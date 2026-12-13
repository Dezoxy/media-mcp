# Provider prerequisites

Media MCP never installs provider changes. Build each patch from the exact
upstream release listed below and verify it against disposable data before
enabling the matching action. A newer image requires a fresh review.

| Component | Purpose | Source and terms |
|---|---|---|
| [Bazarr](bazarr/README.md) | Cache approved candidates and publish a new subtitle exclusively | [GPL v3](bazarr/LICENSE) |
| [Lingarr](lingarr/README.md) | Use the configured OpenAI model without overwriting existing files | [AGPL v3](lingarr/LICENSE) |
| [Wizarr](wizarr/README.md) | Native single-use invitations, saved library scope unverified | Official Wizarr image |
| [Recovery helper](recovery/README.md) | Verify a complete offline copy and change one enrolled library entry | Repository license |

The provider patches are separate source modifications dated 2026-12-13.
Each patch retains the respective upstream license and notices. Keep
upstream notices with the patched sources. None of the patches or the
recovery helper is compiled into the Rust image.

Flodni requires its [single-file API](https://github.com/Dezoxy/flodni/pull/343).
Plex uses its existing API. Check the installed server's supported methods,
candidate identity fields and directory scoping before enabling changes.
