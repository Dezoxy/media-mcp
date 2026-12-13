# 31. Use native Bazarr for subtitle writes and translation

Date: 2026-12-13

## Status

Accepted

Amends [ADR 0028](0028-explicit-high-risk-operations.md) and supersedes
the translation path in [ADR 0029](0029-lingarr-openai.md).

## Context

The operator prefers official images and accepts the limitations of
index checks. Bazarr already handles file selection, queuing and saving
translations through its configured Lingarr integration.

## Decision

Use native Bazarr endpoints for both downloads and translations. Keep
the existing action names for allowlist compatibility. Use Radarr movie
and Sonarr episode IDs for both translation operations. Keep provider
handles in a bounded in-memory cache. Check the exact media selection
and subtitle index before submitting one confirmed request.

Use native Lingarr for translation with its configured OpenAI account.
The operator verifies the upstream configuration. Media MCP neither sets
the model nor enforces a per-job cost ceiling.

## Consequences

No Bazarr or Lingarr patches are required. A missing or stale index and
concurrent writers can still lead to overwrites. Native acceptance does
not identify a queue job. Check for the requested subtitle separately.
Retry requires a new plan and can duplicate usage. Keep Lingarr's direct
cancellation action separate from the Bazarr queue. See the
[native Bazarr instructions](../../../providers/bazarr/README.md).
