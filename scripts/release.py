#!/usr/bin/env python3
"""Validate a release tag and print the release notes from its annotation."""

import re
import subprocess
import sys

TAG_PATTERN = re.compile(r"v([1-9][0-9]{3})\.([1-9]|1[0-2])\.(0|[1-9][0-9]*)")
COMMIT_PATTERN = re.compile(r"(?:[a-f0-9]{40}|[a-f0-9]{64})")


class ReleaseError(ValueError):
    """The proposed release does not match the repository conventions."""


def git(*args: str) -> str:
    result = subprocess.run(
        ["git", *args], capture_output=True, text=True, check=False
    )
    if result.returncode:
        raise ReleaseError(f"Git could not complete {args[0]}")
    return result.stdout


def notes_for(tag: str, expected_commit: str) -> str:
    match = TAG_PATTERN.fullmatch(tag)
    if not match:
        raise ReleaseError("expected a vYYYY.M.N release tag")
    if not COMMIT_PATTERN.fullmatch(expected_commit):
        raise ReleaseError("expected a full commit object ID")
    year, month, sequence = (int(value) for value in match.groups())
    ref = f"refs/tags/{tag}"
    if git("cat-file", "-t", ref).strip() != "tag":
        raise ReleaseError("release tag must be annotated")
    header, separator, notes = git("cat-file", "tag", ref).partition("\n\n")
    lines = header.splitlines()
    if not separator or lines[:3] != [
        f"object {expected_commit}", "type commit", f"tag {tag}"
    ] or git("cat-file", "-t", expected_commit).strip() != "commit":
        raise ReleaseError("release tag must directly name the expected commit")
    git("merge-base", "--is-ancestor", expected_commit, "refs/remotes/origin/main")
    date = git("for-each-ref", "--format=%(taggerdate:iso-strict)", ref).strip()
    if not date.startswith(f"{year:04d}-{month:02d}-"):
        raise ReleaseError("release tag must match the tagger's year and month")

    prefix = f"v{year}.{month}."
    prior = sorted(
        int(existing.rsplit(".", 1)[1])
        for existing in git("tag", "--list", f"{prefix}*").splitlines()
        if TAG_PATTERN.fullmatch(existing)
        and int(existing.rsplit(".", 1)[1]) < sequence
    )
    if len(prior) != sequence or any(
        number != index for index, number in enumerate(prior)
    ):
        raise ReleaseError("release sequence must start at zero and have no gaps")

    signature = git("for-each-ref", "--format=%(contents:signature)", ref).rstrip()
    if signature:
        notes = notes.rstrip().removesuffix(signature)
    if not re.search(r"^Breaking:[ \t]*\S", notes, re.MULTILINE):
        raise ReleaseError("release annotation needs a nonempty Breaking: line")
    return notes.strip()


def main(argv: list[str]) -> int:
    if len(argv) != 2:
        print("usage: python3 scripts/release.py TAG SHA", file=sys.stderr)
        return 2
    try:
        notes = notes_for(*argv)
    except ReleaseError as error:
        print(f"release: {error}", file=sys.stderr)
        return 1
    print(notes)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
