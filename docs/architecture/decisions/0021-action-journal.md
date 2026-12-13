# 21. Keep a private action journal in SQLite

Date: 2026-12-13

## Status

Accepted

## Context

An actions instance needs durable claims so a restart or concurrent request
cannot silently dispatch the same plan again. Diagnostic tools otherwise keep
no history of their own.
See [ADR 0010](0010-on-demand-diagnostics.md).

## Decision

Keep a private SQLite journal for actions only. Record state transitions with
timestamps and numeric targets. Use sanitized enums and digests for other
recorded details. Exclude raw request and response payloads, credentials,
paths and labels. Apply owner-only permissions to the state directory and
database files, including SQLite sidecar files. Retain journal records for
30 days.

Persist claims before dispatch. Treat stale claims as uncertain and keep them
outside automatic resend paths.
See [ADR 0020](0020-action-lifecycle.md).

## Consequences

The journal supports restart recovery and recent action review without
holding provider payloads. Its limited fields and retention constrain later
investigation. Implementation of the journal and retention is pending.
