# 32. Preserve streaming links and metadata

Date: 2026-12-14

## Status

Accepted

Amends the recovery requirements of [ADR 28](0028-explicit-high-risk-operations.md).

## Context

Reading a streaming link can fetch an entire video. The owner wants to
undo library link changes without downloading or retaining media files.
A saved link can point to an unavailable torrent.

## Decision

Require explicit enrollment, a read-only metadata snapshot and one exact
streaming symlink. Move the link to private storage for deletion. For
replacement, atomically exchange it with a different pre-enrolled streaming
link on the same filesystem. Retain the old link and the claim. Restrict
Arr access to reads and reject record removal.

Use v2 helper routes and bind verified link evidence to the exact plan.
Never report an offline media backup. Retain the separate execution opt-in,
readiness checks, writer exclusion and single-use claims from ADR 28.

## Consequences

The operator must update the client and helper together, re-enroll targets
and make fresh plans. Restoration is manual. Restoring a path cannot
recreate a lost torrent, ensure playback or synchronize the library index.
Keep the metadata snapshot and claim artifacts for reconciliation.
