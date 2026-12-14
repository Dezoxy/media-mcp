# Provider prerequisites

Use the official Bazarr, Lingarr and Wizarr images. No third-party
provider patches or private image builds are required. Validate the
installed contracts with disposable data before enabling each action.

| Component | Purpose |
|---|---|
| [Bazarr](bazarr/README.md) | Search, download and queue translation using native APIs |
| [Lingarr](lingarr/README.md) | Translate through Bazarr's configured Lingarr integration |
| [Wizarr](wizarr/README.md) | Native single-use invitations, saved library scope unverified |
| [Recovery helper](recovery/README.md) | Quarantine or exchange one enrolled streaming link and retain its metadata |

The recovery helper runs separately from the Rust image. Flodni requires
its [single-file API](https://github.com/Dezoxy/flodni/pull/343).
Plex uses its existing API. Check the installed server's supported methods,
candidate identity fields and directory scoping before enabling changes.
