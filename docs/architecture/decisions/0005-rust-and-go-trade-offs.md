# 5. Document the Rust and Go trade-offs

Date: 2026-12-13

## Status

Accepted

Clarifies [ADR 0001](0001-rust-and-read-only-flodni.md).

## Context

ADR 0001 chose Rust for a standalone read-only MCP service. It did not
record a language comparison. This assessment explains the trade-offs of
keeping Rust given the current implementation.

## Decision

Keep Rust. Media MCP already uses `rmcp` for stdio and Streamable HTTP,
Serde and schema derives for typed tool arguments, and Tokio and Reqwest for
asynchronous upstream requests. Rust checks ownership, borrowing and safe
sharing of state at compile time. The existing stack uses those checks where
requests share state or combine results from several services.

Go can implement the same service with typed request structs, `net/http`,
context deadlines and goroutines. The standard library covers more of the
HTTP and concurrency plumbing, and Go's garbage collector simplifies memory
management. A rewrite would replace working MCP registration and transport
code, port the integrations, and require revalidating tool schemas, timeouts,
concurrency limits and data filtering against the existing contract.

## Consequences

Rust requires maintaining the Cargo dependency graph and the async and macro
code used by the MCP server. The current build requires a C toolchain and
CMake for TLS. CI builds the executable for AMD64 and ARM64, and the container
ships it in a non-root distroless image.

Read-only access and bounded diagnostics depend on scoped upstream credentials,
fixed routes, explicit field selection, deadlines, response limits and
concurrency limits. A Go implementation would need the same controls. No
comparative benchmarks are recorded. Revisit the language choice if measured
resource use or the maintenance burden blocks a concrete project requirement.
