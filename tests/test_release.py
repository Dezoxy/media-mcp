"""Release validation through the CLI against disposable Git repositories."""

import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "release.py"
NOTES = "Release v2026.12.0\n\nAdd release support.\n\nBreaking: none"


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        repo = tempfile.TemporaryDirectory()
        self.addCleanup(repo.cleanup)
        self.directory = repo.name
        self.env = {
            **os.environ,
            "GIT_AUTHOR_NAME": "Fixture",
            "GIT_AUTHOR_EMAIL": "fixture@example.test",
            "GIT_AUTHOR_DATE": "2026-12-01T00:01:00+01:00",
            "GIT_COMMITTER_NAME": "Fixture",
            "GIT_COMMITTER_EMAIL": "fixture@example.test",
            "GIT_COMMITTER_DATE": "2026-12-01T00:01:00+01:00",
        }
        self.git("init", "--initial-branch=main")
        self.git("commit", "--allow-empty", "-m", "Released")
        self.commit = self.git("rev-parse", "HEAD")
        self.git("update-ref", "refs/remotes/origin/main", self.commit)

    def git(self, *args):
        return subprocess.check_output(
            ["git", *args], cwd=self.directory, env=self.env, text=True
        ).strip()

    def tag(self, name, notes=NOTES):
        self.git("tag", "-a", name, "-m", notes)

    def validate(self, name, sha=None):
        return subprocess.run(
            [sys.executable, SCRIPT, name, sha or self.commit],
            cwd=self.directory,
            env=self.env,
            capture_output=True,
            text=True,
            check=False,
        )

    def assert_rejected(self, name, sha=None):
        result = self.validate(name, sha)
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "")

    def test_prints_annotation_and_accepts_past_tag_after_next_release(self):
        self.tag("v2026.12.0")
        self.tag("v2026.12.1")
        result = self.validate("v2026.12.0")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, NOTES + "\n")
        self.assertEqual(self.validate("v2026.12.1").returncode, 0)

    def test_rejects_lightweight_tag(self):
        self.git("tag", "v2026.12.0")
        self.assert_rejected("v2026.12.0")

    def test_rejects_invalid_date_components_and_month_mismatch(self):
        for name in ("v2026.2.0", "v2026.02.0", "v2026.13.0", "v2026.12.00"):
            with self.subTest(name=name):
                self.tag(name)
                self.assert_rejected(name)

    def test_rejects_skipped_sequence(self):
        self.tag("v2026.12.0")
        self.tag("v2026.12.2")
        self.assert_rejected("v2026.12.2")

    def test_rejects_blank_breaking_line(self):
        self.tag("v2026.12.0", "Body\n\nBreaking: \n\nMore prose")
        self.assert_rejected("v2026.12.0")

    def test_rejects_wrong_commit_and_commit_ahead_of_main(self):
        self.git("commit", "--allow-empty", "-m", "Outside origin main")
        new = self.git("rev-parse", "HEAD")
        self.tag("v2026.12.0")
        self.assert_rejected("v2026.12.0")
        self.assert_rejected("v2026.12.0", new)

    def test_accepts_ancestor_of_origin_main(self):
        self.tag("v2026.12.0")
        self.git("commit", "--allow-empty", "-m", "Subsequent change")
        self.git("update-ref", "refs/remotes/origin/main", "HEAD")
        self.assertEqual(self.validate("v2026.12.0").returncode, 0)
