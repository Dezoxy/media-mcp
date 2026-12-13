# 23. Limit action capacity and gate enablement

Date: 2026-12-13

## Status

Accepted

## Context

Even approved actions can consume shared capacity or incur costs. Diagnostic
signals can be partial and cannot safely serve as automatic write triggers.
See [ADR 0011](0011-resource-limits.md).

## Decision

Enforce hard concurrency limits and quotas before dispatch. Keep
unrestricted paid jobs and automatic remediation outside the action service.
Enable a write action only after verifying its access boundary, provider
contract, approval checks, limits, and failure and verification behavior.
Keep actions disabled until those readiness checks pass.

## Consequences

The service can reject an otherwise approved action when capacity or quota
is exhausted. Adding an action requires evidence that its limits and failure
handling work through the normal entry points. Implementation of limits
and readiness checks is pending.
