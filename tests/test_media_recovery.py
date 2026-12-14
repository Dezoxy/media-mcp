"""Disposable Linux fixture. Only the read-only mount check and Arr HTTP are mocked."""
import hashlib
import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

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
        self.live.symlink_to("/cloud/virtual/synthetic/movie.mkv")
        recorded_size = 10000
        sub = self.backup / "9"
        sub.mkdir(parents=True)
        self.item = {"id": 14, "hasFile": True, "movieFile": {"id": 17}, "tmdbId": 33,
                         "path": "/media", "title": "Example"}
        self.file = {"id": 17, "size": recorded_size, "path": "/media/Movie.mkv", "movieId": 14}
        doc = {"item": self.item, "file": self.file, "link": str(self.live.readlink())}
        contents = json.dumps(doc).encode()
        self.metadata = sub / "metadata.json"
        self.metadata.write_bytes(contents)
        self.row = {"id": 9, "media_type": "movie", "arr_id": 14, "file_id": 17, "size": recorded_size,
                        "arr_path": self.file["path"], "relative_path": self.live.name, "link": doc["link"],
                        "metadata_size": len(contents), "metadata_sha256": checksum(contents)}
        def upstream(kind, resource):
            self.assertEqual(kind, "movie")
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
    def test_no_incorrect_metadata_or_unrelated_paths(self, _):
        for name, value in (("relative_path", "../Movie.mkv"), ("arr_path", "/media/Other.mkv"),
                            ("metadata_sha256", "0" * 64), ("size", 999), ("link", "/different")):
            with self.subTest(field=name), patch.dict(self.row, {name: value}), self.assertRaises(ValueError):
                self.enroll()
        self.metadata.rename(self.metadata.with_suffix(".old"))
        self.metadata.symlink_to(self.metadata.with_suffix(".old"))
        with self.assertRaises(ValueError):
            self.enroll()

    @patch.object(helper, "readonly")
    def test_drift_blocks_mutation(self, _):
        entry = self.enroll()
        args = {"id": 9}
        preview = entry.perform("delete", args, False)
        self.item["title"] = "Changed"
        with self.assertRaises(ValueError):
            entry.perform("delete", dict(args, revision=preview["revision"]), True)
        self.metadata.write_text("changed")
        with self.assertRaises(ValueError):
            entry.perform("delete", args, False)
        self.assertTrue(self.live.is_symlink())

    @patch.object(helper, "readonly")
    def test_record_removal_field_is_ineligible(self, _):
        entry = self.enroll()
        for value in (True, False, None):
            with self.subTest(value=value), self.assertRaises(ValueError):
                entry.preview("delete", {"id": 9, "remove_record": value})
        self.assertTrue(self.live.is_symlink())
        self.assertFalse(entry.receipt.exists())

    @patch.object(helper, "readonly")
    def test_failed_mutation_keeps_claim_and_blocks_replay(self, _):
        entry = self.enroll()
        args = {"id": 9}
        revision = entry.preview("delete", args)["revision"]
        approval = dict(args, revision=revision)
        with patch.object(helper, "rename", side_effect=OSError), self.assertRaises(OSError):
            entry.perform("delete", approval, True)
        self.assertEqual(json.loads(entry.receipt.read_text())["revision"], revision)
        self.assertFalse(entry.completion.exists())
        self.assertTrue(self.live.is_symlink())
        with self.assertRaises(ValueError):
            entry.perform("delete", approval, True)
        self.assertFalse(helper.enroll([self.row], self.backup, self.library, self.exchange))

    @unittest.skipUnless(sys.platform == "linux", "requires Linux renameat2")
    @patch.object(helper, "readonly")
    def test_quarantine_and_replay(self, _):
        entry = self.enroll()
        args = {"id": 9}
        approval = dict(args, revision=entry.preview("delete", args)["revision"])
        result = entry.perform("delete", approval, True)
        self.assertEqual(result["status"], "completed")
        self.assertTrue(entry.quarantine.is_symlink())
        self.assertFalse(helper.enroll([self.row], self.backup, self.library, self.exchange))
        self.assertFalse(self.live.is_symlink())
        with self.assertRaises(ValueError):
            entry.perform("delete", approval, True)
        self.assertEqual(result["remove_record"], False)
        self.assertTrue(result["link_verified"])
        self.assertFalse(result["replacement_link_verified"])
        self.assertTrue(result["metadata_verified"])
        self.assertNotIn("offline_verified", result)
        self.assertEqual(entry.quarantine.readlink(), Path(self.row["link"]))
        claim = json.loads(entry.receipt.read_text())
        self.assertEqual(claim["revision"], approval["revision"])
        self.assertEqual(claim["metadata_path"], "9/metadata.json")
        self.assertEqual(claim["metadata_sha256"], self.row["metadata_sha256"])
        self.assertEqual(entry.completion.read_text(), approval["revision"])
        self.assertEqual(list(self.metadata.parent.iterdir()), [self.metadata])

    @unittest.skipUnless(sys.platform == "linux", "requires Linux renameat2")
    @patch.object(helper, "readonly")
    def test_atomic_exchange_preserves_link(self, _):
        target = "/cloud/virtual/synthetic/release.mkv"
        self.row.update(release_id=27, release_link=target)
        incoming = self.exchange / "9-27.ready"
        incoming.symlink_to(target)
        entry = self.enroll()
        args = {"id": 9, "release_id": 27}
        approval = dict(args, revision=entry.preview("replace", args)["revision"])
        result = entry.perform("replace", approval, True)
        self.assertTrue(result["replacement_link_verified"])
        self.assertEqual(incoming.readlink(), Path(self.row["link"]))
        self.assertFalse(helper.enroll([self.row], self.backup, self.library, self.exchange))
        self.assertEqual(self.live.readlink(), Path(target))

    @patch.object(helper, "readonly")
    def test_invalid_staged_release_is_ineligible(self, _):
        incoming = self.exchange / "9-27.ready"
        target = "/cloud/virtual/synthetic/release.mkv"
        self.row.update(release_id=27, release_link=target)
        incoming.write_bytes(b"fixture regular file")
        with self.assertRaises(ValueError):
            self.enroll()
        incoming.unlink()
        for invalid in (
            self.row["link"], "cloud/virtual/synthetic/release.mkv",
            "/other/virtual/synthetic/release.mkv", "/cloud/virtuality/release.mkv",
            "/cloud/virtual/../release.mkv", "/cloud/virtual/./release.mkv",
            "/cloud/virtual//release.mkv", "/cloud/virtual/release.mkv/",
            "/cloud/virtual/release.mp4",
        ):
            with self.subTest(target=invalid), patch.dict(self.row, {"release_link": invalid}):
                incoming.symlink_to(invalid)
                try:
                    with self.assertRaises(ValueError):
                        self.enroll()
                finally:
                    incoming.unlink()
        incoming.symlink_to("/cloud/virtual/wrong.mkv")
        with self.assertRaises(ValueError):
            self.enroll()

    @patch.object(helper, "readonly")
    def test_staged_link_identity_drift_blocks_mutation(self, _):
        incoming = self.exchange / "9-27.ready"
        target = "/cloud/virtual/synthetic/release.mkv"
        self.row.update(release_id=27, release_link=target)
        incoming.symlink_to(target)
        entry = self.enroll()
        args = {"id": 9, "release_id": 27}
        revision = entry.preview("replace", args)["revision"]
        incoming.rename(incoming.with_suffix(".expired"))
        incoming.symlink_to(target)
        with self.assertRaises(ValueError):
            entry.perform("replace", dict(args, revision=revision), True)
        self.assertEqual(self.live.readlink(), Path(self.row["link"]))
        self.assertFalse(entry.receipt.exists())

    @patch.object(helper, "readonly")
    def test_legacy_and_partial_manifests_are_ineligible(self, _):
        for extra in (
            {"sha256": "0" * 64},
            {"release_id": 27, "release_sha256": "0" * 64, "release_size": 10000},
            {"release_id": 27},
            {"release_link": "/cloud/virtual/synthetic/release.mkv"},
        ):
            with self.subTest(extra=extra), patch.dict(self.row, extra), self.assertRaises(ValueError):
                self.enroll()
        for rows in ({}, [None], [{}]):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                helper.enroll(rows, self.backup, self.library, self.exchange)
