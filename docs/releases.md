# Release Media MCP

Release only with explicit owner approval. Confirm that GitHub restricts
release tag creation to trusted maintainers and blocks tag changes and
deletion. Check GHCR package permissions before first publication.

Before considering a release, review the [actions acceptance evidence](action-readiness.md)
on the exact candidate. The branch and pull request image jobs exercise
the packaged owner flow with a synthetic service on both architectures.
Release approval grants no permission to enable provider operations.

## Prepare

1. Use a clean checkout of origin/main with all tags fetched. Confirm both
   Rust and Docs workflows passed for the exact main commit.
2. Choose the tagger's current year and unpadded month, then the next
   zero-based counter for this repository. Count existing calendar tags,
   including any whose publication failed. Never reuse or move a tag.
3. Write an annotated tag. Include a nonempty `Breaking:` line and document
   migration steps when needed. The example is December 2026's first tag.

```sh
git fetch origin main --tags
git tag --list 'v2026.12.*' --sort=version:refname
tag=v2026.12.0
sha=$(git rev-parse origin/main)
git tag -a "$tag" "$sha" -m "Media MCP $tag" -m "Breaking: none"
python3 scripts/release.py "$tag" "$sha"
```

Review the notes and commit before pushing the single approved tag.

```sh
git push origin "refs/tags/$tag"
```

## Publish and verify

The Rust workflow validates the tag and main checks. Native Linux AMD64
and ARM64 jobs build by digest with BuildKit provenance and SBOMs. Each
job runs the exact image with restricted privileges, checks the MCP protocol
and version, and blocks fixable critical vulnerabilities. The index job
combines both builds under a temporary build tag, signs the index with
GitHub attestations and verifies provenance before adding the version
and full commit SHA tags. The release page records the annotated notes
and image digest. No deployment occurs.

Use the published digest in place of the placeholder below. Confirm access
with the intended registry credentials. Check anonymous access separately
if the package is meant to be public.

```sh
image=ghcr.io/dezoxy/media-mcp
digest=sha256:REPLACE_WITH_INDEX_DIGEST
docker buildx imagetools inspect "$image:$tag"
gh attestation verify "oci://$image@$digest" -R Dezoxy/media-mcp \
  --source-ref "refs/tags/$tag" --source-digest "$sha" \
  --signer-workflow Dezoxy/media-mcp/.github/workflows/rust.yml
docker pull "$image@$digest"
python3 scripts/smoke-image.py "$image@$digest" "$tag"
```

A failed run can leave digests or a build tag in GHCR. Retry failed jobs
on the same run while their artifacts remain available. A full rebuild can
produce a different digest. The workflow refuses to replace an existing
calendar tag with another digest. If recovery requires different code,
fix it through a PR and issue the next approved tag.
