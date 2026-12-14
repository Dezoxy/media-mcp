# 33. Prepare one streaming link on demand

Date: 2026-12-14

## Status

Accepted

Extends [ADR 32](0032-preserve-streaming-links.md) with an optional alternative.

## Context

Manual enrollment requires host access for each title. The owner needs
remote selection without downloading movies or interrupting unrelated work.

## Decision

Keep v2 as default. In v3 select an exact Arr item and corroborate replacement
history against Flodni metadata. Bind the mode and fresh evidence to the plan.
The HTTP listener drops privileges. Only a local worker may temporarily
exclude ordinary writers, persist the original link text and Arr metadata
and change one symlink. Persist permission recovery instructions separately
from the library before taking ownership. Never remove library records.

## Consequences

The listener and worker share a trust boundary. The deployment needs Linux
ownership capabilities, private durable storage and a verified inventory of
writers. Root writers cannot be excluded. Retain records until manual cleanup.
A crash can require reconciliation. An old import may have no remaining
stub and a restored link may have no available peers.
