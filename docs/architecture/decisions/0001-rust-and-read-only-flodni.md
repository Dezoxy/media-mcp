# 1. Use Rust for a standalone read-only Flodni integration

Date: 2026-12-13

## Status

Accepted

## Context

The media stack needs on-demand diagnostics for operators using an MCP client.
Flodni exposes health and session metadata through a scoped HTTP API.

## Decision

Use Rust for a separate Media MCP service, starting with Flodni. Use scoped
read access to the Flodni control API and select the transport separately.

## Consequences

The service can be maintained independently of Flodni and can be extended to
other metadata APIs. Tool implementations must keep metadata and credential
handling within the read-only trust boundary.
