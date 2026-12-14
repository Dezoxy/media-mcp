# Actions readiness

The owner service is opt-in. The default executable and `--http` expose
read-only diagnostics. The `--actions` listener starts with no operations
allowed unless the operator configures them. The portal, private state,
credentials and health reporter are local deployment responsibilities.

Use the [actions guide](actions.md) for individual tool contracts and the
[threat model](architecture/security/threat-model.md) for trust boundaries.
A passing pull request establishes software checks. Live operations need a
separate owner decision and evidence for the intended environment.

For [ChatGPT confirmation](actions.md#chatgpt-confirmation), restrict the
owner route to the trusted app. With **Always ask**, test a declined prompt.
With **Always Allow**, treat the app as having delegated execution authority.
Verify one disposable change and reject replay. The local image test below
covers CLI mode.

## What the repository checks

| Concern | Evidence |
|---|---|
| Transport and tool isolation | [HTTP limits](../tests/test_media_action_boundary.py) and [listener tests](../tests/test_media_actions.py) check Host, Origin, body bounds, credentials, malformed input and mode separation |
| Complete policy | [Catalogue tests](../tests/test_media_action_catalogue.py) enable all 27 integrations with synthetic credentials. All 46 diagnostics advertise read-only, non-destructive behavior. The diagnostic process rejects calls to the 22 approvable operations, 13 previews and six lifecycle tools. The test observes zero provider requests |
| Approval and recovery | [Process tests](../tests/test_media_action_engine.py) and [SQLite tests](../src/actions/journal/tests.rs) cover approval, races, restart, expiry, quotas, private state, migration and retention |
| Acquisition | [Arr updates](../tests/test_media_action_arr.py), [searches and adds](../tests/test_media_action_acquire.py) and [Seerr](../tests/test_media_action_seerr.py) check exact scope, requester, queue, readiness and external job evidence |
| Media side effects | [Subtitles](../tests/test_media_action_subtitles.py), [Flodni](../tests/test_media_action_flodni.py) and [Plex](../tests/test_media_action_plex.py) cover constrained requests, identity drift, lost replies and limits on verification |
| Library links | [Linux fixture](../scripts/check_media_recovery.py) exercises private link moves, atomic exchanges and restart recovery. [Protocol tests](../tests/test_media_action_restricted.py) check evidence and approvals. Run the [automatic mode tests](../scripts/check_automatic.sh) on synthetic Linux storage before enabling v3. For v2 verify exclusive access, saved metadata and the [v2 enrollment](../providers/recovery/README.md) on disposable targets. |
| Cross-service evidence | [Search and trace](../tests/test_media_action_handoff.py) carries an approved search into independent diagnostics with a separate token and verifies that job success can leave a file missing |
| Operator visibility | [Follow-up](../tests/test_media_action_followup.py) and [summary](../tests/test_media_action_summary.py) check the diagnostic ID mapping, fixed aggregate fields and absence of provider traffic |

Run from the root of a clean checkout on Unix with stable Rust, Python 3
and the project prerequisites. The process tests need the built binary.
The general repository test suite can skip process cases when that variable
is unset. Use Linux with a case-sensitive filesystem for the shared checks.

```sh
make docs
make test
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked
for suite in test_stdio.py test_http.py test_integrations.py 'test_media*.py'; do
  MEDIA_MCP_BIN=target/debug/media-mcp python3 -m unittest discover -s tests -p "$suite" || exit 1
done
python3 -m unittest discover -s tests -p test_release.py
```

## Test the packaged approval path

Use a local Docker daemon and a Unix terminal. The test driver needs
Python 3 inside a second container to emulate a provider and MCP client.
Its image is pinned separately in [the test fixture](../tests/actions-smoke/Dockerfile).
The driver has no role in the product image. Build stages can download
pinned dependencies. The smoke tests run with external networking disabled.

```sh
docker build --build-arg APP_VERSION=dev -t media-mcp:local .
docker build -t media-mcp-test-driver:local tests/actions-smoke
python3 scripts/smoke-image.py media-mcp:local dev
python3 scripts/smoke-actions-image.py media-mcp:local media-mcp-test-driver:local
```

The [packaged owner test](../scripts/smoke-actions-image.py) starts a
new synthetic listener and a loopback-only fake Sonarr in the same private
network namespace. Containers run as UID and GID 65532 with read-only
root filesystems and a temporary journal. The test creates a plan, checks
denial before approval, uses the packaged CLI in a separate terminal process,
and requires one verified update with no replay. It takes only image names.
The test's simulated approval applies exclusively to this disposable fixture.
Never automate the owner prompt for a real instance.

## Before enabling any live operation

1. **Verify isolation.** Keep diagnostics stateless. Confirm the actions
   instance has its own owner-only connector, private loopback route and
   unique random bearer. Test that other portal users, the diagnostic
   token and an unauthenticated connection all fail. Never give an MCP
   client, connector or automation account shell access to the owner
   process, container runtime, journal or provider keys.
2. **Prepare private state.** Give the actions listener and the local CLI
   the same durable state directory and matching binary version. Verify
   permissions, file locking, stable time and a single writer. Test restart
   recovery with synthetic credentials first. A temporary filesystem is
   suitable only for the disposable test. Keep state outside shared backups.
3. **Verify each provider.** Start with an empty allowlist. Check the
   installed API version, identity, permission boundaries, response
   shapes and supported routes against a disposable staging service.
   Use [the minimum provider configuration](actions.md#plans-and-local-approval).
   Confirm the actual Seerr requester cannot administer or auto-approve.
   Treat administrator credentials and broad action keys as privileged.
4. **Verify readiness independently.** Install a trusted local reporter for
   [gated operations](actions.md#required-readiness-evidence). Exercise
   playback, missing mounts, failing storage, maintenance, stale samples
   and reporter outages in staging. Confirm dispatch remains blocked.
   A successful check alone cannot prevent races after submission.
5. **Authorize one trial.** Only after separate owner authorization,
   enable one named operation with a disposable target. Read the numeric
   identity and side effects in the chosen approval channel. Verify provider
   results and downstream evidence. Expand the allowlist only after
   checking each operation independently.

Keep any operation without verified provider support advisory. Each
[explicit L3 selection](actions.md#explicit-l3-execution) needs a separate
staging check for stale state, incomplete evidence and duplicate dispatch.

## Stop and reconcile

Disable access at the owner connector. Stop new submissions, inspect
`action_summary` and preserve outstanding plan IDs privately. Allow in-flight
work to finish where possible. After an interruption inspect the actual
provider and use `action_status`, `action_verify` and `action_follow_up`
as appropriate. A lost response can mean a provider already accepted a
request. Never replay it automatically. Record a manual resolution only
after an independent check.

Stop the owner instance before changing its policy, keys or binary.
Reconcile unresolved plans before a change invalidates their policy
bindings. A version 2 journal needs a compatible binary. Preserve it
privately and leave actions disabled if the previous binary cannot read
it. Never restore an older journal to regenerate an approval. Stopping
the listener does not undo an upstream change or stop an accepted job.
The diagnostic service can continue independently.
