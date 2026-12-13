# Bazarr v1.6.3 guarded subtitle download patch

`guarded.patch` targets upstream Bazarr release `v1.6.3`, commit
`63233e50926eee5386efdf1e179bc594b4214727`. It adds an opt-in, create-only
provider download path for media-mcp.

From a clean checkout of the upstream commit, verify and apply the patch.
Set `patch` to its absolute path in your media-mcp checkout.

```sh
git switch --detach 63233e50926eee5386efdf1e179bc594b4214727
git apply --check "$patch"
git apply "$patch"
```

Run the targeted Linux tests against the Bazarr 1.6.3 runtime.

```sh
docker run --rm --entrypoint sh -v "$PWD:/src" -w /src \
  lscr.io/linuxserver/bazarr:1.6.3 -c \
  '/lsiopy/bin/python -m pip install "pytest<9" && /lsiopy/bin/python -m pytest -q tests/bazarr/test_guarded_download.py tests/bazarr/test_provider_api_paths.py tests/bazarr/test_api_auth.py'
```

## Setup and API

Set `BAZARR_GUARDED_DOWNLOAD=1` on the patched Bazarr process. This API
requires a POSIX media mount with hard-link support and Bazarr configured to
write language-tagged subtitles beside the video (`single_language` off,
`subfolder: current`). Use the normal Bazarr API key and a single Bazarr
process so search, preview and download share their candidate cache.

1. Run the existing approved provider search for the movie or episode. Each
   eligible result among the first 20 results includes a positive numeric
   `guarded_candidate_id`. The candidate expires after five minutes and may
   be evicted sooner if the bounded cache fills.
2. Preview the selected candidate using
   `GET /api/providers/movies/guarded?radarrid=N&candidateid=M` or
   `GET /api/providers/episodes/guarded?episodeid=N&candidateid=M`. Preview
   reads the candidate cache, indexed target and filesystem without a new
   provider search. A successful response contains `id`, `candidateId`,
   `provider`, `language`, `forced`, `hearingImpaired`, and `fingerprint`.
3. Send `POST` to the same guarded route with a JSON body containing exactly
   the numeric `radarrid` or `episodeid`, numeric `candidateid`, and preview
   `fingerprint`. A successful response repeats the preview fields and adds
   `status: "completed"` after file publication.

## Limits

- The cached choice binds the provider's original private handle, the current
  path and video identity, the language profile, and the variant. A library
  video may be a symlink with a visible target. The output directory must be
  writable and unlinked. Provider handles and paths are never accepted as
  guarded API inputs.
- The guarded route checks for an existing same-language indexed subtitle or
  recognizable local sidecar and blocks rather than replacing it. The final
  SRT path is created atomically without overwriting an existing entry even
  if another process gets there first. Cross-format checks happen before the
  create-only publication and do not lock other Bazarr workflows.
- A candidate can be used once. The operation calls its selected provider
  once with no alternate provider or wrapper retry. Provider implementations
  retain their own HTTP limits and may consume quota. Embedded and Whisper
  extraction are outside this API. Each downloaded and rendered subtitle is
  limited to 1 MiB and the final UTF-8 output must parse as non-empty SubRip.
- The guard only installs the SRT file. Standard Bazarr indexing can discover
  it afterwards. The guarded write does not run subtitle synchronization,
  post-processing or notifications. A lost HTTP response leaves the outcome
  unknown until the destination is inspected.
