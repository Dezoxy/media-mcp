import importlib.util
import io
import unittest
from pathlib import Path
from unittest.mock import patch


spec = importlib.util.spec_from_file_location(
    "link_candidates", Path(__file__).resolve().parents[1] / "providers/recovery/candidates.py",
)
discovery = importlib.util.module_from_spec(spec)
spec.loader.exec_module(discovery)


ORIGINAL = "a" * 40
ALTERNATIVE = "b" * 40
LINK = "/cloud/virtual/movies/example.mkv"
ALTERNATE = "movies/example-alternate.mkv"


def imported(release_id, file_id, info_hash, name, kind="movie"):
    return {
        "id": release_id,
        f"{kind}Id": 10,
        "seriesId": 15,
        "eventType": "downloadFolderImported",
        "downloadId": info_hash.upper(),
        "data": {"fileId": str(file_id), "droppedPath": f"/media/staging/{name}"},
    }


class CandidateDiscovery(unittest.TestCase):
    def setUp(self):
        self.item = {"id": 10, "hasFile": True, "movieFile": {"id": 20}, "imdbId": "tt1000001"}
        self.file = {"id": 20, "movieId": 10, "path": "/media/library/example.mkv", "size": 1234}
        self.history = [
            imported(42, 20, ORIGINAL, "example.mkv"),
            imported(41, 19, ALTERNATIVE, "example-alternate.mkv"),
        ]
        self.stub = {
            "hash": ALTERNATIVE, "file_index": 0, "fuse_path": ALTERNATE,
            "path": "/synthetic/stubs/" + ALTERNATE, "size": 5678, "imdb": self.item["imdbId"],
        }
        self.stubs = [self.stub]
        self.kind = "movie"
        self.total = None

    def metadata(self, resource, limit):
        if resource.startswith("list?"):
            self.assertEqual(resource, "list?type=movies" if self.kind == "movie" else "list?type=tv")
            return self.stubs
        self.assertEqual(resource, f"file?hash={self.stub['hash']}&file_index={self.stub['file_index']}")
        return {
            "hash": self.stub["hash"], "file_index": self.stub["file_index"],
            "stub": {**self.stub, "type": "movie" if self.kind == "movie" else "tv"},
        }

    def discover(self):
        with patch.object(discovery, "_arr_history", return_value={
            "page": 1, "pageSize": discovery.HISTORY_LIMIT,
            "totalRecords": self.total if self.total is not None else len(self.history),
            "records": self.history,
        }) as arr, patch.object(discovery, "_flodni", side_effect=self.metadata):
            result = discovery.candidates(self.kind, self.item, self.file, LINK)
            arr.assert_called_once_with(self.kind, 10)
            return result

    def test_exact_import_and_file_evidence_is_re_resolved(self):
        self.assertEqual(self.discover(), [
            {"release_id": 41, "label": "Arr import 41", "link": "/cloud/virtual/" + ALTERNATE},
        ])
        self.stub["hash"] = "d" * 40
        self.assertEqual(self.discover(), [])

    def test_same_title_metadata_without_import_is_insufficient(self):
        self.history.pop()
        self.assertEqual(self.discover(), [])

    def test_conflicting_original_mapping_blocks_discovery(self):
        self.stubs.append({**self.stub, "fuse_path": "movies/example.mkv"})
        self.assertEqual(self.discover(), [])

    def test_duplicate_arr_import_blocks_release(self):
        self.history.append({**self.history[1], "id": 44})
        self.assertEqual(self.discover(), [])

    def test_truncated_history_blocks_discovery(self):
        self.total = len(self.history) + 1
        self.assertEqual(self.discover(), [])

    def test_duplicate_index_or_path_blocks_release(self):
        self.stubs.append({**self.stub, "fuse_path": "other/example.mkv"})
        self.assertEqual(self.discover(), [])
        self.stubs[-1] = {**self.stub, "hash": "c" * 40}
        self.assertEqual(self.discover(), [])

    def test_noncanonical_path_blocks_release(self):
        self.stub["fuse_path"] = "movies/../example-alternate.mkv"
        self.assertEqual(self.discover(), [])

    def test_file_detail_disagreement_blocks_release(self):
        metadata = self.metadata

        def disagreement(resource, limit):
            response = metadata(resource, limit)
            if resource.startswith("file?"):
                response["stub"]["size"] += 1
            return response

        self.metadata = disagreement
        self.assertEqual(self.discover(), [])

    def test_sonarr_requires_exact_episode_coordinates_and_series(self):
        self.kind = "episode"
        self.item = {
            "id": 10, "hasFile": True, "episodeFileId": 20, "seriesId": 15,
            "seasonNumber": 0, "episodeNumber": 3,
        }
        self.history = [
            imported(42, 20, ORIGINAL, "example.mkv", "episode"),
            imported(41, 19, ALTERNATIVE, "example-alternate.mkv", "episode"),
        ]
        self.stub["episode"] = 3  # Flodni omits season zero.
        self.assertEqual(len(self.discover()), 1)
        self.stub["episode"] = 4
        self.assertEqual(self.discover(), [])
        self.stub["episode"] = 3
        self.history[1]["seriesId"] = 16
        self.assertEqual(self.discover(), [])

    def test_flodni_uses_fixed_read_only_endpoint_and_bearer_token(self):
        with patch.object(Path, "open", return_value=io.StringIO("synthetic-token\n")), patch.object(
            discovery.http.client, "HTTPConnection",
        ) as connect:
            response = connect.return_value.getresponse.return_value
            response.status = 200
            response.read.return_value = b"[]"
            self.assertEqual(discovery._flodni("list?type=movies", 1024), [])
            connect.assert_called_once_with("flodni", 9080, timeout=2)
            connect.return_value.request.assert_called_once_with(
                "GET", "/api/library/list?type=movies", headers={"Authorization": "Bearer synthetic-token"},
            )
            response.read.assert_called_once_with(1025)
            connect.return_value.close.assert_called_once_with()

    def test_unavailable_metadata_is_fail_closed(self):
        with patch.object(discovery, "_arr_history", side_effect=OSError("private request")):
            self.assertEqual(discovery.candidates("movie", self.item, self.file, LINK), [])


if __name__ == "__main__":
    unittest.main()
