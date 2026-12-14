# Single-entry recovery helper

This separate Linux process handles pre-enrolled streaming library symlinks.
It moves the original link into private storage or exchanges it with
a different pre-enrolled link. It retains metadata and uses Arr GET
requests only. It never follows either link or saves video bytes.
Restoring a link depends on the original torrent remaining available.

## Deployment prerequisites

Run Python 3.11 or newer as a dedicated non-root UID in the owner listener's
network namespace. The helper listens on IPv4 loopback port 8097. Keep this
process, its secrets and mounts out of the Media MCP container. Keep its
loopback traffic private. No live instance is installed by this repository.

- Mount the private, immutable metadata directory read-only at `/snapshot`.
  Preserve it for as long as restoration is needed. Keep the same mount
  throughout the helper lifetime. Keep the torrent filesystem outside
  the helper. No original video or staged physical release is needed.
- Mount the existing library tree at `/library`. The corresponding Arr
  paths start at `/media/`. Grant narrowly scoped write permissions only
  in enrolled parent directories and the helper's private mode-0700
  `/library/.media-recovery` directory. This must be one Linux mount with
  atomic rename support. Disallow directory symlinks and shared hard links.
- Bind the host's existing stack lock at `/run/locks/media-stack.lock`.
  Keep Arr imports, automatic upgrades and other writers quiescent for the
  enrolled paths. The lock only coordinates processes that participate in
  it. Do not enable a shared-writer installation without that exclusion.
- Mount a dedicated random key of at least 32 characters as
  `/run/secrets/recovery` and the matching Arr provider keys at
  `/run/secrets/radarr` or `/run/secrets/sonarr`. Only the helper needs
  access to the snapshot. Give it private access to the named Arr services
  on their default ports. Disable HTTP request logging.
- Mount an operator-controlled read-only manifest at
  `/etc/media-recovery/entries.json`. Run `python3 -I helper.py` from
  this directory. Restart to load a different manifest. Do not reuse IDs.

## Enrollment

Enroll each title explicitly. Record the original symlink target using
`readlink` and the size from Arr. Never open or hash the target video.
Hash the exact saved metadata JSON bytes with SHA-256. Replace example
sizes and digests before use. The manifest is a JSON array.

```json
[
  {
    "id": 9,
    "media_type": "movie",
    "arr_id": 14,
    "file_id": 17,
    "relative_path": "Example/Example.mkv",
    "arr_path": "/media/Example/Example.mkv",
    "link": "/cloud/virtual/movies/Example.mkv",
    "size": 1073741824,
    "metadata_size": 1024,
    "metadata_sha256": "<metadata document SHA-256>",
    "release_id": 27,
    "release_link": "/cloud/virtual/movies/Example-alternate.mkv"
  }
]
```

Store the complete matching Arr GET objects as `item` and `file` and the
original symlink target as `link` in `/snapshot/9/metadata.json`. Keep this
private. Use Radarr movie and moviefile records or Sonarr episode and
episodefile records. Shared episode files are ineligible.

For replacement, place a **symlink** at `/library/.media-recovery/9-27.ready`
whose target exactly matches `release_link`. Check the title, release and
availability independently before enrollment. Both targets must be distinct
absolute paths below `/cloud/virtual/` with the correct video extension.
For deletion alone omit both release fields and the staging link.

## Upgrade and verification

Disable the two execution selections before migrating from v1. Preserve
old claims. Restart both components with a fresh enrollment and make new
plans. The v2 helper rejects the old routes. The server rejects the old
`remove_record` parameter, including a false value. Do not retry pending
or uncertain requests.

Run `python3 scripts/check_media_recovery.py` from the repository root
with Docker to test Linux filesystem behavior using synthetic data.

## Recovery and reconciliation

The helper persists `9.claimed` before moving anything. The claim records
the review revision and metadata reference. Deletion moves the link to
`9.removed`. Replacement exchanges the links so `9-27.ready` holds the
original. A separate `9.completed` records success. No provider record is
removed. Indexing may lag until a separately authorized refresh.

A claim blocks reuse across restarts. If completion is missing, inspect
the live path, saved metadata, Arr state and both private paths before
acting. Never replay the operation. For manual restoration exclude writers
and hold the shared lock. Verify the saved link against the metadata,
then restore into an empty original path or reverse the exchange only
after confirming both links still match. Preserve the claims and use
a new enrollment ID for future work.

## Automatic link preparation (optional v3)

Use all four Python modules from one revision. Launch
`python3 -B -E -s /opt/recovery/automatic.py` with a read-only code mount.
Use the same loopback and lock as v2, both Arr credentials and a read-only
Flodni bearer in `/run/secrets/flodni`. Give the listener UID/GID 65530
read access to keys and traversal of the library, with no writer groups.
Mount the library at `/library` and separate durable root-owned 0700 storage
at `/state`. Never mount the virtual media. Drop all capabilities except
CHOWN, DAC_OVERRIDE, FOWNER, FSETID, SETUID and SETGID. The root parent
uses a private socket pair. Only its unprivileged child listens for HTTP.

Disable both actions and retire outstanding plans before switching modes.
Set `automatic_links = true` only with this helper. Test with
`sh scripts/check_automatic.sh` first. Confirm no privileged writers can
modify the tree. Sticky ancestor permissions during handoff can temporarily
block renaming siblings owned by other users.

Discovery accepts only exact imports within a complete 25-record history
and returns up to ten matching stubs. It does not check swarm availability.
Preview captures evidence in memory. Confirmed execution saves original link
text and metadata in a private revision JSON file before any link change.
No automatic expiry applies. Monitor free space and restrict backups.

On interruption let startup restore permissions under the stack lock.
Stop writers and inspect any pending revision, completion marker, saved
metadata, temporary replacement and live link before considering a retry.
Never clear a permission journal by hand. Recreate a missing link from its
saved text only after checking the destination and current Arr identity.
Preserve any replacement separately and verify reindexing and playback.
Retire resolved records manually with owner approval.
