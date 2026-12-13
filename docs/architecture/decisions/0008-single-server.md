# 8. Run one modular Media MCP server

Date: 2026-12-13

## Status

Accepted

## Context

A single [episode trace][adr8-1] can check a request in Seerr, a file record
in Sonarr and playback in Plex. Splitting those reads across MCP servers
would require the client or another service to join the results and handle
the private identifiers described in [ADR 0006](0006-trace-evidence.md).

## Decision

Package the integrations as modules in one Rust binary. At startup the
[server][adr8-2] combines their tool routers, selects tools according to the
configured providers and serves either stdio or HTTP.

## Consequences

Operators configure one server and cross-provider tools can share its
registry. A crash or restart interrupts every integration in that process.
Separate servers would allow independent releases and isolate credentials.
Revisit the split if providers require different trust boundaries.

[adr8-1]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/src/trace.rs
[adr8-2]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/src/main.rs
