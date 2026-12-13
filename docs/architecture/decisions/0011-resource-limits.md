# 11. Bound diagnostic work and isolate upstream failures

Date: 2026-12-13

## Status

Accepted

## Context

A diagnostic can depend on several services. A slow or oversized response
can consume shared capacity, and an unavailable provider can leave only part
of the evidence needed to answer a question.

## Decision

Allow up to four concurrent calls that read upstreams per process, including
at most one multi-service probe. Return a busy error when the relevant
capacity is exhausted. Run service checks independently within a probe and
report a status for each service. Keep available sections in multi-source
traces. See the [tool handler][adr11-1], [probe registry][adr11-2] and
[trace implementation][adr11-3].

Give each registry probe a five-second budget and cap each registry response
at 512 KiB. Use route-specific body caps and deadlines for Flodni, including
a 30-second budget for the library audit. Allow one library audit and one
torrent report at a time and return a busy error for additional attempts.
See the [Flodni client][adr11-4].

## Consequences

A provider outage can leave usable evidence from other sources. The body
limit can reject a valid but large result. A single call can still make
several upstream requests. A client timeout can leave a scan running in
Flodni, so immediate retries can add load after Media MCP releases a slot.

[adr11-1]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/src/main.rs
[adr11-2]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/src/probe.rs
[adr11-3]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/src/trace.rs
[adr11-4]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/src/flodni.rs
