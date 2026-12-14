# 34. Read Grafana Cloud metrics with a scoped credential

Date: 2026-12-14

## Status

Accepted

## Context

The Mac mini can send the metrics used by Media MCP directly from Alloy to
Grafana Cloud. It needs a query backend for diagnostics when Prometheus
stops running on the host. The Cloud metrics API exposes the approved
metrics and Grafana-managed alert states from the same stack.

## Decision

Extend the Prometheus integration with an opt-in Grafana Cloud backend.
The diagnostic process sends fixed instant queries over verified HTTPS
to the configured Grafana metrics origin using Basic authentication with
a stack-scoped `metrics:read` token mounted as a file. The token grants
access to the stack's metrics only. The existing diagnostic limits on
request time, response size and concurrency also apply to this backend.

## Consequences

Cloud-backed monitoring depends on outbound connectivity and Cloud metric
freshness. Target health comes from the collected `up` series. Missing
targets count as unknown against the configured scrape inventory. Alert
counts summarize the Cloud-managed alerts for this host and distinguish
an empty response from an empty response with stale host metrics.
The [configuration and tool behavior][adr34-1] document the contract.
Operators can continue to configure a local Prometheus backend.

[adr34-1]: ../../../README.md#grafana-cloud-metrics
