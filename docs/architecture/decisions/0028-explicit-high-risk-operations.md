# 28. Select higher-risk operations individually

Date: 2026-12-13

## Status

Accepted

Amends [ADR 0027](0027-chatgpt-action-confirmation.md),
[ADR 0026](0026-subtitle-effects.md) and
[ADR 0024](0024-readiness-evidence.md).

## Context

Existing installations already list the 13 advisory names. Changing their
meaning in place would turn a routine upgrade into a permission grant.
Some providers can replace files or act on more than one target even when
the operator supplied a single ID.

## Decision

Require each executable L3 name in both `allow` and `execute_l3`. Preserve
the static advisory response in the absence of the second opt-in. Reject
unknown, duplicate, unsupported or unlisted execution selections at startup.
Require an exact plan and the same atomic claim used by other operations.
Include the effective policy, credentials and provider evidence in the
binding. A stale target needs a new plan. Never replay a submission when
its outcome is uncertain.

Local approval remains the default. In ChatGPT mode the operator chooses
whether the owner connector asks on every call. Always Allow delegates
both planning and confirmation to the client. The server verifies the
exact review and cannot prove that a person confirmed it. The connector
must be private and independent of diagnostics.

Use a fresh readiness sample for disruptive actions. Stopping a particular
Plex session is the exception to idle playback. It requires healthy storage,
clear maintenance and the same active viewer, device, item and session.
A Plex acknowledgement alone proves no downstream result.

Require providers to enforce single-file cache actions, no-clobber subtitle
publication and a dedicated local translation backend without paid fallback.
Never approximate these operations with quota-wide eviction, general
translation queues or caller-supplied paths. Require a complete independent
offline copy and metadata for destructive library work. A cache entry or
virtual library stub is insufficient.

Keep file access outside the MCP process. A local helper checks a read-only
snapshot, claims a single manifest ID and quarantines the prior link.
Optional movie record removal never asks Radarr to recursively delete files.
Guard invitation creation and redemption inside Wizarr. Return the join link
once to the owner on successful dispatch. Never persist it in the journal.
Treat chat history as confidential. See the
[provider deployment notes](../../../providers/README.md).

## Consequences

The provider and owner changes can ship independently. Unsupported
providers must stay in advisory mode. Validate each installed contract in
isolation before enabling its name. Reverting the selection disables new
plans and invalidates outstanding bindings. Reconcile unresolved changes
with the provider before reverting the binary.
