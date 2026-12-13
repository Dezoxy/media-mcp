# Native Bazarr subtitle actions

Use the official Bazarr image. The adapter targets the
[v1.6.3 API](https://github.com/morpheus65535/bazarr/tree/v1.6.3/bazarr/api).
Configure the private Bazarr URL and API key file in the actions instance.
Select each write in both `allow` and `execute_l3`.

## Before enabling

- Use language-tagged files beside each video. Disable single-language
  naming and set the subtitle folder to the current directory.
- Configure [Lingarr](../lingarr/README.md) as the Bazarr translator.
  Check this in Bazarr before activation and after configuration changes.
  The native request uses the configured translator. Media MCP avoids
  reading the full settings endpoint, which includes unrelated credentials.
- Refresh the subtitle index. Test on a disposable title with an English
  external SRT and no Hungarian subtitle, then confirm the index reflects
  the new subtitle. Check the Bazarr queue before submitting again.

## Downloads

Use an approved movie or episode provider search. Pick the numeric
candidate from the original response and submit a separate exact plan
for the same item. The native provider reference stays in process memory.
References expire after five minutes and do not survive restart.
No additional search occurs during planning or verification.

## Translation

Both translation actions use the Radarr movie ID or Sonarr episode ID.
The server selects a single indexed, ordinary English SRT beside the
video. It excludes forced and hearing-impaired sources, embedded tracks
and ambiguous selections. It refuses an indexed Hungarian subtitle.
The native request is `PATCH /api/subtitles` with action `translate`.
Bazarr queues the work and sends subtitle text to the configured service.
No separate Lingarr job ID is required. Retry is a fresh submission with
a new review and may incur charges again.

## Limits

The index is checked during planning and again before dispatch. It may
be stale, and another writer can create a track after the check. Native
Bazarr can overwrite that file. There is no atomic no-overwrite guarantee.

An HTTP 204 means Bazarr accepted the request. It supplies no job ID.
Use `action_verify` to check the index later. An observed subtitle cannot
prove which job wrote it, its quality or whether translation is complete.
Inspect Bazarr when the result is uncertain. Never infer failure from
absence alone or automatically resubmit a timed-out request.
