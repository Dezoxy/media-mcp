# 22. Verify provider outcomes separately from acceptance

Date: 2026-12-13

## Status

Accepted

## Context

A successful provider response can acknowledge a job whose outcome is still
pending. A timeout can leave the outcome unknown.

## Decision

Report provider acceptance, observed running state and verified outcomes
separately. Report an unverified outcome as unknown when available evidence
cannot establish the result. Support explicit, bounded status polling using
the provider's supported read operations. Keep polling separate from dispatch
and prohibit blind retries of changes.
See [ADR 0020](0020-action-lifecycle.md).

## Consequences

A provider without usable read evidence can leave an action unverified.
Operators may need a later status check after the polling bound is reached.
Implementation of job verification is pending.
