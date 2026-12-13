# 9. Expose purpose-specific read tools

Date: 2026-12-13

## Status

Accepted

## Context

Operators need queries such as looking up a Radarr movie by TMDB ID.
Configured service credentials can grant access to data or operations
outside those diagnostic needs.

## Decision

Expose named tools with typed arguments. For example, the
[library tools][adr9-1] accept a numeric movie ID. The integration chooses
the GET route. The [upstream client][adr9-2] uses a configured origin,
encodes query values separately and refuses redirects. Return only the
fields selected for that tool under [ADR 0004](0004-diagnostic-metadata.md).

Do not expose tools for caller-selected URLs, arbitrary API requests,
filesystem access or command execution. A read-only MCP annotation describes
the intent. The handler and upstream client enforce the operation.

## Consequences

Callers can perform only the diagnostics represented in the tool catalogue.
An arbitrary API tool would cover more endpoints and would need to constrain
caller-selected routes, credential use and returned data. Each new operation
requires a new tool or a change to an existing contract.

[adr9-1]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/src/tools/library.rs
[adr9-2]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/src/probe.rs
