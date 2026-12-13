# Project plan

## Part A — How a session works

Use one focused feature branch and one pull request per step. Record design
decisions and verification alongside the change. Keep bootstrap tooling and
product changes in separate commits.

## Part B — Roadmap and step list

| ID | Step | Done when | Depends |
|---|---|---|---|
| S000 | Establish the public repository base | The shared checks pass and main contains the harness | — |
| S001 | Add the read-only Flodni tools | An MCP client can exercise the tools against a test upstream | S000 |
| S002 | Add authenticated HTTP | The HTTP and stdio tests pass against a synthetic upstream | S001 |
| S003 | Container and release automation | CI checks images and validates calendar tags | S002 |
| S004 | Configurable read-only integrations | An MCP client can inspect configured endpoints with synthetic API fixtures | S003 |
| S005 | Plex and Tautulli playback diagnostics | Trusted clients can inspect playback and bounded history without exposing private paths | S004 |
| S006 | Sonarr and Radarr library and import diagnostics | Tools report bounded queues and events and identify individual missing items | S005 |
| S007 | Indexer, feed and download diagnostics | Operators can inspect indexer health, feed freshness and queue signals without triggering a download | S006 |
| S008 | Subtitle diagnostics | Operators can inspect specific subtitle variants and a filtered page of wanted items | S007 |
| S009 | Requests and collections | Operators can distinguish request approval from availability and inspect collection run signals | S008 |
| S010 | Monitoring diagnostics | Operators can inspect aggregate alerts and fixed media and log queries without retrieving labels or logs | S009 |
| S011 | Trace a movie or episode | An operator can correlate request, library, import and playback evidence by ID with per-source gaps | S010 |
| S012 | Optional Lingarr and Wizarr keys | Keys enable bounded request history and aggregate counts without changing public probes | S008, S009 |
| S013 | Actions architecture and approval policy | Document threats, risk classes and a separately authorized execution path | S012 |
| S014 | Isolated actions runtime | An explicit owner-only listener exposes only allowed action tools and rejects diagnostic credentials | S013 |
| S015 | Approval and execution journal | An exact, fresh, locally approved plan can be claimed once and abandoned work cannot replay | S014 |
| S016 | Single-item monitoring and refresh | Verify monitoring changes and track bounded refresh jobs for Sonarr and Radarr | S015 |
| S017 | Acquisition controls | Check queue and file conflicts and track scoped searches and additions | S016 |
| S018 | Seerr decisions | Bind single requests to a limited requester or the exact pending request | S017 |
| S019 | Subtitle actions | Guard provider lookups and cancellation while keeping overwrite and spend risks advisory | S018 |
| S020 | Flodni active checks | Resolve one stored target for a gated probe or single-torrent scrape | S019 |
| S021 | Plex maintenance | Bound metadata refresh and scan scope to a verified library item | S020 |
| S022 | Cross-service remediation | Coordinate safe next steps and distinguish evidence from a confirmed repair | S021 |
| S023 | Action observability | Report bounded journal counts and failure signals without private labels | S022 |
| S024 | Execution readiness | Exercise denial, approval, recovery and result verification across transports and packaging | S023 |

### Follow-up backlog

- [Open follow-ups](plan/backlog.md)
- [Closed follow-ups](plan/backlog-closed.md)

## Part C — Step details

The [actions design](actions.md) records the approval, risk and provider
contracts for S013 through S024. These steps require no live writes.

The first product step implements bounded metadata
requests to Flodni. The tests exercise the MCP entry point.

## Part D — Open questions

Deployment routing and credential provisioning remain separate work.

## Part E — Where the steps stand

### Where the project stands

Read-only diagnostics cover playback, libraries, imports, requests,
subtitles and monitoring over stdio and HTTP. Movie and episode traces
combine evidence from configured services.

A separate owner process supports 22 locally approvable operations and
13 previews with separate opt-in execution for supported L3 operations. Each
approval covers
one plan and expires five minutes after planning. See the [actions
guide](actions.md) and [readiness checklist](action-readiness.md) for
limits and verification. Publication requires a separately approved release
tag. Production routing, credentials and provider trials remain separate.

<!-- plan-progress: begin (written by "make plan-progress", never by hand) -->

### Finished steps

| Finished | Step | Title | File |
|---|---|---|---|
| 2026-12-13 | S000 | Establish the public repository base | [S000.md](plan/steps/S000-S019/S000.md) |
| 2026-12-13 | S001 | Add the read-only Flodni tools | [S001.md](plan/steps/S000-S019/S001.md) |
| 2026-12-13 | S002 | Add authenticated HTTP | [S002.md](plan/steps/S000-S019/S002.md) |
| 2026-12-13 | S003 | Container and release automation | [S003.md](plan/steps/S000-S019/S003.md) |
| 2026-12-13 | S004 | Configurable read-only integrations | [S004.md](plan/steps/S000-S019/S004.md) |
| 2026-12-13 | S005 | Plex and Tautulli playback diagnostics | [S005.md](plan/steps/S000-S019/S005.md) |
| 2026-12-13 | S006 | Sonarr and Radarr library and import diagnostics | [S006.md](plan/steps/S000-S019/S006.md) |
| 2026-12-13 | S007 | Indexer, feed and download diagnostics | [S007.md](plan/steps/S000-S019/S007.md) |
| 2026-12-13 | S008 | Subtitle diagnostics | [S008.md](plan/steps/S000-S019/S008.md) |
| 2026-12-13 | S009 | Requests and collections | [S009.md](plan/steps/S000-S019/S009.md) |
| 2026-12-13 | S010 | Monitoring diagnostics | [S010.md](plan/steps/S000-S019/S010.md) |
| 2026-12-13 | S011 | Trace a movie or episode | [S011.md](plan/steps/S000-S019/S011.md) |
| 2026-12-13 | S012 | Optional Lingarr and Wizarr keys | [S012.md](plan/steps/S000-S019/S012.md) |
| 2026-12-13 | S013 | Actions architecture and approval policy | [S013.md](plan/steps/S000-S019/S013.md) |
| 2026-12-13 | S014 | Isolated actions runtime | [S014.md](plan/steps/S000-S019/S014.md) |
| 2026-12-13 | S015 | Approval and execution journal | [S015.md](plan/steps/S000-S019/S015.md) |
| 2026-12-13 | S016 | Single-item monitoring and refresh | [S016.md](plan/steps/S000-S019/S016.md) |
| 2026-12-13 | S017 | Acquisition controls | [S017.md](plan/steps/S000-S019/S017.md) |
| 2026-12-13 | S018 | Seerr decisions | [S018.md](plan/steps/S000-S019/S018.md) |
| 2026-12-13 | S019 | Subtitle actions | [S019.md](plan/steps/S000-S019/S019.md) |
| 2026-12-13 | S020 | Flodni active checks | [S020.md](plan/steps/S020-S039/S020.md) |
| 2026-12-13 | S021 | Plex maintenance | [S021.md](plan/steps/S020-S039/S021.md) |
| 2026-12-13 | S022 | Cross-service remediation | [S022.md](plan/steps/S020-S039/S022.md) |
| 2026-12-13 | S023 | Action observability | [S023.md](plan/steps/S020-S039/S023.md) |
| 2026-12-13 | S024 | Execution readiness | [S024.md](plan/steps/S020-S039/S024.md) |

### In flight

| Started | Step | Title | Status | File |
|---|---|---|---|---|

<!-- plan-progress: end -->
