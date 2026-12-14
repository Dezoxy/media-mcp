"""Linux permission and process interruption checks on disposable directories."""
import errno
import os
import stat
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from providers.recovery import writer_guard


@unittest.skipUnless(sys.platform == "linux" and os.geteuid() == 0, "requires Linux root")
class WriterGuard(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        root.chmod(0o755)
        self.library = root / "library"
        self.state = root / "state"
        self.relative = "series/example/Season 1/Episode.MKV"
        self.media = self.library / self.relative
        self.media.parent.mkdir(parents=True)
        self.media.symlink_to("/cloud/virtual/synthetic/episode.mkv")
        self.state.mkdir(mode=0o700)
        self.directories = [self.library, self.library / "series", self.media.parent.parent,
                            self.media.parent]
        for directory in self.directories:
            os.chown(directory, 1000, 1000)
            directory.chmod(0o2775)
        self.neighbor = self.directories[1] / "neighbor"
        self.neighbor.mkdir()
        os.chown(self.neighbor, 1000, 1000)

    def verify_restored(self):
        for directory in self.directories:
            info = directory.stat()
            self.assertEqual((info.st_uid, info.st_gid, stat.S_IMODE(info.st_mode)),
                             (1000, 1000, 0o2775))
        self.assertEqual(list(self.state.iterdir()), [])

    def check_competing_writer(self):
        child = os.fork()
        if child == 0:
            try:
                os.setgid(1000)
                os.setuid(1000)
                attempts = [lambda: self.media.unlink(),
                            lambda: self.media.with_name("new.mp4").touch(),
                            lambda: self.media.parent.chmod(0o777)]
                attempts.extend(lambda directory=directory: directory.rename(
                    directory.with_name("moved")) for directory in self.directories[1:])
                for attempt in attempts:
                    try:
                        attempt()
                    except OSError as error:
                        if error.errno in (errno.EPERM, errno.EACCES):
                            continue
                    os._exit(1)
                self.neighbor.rename(self.neighbor.with_name("sibling"))
                (self.neighbor.with_name("sibling") / "new.mp4").touch()
            except Exception:
                os._exit(2)
            os._exit(0)
        _, status = os.waitpid(child, 0)
        self.assertEqual(os.waitstatus_to_exitcode(status), 0)

    def test_uid_1000_cannot_remove_link_or_rename_ancestors(self):
        with writer_guard.protect(self.library, self.relative, self.state) as parent:
            self.assertEqual(os.fstat(parent).st_ino, self.media.parent.stat().st_ino)
            self.check_competing_writer()
        self.assertTrue(self.media.is_symlink())
        self.verify_restored()

    def test_rejects_bad_paths_and_symlink_directories(self):
        for relative in ("other/example.mkv", "series/../example.mkv", "series/example.avi",
                         "/series/example.mkv", "series//example.mp4"):
            with self.subTest(relative=relative), self.assertRaises(ValueError):
                with writer_guard.protect(self.library, relative, self.state):
                    self.fail("guard yielded")
        (self.library / "movies").symlink_to(self.library / "series", target_is_directory=True)
        with self.assertRaises(OSError):
            with writer_guard.protect(self.library, "movies/example.mkv", self.state):
                self.fail("guard yielded")
        self.verify_restored()

    def test_recovers_after_exception_in_guarded_operation(self):
        with self.assertRaises(RuntimeError):
            with writer_guard.protect(self.library, self.relative, self.state):
                raise RuntimeError("synthetic operation failure")
        self.verify_restored()

    def test_recovers_after_process_exits_inside_guard(self):
        child = os.fork()
        if child == 0:
            with writer_guard.protect(self.library, self.relative, self.state):
                os._exit(42)
            os._exit(1)
        _, status = os.waitpid(child, 0)
        self.assertEqual(os.waitstatus_to_exitcode(status), 42)
        self.check_competing_writer()
        with self.assertRaises(ValueError):
            with writer_guard.protect(self.library, self.relative, self.state):
                self.fail("guard yielded with pending intent")
        writer_guard.recover(self.library, self.state)
        writer_guard.recover(self.library, self.state)
        self.verify_restored()

    def test_recovers_after_interruption_between_intent_and_first_mutation(self):
        child = os.fork()
        if child == 0:
            with patch.object(writer_guard.os, "fchown", side_effect=lambda *_: os._exit(42)):
                with writer_guard.protect(self.library, self.relative, self.state):
                    os._exit(1)
        _, status = os.waitpid(child, 0)
        self.assertEqual(os.waitstatus_to_exitcode(status), 42)
        writer_guard.recover(self.library, self.state)
        self.verify_restored()

    def test_parent_blocks_rename_before_child_ownership_changes(self):
        real_chown = os.fchown

        def check_handoff(fd, owner, group):
            info = os.fstat(fd)
            if info.st_uid == 1000 and info.st_ino == self.media.parent.stat().st_ino:
                child = os.fork()
                if child == 0:
                    os.setgid(1000)
                    os.setuid(1000)
                    try:
                        self.media.parent.rename(self.media.parent.with_name("moved"))
                    except PermissionError:
                        os._exit(0)
                    os._exit(1)
                _, status = os.waitpid(child, 0)
                self.assertEqual(os.waitstatus_to_exitcode(status), 0)
            real_chown(fd, owner, group)

        with patch.object(writer_guard.os, "fchown", side_effect=check_handoff):
            with writer_guard.protect(self.library, self.relative, self.state):
                pass
        self.verify_restored()

    def test_recover_preserves_intent_if_directory_inode_is_replaced(self):
        child = os.fork()
        if child == 0:
            with writer_guard.protect(self.library, self.relative, self.state):
                os._exit(42)
            os._exit(1)
        _, status = os.waitpid(child, 0)
        self.assertEqual(os.waitstatus_to_exitcode(status), 42)
        saved = self.media.parent.with_name("held")
        self.media.parent.rename(saved)
        self.media.parent.mkdir(mode=0o755)
        with self.assertRaises(ValueError):
            writer_guard.recover(self.library, self.state)
        self.assertEqual(stat.S_IMODE(self.media.parent.stat().st_mode), 0o2755)
        self.assertTrue((self.state / "writer-guard.json").is_file())
        self.media.parent.rmdir()
        saved.rename(self.media.parent)
        writer_guard.recover(self.library, self.state)
        self.verify_restored()
