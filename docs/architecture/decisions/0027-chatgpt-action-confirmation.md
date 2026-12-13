# 27. Allow exact-plan confirmation through trusted ChatGPT

Date: 2026-12-13

## Status

Accepted

Supersedes [ADR 0019](0019-action-authorization.md) and
[ADR 0020](0020-action-lifecycle.md).

## Context

The owner wants to review and execute a provider change from ChatGPT without
switching to a terminal. The existing local CLI establishes independent
approval through OS permissions. The actions listener authenticates a dedicated
bearer and has no proof that an authenticated request followed a human click.

## Decision

Keep local approval as the default. In local mode, a separate local CLI grant
authorizes one exact plan ID and the MCP execution call claims that grant once.

Allow an owner-only actions instance to opt into `approval = "chatgpt"`. Require
the owner to set **Always ask** for this specific trusted ChatGPT app. In this
mode `action_confirm_execute` takes the plan ID and exact review fields
(`operation`, `target_id`, `scope`, `risk`, `impact`, `expires_at`). The
server compares them with the stored pending plan and atomically claims that
exact plan for execution without a separate grant. The local `--approve`
command is disabled for this mode. Keep `--resolve` for emergency
reconciliation after verifying the provider outcome.

Both paths bind an immutable five-minute plan to the action, numeric target,
validated arguments, provider origin, policy and observed preconditions.
Recheck expiry, policy, origin and preconditions before dispatch. L0 stays
read-only, L1 and L2 require authorization for each change, and L3 stays advisory.
Keep uncertain outcomes in the journal and prohibit replay after dispatch
may have occurred. See [ADR 0022](0022-job-verification.md) for verification.

## Consequences

The owner can complete the approval flow in ChatGPT. In this mode the owner
trusts ChatGPT to prompt before each execution call. Any other authenticated
client with access to the bearer-protected route can submit its own exact
confirmation and authorize a plan. Exact matching prevents substitution and
single-use claiming prevents duplicate dispatch. The server cannot attest to
the click or enforce the app permission. Keep the route and credential
exclusive to the trusted integration and verify the permission and prompt
in ChatGPT before enabling live writes.
