# Single-entry recovery helper

This separate Linux process handles pre-enrolled streaming library symlinks.
It never downloads a missing original. The normal backup of a streaming
library may contain only links. A link, stub or collection of cached ranges
cannot satisfy the independent full-file check.

## Deployment prerequisites

Run Python 3.11 or newer as a dedicated non-root UID in the owner listener's
network namespace. The helper listens on IPv4 loopback port 8097. Keep this
process, its secrets and mounts out of the Media MCP container. Keep its
loopback traffic private. No live instance is installed by this repository.

- Mount a trusted immutable, read-only snapshot at `/snapshot`. Use a
  separate offline recovery source, isolated from the library's writers.
  Verify the trusted manifest against the original before enrolling it.
  Startup hashes every enrolled offline file and metadata document. Only
  enroll the small set of items that may be changed. File identity checks
  require the same read-only snapshot to remain mounted until shutdown.
- Mount the existing library tree at `/library`. The corresponding Arr
  paths start at `/media/`. Grant narrowly scoped write permissions only
  in enrolled parent directories and the helper's private mode-0700
  `/library/.media-recovery` directory. This must be one Linux mount with
  atomic rename support. Disallow directory symlinks and shared hard links.
  Use ordinary regular files for replacements. Verify their owner, mode,
  extension, identity and readability by library consumers before staging.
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

Each manifest entry binds the current link, original SHA-256, backed-up
Arr item and file metadata, and optionally a staged replacement. These
example digests and sizes are placeholders. The manifest is a JSON array.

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
    "sha256": "<original SHA-256>",
    "metadata_size": 1024,
    "metadata_sha256": "<metadata document SHA-256>",
    "release_id": 27,
    "release_size": 1073741824,
    "release_sha256": "<replacement SHA-256>"
  }
]
```

Place the complete media bytes at `/snapshot/9/original`. The file
`/snapshot/9/metadata.json` must include the complete matching Arr GET
objects as `item` and `file`, and the original `link` and `sha256`.
Keep these files private. A movie uses Radarr movie and moviefile records.
An episode uses Sonarr episode and episodefile records. Shared episode
files are ineligible. A separately verified replacement must already
exist at `/library/.media-recovery/9-27.ready`. Omit all three release
fields for a deletion-only enrollment.

## Recovery and reconciliation

The helper persists a claim before moving anything. A deletion moves the
link to `9.removed`. A replacement atomically exchanges the selected
`.ready` file with the link, leaving the old link at the staging name.
These are filesystem changes. Arr and Plex can still display old metadata
until a separately authorized refresh. Optional movie record removal uses
only the exact Radarr ID with file deletion and exclusion creation off.
The helper checks for a subsequent 404. Removing a Sonarr series is never
an alternative to removing one episode.

Every claim, even after an uncertain result, blocks further use of that
entry across restarts. Inspect `9.claimed`, the live entry, the quarantine
or staging path, the backup and the Arr record independently. A missing
completion line can indicate a partial operation. Preserve all artifacts.
Recover manually under the shared lock after stopping competing writers.
Use a new audited enrollment for a later operation. Never retry a lost
response or remove the claim automatically.
