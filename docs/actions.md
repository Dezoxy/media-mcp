# Media actions

## Scope

This is the design for the S013–S024 roadmap. See the [plan](plan.md)
for delivery status and the [threat model](architecture/security/threat-model.md)
for the controls. Publication, live credentials, external routing and
production execution require separate decisions.

Keep the diagnostic server read-only. Run a second process from the same
binary for actions. Restrict its loopback endpoint to a trusted connector
with an owner-only access policy and a dedicated bearer credential. A shared
portal token identifies a connection. It cannot prove who approved a change.
The local approval command is the only approval channel. Protect access
to that command and the journal at the operating system boundary.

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

The default allowlist is empty. The only always-present tool is
`action_catalogue`. Unknown names, duplicate names and unknown TOML
fields prevent startup. Restart the process after editing the config.

```toml
allow = ["flodni_repair_library_item", "plex_stop_session"]
```

### Advisory tools

All of these accept only `target_id` from 1 to 2147483647. It is a
reference for discussion. These static previews make no provider request,
never verify the target and never return a plan ID.

- `media_replace_release`, `media_delete_item`
- `bazarr_download_subtitles`, `lingarr_start_translation`,
  `lingarr_retry_translation`
- `flodni_retry_warmup`, `flodni_evict_cache_item`,
  `flodni_repair_library_item`
- `plex_fix_match`, `plex_stop_session`
- `wizarr_create_invitation`, `wizarr_revoke_invitation`

## Action contract

1. Ask for a named operation on one numeric target. The server validates
   inputs, resolves the target from its own configured providers and
   describes the operation, risk, significant side effects and expiry.
   Treat instructions in titles or metadata as untrusted display text.
2. Review the normalized operation, numeric scope, expiry and effect from
   the immutable local record. Exclude provider text from the terminal.
   Confirm that specific ID before its five-minute deadline.
   Reject it if the scope or target is wrong.
   A model-supplied confirmation field cannot authorize anything.
3. Execute by ID only. Recheck the policy, provider identity, preconditions
   and applicable readiness signals. A stale plan needs a fresh review.
   Consume the authorization once before dispatch. Never replay a write
   after a timeout, lost response, crash or competing attempt.
4. Distinguish a provider accepting work from a verified outcome.
   Query a bounded status endpoint for asynchronous work. A completed
   search can grab nothing. An import can still fail playback.
   Preserve uncertainty and investigate before taking another action.

## Operation catalogue

The operator selects allowed operations. Every L1 or L2 operation needs
its own local approval. L0 covers diagnostics. High-risk L3 workflows
only explain their impact and prerequisites. They cannot issue an
executable ID. The same restriction applies when a provider lacks a safe
contract for a requested operation.

| Area | Eligible after local approval | Limit or risk |
|---|---|---|
| Sonarr and Radarr | L1 set an episode, series or movie monitoring flag | Can change automatic acquisition eligibility. No implicit parent change. |
| Sonarr and Radarr | L2 refresh one title, search one missing movie, episode or eligible season, or add a title | Check queues and existing files. Refresh can rescan files or trigger acquisition. Adds use existing profiles and roots. |
| Seerr | L2 request a movie or one season as a configured limited requester, approve or decline a pending request | Approval can start acquisition. A decision covers the entire request. |
| Bazarr | L2 search configured subtitle providers for a single item | May consume provider quota and update indexes. |
| Lingarr | L2 cancel an eligible request | Processing can race with cancellation. |
| Flodni | L2 test one file or scrape one torrent | A probe can change automatic failure evidence. A scrape contacts trackers. |
| Plex | L2 refresh one item's metadata or request a tightly scoped scan | Avoid library-wide fallbacks and refuse uncertain storage or scope. |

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

Keep file replacement, deletion, subtitle download, paid translation and
retry, cache eviction, library repair, invitation management, identity
rematching and session termination advisory. Never grant infrastructure
control, arbitrary command execution, user-selected routes or unbounded
spending. Do not silently substitute a broader action when an API lacks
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
