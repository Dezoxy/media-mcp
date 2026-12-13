# Guarded Wizarr invitations

`guarded.patch` targets unmodified Wizarr
[v2026.12.0](https://github.com/wizarrrr/wizarr/releases/tag/v2026.12.0),
commit `7f3e54624812cb40084357ecdb1f75b658a5244c`. Keep the patch tied to this
commit. The provider requires SQLite and PlexAPI 4.18.3 from the upstream
lockfile.

## Apply and test in a disposable checkout

```sh
git clone --branch v2026.12.0 https://github.com/wizarrrr/wizarr.git wizarr-guarded
cd wizarr-guarded
test "$(git rev-parse HEAD)" = 7f3e54624812cb40084357ecdb1f75b658a5244c
git apply --check /path/to/media-mcp/providers/wizarr/guarded.patch
git apply /path/to/media-mcp/providers/wizarr/guarded.patch
uv sync --locked --python 3.13
uv run --locked --python 3.13 pytest -q \
  tests/test_guarded_invitations.py \
  tests/test_api_invitation_server_selection.py \
  tests/test_api_restx.py \
  tests/test_plex_oauth_multi_server.py \
  tests/test_plex_oauth_callback.py \
  tests/test_invite_library_selection.py \
  tests/test_invite_delete_by_id.py
```

The tests use synthetic accounts, a temporary SQLite database migrated by
Alembic, Flask test clients and mocked Plex operations. The tests do not
require a Plex connection.

In a separately approved rollout, build the Wizarr image from the patched
checkout and use the upstream entrypoint to apply Alembic revision
`20261213_guarded_invitation`. Take a SQLite backup first and coordinate
replacement of all Wizarr workers. Older workers lack the guarded redemption
check. The migration refuses downgrade while guarded records exist because
restoring legacy redemption for those links would discard their scope.

Restrict the guarded API to the owner-action service. It uses Wizarr's existing
`X-API-Key` mechanism. That credential also grants access to Wizarr's
administrative API. Serve `/j/<code>` at the configured invite origin and keep
invitation URLs out of access logs and telemetry at every HTTP layer that
handles them.

## Contract

All four operations accept exact JSON objects and require the API key.

| Method and path | Request | Success |
| --- | --- | --- |
| `POST /api/guarded-invitations/create/preview` | `server_id`, `library_id` | 200 with both IDs and `revision` |
| `POST /api/guarded-invitations/create` | `server_id`, `library_id`, `revision` | 201 with both IDs, invitation `id`, Unix-second `created` and `expires`, `unlimited: false`, and relative `url` |
| `POST /api/guarded-invitations/revoke/preview` | Invitation `id` | 200 with all three IDs and `revision` |
| `POST /api/guarded-invitations/revoke` | Invitation `id`, `revision` | 200 with `id` and `revoked: true` |

IDs are positive signed 32-bit integers. Revisions are opaque lowercase
hexadecimal strings of length 64. The creation response is the only invitation
API response with a guarded link, under `Cache-Control: no-store`. The relative
link is `/j/<code>` with ten ASCII uppercase letters or digits. Invalid
requests return 400, missing or invalid keys return 401, and stale or
ineligible targets return 409. Errors contain generic text.

## Behavior and limits

- Each invitation grants access to one explicitly selected library on one
  verified Plex server. The 24-hour limit applies to redemption. Plex access
  granted after redemption has no scheduled expiry.
- SQLite serializes guarded creation, redemption claims and revocation. A
  redemption claim persists before the Plex write. A timeout, crash or failed
  share consumes the link. Inspect Plex directly to reconcile an uncertain
  result before creating a replacement. A successful share can outlive a
  failure to record its receipt in SQLite.
- Redemption checks the approved server and library records again. It resolves
  the Plex library by local section key and name and passes precisely its
  corresponding cloud section ID, with downloads, Live TV and camera uploads
  disabled. Missing or ambiguous library scope fails closed. Plex Home, updates
  to existing shares, companion provisioning and automatic Plex share
  acceptance are outside this flow. The recipient accepts the resulting share
  in Plex.
- The server's verified state is Wizarr's record of prior connection
  verification. Keep the approved Plex server URL bound to the same server
  through redemption. The checkout tests simulate Plex behavior and exercise no
  live Plex or Wizarr services.
