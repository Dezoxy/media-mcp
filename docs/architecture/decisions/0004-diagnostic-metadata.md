# 4. Return selected media and viewer metadata

Date: 2026-12-13

## Status

Accepted

## Context

Counts alone cannot identify a buffering stream or let the operator check
a specific episode. Raw playback responses include file paths, network
information and account details.

## Decision

Allow purpose-specific read tools to return short media titles, numeric
media identifiers, episode numbers and viewer display labels for playback.
Select fields individually and treat labels as untrusted data. Do not expose
response bodies, account contact fields, IP addresses, paths, credentials,
free-form upstream errors or raw logs. Keep the general probes aggregate.

## Consequences

The service holds no history of its own. A client can retain its tool
results. Users with access to the same server can see the same playback
metadata. Restrict access to trusted operators. A display label can identify
a viewer and should never be used as proof of identity.
