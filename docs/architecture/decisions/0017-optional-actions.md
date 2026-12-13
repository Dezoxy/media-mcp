# 17. Add optional purpose-specific provider actions

Date: 2026-12-13

## Status

Accepted

## Context

Some operator workflows end with a provider change after diagnostics identify
a problem. The original read-only integration and purpose-specific tool
decisions define the existing diagnostic contract.
See [ADR 0001](0001-rust-and-read-only-flodni.md) and
[ADR 0009](0009-purpose-specific-tools.md).

## Decision

Add optional, named provider actions with typed inputs and bounded outputs.
Require the explicit owner authorization in
[ADR 0019](0019-action-authorization.md). Keep read-only diagnostics as the
default and preserve their existing tool contracts. Exclude arbitrary
commands, URL requests and file access from the tool catalogue.

## Consequences

Each writable operation needs its own contract and provider review. The
existing diagnostic deployment continues to support read-only workflows.
Implementation of actions is pending.
