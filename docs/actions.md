# Media actions

## Scope

The [plan](plan.md) and [threat model](architecture/security/threat-model.md)
cover the owner actions service. Follow the [readiness checklist](action-readiness.md)
before enabling it. Publication, live credentials, external routing and
production execution require separate decisions.

Keep the diagnostic server read-only. Run a second process from the same
binary for actions. Restrict its loopback endpoint to a trusted connector
with an owner-only access policy and a dedicated bearer credential. A shared
portal token identifies a connection. It cannot prove who approved a change.
Local approval is the default. The operator can instead configure the
trusted ChatGPT connection to handle confirmation. Protect the journal
and command access at the operating system boundary.

## Running the isolated listener

Start a separate process with a clean environment. Use the same binary as
diagnostics and supply a different, randomly generated secret through the
local secret manager. Never reuse the diagnostic bearer or a provider key.
The two processes cannot detect credential reuse across isolated hosts.
Use a dedicated owner-only portal route. Loopback and a shared bearer
alone cannot verify which person is calling.

| Variable | Actions process |
|---|---|
| `MEDIA_MCP_ACTIONS_CONFIG` | Required TOML file, at most 64 KiB |
| `MEDIA_MCP_ACTIONS_HTTP_TOKEN` | Dedicated 32–256 character URL-safe bearer without padding |
| `MEDIA_MCP_ACTIONS_BIND` | Optional numeric loopback socket, default `127.0.0.1:8081` |

Run `media-mcp --actions` and connect over Streamable HTTP at `/mcp`.
Diagnostic settings and action settings cannot share one environment.
The listener uses the same Host, Origin, body-size and bearer checks as
the diagnostic listener. Keep it private. There is no actions stdio mode.

An empty allowlist enables no provider actions. The catalogue covers
22 standard operations and 13 higher-risk previews. Each preview stays static
until explicitly enabled for execution. Configuring an executable
operation also exposes status, execution, verification, follow-up and
summary tools. The only always-present tool is
`action_catalogue`. Unknown names, duplicate names and unknown TOML
fields prevent startup. Restart the process after editing the config.

```toml
allow = ["flodni_repair_library_item", "plex_stop_session"]
```

### Advisory tools

In preview mode these accept only `target_id` from 1 to 2147483647. It is a
reference for discussion. These static previews make no provider request,
never verify the target and never return a plan ID.

- `media_replace_release`, `media_delete_item`
- `bazarr_download_subtitles`, `lingarr_start_translation`,
  `lingarr_retry_translation`
- `flodni_retry_warmup`, `flodni_evict_cache_item`,
  `flodni_repair_library_item`
- `plex_scan_library_path`, `plex_fix_match`, `plex_stop_session`
- `wizarr_create_invitation`, `wizarr_revoke_invitation`

### Explicit L3 execution

A name must occur in both top-level lists. Include only operations whose
provider contracts have passed a disposable staging trial. Omitting
`execute_l3` preserves all 13 previews. The following example permits
one scoped scan and keeps session termination advisory.

```toml
allow = ["plex_scan_library_path", "plex_stop_session"]
execute_l3 = ["plex_scan_library_path"]
state_dir = "state"
readiness_file = "readiness.json"

[providers.plex]
url = "http://127.0.0.1:32400"
api_key_file = "plex.key"
```

All L3 plans require the existing single-use confirmation and a fresh
readiness sample. Only session termination allows busy playback.
Provider rejection, missing evidence or drift blocks planning or dispatch.
See [ADR 28](architecture/decisions/0028-explicit-high-risk-operations.md).

### Conditional writes

The [provider instructions](../providers/README.md) cover native APIs
and the recovery helper. Do not enable an operation until its requirements are met.

| Operation | Exact input | Effect |
|---|---|---|
| `bazarr_download_subtitles` | `target_id`, `media_type` of movie or episode, `candidate_id` | Queue one native download after index checks. Overwrites remain possible. Use the ID in `delivery.candidates` within five minutes. |
| `wizarr_create_invitation` | Wizarr server `target_id` and `library_id` | Request one Plex library, one use and 24 hours to redeem. Saved scope unverified. Access may continue after redemption. |
| `wizarr_revoke_invitation` | Invitation `target_id` | Check for a pending single-use invitation. Deletion can race redemption and does not revoke a Plex share. |
| `media_delete_item` | Enrollment `target_id` | Move one streaming link to private storage. Retain the Arr record. |
| `media_replace_release` | Enrollment `target_id` and `release_id` | Exchange two enrolled streaming links. Keep the original link in the staging slot. |

Use `[providers.wizarr]` with the private API origin and key file. For
creation also set `invitation_origin` to the bare HTTPS public join origin.
The original dispatch returns `delivery.invitation_url` once. The ID in
`job_id` can select an unused invite for revocation. The chat can retain
the link. The journal and status tools cannot recover it. Never request
another link automatically after a timeout. Native Wizarr lists the link.
Media MCP checks the selected server and library before and after creation.
The API cannot prove the saved library association. The response reports
`saved_library_scope: unverified`. Wizarr can grant all enabled libraries
if no selection resolves. See the
[native API notes](../providers/wizarr/README.md).

For automatic mode set `automatic_links = true` under `[providers.recovery]`
and use the [v3 helper](../providers/recovery/README.md). For both link actions
pass `media_type` (movie or episode) and the Arr item ID as `target_id`.
Omit `release_id` on replacement to list alternatives without creating a
plan. Select one returned ID for a fresh plan. Execution saves link text
and metadata privately before unlinking or replacing the symlink.

For the default manual mode use `[providers.recovery]` with `url = "http://127.0.0.1:8097"` and its own
`api_key_file`. Upgrade both components to the [v2 helper](../providers/recovery/README.md)
before opting in. Retire pending legacy plans. Remove `remove_record` from
clients and enroll the original link, saved metadata and any replacement
link explicitly. A restored link requires an available torrent. No operation
downloads or protects the video bytes. See [ADR 32](architecture/decisions/0032-preserve-streaming-links.md).
A verified filesystem change does not establish that Arr
and Plex have reindexed it. Check those services separately.

## ChatGPT confirmation

Use **Always ask** for per-call prompts. With **Always Allow**, ChatGPT can
submit both calls without a separate human click. Choose this only for an
owner-only connection trusted to make the named changes. Keep this
route exclusive to the trusted client. Any client with authenticated access
can send both requests. The server cannot attest to a human click or detect
a disabled prompt. If this trust boundary is unsuitable, keep local mode.
See [ADR 27](architecture/decisions/0027-chatgpt-action-confirmation.md).

Add the following top-level line before any provider tables in the
[configuration below](#plans-and-local-approval). It enables no operations
by itself. Restart the owner listener and refresh the connector tool list.

```toml
approval = "chatgpt"
```

1. Ask for one allowed change. Confirm the planning call. It stores a
   pending plan and returns a `plan_id` and a `review` object.
2. Check the operation, numeric target, scope, risk, impact and expiry.
   Decline the execution prompt if any field is unclear or incorrect.
   The pending plan expires five minutes after creation.
3. Confirm `action_confirm_execute` in ChatGPT with that ID and the exact
   review. The server compares the stored plan and claims it atomically.
   Quotas, identity, freshness and readiness checks still apply. The
   provider request uses the stored plan. No reusable grant is issued.
4. Check `action_status` after a lost response. Never repeat a submission.
   Emergency reconciliation of an unknown outcome still uses `--resolve`.

In this mode the server omits `action_execute` and disables `--approve`.
With `approval = "local"` or no setting, it omits `action_confirm_execute`.
Changing the policy invalidates earlier plans.

## Plans and local approval

On a Unix host, configure the smallest required set of operations. This
example enables one action for an existing episode. Use upstream-local
numeric IDs. A key file contains one service credential. Keep the file
and the configuration under operator control. Protect parent directories
from untrusted writers. Relative paths resolve against the configuration
directory. Run the owner process separately from automation accounts.
Deny agents access to that account, its shell, credentials and mounts.
A terminal verifies an interactive workflow. The OS enforces identity.

```toml
allow = ["sonarr_set_episode_monitored"]
state_dir = "state"

[providers.sonarr]
url = "http://127.0.0.1:8989"
api_key_file = "sonarr.key"
```

The listener requires a matching set of providers and refuses unnecessary
keys. Prefer a private network with verified TLS for remote origins.
Use bare HTTP or HTTPS origins. The client disables redirects, ambient
proxies and automatic retries. It reads a bounded response and returns
fixed result codes. Stop the instance before changing policy or credentials
and restart it with the new files. A policy or key change invalidates
earlier authorizations. Back up no credentials with the journal.

1. Call `sonarr_set_episode_monitored` with
   `{"target_id":12,"monitored":true}`. Review the returned operation,
   series and episode coordinates, prior and proposed values, effect
   and expiry. The server refuses a no-op. No write to Sonarr occurs
   at this point.
2. On the owner host, set `MEDIA_MCP_ACTIONS_CONFIG` to the same config
   for the local CLI. Run `media-mcp --approve PLAN_ID` in a terminal.
   Inspect the local record and type the exact displayed confirmation.
   Never automate this step. Credentials for the portal and providers
   are unnecessary for this command. Leaving it pending grants nothing.
3. Call `action_execute` with only `{"plan_id":"…"}` within five minutes
   of planning. A durable claim precedes revalidation. Changed identity,
   policy or state blocks dispatch. For monitoring, the service sends
   one update and reads back the flag and identity.
4. Use `action_status` with the same ID to read the journal.
   `action_verify` can recheck provider evidence for an unresolved plan.
   A verified setting confirms observed state. Other writers can change
   a setting independently.

After lost responses, read status first. Interrupted submissions become
`unknown` when the service restarts. An unresolved plan blocks another
plan on the same operation and target. Reconcile manually when a read
cannot establish the outcome. After independently checking the provider,
`media-mcp --resolve PLAN_ID` closes the record in a terminal. It sends
nothing, proves no success and never reuses the approval. Any new attempt
requires a new plan and fresh approval.

If saving an outcome fails, only the SQLite update is retried once.
If the error persists, stop the instance, repair private storage and
restart. Treat any interrupted dispatch as uncertain. Never reissue a
provider request as part of storage recovery.

### Private state and limits

Keep the SQLite directory on a local filesystem with reliable file locks.
One actions process owns it. Run the CLI as the same OS user. Use a
dedicated mount unavailable to diagnostics. Require mode `0700` for the
directory and `0600` for its database and rollback file. The journal
contains numeric identifiers, flags, random plan IDs, digests, timestamps,
states and fixed codes. Treat it as sensitive. Exclude it from shared
backups and snapshots. Restoring an old journal could revive approvals.
If state is lost, stop the service and reconcile pending work manually.

The server expires approvals after five minutes and purges plans and
their events 30 days after creation, at startup and once per minute.
An offline host retains its files until maintenance resumes. Time limits
assume a reliable system clock. Four requests can use the engine at once.
It admits 60 engine calls per rolling minute per process. SQLite limits
proposals to 20 per rolling hour and dispatch claims to three per rolling
minute. Only one claim can be dispatching at once. Timeouts after sending
a request can leave the outcome unknown. Check the provider before
starting any related work.

## Sonarr and Radarr operations

Use the application's numeric ID for `target_id`. Each tool makes a plan
for one target. Inspect the ID, risk and expected scope at the approval
prompt. A monitoring change affects future acquisition eligibility and
the provider may recalculate automatic tags.

| Tools | Additional inputs | Verification |
|---|---|---|
| `sonarr_set_episode_monitored` | `monitored` boolean | Series, episode coordinates and flag |
| `sonarr_set_series_monitored`, `radarr_set_movie_monitored` | `monitored` boolean | TVDB or TMDb identity and flag |
| `sonarr_refresh_series`, `radarr_refresh_movie` | None | Job ID, command, singleton scope, successful completion and stable target identity |

A refresh can update files, reconcile folders or start new acquisition.
An empty target array could refresh the whole library. The adapter sends
only a singleton. Check progress with `action_verify`. Each call polls
once. A failed poll preserves the last confirmed state.
A verified refresh confirms provider-reported job success and a stable
target identity. The provider can log metadata or rescan errors without
failing the overall job. Check files and playback independently.

### Required readiness evidence

Configure a trusted local health reporter before enabling refreshes. Set
`readiness_file` at the top level, before any provider table. It points
to a private regular JSON file. The reporter must replace it atomically
after independently checking playback, mounted storage and maintenance
for every configured service and library. A check gates submission. A
queued job may run later when conditions have changed.
It must clear or invalidate evidence if any check fails. Never generate
a positive sample from a user prompt or the clock alone. The following
shape is deliberately unusable as a healthy sample.

```json
{
  "observed_at": 0,
  "playback_idle": false,
  "storage_healthy": false,
  "maintenance_clear": false
}
```

All three booleans must be true. The observation must be at most 30
seconds old, in Unix seconds, with no future timestamp. Use a single
link, mode `0400` or `0600` and an owner-readable file in a protected
directory. Keep the reporter outside MCP. Bind the directory read-only
into the container so replacements remain visible. Missing or invalid
evidence blocks planning and dispatch. A change after the final check
is still possible. The integration does not install a reporter.

## Acquisition controls

A search allows the provider to choose a release and start downloading
immediately. A title add enables monitoring. Require fresh readiness
evidence for both. Supply positive numeric IDs only.

| Tool | Target and scope |
|---|---|
| `sonarr_search_episode` | `target_id` is one missing, aired Sonarr episode |
| `sonarr_search_season` | `target_id` is a Sonarr series. Supply `season`, including zero for specials |
| `radarr_search_movie` | `target_id` is one available, released, missing Radarr movie |
| `sonarr_add_series` | `target_id` is a TVDB ID for a confirmed standard series |
| `radarr_add_movie` | `target_id` is a TMDb movie ID |

Search requires monitored records, consistent evidence of missing files
and no detected conflict in the provider queue. A season must have
1–100 uniquely identified, eligible episodes. Sonarr checks the whole
season for queue conflicts. It can select a multi-episode release that
also affects neighboring episodes, including potential upgrades. Keep
search disabled if that behavior is unacceptable. Calls scoped to an
existing title cannot detect every unassociated queue entry. Another
writer can change the queue after the last check.

Only when enabling an add, include `quality_profile_id` and
`root_folder_id` as positive integers in that provider's table.
The server resolves both from the provider. It blocks duplicate targets,
ambiguous or incomplete queues, inaccessible roots, missing free space,
and any folders the provider reports as unmapped. The first 100 queue
entries must cover the whole queue. A missing root inventory blocks the
operation. These checks cannot guarantee an empty destination when the
initial scan runs. Adds disable explicit search on add. The initial scan
can import existing files and monitoring can acquire new releases later.

A verified add means an independent lookup matched the item, approved
profile and root. A verified search means the exact provider command
reported success. The result code distinguishes queue or file evidence,
no observed acquisition and inconclusive checks. A file can appear
independently of the search. Check imports and playback separately.

## Seerr requests

The service key can act as an administrator. Keep it private and use
a separate limited Seerr account for creating requests. Only creation
requires a configured `requester_id` above 1 in `[providers.seerr]`.
Use a numeric ID belonging to the intended requester. The example uses
synthetic settings.

```toml
allow = ["seerr_request_movie", "seerr_request_season"]
state_dir = "state"
readiness_file = "readiness.json"

[providers.seerr]
url = "http://127.0.0.1:5055"
api_key_file = "seerr.key"
requester_id = 2
```

| Operation | Exact target and effect |
|---|---|
| `seerr_request_movie` | `target_id` is a TMDb movie ID. Request the normal quality version |
| `seerr_request_season` | `target_id` is a TMDb TV ID. Include one positive `season` |
| `seerr_approve_request` | `target_id` is the pending request ID. Approval may start acquisition immediately |
| `seerr_decline_request` | `target_id` is the pending request ID. Decline the entire request |

Creation requires an explicit effective requester with only ordinary
request permission for the relevant media. The server verifies identity,
permissions, quota and catalogue evidence. It refuses auto-approval,
administration, quota overrides and unexpected privileges. A request
can trigger notifications and lead to acquisition. Verify that Seerr
honors the explicit actor header before enabling any tool.

Decisions use the management actor with ID 1, each with a fresh owner
approval. Check the exact identity, quality and season set before approval.
The server rejects unsupported overrides and rechecks pending state and
revision. Creation and approval require fresh readiness evidence. A
decline does not start acquisition. No caller can select an account,
root folder, server, profile, tags or quota bypass.

Upstream permissions and request revisions can change in the interval
between read and submission. Server defaults can affect destination and
acquisition. Missing catalogue tracking information can also result
from a failed lookup. The server still relies on Seerr's create-time
duplicate, quota and availability checks. Verification checks the recorded
request state and scope. A failed handoff and an already completed request
have distinct result codes. Check jobs, files and playback separately.

## Subtitle provider searches and cancellation

Configure the applicable provider tables with a URL and protected key
file. Each action needs its own approval.

| Tool | `target_id` | Exact effect |
|---|---|---|
| `bazarr_search_movie_subtitles` | Radarr movie ID | Search configured providers for that movie |
| `bazarr_search_episode_subtitles` | Sonarr episode ID | Search configured providers for that episode |
| `lingarr_cancel_translation` | Lingarr translation request ID | Request cancellation of a pending file translation |

A Bazarr provider search can consume quota and reindex media. Even though
the request uses HTTP GET, only an approved execution can submit it.
Require fresh readiness evidence and an available provider. Results say
whether Bazarr reported any candidates. An empty result can also reflect
provider failures. Only numeric candidate IDs and
sanitized selection details reach the caller. A missing response
leaves an unknown outcome. Verification never repeats the search.

Lingarr requires the same movie or episode job in the latest 50 requests
and the exact detail record. Pending translations alone qualify. Reject
proofreading, active or finished work and any changed job or output.
The worker can start or finish between the final check and cancellation.
Lingarr can mark a completed job cancelled. A verified result confirms
the observed status only. It cannot guarantee that no subtitle was written
or that charges stopped. Inspect the provider when either matters.

For compatibility, `lingarr_start_translation` and
`lingarr_retry_translation` keep their names. Both use the Bazarr API key,
a Radarr movie ID or Sonarr episode ID as `target_id`, and `media_type`
of `movie` or `episode`. Retry submits a fresh job after a new review.
Check the earlier job in Bazarr first. It can still be running.

Bazarr translates an indexed English SRT to Hungarian using its configured
translator. Configure Lingarr with OpenAI. Usage has no per-job cost cap.
Native downloads and translations check the index before submitting, but
racing or unindexed files can be overwritten. Accepted requests have no
queue ID. Use `action_verify` to observe a matching indexed subtitle later.
This cannot identify the writer. See the
[Bazarr setup](../providers/bazarr/README.md).

## Flodni active checks

The L3 operations `flodni_retry_warmup`, `flodni_evict_cache_item` and
`flodni_repair_library_item` require both Arr providers and a Flodni build
with the file-action API and dedicated `file_action` and `read` scopes.
Supply `media_type` of `movie` or `episode` and the matching Radarr movie or
Sonarr episode ID as `target_id`. The current import must still identify
one registered MKV. Repair covers a stale file index in that registration.
It cannot create missing Arr links. A queued warmup does not prove a cache hit.


Use a Radarr movie ID or a Sonarr episode ID as `target_id`. Configure
the corresponding Arr provider and `[providers.flodni]` with the control
origin and a separate bearer key file. Limit the Flodni token to `read`
plus `engine` for probes or `scrape` for tracker checks. Keep this key
away from diagnostics. Each action needs its own approval.

| Tool | Input system | Possible effects |
|---|---|---|
| `flodni_probe_movie` | Radarr | Read up to 1 MiB, update health evidence |
| `flodni_probe_episode` | Sonarr | Read up to 1 MiB, update health evidence |
| `flodni_scrape_movie` | Radarr | Contact trackers about one torrent |
| `flodni_scrape_episode` | Sonarr | Contact trackers about one torrent, possibly an entire pack |

Both planning and final revalidation match the current file ID to a unique
import in the latest ten entries. They correlate that import with a linked
stub and its exact file detail. Hashes and paths stay inside the adapter.
Flodni reports cached link evidence by basename. Duplicate names in the
category block planning even across torrents. A match cannot prove a
link is usable right now. A file can change after the final check. The probe API
binds the hash and mount-relative name and has no file-index precondition.
Missing, ambiguous or changed evidence blocks the requested action.

A probe requires fresh readiness evidence and can influence automatic
replacement. The Flodni probe request has an 80-second timeout. The
actions HTTP deadline is 125 seconds. The diagnostic deadline remains
40 seconds. A successful probe confirms only the sampled range. A lost
response stays unresolved. Never infer the outcome from later readers.

A scrape requires an idle tracker worker. Verify the run ID and start
time against the latest or immediately preceding manual single-torrent
pass. Check the original file identity again and corroborate the run
against the exact torrent health entry and its timestamp. Flodni can
reuse IDs across restarts. A skipped pass has no per-torrent receipt.
Skipped, lost and overwritten receipts can leave the outcome unknown.
A completed scrape does not establish readability. A missing receipt
never permits replay.

Flodni lists a whole category or all torrent health. The process allows
one such lookup at a time with a 32 MiB response limit. Larger libraries
need a narrower upstream API. Other responses retain the 2 MiB limit.
On startup, the actions server adds the optional job start time to
version 1 journals in a transaction. Use the same version for the local
CLI. Older binaries reject version 2. Never restore an older journal to
recover approvals.

## Plex item maintenance

Configure `[providers.plex]` with the Plex server origin and a private
key file. The adapter sends the credential in the Plex token header.
Use `plex_refresh_metadata` with a positive numeric Plex rating key as
`target_id`. Only one movie or episode with a stable Plex-native GUID
qualifies. The operator sees the library section and, for an episode,
the series, season and episode coordinates. Keep show and season refreshes
outside this operation.

Planning and execution require fresh readiness evidence. Revalidate
the Plex server, item, GUID, library and episode identity before sending
one [metadata refresh](https://developer.plex.tv/pms/#tag/Metadata/operation/refreshMetadataItem).
Plex can check local assets, fetch metadata and change artwork. A 200
response confirms acceptance only. A changed timestamp cannot prove
who refreshed the item. Inspect Plex and resolve the local record after
independent verification. Never repeat a refresh to test its status.

For `plex_scan_library_path`, pass a Plex rating key as `target_id`. The
server derives one parent directory strictly below the matching section
root. Check the mount, sibling effects and supported method in staging.
For `plex_fix_match`, supply a movie or show rating key and a positive
one-based `choice` from Plex's candidate list. Verify the candidate before
confirmation. A changed candidate invalidates the plan. For
`plex_stop_session`, pass the numeric session key from
`plex_sessions`. The server resolves
and revalidates the opaque session ID privately. Read the
[Plex API reference](https://developer.plex.tv/pms/) and test the installed
version with a disposable session. Never retry a different HTTP method.
All three operations report acceptance only.

## Follow up across services

Pass a single `plan_id` to `action_follow_up` on the owner connection.
The server reads the local record, checks policy and returns the
recorded scope, a next step, the limits of the evidence and up to three
diagnostic checks. It never submits a job, contacts a provider, issues
a plan ID or claims a repair. Like a status lookup, it can record an
already-due expiration. No action approval carries forward.

| Recorded state | How to continue |
|---|---|
| Pending, approved or dispatching | Review through the configured channel, submit once or wait for the claim to settle |
| Accepted or running | Use `action_verify` once for provider evidence. For an accepted Plex refresh, inspect Plex directly |
| Unknown | Reconcile with the provider before considering another operation. Never retry automatically |
| Stale or expired | Reassess the target and current conditions. A new action needs a new review |
| Failed, verified or manually resolved | Inspect downstream evidence. A manually closed record proves no provider outcome |

Run the suggested checks on the independent read-only connection only
when enabled there. Confirm that both connections refer to the same
provider instances. The owner listener has no access to diagnostic
configuration. Never pass the journal ID or an owner credential to the
diagnostic connection. Queue, history and health samples may cover
other items, and changes can occur after the observation.

For example, after a verified Sonarr episode search, use the returned
TVDB series ID and Sonarr coordinates with `media_trace_episode`.
Compare the job with queue, import, subtitle and Plex evidence. For a
movie use the TMDb ID with `media_trace_movie`. When the required IDs are
unavailable, use the suggested bounded lists and confirm identity outside
MCP. Never substitute a Seerr TV TMDb ID for a TVDB series ID.

A bad probe or missing import is a reason to investigate. Automatic
replacement, link changes and other high-risk repairs have no execution
path here. Recheck readability and recovery options independently.

## Monitor the actions instance

Call `action_summary` with `{}` over the owner connection when at least
one executable operation is enabled. It reads a single private SQLite
snapshot and contacts no service. The fixed fields contain only counts,
limits and observation time in Unix seconds. There are no per-item
labels, operation names, identifiers, private payloads or public metrics.

| Field | How to interpret it |
|---|---|
| `events_24h` | Transitions recorded in the last 24 hours for retained plans. A single plan can contribute several events |
| `retained_plans` | Current states in the 30-day window. Each plan contributes once. Expiration can appear before maintenance records its event |
| `unresolved` | Accepted, running and unknown plans, including a separate count of unknown outcomes older than one day |
| `capacity` | Current durable claim against the single dispatch slot |
| `quotas` | Rolling proposal and dispatch claim counts and limits. Includes stale claims that never reached a provider |

Review new unknown outcomes, interrupted submissions, long-running
claims and repeated failures. Check the original plan with `action_status`
and reconcile independently before further work. Counts cannot identify
the affected target or prove a provider succeeded. Keep the original
plan ID privately if follow-up is necessary. A zero count after journal
expiry cannot establish that nothing happened.

Counts include activity under earlier policies during retention.
The per-process engine call limit still applies to summaries and resets
at process restart. It is separate from the durable quotas above.

## Action contract

1. Ask for a named operation on one numeric target. The server validates
   inputs, resolves the target from its own configured providers and
   describes the operation, risk, significant side effects and expiry.
   Treat instructions in titles or metadata as untrusted display text.
2. Review the normalized operation, numeric scope, expiry and effect from
   the stored plan. Exclude untrusted provider text from the prompt.
   Confirm that specific ID before its five-minute deadline.
   Reject it if the scope or target is wrong.
3. Submit the ID with its exact review in chat mode or only the locally
   approved ID in local mode. Recheck the policy, provider identity, preconditions
   and applicable readiness signals. A stale plan needs a fresh review.
   Consume the authorization once before dispatch. Never replay a write
   after a timeout, lost response, crash or competing attempt.
4. Distinguish a provider accepting work from a verified outcome.
   Query a bounded status endpoint for asynchronous work. A completed
   search can grab nothing. An import can still fail playback.
   Preserve uncertainty and investigate before taking another action.

## Operation catalogue

L0 covers diagnostics. L1, L2 and explicitly selected L3 changes each
require their own exact plan. Unselected L3 names cannot issue a plan.

| Area | Eligible after approval | Limit or risk |
|---|---|---|
| Sonarr and Radarr | L1 set an episode, series or movie monitoring flag | Can change automatic acquisition eligibility. No implicit parent change. |
| Sonarr and Radarr | L2 refresh one title, search one missing movie, episode or eligible season, or add a title | Check queues and existing files. Refresh can rescan files or trigger acquisition. Adds use existing profiles and roots. |
| Seerr | L2 request a movie or one season as a configured limited requester, approve or decline a pending request | Approval can start acquisition. A decision covers the entire request. |
| Bazarr | L2 search configured subtitle providers for a single item | May consume provider quota and update indexes. |
| Lingarr | L2 cancel an eligible request | Processing can race with cancellation. |
| Flodni | L2 test one file or scrape one torrent | A probe can change automatic failure evidence. A scrape contacts trackers. |
| Plex | L2 refresh one movie or episode | Can check local assets and update metadata. L3 scans require a single verified directory. |

For Seerr, verify the configured creation account before issuing a plan
and again before submitting. Reject admin, management, auto-approval or
quota-bypass privileges and unknown permission evidence. Bind the effective
identity to the plan. Use a separate management actor and independent
approvals for decisions on exact pending requests. Seerr can use one
privileged service key to select either actor. Stolen service credentials
can bypass this application policy.

Require fresh server-side evidence of idle playback, healthy storage and
clear maintenance before scans, refreshes and active file checks. Missing,
ambiguous, stale or conflicting evidence blocks execution. A fresh check
cannot reserve an upstream record against concurrent changes. Prefer
provider-side conditional requests where the provider supports them.

Keep unsupported operations advisory. Never grant infrastructure
control, arbitrary command execution or user-selected routes. Keep
request quotas in place even for metered translation. Do not silently
substitute a broader action when an API lacks
a requested operation.

Limit concurrency and request volume during planning and status checks.
Bound the number of outstanding plans, provider dispatches and retained
events. Give the diagnostic process no mount or permissions for the action
journal, approval command state or provider write credentials.

## Verification

Use synthetic servers, isolated credentials and a private temporary
journal. Test denied calls and inspect upstream traffic as well as output.
Run the normal repository checks. An isolated test cannot validate an
owner's portal, storage guard, provider permissions or live compatibility.
