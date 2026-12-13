# 2. Delegate sign-in to the portal

Date: 2026-12-13

## Status

Accepted

## Context

A remote MCP client needs authenticated access. Local clients already use
stdio. A portal can sign users in and forward an upstream credential.

## Decision

Keep stdio as the default. For Streamable HTTP, let the portal perform OAuth
and require a separate bearer credential on the loopback endpoint. Reject
reuse of the Flodni token. Strip incoming credentials before tool routing.

## Consequences

The portal controls identity and access for all tools. Direct OAuth resource
server support would allow per-user policies but requires separate token
validation and discovery. All portal users currently share one permission set.
A deployment needs a trusted connector and independent token rotation.
