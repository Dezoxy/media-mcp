# media-mcp

A Rust MCP server for read-only diagnostics of self-hosted media services.
By default an MCP client launches the executable over stdio without a
listener. An optional Streamable HTTP transport serves the same tools.
Neither mode stores a database or requests media bytes.

For owner actions, run a separate process with
[`--actions`](docs/actions.md#running-the-isolated-listener). Its own
configuration controls the enabled actions and advisory tools. Provider
changes require a separate confirmation for each exact plan. Choose
[ChatGPT confirmation](docs/actions.md#chatgpt-confirmation) on a trusted
owner connection or keep [local approval](docs/actions.md#plans-and-local-approval)
as the default. Diagnostic modes have no action tools.
The optional [recovery helper](providers/recovery/README.md) retains
links and metadata only. It never saves videos or removes library records.
Restoring a link depends on the original torrent remaining available.

Read the [actions readiness checklist](docs/action-readiness.md) before
enabling the owner listener. It starts with an empty operation allowlist.
The [operation catalogue](docs/actions.md#operation-catalogue) explains
the 35 operations. The 13 higher-risk names stay advisory until explicitly
selected in [both lists](docs/actions.md#explicit-l3-execution). Check the
[provider requirements](providers/README.md) before enabling writes.

## Run locally

Build on Unix with stable Rust, a C toolchain and CMake. SQLite is bundled.

```sh
cargo build --release --locked
```

Set your MCP client's command to the absolute path of
`target/release/media-mcp`, with no arguments. Supply these environment
variables through the client's secret manager or inherited environment
to enable Flodni.

| Variable | Value |
|---|---|
| `FLODNI_URL` | Control API origin, e.g. `http://127.0.0.1:9080`. No path, credentials or query. |
| `FLODNI_TOKEN` | Dedicated Flodni bearer token with only the `read` scope. Omit the Bearer prefix. |
| `FLODNI_TOKEN_FILE` | Path to a regular file containing the token. Use in place of `FLODNI_TOKEN`. |

Use HTTPS across networks. Plain HTTP sends the token in cleartext.
The operator chooses the origin and provisions the token. The server cannot
verify the scopes on a supplied credential. Redirects and HTTP proxies are
disabled. Keep secrets out of command arguments and shared client settings.

## Configure integrations

Enable at least one integration. Use the service's uppercase environment
prefix, with any hyphens replaced by underscores. Set `<PREFIX>_URL`
and, where required, either `<PREFIX>_TOKEN` or `<PREFIX>_TOKEN_FILE`.
Use a bare HTTP or HTTPS origin with no path, query, fragment or credentials.

Alternatively, set `MEDIA_MCP_CONFIG` to a TOML file. For example, to enable
Sonarr with a credential mounted as a file:

```toml
[integrations.sonarr]
enabled = true
url = "https://sonarr.example.test"
api_key_file = "sonarr.key"
```

Keep configuration and credential directories under trusted operator control.
Relative credential paths start beside the TOML file. `token_file` and
`api_key_file` are equivalent. TOML credentials are always file references.
The server rejects two credential sources or a service configured in both
TOML and environment variables. An integration disabled in TOML still counts
as configured for conflict checks. Environment variables can enable additional
services with no TOML entry.

| Category | Integration names |
|---|---|
| Media and libraries | `flodni`, `plex`, `sonarr`, `radarr`, `prowlarr`, `bazarr`, `seerr`, `tautulli`, `cloud-bridge`, `ncore-list`, `wizarr`, `lingarr` |
| Supporting services | `flaresolverr`, `browser`, `rsshub` |
| Monitoring and access | `grafana`, `prometheus`, `loki`, `alertmanager`, `blackbox`, `cadvisor`, `alloy`, `cloudflared`, `grafana-mcp`, `exportarr-sonarr`, `exportarr-radarr`, `exportarr-prowlarr` |

Flodni and Grafana use bearer credentials, Plex uses its token header, and
Sonarr, Radarr, Prowlarr, Bazarr, Seerr and Tautulli use API key headers.
The public Lingarr version and Wizarr health probes never send a key.
To enable the additional tools, configure `LINGARR_TOKEN_FILE` or
`WIZARR_TOKEN_FILE` alongside the respective service URL. The equivalent
TOML setting is `api_key_file`. Each tool sends its own `X-Api-Key` header
only on its fixed diagnostic route. Other public probes remain anonymous.
A public check leaves `authenticated` null. Call the dedicated tool to
check access. If Lingarr authentication is disabled upstream, a successful
request alone cannot establish that the key was validated.

Choose read-only credentials wherever the upstream supports them. Some
services issue API keys with write privileges. The diagnostic server limits its
own requests to fixed GET endpoints regardless of the key's privileges.

### Grafana Cloud metrics

The `prometheus` integration can read the Grafana Cloud metrics produced by
the Mac mini homelab. Set its metrics endpoint and instance ID in TOML. Use
the origin of the query endpoint from the Cloud Portal and a stack-scoped
access policy token with only `metrics:read`.

```toml
[integrations.prometheus]
enabled = true
url = "https://prometheus-prod-example.grafana.net"
cloud_tenant = "123456"
token_file = "/run/secrets/grafana-cloud-metrics-reader"
expected_targets = 22
```

`expected_targets` is the number of scrape targets in the collector's
inventory, including targets that may be temporarily offline. The server
sends Basic authentication to the fixed query route on the configured
Grafana Cloud HTTPS origin. It uses no redirects or proxy and sends no
media content. This mode requires direct network access to the metrics
endpoint. A working API credential and fresh host telemetry are reported
separately. Local monitoring remains available through the normal
Prometheus integration settings.

## Streamable HTTP for a trusted portal

Use the same integration settings as above and supply a separate secret in
`MEDIA_MCP_HTTP_TOKEN`. Generate 32 random bytes, for example with
`openssl rand -hex 32`, and store the result in a secret manager. The server
accepts 32–256 ASCII letters, digits, underscores or hyphens. It refuses to
start with a missing or invalid portal credential or if the portal token
matches an upstream credential.

Run `target/release/media-mcp --http`. The default endpoint is
`http://127.0.0.1:8080/mcp`. To change the listening address, set
`MEDIA_MCP_BIND` to a numeric loopback address and nonzero port.

Configure the portal to authenticate users with OAuth and inject
`Authorization: Bearer <portal-token>` on every upstream request. Only the
server needs the upstream credentials. The portal controls which users can
access the available tools. Media MCP cannot distinguish individual portal users.

The local HTTP hop is plaintext. A remote portal needs a trusted proxy or
tunnel connector with access to the same loopback interface. In containers,
loopback is local to the network namespace. Secure the remote hop and set
Host to the bound address and port or localhost with that port. The server
rejects Origin headers and query strings. Use the exact `/mcp` path and
stateless JSON responses. Request bodies are limited to 64 KiB.
No portal, proxy or deployment is provisioned by this repository.

## Tools

Use an empty object unless a tool lists arguments. The media tools summarize configured
integrations. The four Flodni tools are available when Flodni is enabled.
Library paths, torrent identifiers and upstream error bodies stay out of tool
output.

| Tool | What to look for |
|---|---|
| `media_integrations` | List integration configuration status without contacting upstreams. |
| `media_capabilities` | Report which diagnostic categories each integration supports without contacting upstreams. |
| `media_connectivity` | Summarize connectivity and API authentication checks for enabled integrations. |
| `media_status` | Summarize live integration health. |
| `media_versions` | Report versions from upstreams that expose them. |
| `media_diagnostics` | Summarize integration checks, including extra aggregate Grafana diagnostics when Grafana is enabled. |
| `flodni_status` | Health and startup checks. If startup fails, check `startup_error`. Unknown fields are null. |
| `flodni_sessions` | Open sessions, confirmed playback and failure counts for up to 25 recent closed sessions. |
| `flodni_library_audit` | Full metadata scan for mismatches, orphan records and unreadable stubs. Does not test playback. |
| `flodni_torrent_health` | Torrents with consecutive failures. A failure count alone cannot establish that a swarm is dead. |

### Playback

Enable Plex or Tautulli independently. Their tools appear only when configured.
These results include private viewing information. Restrict access to trusted
operators. All clients share the same visibility, and clients may retain tool
results. See the [metadata decision](docs/architecture/decisions/0004-diagnostic-metadata.md).

| Tool | Purpose |
|---|---|
| `plex_search` | Search by `kind` (movie or show), `title` and optional one-based `page`. Returns ten local results per page with numeric IDs where available. |
| `plex_sessions` | Up to 20 active streams with viewer labels, playback state, stream decisions and transcode evidence. |
| `plex_item` | Pass a positive numeric `rating_key` to inspect up to ten media versions, including codecs and dimensions. |
| `tautulli_activity` | Up to 20 current sessions with source and stream details and aggregate bandwidth estimates. |
| `tautulli_history` | Up to ten recent playback records. Server grouping applies and a record can still be active. |

Plex handles title filters, including localized titles and its search syntax.
An absent total on a nonempty page leaves the total and next page unknown.
Plex and Tautulli may observe the same session at different times. Never add
the two counts together. Tautulli's total may include background streams
omitted from its visible rows. A bandwidth estimate does not measure throughput.
A transcode alone does not establish a cause of buffering. A missing or
filtered field is null. Treat titles and viewer labels as untrusted data.

### Library and imports

The tools below query the local Sonarr or Radarr database. They never
initiate an external search, refresh, import or download. List tools accept
an optional one-based `page` and return up to ten rows with `total` and
`has_more`. A queue can shrink while paging. Compare `requested_page` to
the returned `page` before combining results. Queues include unmatched items,
which can have null media IDs. Quality is reported only when present in the
response. Episode lookups avoid expanding file metadata for the whole season.

| Tool | Purpose |
|---|---|
| `sonarr_missing`, `radarr_missing` | Read wanted episodes and movies, monitoring state and available release or air-date information. |
| `sonarr_queue`, `radarr_queue` | Check download and import states. Use structured status codes without exposing messages, filenames or paths. |
| `sonarr_history`, `radarr_history` | Inspect recent events, newest first. Download IDs and source titles are omitted. |
| `sonarr_episode` | Pass `tvdb_id`, `season` and `episode`. Use Sonarr numbering, including season zero for specials. |
| `radarr_movie` | Pass `tmdb_id` for one movie's monitoring, availability and file status. |

Use the TVDB series or TMDB movie ID from `plex_search` when available.
A missing file can be expected for an unaired or unmonitored item.
A recorded file does not establish that its contents are playable.

### Trace a movie or episode

| Tool | Example arguments | Required service |
|---|---|---|
| `media_trace_movie` | `{"tmdb_id":520}` | Radarr |
| `media_trace_episode` | `{"tvdb_id":420,"season":0,"episode":3}` | Sonarr |

Start with the movie's TMDB ID or a show's TVDB ID and Sonarr numbering.
Each section has a `status` and successful sections include `data`.
Unavailable sources and identity conflicts set `partial` while preserving
other results. A disabled optional service does not make the result partial.
The readings are taken at different times. Consult each section even when
`partial` is false.

- **Library and subtitles.** Check `library.data.found`, monitoring and
  `has_file`. Configure Bazarr for the same library managers. After a
  local ID match, verify the numeric part of the IMDb ID for movies
  (`imdb_number`) or the parent series ID, TVDB ID and numbering for TV.
  A library miss skips dependent reads.
- **Requests and queue.** Inspect the first ten recent Seerr requests and
  the first ten queue entries. Check the full season list on each sampled
  TV request and return only matches for the requested season.
  An empty sample cannot rule out an older request or a later queue entry.
- **Import and Flodni.** Compare up to ten import events against the exact
  item and current file ID. Compare that import privately with open and
  up to 25 recent closed Flodni sessions. Require the complete download
  identifier, the exact original filename and one consistent positive file
  index among matching observations. An observed match cannot verify the
  current link target or playback. No matching session means unknown.
- **Plex and Tautulli.** Send the library title to the configured Plex
  server to find up to ten candidates. Require a unique matching external
  ID in that sample. For an episode, also check the show key, numbering
  and the episode's own TVDB ID. A conflict skips playback reads.
  Match the resulting Plex key and media type against up to 20 Plex
  sessions and ten recent Tautulli records. Before fetching history,
  compare the Plex and Tautulli server identities privately. A missing
  or conflicting server identity prevents the history lookup. Check the
  private item GUID of matching history rows to catch reused keys after a
  migration. Matched records can include viewer display names.
- **Service metrics.** Prometheus estimates cover all monitored instances.
  They do not establish which title, if any, caused a stall.

Filtered lists return at most three matches and identify how many entries
were inspected. The traces never fetch media, probe swarms, trigger a
library scan or request a full torrent report.

### Indexers and downloads

| Tool | Purpose |
|---|---|
| `prowlarr_status` | Count issues by severity and show up to ten blocked indexer IDs and expiry times without sending test queries. |
| `prowlarr_history` | Read ten recent events per one-based `page`, including success, duration and numeric indexer IDs. No search terms or releases. |
| `ncore_list_status` | Show cached movie count, last successful refresh and age in seconds. A stale feed can still report its last known count. |
| `cloud_bridge_status` | Check public bridge health alongside separate first-page queue signals from configured Sonarr and Radarr. |

Prowlarr status rows cover reported problems. An empty list cannot prove
that all indexers work. The Cloud Bridge tool never logs in or dispatches
download commands. Queue counts may reflect other clients. Use the paged
queue tools to investigate individual imports.

### Subtitles

| Tool | Purpose |
|---|---|
| `bazarr_missing_movies` | Read a page of movies missing subtitles with Radarr IDs and language flags. |
| `bazarr_missing_episodes` | Read a page of episodes missing subtitles with Sonarr IDs and episode numbers. |
| `bazarr_movie` | Read available and missing variants by local `radarr_id`. |
| `bazarr_episode` | Read available and missing variants by local `sonarr_episode_id`. |
| `bazarr_health` | Count issues without returning free-form messages. |

Each wanted tool accepts an optional one-based `page` and an optional
two-letter lowercase `language`, for example `{"page":1,"language":"hu"}`.
The language filter applies to that ten-item page. The `total` and
`has_more` fields refer to the unfiltered list. A page with zero matches
does not rule out matches elsewhere. Each item lists at most 20 missing
subtitle variants with forced and hearing-impaired flags.

An exact lookup requires a single matching ID. `available` reflects the
variants Bazarr reports. Its settings can hide embedded subtitles.
The tools never download or test subtitle files. Lingarr exposes
its version via `media_versions`. With a key, `lingarr_queue` reads up to ten
translation requests per page, newest first. Pass an optional one-based
`page`. The total includes finished jobs. Lingarr counts before reading the page,
so the total and `has_more` can lag behind new jobs. Each row selects a request ID,
media ID and type, job type, status and available UTC timestamps. Missing
or ambiguous timestamps are null. Subtitle content, paths, errors and job
logs stay private.

### Requests and collections

| Tool | Purpose |
|---|---|
| `seerr_status` | Read request counts, including overlapping approval and availability states. |
| `seerr_requests` | Read ten requests per page. Optional `page` starts at 1. Set `pending_only` to true for the pending queue. |
| `kometa_status` | Report the age of the last Prometheus container observation, counts of scheduled and full run markers in Loki over 24 hours and the total Plex collection count. |

Seerr reports request status separately from media availability for the
requested standard or 4K variant. Results contain numeric media IDs and up
to 20 requested seasons per item. The `processing` count includes approved
requests whose requested variant is unavailable, even without an active
download. The list can exclude blocklisted media, so its total can differ
from the count endpoint. Requester identities stay private.
Wizarr uses the public health endpoint via `media_status`. With a key,
`wizarr_status` reads the four `/api/status` counts (`users`, `invites`,
`pending`, `expired`). These categories can overlap. Wizarr may record key
usage. No account lists, invitation codes, contact information or invitation
links are requested.

Kometa runs on a schedule. Its tool appears when Prometheus or Loki is
configured. All three signals are independent. Plex counts include
collections from any source. Targeted collection, library and test runs
are excluded. A finish marker does not establish a successful refresh.
A missing metric is reported as `no_data`, distinct from zero.
A partial report retains the available signals.

### Monitoring

| Tool | Purpose |
|---|---|
| `grafana_overview` | Check Grafana health and visible data sources, dashboards (first 100) and rule groups. |
| `grafana_alerts` | Count visible rules by state and evaluation health. |
| `prometheus_alerts` | Count firing and pending instances and critical and warning severities from the configured backend. Local mode includes the firing Watchdog subset. Cloud mode uses Grafana-managed alert-state metrics. |
| `prometheus_targets` | Count scrape targets by health. Cloud mode reports missing or stale target samples as unknown. |
| `prometheus_media_health` | Estimate Flodni read timeouts and confirmed playback stalls over 30 minutes. Include current oldest read age, cache bytes and quota. |
| `loki_media_summary` | Count log lines and lines matching error, timeout, fatal or panic, case-insensitively. |
| `alertmanager_status` | Count alerts by state and severity. `active_watchdogs` counts the subset of active alerts named Watchdog. Severity counts include suppressed alerts. |

Loki requires a `service` and accepts `window_minutes` of 5, 30 (default) or
60. For example, `{"service":"plex","window_minutes":30}` checks the Plex
Compose service. The supported names are `flodni`, `plex`, `tautulli`,
`sonarr`, `radarr`, `prowlarr`, `bazarr`, `cloud-bridge`, `ncore-list`,
`seerr`, `lingarr`, `kometa` and `wizarr`. Logs must carry the
`compose_service` label. When the window contains lines but the pattern
never matches, the query returns zero. An empty window stays unknown.
Matches can be harmless. No log text, metric
labels, alert annotations or user-supplied query expressions are exposed.

The query tools keep zero readings distinct from empty results (`no_data`)
and errors (`unavailable`). Missing samples can reflect collection gaps.
Prometheus estimates counter increases over the window, so they can be
fractional. Signals cover the monitored services across all instances.
They cannot attribute a timeout to a specific movie or viewer.

Grafana Cloud queries use the homelab's `instance="pilot"` metric labels and
`macmini_pilot="true"` for Grafana-managed alerts. The alert counts use
Grafana's `alertstate` label, which includes recovering, evaluation-error and
no-data instances under firing. The Cloud response includes
`host_metrics_fresh` and sets `firing_watchdogs` to null. When host metrics
are stale and the alert vector is empty, the tool reports `no_data`.
Notification delivery and silences remain visible in Grafana Cloud.

### Request limits

Integration probes use fixed GET endpoints and bounded responses of up to
512 KiB per request. Each service has a five-second timeout. At most one
multi-service probe runs at a time per process. Reported failures may reflect
an inaccessible service, expired credentials or an incompatible response.
Grafana diagnostics report counts for data sources, dashboards from the first
100 search results and rule groups, where the credential has access.
A failed optional Grafana check reports `partial` with that check's error.
`authenticated` reflects the primary API check. A null value means no
credential was tested or the result was inconclusive. An accepted request
does not establish token scopes or prove anonymous access is disabled.

Each process accepts up to four concurrent calls, including at most one
audit and one torrent report. Ordinary GET requests time out after five
seconds each. Status uses two requests. Audits have a 30-second timeout.
Flodni may continue a scan after the client disconnects. Avoid immediate
retries. Response limits are 64 KiB for health and startup, 2 MiB for
sessions, 4 MiB for audits and 32 MiB for torrent reports.

## Verify

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked
MEDIA_MCP_BIN=target/debug/media-mcp python3 -m unittest discover -s tests -p test_stdio.py
MEDIA_MCP_BIN=target/debug/media-mcp python3 -m unittest discover -s tests -p test_http.py
MEDIA_MCP_BIN=target/debug/media-mcp python3 -m unittest discover -s tests -p test_integrations.py
MEDIA_MCP_BIN=target/debug/media-mcp python3 -m unittest discover -s tests -p 'test_media*.py'
```

The smoke tests run a local synthetic HTTP server and a real MCP subprocess.
See [documentation](docs/README.md), [contributor instructions](AGENTS.md)
and [security reporting](SECURITY.md). Review optional agent settings and
hooks before enabling them. See [tooling provenance](.claude/UPSTREAM.md)
and [upstream license](.claude/UPSTREAM-LICENSE).

## License

Media MCP uses the [MIT license](LICENSE). Vendored agent tooling retains
its [upstream copyright and license](.claude/UPSTREAM-LICENSE).

## Container

Build and exercise an isolated local image with Docker and Python 3.

```sh
docker build --build-arg APP_VERSION=dev -t media-mcp:local .
python3 scripts/smoke-image.py media-mcp:local dev
```

For stdio use the following command after supplying the Flodni settings
in your environment. Keep stdin open without allocating a terminal.

```sh
docker run --rm -i --read-only --cap-drop ALL --security-opt no-new-privileges \
  -e FLODNI_URL -e FLODNI_TOKEN media-mcp:local
```

The container runs as UID and GID 65532. Choose a Flodni origin reachable
from its network namespace. The HTTP listener still binds only to loopback.
Publishing a Docker port alone will not make it reachable from a portal.
Use a trusted connector sharing its network namespace for HTTP.
The separate [packaged actions test](docs/action-readiness.md#test-the-packaged-approval-path)
uses an isolated synthetic provider, local approval and replay checks.

## Releases

A release uses `vYYYY.M.N`, with the month unpadded and an independent
counter starting at zero each month. The git tag, image version,
`--version` and MCP handshake agree. Untagged builds default to `dev`.
Cargo package metadata is internal and the crate is unpublished.

See [release instructions](docs/releases.md) and the [calendar version
decision](docs/architecture/decisions/0003-calendar-releases.md).
