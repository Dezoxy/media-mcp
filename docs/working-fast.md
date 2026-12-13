# Working fast with agents on one machine

How a session gets the most out of the machine it runs on, and where the
time really goes. Written from the first weeks of a project built from this
base (several steps a day, each implemented and reviewed by subagents on one
development machine); the numbers below are that project's and are marked
as examples. Measure your own once and write them into your repository's
copy of this page: a rule about parallel work that rests on somebody else's
machine is a guess.

## Where the time goes

On that project the machine was not what a step waited for: with a local
cluster up and seven agents at work the load stood at 1 of 12 cores. A step
waits, in this order, for:

1. the agents that write and review it (minutes per contract, minutes per
   review);
2. the main session reading each diff before it commits, one at a time;
3. CI on each pull request.

So the levers are how much runs side by side, and how little waits on
something that is already known. More processor does nothing for any of the
three.

## Measure once, then write it down

A table like this, in your repository's own page, with your numbers. *The
values shown are one project's on a 12-core, 11 GB machine.*

| What | Example | Why you need it |
|---|---|---|
| The whole test suite alone, at 4, 8 and N workers | 2 min 42 s, 2 min 03 s, 1 min 55 s at 10 | The default worker count; where the curve goes flat |
| The whole suite beside the shared environment | 3 min 10 s at 4 workers | Whether the machine carries both at once |
| Bringing the shared environment up from nothing | 5 min | What a broken one costs to replace |
| A deploy, a smoke check, a demo | 90 s, 40 s, 30 s | What a verification round costs |
| The slowest CI job | 8 min | What every pull request waits for |
| One contract at an implementer | 3 to 15 min | How many contracts fit in an hour, per lane |
| One review | 3 to 13 min | Whether to wait for it or to work beside it |
| Memory with everything running | 5.6 of 11 GB used | Whether one more suite fits |

## What makes it faster

- **Several steps side by side, each in a worktree of its own** (the plan's
  Part A, "Two or three steps side by side"). Steps are chosen by lane so
  that they do not meet.
- **Several implementers inside one step when their files do not overlap.**
  Each works on a branch cut from the step's branch; each finished contract
  is rebased onto the step's branch and fast-forwarded. Contracts that edit
  one file go one after another.
- **Every contract of a step written before the first one returns**, one
  concern each, with any shared numbers (a migration's, a decision's)
  handed out in order. The next contract then starts the moment the
  previous one comes back.
- **An implementer gets a worktree of its own from the harness** (the
  Agent tool's worktree isolation). A subagent cannot write outside the
  session's own worktree, and one that is sent to a sibling worktree stops
  without writing, rightly. The main session reads the diff in the agent's
  worktree, commits it there and moves the commit with git; it copies no
  file and tells no agent to write around the guard.
- **Commands against a shared environment run from a separate checkout** of
  the step's branch, so a deploy never reads a script that an implementer
  is editing.
- **Each test run has a database, a port and a container name of its own**,
  per step, and per implementer when several of one step run at once. A
  test target that removes "its" container when it starts destroys another
  run that uses the same name.
- **Named test files during a contract, the whole suite once per step.**
- **As many workers as the suite's curve rewards when it runs alone, fewer
  beside others.** Three runs at ten workers are thirty processes. CI sets
  its own count in the workflow, so the default can follow the development
  machine.
- **A test database copied from a template, not built from every
  migration.** On that project this took the whole suite from 3 min 00 s to
  2 min 11 s at the same worker count, and it speeds CI as much.
- **Reviewers at once, and early.** A step's reviewers read the same
  commits and change nothing, so they run together, and they start when the
  last contract that changes product code is in, not when the last contract
  of test support is.
- **A fact-check before a documents step closes.** A reviewer that reads
  every row of a document against its evidence finds in minutes what a
  person finds in an afternoon; on that project, fifteen things in 54 rows.
- **A pull request merged by hand the moment its checks are green**, and
  other work until then. Do not wait on auto-merge (the plan's merge rule).

## What does not help

- **More workers than the curve rewards.** After a point a few long tests
  each hold one worker.
- **More cores, when the load is low.** Look at the load before asking for
  hardware.
- **A CI runner on the development machine, for a public repository.** It
  cuts the wait, and it lets anybody's pull request run code there.
- **Waiting.** A session that waits for a merge, for a review or for one
  agent while others could start loses more than any setting gains.
- **Committing unread work.** Reading is slower than building and is where
  wrong designs are caught; skipping it moves the cost to the next step.

## One test lock for the machine

When the owner runs several agent sessions on one machine, each in a worktree
of its own (the plan's Part A, "A dispatcher and workers"), two of them must
not run a suite or a test database at once: a recipe that starts a container
under a fixed name ends the other session's, and two suites may not fit in
the machine's memory. A rule both sessions have to remember is a rule one of
them breaks, so the recipe takes a lock. `scripts/machine_lock.sh` is sourced
in front of each recipe that starts a suite or a container:

```make
# Not `:=`: the target's name is read where the recipe runs.
MACHINE_LOCK = MACHINE_LOCK_LABEL=$@ . scripts/machine_lock.sh

pytest:
	$(MACHINE_LOCK) && exec uv run pytest $(PYTEST_ARGS)
```

- **`exec`** where the recipe is one command. With `&&` in the line make
  starts a shell for it; without `exec` that shell dies alone at a SIGTERM to
  make (`timeout 600 make pytest`) and the run lives on, holding the lock.
- **In a recipe that is one shell block**, the lock is the line after
  `set -e`, before anything that takes a container away and before an exit
  trap, so a run that gave up waiting touches nothing of the holder's.
- **Leaf targets only.** A target that reaches another through `$(MAKE)`
  takes no lock of its own, or it waits on the inner one.
- A second run prints who holds the lock and waits `MACHINE_LOCK_WAIT`
  seconds (1,800 unless set), then runs nothing and exits 75. The lock is
  cooperative: a test file run by hand takes none. Every repository on the
  machine that uses the script shares the one lock.

`tests/test_machine_lock.py` tests the script. This base's `Makefile` has no
recipe that takes the lock; in your repository add a case that pins which
recipes take it and where.

## What to keep to

- One whole suite at a time beside the shared environment, at the worker
  count that was measured to fit. Between sessions the lock above keeps to
  it; inside a session it is the session's to keep for what it runs by hand.
- An unattended stretch runs where the session survives a client that
  disconnects (a terminal multiplexer on the machine, a remote-control
  service), not in a desktop session whose client may sleep. On that
  project a desktop session stood still for six hours while its client was
  away.
- A checkpoint at every close (the plan's Part A, step 7), so that a
  compaction or a new session loses nothing. Do not compact by hand while
  background agents run: an interrupted compact stops them all.
- The advisor at its three fixed points (the plan's Part A, step 4), also
  when many agents are returning results at once: that is when it slips.
- Launches staggered, not all at once. On that project six implementers,
  each with a test database, put the machine's load at 79, and a command
  hook that normally answers in two seconds took sixteen, past its time
  limit. Claude Code does not block a call whose hook ran out of time, so
  the guard asks, before it reads anything, for a command over 16384 bytes
  typed, over 8192 bytes once heredoc bodies written to files are dropped,
  or of more than 1000 parts, and its watchdog answers `ask` at 5 of the 10
  seconds for a command it is still reading; each ask says the command was
  not read. Write a long script with the Write tool and run the file.
- A test database's port outside the operating system's ephemeral range
  (on Linux 32768 to 60999). A run on a port inside it failed to bind
  because another process had been given that port as a source port.
- The shared environment is created and deleted on the owner's word.
