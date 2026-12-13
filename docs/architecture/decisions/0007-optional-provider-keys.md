# 7. Separate public probes from optional authenticated diagnostics

Date: 2026-12-13

## Status

Accepted

## Context

Lingarr exposes its version and Wizarr exposes health without credentials.
Existing installations use these checks. Reading translation requests or
invitation counts needs additional access. Upstream keys can grant broader
permissions than an operator needs for diagnostics.

## Decision

Keep both public probes credential-free. Register each additional tool only
when its service has a configured API key. Send the key in a header on the
specific GET route for that tool. Never retry a rejected request anonymously.

Limit Lingarr to one page of ten request summaries. Select numeric identifiers,
known categories, status and UTC timestamps. Use the aggregate Wizarr endpoint
and return only counts. Do not fetch account or invitation lists.

## Consequences

A successful public check leaves authentication unknown. Operators verify
each key by invoking the corresponding tool. A configured key can expire
without affecting public checks. Wizarr can update the last-used timestamp
on a successful key check. Neither tool starts work or manages invitations.
The portal's existing shared access policy applies to both tools.
