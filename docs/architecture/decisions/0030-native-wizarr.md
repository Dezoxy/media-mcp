# 30. Use the native Wizarr invitation API

Date: 2026-12-13

## Status

Accepted

Amends the invitation decision in
[ADR 0028](0028-explicit-high-risk-operations.md).

## Context

The operator wants the official Wizarr image and accepts its redemption
behavior. Native Wizarr stores library associations separately from the
legacy field returned by its invitation API. Tests found an empty field
both for a correctly saved selection and for an invalid library ID.

## Decision

Use native creation and deletion. Check the selected server and library
before and after creation. Read back the pending single-use invitation and
its expiry. Return the link once with an explicit unverified library scope
when those checks pass. Never infer the saved association from an empty
legacy list. Refuse conflicting evidence. Check for unused status before
deletion and absence afterward.

## Consequences

There is no Wizarr patch or migration to maintain. Native redemption can
fall back to all enabled libraries. Revocation can race redemption. Keep
the key private and inspect uncertain outcomes in Wizarr and Plex. See
the [provider notes](../../../providers/wizarr/README.md).
