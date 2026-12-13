# 19. Require local owner approval for provider changes

Date: 2026-12-13

## Status

Superseded by [ADR 0027](0027-chatgpt-action-confirmation.md)

## Context

Connecting to the actions service gives a client the ability to request a
plan. Executing a provider change requires the owner's separate authorization
for the exact change.

## Decision

Treat L0 operations as reads. Allow L1 low-impact operational changes and L2
acquisition or other impactful changes only after the owner independently
grants the exact plan through a local CLI. Keep approval outside MCP and
apply it separately to every change.
See [ADR 0020](0020-action-lifecycle.md).

Give L3 destructive or high-risk requests advisory previews only, with no
executable path. Exclude shell execution, deletion, file replacement,
administration, invitations, termination and unrestricted spending from
executable actions.

## Consequences

An operator must leave the MCP client to authorize a write. The local approval
step prevents approval from being issued through a tool call, while exact
binding limits what a granted plan can change. Implementation of action
classification and approval is pending.
