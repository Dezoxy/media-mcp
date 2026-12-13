# 18. Isolate actions in a separate server instance

Date: 2026-12-13

## Status

Accepted

## Context

The diagnostic server can serve clients through the portal. Provider writes
require a distinct access and credential boundary. The release already
packages the server as one modular binary.
See [ADR 0002](0002-portal-authentication.md) and
[ADR 0008](0008-single-server.md).

## Decision

Run an optional actions instance separately using the same Rust binary and
container image. Bind its HTTP listener to loopback and require its own
owner-only bearer credential. Give the instance separate action configuration,
provider credentials and private state. Keep every diagnostic mode read-only
and keep the actions listener outside the diagnostic portal route.

## Consequences

Operators can deploy or stop actions independently while maintaining one
release artifact. Enabling actions adds a process, credential set and state
directory. Implementation of the isolated instance is pending.
