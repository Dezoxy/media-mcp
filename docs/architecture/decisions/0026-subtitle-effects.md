# 26. Limit subtitle actions to provider searches and pending cancellation

Date: 2026-12-13

## Status

Accepted

Extends [ADR 0019](0019-action-authorization.md) and
[ADR 0023](0023-action-limits.md).

## Context

Bazarr searches can use provider quota and reindex files. Downloads
and Lingarr translation can overwrite existing subtitles. The evaluated
Lingarr interface cannot guarantee a spending ceiling for one job.

## Decision

Allow individual provider searches only with local approval and fresh
readiness evidence. Keep downloads, translation and retry advisory.
Allow cancellation only for an explicitly pending file translation whose
identity is corroborated by the recent job list and the detail endpoint.
Revalidate the same evidence immediately before submitting.

## Consequences

Cancellation can race with completion. A cancelled status cannot establish
that no file was written or that all charges stopped. A job absent from
the bounded list is ineligible. A provider search may return no results
even during a provider failure. Never repeat the search to verify it.
