# 3. Publish multi-platform images using calendar tags

Date: 2026-12-13

## Status

Accepted

## Context

Operators need to match a running MCP session to an image and source commit.
Flodni uses calendar releases. The two projects ship independently.

## Decision

Use independent annotated vYYYY.M.N tags with unpadded months and counters
starting at zero. Publish a single GHCR index for Linux AMD64 and ARM64.
Use the same tag in the executable and MCP handshake. Keep normal branch
and pull request builds free of registry writes.

## Consequences

The counter communicates release order. Compatibility comes from the
mandatory breaking-change note. Operators can pin the verified index digest.
Each architecture needs native CI capacity and a passing image smoke test.
