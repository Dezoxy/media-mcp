# 6. Verify identities before combining diagnostic results

Date: 2026-12-13

## Status

Accepted

## Context

A title can refer to several releases. Different Plex servers can reuse
local item keys. A false match could attribute playback to the wrong viewer.
One unavailable upstream should not obscure independent observations.

## Decision

Use external catalogue IDs and local library IDs for movie and episode
traces. Treat titles as search hints. Check the Plex server identity against
Tautulli before reading history and verify item identity before attributing
playback. Keep import names and download identifiers in memory only for
the comparison with recent Flodni activity.

Report bounded observations separately for each source. Preserve usable
results when another source fails. Keep system-wide metrics separate from
the evidence for one title.

## Consequences

The trace can return partial results and miss older events. A missing match in a
sample establishes neither absence from the library nor a failed playback.
The trace cannot establish the current symlink target or prove that a file
will play. It avoids full library scans and active playback probes.
