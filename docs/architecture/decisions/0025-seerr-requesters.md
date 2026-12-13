# 25. Separate Seerr request creation from management decisions

Date: 2026-12-13

## Status

Accepted

Extends [ADR 0019](0019-action-authorization.md).

## Context

The service key can act with administrative privileges. Creating a request
through that identity can bypass limits and start acquisition. Requesters,
permissions and pending requests can change during local review.

## Decision

Create a request only for a configured limited requester. Require explicit
actor selection and verify the corresponding identity, normal request
permissions, quota and catalogue evidence. Reject ambiguous privileges,
automatic approval and quota bypass. Show the risk of acquisition.

Expose approval and decline as separate management operations with separate
local approvals. Bind each to the entire current pending request, including
the requester, media, quality and season scope. Never allow the caller to
supply an actor or a routing override.

## Consequences

A service key with management powers remains sensitive even when the
adapter limits its use. Verify that Seerr honors the selected identity
before enabling creation. An accepted request or approved handoff can
still fail during acquisition or import. Check each outcome separately.
