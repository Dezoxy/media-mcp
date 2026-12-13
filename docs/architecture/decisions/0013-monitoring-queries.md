# 13. Expose fixed monitoring operations

Date: 2026-12-13

## Status

Accepted

## Context

Operators need to distinguish a failed scrape from a silent service.
Monitoring backends also contain private labels, annotations and log
messages, and accept expressions that can scan far more data than these
diagnostics require.

## Decision

Expose named read operations for Grafana, Prometheus, Loki and Alertmanager.
Build PromQL and LogQL expressions in the server and keep the query
languages internal. For the Loki media summary, accept an allowlisted
Compose service and a window of 5, 30 or 60 minutes. Return counts for total
lines and matches of the fixed error pattern. Keep log text, metric labels,
alert annotations and raw query errors out of tool results. See the
[monitoring tools][adr13-1] and [fixed queries][adr13-2].

Accept at most one numeric sample per aggregate. Preserve the difference
between a numeric zero, an empty result and a failed query. Keep successful
fields when individual queries fail. See the [sample parser][adr13-3].

## Consequences

Supporting a new query requires a change to the server and review of its
inputs and output. Counts depend on backend visibility and ingestion. A
window with logs and zero error matches differs from a window with no logs.
Only the first supports reporting zero matches. Flodni counter estimates
cover monitored instances without identifying a title or viewer.

[adr13-1]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/src/tools/monitoring.rs
[adr13-2]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/src/monitoring.rs
[adr13-3]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/src/metrics.rs
