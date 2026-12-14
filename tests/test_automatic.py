"""Use dangling links to prove neither preview nor execution needs video bytes."""
import os
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "providers/recovery"))
import automatic as api
sys.path.pop(0)


@unittest.skipUnless(sys.platform == "linux" and os.geteuid() == 0, "requires Linux root")
class Automatic(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.state = root / "state"
        self.state.mkdir(mode=0o700)
        library = root / "library"
        self.link = library / "movies/title/video.mkv"
        self.link.parent.mkdir(parents=True)
        self.old = "/cloud/virtual/old.mkv"
        self.link.symlink_to(self.old)
        self.item = dict(id=1, title="Example", path="/media/movies/title", tmdbId=12,
                         hasFile=True, movieFile={"id": 2})
        self.file = dict(id=2, movieId=1, path=self.item["path"] + "/video.mkv", size=10**10)
        self.body = dict(media_type="movie", id=1)
        self.options = [dict(release_id=7, label="Arr import 7", link="/cloud/virtual/new.mkv")]
        self.enterContext(patch.multiple(api, LIBRARY=library, STATE=self.state,
                          provider=lambda _, key: {"movie/1": self.item, "moviefile/2": self.file}[key],
                          candidates=lambda *_: self.options))

    def test_delete(self):
        doc = api.prepare("delete", self.body)
        self.assertEqual(list(self.state.iterdir()), [])
        rev = api.digest(doc)
        api.change(doc, rev)
        self.assertFalse(os.path.lexists(self.link))
        record = self.state / (rev + ".json")
        self.assertIn(self.old, record.read_text())
        self.assertLess(record.stat().st_size, 4096)
        self.assertTrue((self.state / (rev + ".completed")).exists())

    def test_replace(self):
        self.assertNotIn("link", api.prepare("candidates", self.body)["candidates"][0])
        doc = api.prepare("replace", dict(self.body, release_id=7))
        api.change(doc, api.digest(doc))
        self.assertEqual(os.readlink(self.link), self.options[0]["link"])
        with self.assertRaises(ValueError):
            api.change(doc, api.digest(doc))

    def test_changed_link(self):
        doc = api.prepare("delete", self.body)
        self.link.unlink()
        self.link.symlink_to("/cloud/virtual/changed.mkv")
        with self.assertRaises(ValueError):
            api.change(doc, api.digest(doc))
        self.assertTrue(self.link.is_symlink())
        self.assertEqual(list(self.state.iterdir()), [])

    def test_unresolved(self):
        doc = api.prepare("delete", self.body)
        (self.state / "pending").touch()
        with self.assertRaises(FileExistsError):
            api.change(doc, api.digest(doc))
        self.assertTrue(self.link.is_symlink())

    def test_regular_file(self):
        self.link.unlink()
        self.link.touch()
        with self.assertRaises(ValueError):
            api.prepare("delete", self.body)

    def test_isolated_lookup_and_confirm(self):
        self.state.parent.chmod(0o755)
        lock = self.state.parent / "lock"
        lock.touch()
        with patch.object(api, "LOCK", lock), lock.open("rb") as listener:
            preview = api.process("/v3/delete/preview", self.body, listener)
            self.assertEqual(list(self.state.iterdir()), [])
            with self.assertRaises(ValueError):
                api.process("/v3/delete", dict(self.body, revision="wrong"), listener)
            self.assertTrue(self.link.is_symlink())
            result = api.process("/v3/delete", dict(self.body, revision=preview["revision"]), listener)
            self.assertEqual(result["status"], "completed")
