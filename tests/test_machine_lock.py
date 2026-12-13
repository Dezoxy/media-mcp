"""The machine's test lock: one suite or test database at a time on one machine.

`scripts/machine_lock.sh` is sourced by the Makefile recipes that start a
suite or a container (docs/working-fast.md, "One test lock for the machine";
this base's own Makefile has no such recipe, so nothing here takes the lock
but these tests). It takes one exclusive `flock` in the recipe's own
shell, so a second session's run on the same machine waits and says who holds
the lock, and one that waited too long runs nothing. These tests source it as
a recipe does (`/bin/sh`, the label in `MACHINE_LOCK_LABEL`), each with a lock
folder of its own (`MACHINE_LOCK_DIR`), so they never meet a real run's lock.

The order of two runs is read from files the commands leave, never from a
sleep, and every wait on a file has a deadline: a hang would otherwise end as
a cancelled job with no message.

Run: python3 -m unittest discover -s tests
"""

import os
import re
import shutil
import signal
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRIPT = ROOT / "scripts" / "machine_lock.sh"
DEADLINE_SECONDS = 30
HOLD = "touch started; while [ ! -e release ]; do sleep 0.05; done; touch first-done"


@unittest.skipUnless(shutil.which("flock"), "needs flock, as the lock does")
class MachineLock(unittest.TestCase):
    def setUp(self) -> None:
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.work = Path(folder.name)
        self.locks = self.work / "locks"
        self.started: list[subprocess.Popen[str]] = []
        self.addCleanup(self.stop_what_is_left)

    def stop_what_is_left(self) -> None:
        (self.work / "release").touch()
        for process in self.started:
            try:
                process.wait(DEADLINE_SECONDS)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait()

    def start(self, label: str, command: str, **env: str) -> subprocess.Popen[str]:
        return self.run_as(
            label,
            ["/bin/sh", "-c", f'MACHINE_LOCK_LABEL={label} . "{SCRIPT}" && {command}'],
            **env,
        )

    def run_as(
        self, label: str, arguments: list[str], **env: str
    ) -> subprocess.Popen[str]:
        # The caller's own settings for the lock are not the test's.
        outer = {
            k: v
            for k, v in os.environ.items()
            if k not in ("MACHINE_LOCK_WAIT", "MACHINE_LOCK_LABEL", "MAKEFLAGS")
        }
        with (self.work / f"{label}.err").open("w", encoding="utf-8") as errors:
            process = subprocess.Popen(
                arguments,
                cwd=self.work,
                env={**outer, "MACHINE_LOCK_DIR": str(self.locks), **env},
                stdout=subprocess.DEVNULL,
                stderr=errors,
                text=True,
            )
        self.started.append(process)
        return process

    def said(self, label: str) -> str:
        return (self.work / f"{label}.err").read_text(encoding="utf-8")

    def wait_for(self, what: str, happened) -> None:
        deadline = time.monotonic() + DEADLINE_SECONDS
        while not happened():
            if time.monotonic() > deadline:
                self.fail(f"waited {DEADLINE_SECONDS} s for {what}")
            time.sleep(0.02)

    def test_a_run_gets_the_lock_records_itself_and_keeps_its_own_status(self) -> None:
        run = self.start("alone", "touch ran; exit 7")

        self.assertEqual(run.wait(DEADLINE_SECONDS), 7)
        self.assertTrue((self.work / "ran").exists())
        holder = (self.locks / "tests.holder").read_text(encoding="utf-8")
        self.assertRegex(
            holder,
            rf"^alone in {re.escape(str(self.work))} since "
            r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ \(pid \d+\)\n$",
        )
        self.assertEqual(self.said("alone"), "")

    def test_a_second_run_waits_for_the_first_and_says_who_holds_the_lock(self) -> None:
        self.start("first", HOLD)
        self.wait_for("the first run to start", (self.work / "started").exists)
        second = self.start(
            "second", "[ -e first-done ] && touch in-order; touch second-done"
        )
        self.wait_for("the second run to say it waits", lambda: self.said("second"))

        self.assertFalse((self.work / "second-done").exists())
        self.assertRegex(
            self.said("second"),
            r"^machine lock: held by first in \S+ since \S+ \(pid \d+\); "
            rf"second in {re.escape(str(self.work))} waits up to 1800 s\n$",
        )

        (self.work / "release").touch()
        self.assertEqual(second.wait(DEADLINE_SECONDS), 0)
        self.assertTrue((self.work / "in-order").exists())
        # The lock's record is the one who holds it now.
        holder = (self.locks / "tests.holder").read_text(encoding="utf-8")
        self.assertTrue(holder.startswith("second in "), holder)

    def test_a_run_that_waited_too_long_runs_nothing_and_fails(self) -> None:
        self.start("first", HOLD)
        self.wait_for("the first run to start", (self.work / "started").exists)

        late = self.start("late", "touch late-ran", MACHINE_LOCK_WAIT="1")

        self.assertEqual(late.wait(DEADLINE_SECONDS), 75)
        self.assertFalse((self.work / "late-ran").exists())
        said = self.said("late").splitlines()
        self.assertEqual(len(said), 2, said)
        self.assertIn("held by first in ", said[0])
        self.assertRegex(
            said[1],
            r"^machine lock: still held after 1 s by first in .*; nothing was run$",
        )

    def test_a_wait_of_zero_is_no_way_past_a_held_lock(self) -> None:
        self.start("first", HOLD)
        self.wait_for("the first run to start", (self.work / "started").exists)

        hasty = self.start("hasty", "touch hasty-ran", MACHINE_LOCK_WAIT="0")

        self.assertEqual(hasty.wait(DEADLINE_SECONDS), 75)
        self.assertFalse((self.work / "hasty-ran").exists())

    def test_the_lock_is_free_again_when_its_run_has_ended(self) -> None:
        self.assertEqual(self.start("one", "exit 3").wait(DEADLINE_SECONDS), 3)

        after = self.start("two", "touch two-ran", MACHINE_LOCK_WAIT="0")

        self.assertEqual(after.wait(DEADLINE_SECONDS), 0)
        self.assertTrue((self.work / "two-ran").exists())
        self.assertEqual(self.said("two"), "")

    def test_a_wait_that_is_no_number_of_seconds_runs_nothing(self) -> None:
        for value in ("soon", "-1", "1.5", ""):
            with self.subTest(value=value):
                label = f"bad{len(self.started)}"
                run = self.start(label, "touch bad-ran", MACHINE_LOCK_WAIT=value)

                if value == "":
                    # An empty value is an unset one: the default.
                    self.assertEqual(run.wait(DEADLINE_SECONDS), 0)
                    (self.work / "bad-ran").unlink()
                    continue
                self.assertEqual(run.wait(DEADLINE_SECONDS), 64)
                self.assertFalse((self.work / "bad-ran").exists())
                self.assertIn("MACHINE_LOCK_WAIT", self.said(label))

    def test_a_recipe_that_gave_up_waiting_removes_nothing_and_runs_no_trap(
        self,
    ) -> None:
        # The shape of a recipe with a test database: `set -e`, the lock, the removal of the
        # containers of its name, the exit trap that removes them again. A run
        # that gave up must reach neither: both would end the holder's database.
        self.start("first", HOLD)
        self.wait_for("the first run to start", (self.work / "started").exists)

        late = self.run_as(
            "late",
            [
                "/bin/sh",
                "-c",
                f'set -e; MACHINE_LOCK_LABEL=late . "{SCRIPT}"; touch removed; '
                "trap 'touch trap-ran' EXIT; touch late-ran",
            ],
            MACHINE_LOCK_WAIT="0",
        )

        self.assertEqual(late.wait(DEADLINE_SECONDS), 75)
        for left in ("removed", "trap-ran", "late-ran"):
            self.assertFalse((self.work / left).exists(), left)

    def test_a_process_the_run_left_behind_still_holds_the_lock(self) -> None:
        # The shell that took the lock is gone and a process it started is
        # not: that is still load on the machine, and the lock says so.
        gone = self.start("gone", f"{{ {HOLD}; }} &")
        self.assertEqual(gone.wait(DEADLINE_SECONDS), 0)
        self.wait_for("the child to start", (self.work / "started").exists)

        refused = self.start("refused", "touch refused-ran", MACHINE_LOCK_WAIT="0")
        self.assertEqual(refused.wait(DEADLINE_SECONDS), 75)
        self.assertFalse((self.work / "refused-ran").exists())

        (self.work / "release").touch()
        after = self.start("after", "touch after-ran")
        self.assertEqual(after.wait(DEADLINE_SECONDS), 0)
        self.assertTrue((self.work / "after-ran").exists())

    @unittest.skipUnless(shutil.which("make"), "needs make")
    def test_a_sigterm_to_make_ends_the_run_and_frees_the_lock(self) -> None:
        # The idiom docs/working-fast.md gives for a recipe. Without `exec`
        # make's shell dies at the signal and the run lives on, holding the
        # lock, which is what `timeout 600 make pytest` would leave behind.
        (self.work / "Makefile").write_text(
            f'MACHINE_LOCK = MACHINE_LOCK_LABEL=$@ . "{SCRIPT}"\n'
            "held:\n"
            "\t$(MACHINE_LOCK) && exec /bin/sh -c "
            "'touch started; while :; do sleep 0.05; done'\n",
            encoding="utf-8",
        )
        make = self.run_as("make", ["make", "held"])
        self.wait_for("the run to start", (self.work / "started").exists)

        make.send_signal(signal.SIGTERM)
        self.assertNotEqual(make.wait(DEADLINE_SECONDS), 0)

        # The run's last `sleep` may outlive it by its 0.05 s: wait, not 0.
        after = self.start("after", "touch after-ran", MACHINE_LOCK_WAIT="5")
        self.assertEqual(after.wait(DEADLINE_SECONDS), 0)
        self.assertTrue((self.work / "after-ran").exists())

    def test_a_lock_file_that_cannot_be_opened_runs_nothing(self) -> None:
        (self.work / "locks").write_text("a file where the folder should be")

        for shell in ("/bin/sh", shutil.which("bash")):
            if shell is None:
                continue
            with self.subTest(shell=shell):
                label = Path(shell).name
                run = self.run_as(
                    label,
                    [shell, "-c", f'MACHINE_LOCK_LABEL=x . "{SCRIPT}" && touch ran'],
                )

                self.assertNotEqual(run.wait(DEADLINE_SECONDS), 0)
                self.assertFalse((self.work / "ran").exists())
                self.assertNotIn("still held", self.said(label))

    def test_the_holder_not_yet_written_is_said_so(self) -> None:
        # The first run has the lock and has not written its record yet: a
        # stand-in holds the lock file itself and writes none.
        self.locks.mkdir()
        self.started.append(
            subprocess.Popen(
                ["flock", str(self.locks / "tests.lock"), "/bin/sh", "-c", HOLD],
                cwd=self.work,
            )
        )
        self.wait_for("the stand-in to start", (self.work / "started").exists)

        late = self.start("late", "touch late-ran", MACHINE_LOCK_WAIT="0")

        self.assertEqual(late.wait(DEADLINE_SECONDS), 75)
        self.assertIn("held by (holder not yet recorded)", self.said("late"))


class WithoutFlock(unittest.TestCase):
    def test_a_machine_without_flock_runs_the_command_and_says_so(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            empty = Path(folder, "bin")
            empty.mkdir()
            run = subprocess.run(
                [
                    "/bin/sh",
                    "-c",
                    f'MACHINE_LOCK_LABEL=bare . "{SCRIPT}" && : >ran',
                ],
                cwd=folder,
                env={
                    "PATH": str(empty),
                    "MACHINE_LOCK_DIR": str(Path(folder, "locks")),
                },
                capture_output=True,
                text=True,
                check=False,
            )

            self.assertEqual(run.returncode, 0, run.stderr)
            self.assertTrue(Path(folder, "ran").exists())
            self.assertEqual(
                run.stderr,
                "machine lock: no flock on this machine, bare runs without the lock\n",
            )
            self.assertFalse(Path(folder, "locks").exists())


if __name__ == "__main__":
    unittest.main()
