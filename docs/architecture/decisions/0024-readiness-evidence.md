# 24. Require independent readiness evidence for disruptive operations

Date: 2026-12-13

## Status

Accepted

Extends [ADR 0023](0023-action-limits.md).

## Context

A metadata refresh, provider search or active probe can touch media
or influence downstream processing. A caller cannot attest that playback
is idle, storage is healthy and maintenance is clear. One service's
health check cannot establish all three conditions.

## Decision

Require server-side evidence for gated plans and check again immediately
before dispatch. Refuse uncertain evidence. A trusted local reporter supplies
a short-lived private JSON file under operator control. Use one sample
covering the whole configured scope. Reject a missing, stale, future,
unsafe or incomplete sample. The MCP client has no route to create it.

The reporter is an external deployment dependency. Its inputs depend on the
operator's storage, mounting, backup and maintenance arrangements. Keep
that policy outside the media adapters. Leave unsupported operations such
as a Plex directory scan advisory until scope and API behavior are proven.

## Consequences

The service can run with these operations blocked. A check cannot reserve
storage or prevent a later playback start. A queued job may outlive the
sample. A compromised reporter can falsely authorize the readiness check,
so protect its permissions separately from the client. A valid sample
does not grant approval or bypass the target checks.
