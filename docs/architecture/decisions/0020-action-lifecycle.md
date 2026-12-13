# 20. Bind execution to an expiring single-use plan

Date: 2026-12-13

## Status

Superseded by [ADR 0027](0027-chatgpt-action-confirmation.md)

## Context

Arguments, credentials or provider state can change after the owner reviews
a proposed operation. A connection can fail after a provider has already
received a request.

## Decision

Create an immutable plan valid for five minutes. Bind it to the action,
numeric target, validated arguments, provider origin, applicable policy and
observed preconditions. Grant only the exact plan ID through the local owner
CLI. Execute only an approved ID and claim it once. Recheck expiry, policy,
origin and preconditions before dispatch.
See [ADR 0019](0019-action-authorization.md).

Treat an uncertain dispatch outcome as unknown. Keep the claim and prohibit
replay of that plan. Use verification to establish any observable outcome.
See [ADR 0022](0022-job-verification.md).

## Consequences

Expired plans or changed preconditions require a fresh plan and approval.
A single-use claim limits duplicate dispatch but cannot establish what an
upstream did during a timeout. Implementation of the plan lifecycle is pending.
