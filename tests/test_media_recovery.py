"""Disposable Linux fixture. Only the read-only mount check and Arr HTTP are mocked."""
import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import sys

from providers.recovery import helper


def checksum(data):
    return hashlib.sha256(data).hexdigest()


class Recovery(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name).resolve()
        self.backup = root / "backup"
        self.library = root / "library"
        self.exchange = self.library / ".media-recovery"
        self.exchange.mkdir(parents=True, mode=0o700)
        self.live = self.library / "Movie.mkv"
        self.live.symlink_to("/synthetic/offline/movie.mkv")
        data = b"synthetic recovered bytes"
        sub = self.backup / "9"
        sub.mkdir(parents=True)
        self.original = sub / "original"
        self.original.write_bytes(data)
        self.item = dict(id=14, hasFile=True, movieFile={"id": 17}, tmdbId=33,
                         path="/media", title="Example")
        self.file = dict(id=17, size=len(data), path="/media/Movie.mkv", movieId=14)
        doc = dict(item=self.item, file=self.file, link=str(self.live.readlink()), sha256=checksum(data))
        contents = json.dumps(doc).encode()
        self.metadata = sub / "metadata.json"
        self.metadata.write_bytes(contents)
        self.row = dict(id=9, media_type="movie", arr_id=14, file_id=17, size=len(data),
                        arr_path=self.file["path"], relative_path=self.live.name, link=doc["link"],
                        sha256=doc["sha256"], metadata_size=len(contents), metadata_sha256=checksum(contents))
        self.writes = []

        def upstream(kind, method, resource):
            self.assertEqual(kind, "movie")
            if method == "ABSENT":
                self.assertEqual(resource, "movie/14")
                return bool(self.writes)
            if method == "DELETE":
                self.writes.append(resource)
                return None
            self.assertEqual(method, "GET")
            return {"movie/14": self.item, "moviefile/17": self.file}[resource]

        fake = patch.object(helper, "provider", upstream)
        fake.start()
        self.addCleanup(fake.stop)

    def enroll(self):
        return helper.Entry(self.row, self.backup, self.library, self.exchange)

    def test_writable_or_unmounted_snapshot_is_ineligible(self):
        with self.assertRaises(ValueError):
            self.enroll()

    @patch.object(helper, "readonly")
    def test_no_partial_data_missing_metadata_or_unrelated_paths(self, _):
        for name, value in (("relative_path", "../Movie.mkv"), ("arr_path", "/media/Other.mkv"),
                            ("metadata_sha256", "0" * 64), ("size", 999), ("sha256", "1" * 64)):
            with self.subTest(field=name), patch.dict(self.row, {name: value}), self.assertRaises(ValueError):
                self.enroll()
        self.original.unlink()
        self.original.symlink_to(self.metadata)
        with self.assertRaises(ValueError):
            self.enroll()

    @patch.object(helper, "readonly")
    def test_drift_blocks_mutation(self, _):
        entry = self.enroll()
        args = {"id": 9, "remove_record": True}
        preview = entry.perform("delete", args, False)
        self.item["title"] = "Changed"
        with self.assertRaises(ValueError):
            entry.perform("delete", dict(args, revision=preview["revision"]), True)
        self.metadata.write_text("changed")
        with self.assertRaises(ValueError):
            entry.perform("delete", args, False)
        self.assertTrue(self.live.is_symlink())
        self.assertFalse(self.writes)

    @unittest.skipUnless(sys.platform == "linux", "requires Linux renameat2")
    @patch.object(helper, "readonly")
    def test_single_record_delete_and_replay(self, _):
        entry = self.enroll()
        args = {"id": 9, "remove_record": True}
        approval = dict(args, revision=entry.preview("delete", args)["revision"])
        result = entry.perform("delete", approval, True)
        self.assertEqual(result["status"], "completed")
        self.assertTrue(entry.quarantine.is_symlink())
        self.assertFalse(helper.enroll([self.row], self.backup, self.library, self.exchange))
        self.assertFalse(self.live.is_symlink())
        with self.assertRaises(ValueError):
            entry.perform("delete", approval, True)
        self.assertEqual(self.writes, ["movie/14?deleteFiles=false&addImportExclusion=false"])

    @unittest.skipUnless(sys.platform == "linux", "requires Linux renameat2")
    @patch.object(helper, "readonly")
    def test_atomic_exchange_preserves_link(self, _):
        data = b"new verified release"
        self.row.update(release_id=27, release_sha256=checksum(data), release_size=len(data))
        incoming = self.exchange / "9-27.ready"
        incoming.write_bytes(data)
        entry = self.enroll()
        args = {"id": 9, "release_id": 27}
        approval = dict(args, revision=entry.preview("replace", args)["revision"])
        entry.perform("replace", approval, True)
        self.assertTrue(incoming.is_symlink())
        self.assertFalse(helper.enroll([self.row], self.backup, self.library, self.exchange))
        self.assertEqual(self.live.read_bytes(), data)
        self.assertFalse(self.writes)
