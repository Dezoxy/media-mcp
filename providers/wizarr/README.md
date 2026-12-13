# Native Wizarr invitations

Use the official Wizarr image. No provider patch, custom build or database
migration is required. The contract was tested against
[Wizarr v2026.12.0](https://github.com/wizarrrr/wizarr/tree/v2026.12.0)
with a disposable SQLite database and synthetic Plex records.

## Configuration

Configure the owner instance's private Wizarr API origin and API key file.
The key also grants administrative access. For creation, set
`invitation_origin` to the bare HTTPS public join origin. Keep invite URLs
out of logs and protect the private chat. Only enable the desired operations
in both `allow` and `execute_l3`.

## Creation

Use Wizarr's numeric server and library IDs. Media MCP checks
`GET /api/servers` and `GET /api/libraries` during planning, immediately
before creation and again after reading back the invitation. Wizarr can
populate an empty library catalogue when it receives that library request.
Initialize the catalogue first.

Media MCP sends one `POST /api/invitations` with one server, one library,
`expires_in_days: 1`, `unlimited: false`, downloads, live TV and mobile
uploads disabled. It checks the pending invitation via
`GET /api/invitations`. The 24-hour limit applies to redemption. Plex
access can continue afterward.

**Saved library scope is unverified.** Wizarr's list API exposes a legacy
field that can be empty even when the correct association exists. A
verified creation confirms the invitation record and observed expiry.
It cannot verify the actual share. If no selection resolves at redemption,
native Wizarr can grant all enabled libraries or modify an existing share.
Review the invitation in Wizarr before forwarding when access matters.

Only the original successful MCP response delivers the join URL, with
`saved_library_scope` set to `unverified`. Native Wizarr still lists it.
Conflicting evidence, timeouts or failed readback withhold the link.
An invitation may still exist. Inspect Wizarr before retrying.

## Revocation

Supply the numeric invitation ID. Media MCP checks the pending single-use
record during planning and again before `DELETE /api/invitations/{id}`.
It verifies absence in the list. Native deletion is unconditional, so a
recipient could redeem the link between the last check and deletion.
Deletion does not remove a Plex share. Check Plex separately.
