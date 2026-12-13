# 10. Run diagnostics on demand

Date: 2026-12-13

## Status

Accepted

## Context

Operators inspect current state and recent evidence during troubleshooting.
Providers such as Tautulli already supply playback history to the
[trace tools][adr10-1].

## Decision

Read providers on demand and assemble results in memory for each call. Keep
configuration and shared HTTP clients for the life of the process. The
[registry][adr10-2] answers inventory and capability requests locally. Keep
diagnostic results out of persistent storage and caches. Leave periodic
collection to monitoring services.

## Consequences

Media MCP adds no scheduled upstream traffic and has no diagnostic store to
back up or retain. Provider reads depend on upstream latency and
availability. Background polling with storage could provide earlier
observations during an outage, at the cost of recurring reads and a new
retention responsibility. Historical evidence is limited to the data
upstreams expose at call time.

[adr10-1]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/src/trace.rs
[adr10-2]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/src/probe.rs
