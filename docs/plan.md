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

### Follow-up backlog

- [Open follow-ups](plan/backlog.md)
- [Closed follow-ups](plan/backlog-closed.md)

## Part C — Step details

The first product step implements bounded metadata
requests to Flodni. The tests exercise the MCP entry point.

## Part D — Open questions

Deployment routing and credential provisioning remain separate work.

## Part E — Where the steps stand

### Where the project stands

Read-only diagnostics cover playback, libraries, imports, requests,
subtitles and monitoring over stdio and HTTP. Movie and episode traces
combine evidence from configured services. Publication requires a
separately approved release tag.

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

### In flight

| Started | Step | Title | Status | File |
|---|---|---|---|---|

<!-- plan-progress: end -->
