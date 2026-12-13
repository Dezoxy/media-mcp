# shellcheck shell=sh
# One test lock for the machine. Source it from the Makefile recipes that start
# a suite, a test database or another container (docs/working-fast.md, "One
# test lock for the machine", shows the lines). SOURCED, never run: the
# shell of the recipe then holds one exclusive flock until it ends, with every
# process it starts. Two agent sessions on one machine, each in a worktree of
# its own, then never run a suite or a test database at once: the second waits
# and says who holds the lock, and one that waited too long runs nothing
# (exit 75).
#
# Why sourced and not a wrapper around a second target: the recipes stay under
# their own names, `make -n` prints the line and takes no lock (a line that
# holds $(MAKE) runs under -n), and the kernel frees the lock when the last
# process of the run is gone, however it ended.
#
# What it reads:
#   MACHINE_LOCK_LABEL  who asks (the make target); for the messages only.
#   MACHINE_LOCK_WAIT   whole seconds to wait for a held lock (default 1800).
#                       0 does not wait; it is no way past a held lock.
#   MACHINE_LOCK_DIR    where the lock and its record live (default
#                       ~/.cache/machine-locks, so every repository on the
#                       machine that uses this file shares the one lock). It
#                       exists for the tests of this file: another folder is
#                       another lock.
#
# What it is not: a lock on the test runner. A test file run by hand takes
# none. Without flock on the machine it says so and the run goes on. It has no
# switch for CI: a variable that CI sets is one a person can set too, and an
# uncontended lock on a fresh runner costs nothing.
#
# POSIX sh (recipes run in /bin/sh). It uses descriptor 9 and names that start
# with machine_lock_.

machine_lock_label="${MACHINE_LOCK_LABEL:-a run}"
if ! command -v flock >/dev/null 2>&1; then
  echo "machine lock: no flock on this machine, $machine_lock_label runs without the lock" >&2
else
  machine_lock_wait="${MACHINE_LOCK_WAIT:-1800}"
  case "$machine_lock_wait" in
    *[!0-9]*)
      echo "machine lock: MACHINE_LOCK_WAIT is whole seconds, not '$machine_lock_wait'; nothing was run" >&2
      exit 64
      ;;
  esac
  machine_lock_dir="${MACHINE_LOCK_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/machine-locks}"
  # dash leaves at a redirection that fails on exec; bash goes on, and flock
  # on a descriptor that is not open would read as a lock that is held.
  if ! mkdir -p "$machine_lock_dir" || ! exec 9>>"$machine_lock_dir/tests.lock"; then
    echo "machine lock: cannot open $machine_lock_dir/tests.lock; nothing was run" >&2
    exit 73
  fi
  if ! flock -n 9; then
    # The holder writes its record after it has the lock, so a run that asks
    # in between finds the last holder's line or none.
    machine_lock_holder="$(cat "$machine_lock_dir/tests.holder" 2>/dev/null || true)"
    machine_lock_holder="${machine_lock_holder:-(holder not yet recorded)}"
    echo "machine lock: held by $machine_lock_holder; $machine_lock_label in $PWD waits up to $machine_lock_wait s" >&2
    if ! flock -w "$machine_lock_wait" 9; then
      machine_lock_holder="$(cat "$machine_lock_dir/tests.holder" 2>/dev/null || true)"
      echo "machine lock: still held after $machine_lock_wait s by ${machine_lock_holder:-(holder not yet recorded)}; nothing was run" >&2
      exit 75
    fi
  fi
  printf '%s in %s since %s (pid %s)\n' "$machine_lock_label" "$PWD" \
    "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$$" >"$machine_lock_dir/tests.holder"
fi
