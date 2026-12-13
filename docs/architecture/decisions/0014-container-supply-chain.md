# 14. Limit the container runtime and verify image provenance

Date: 2026-12-13

## Status

Accepted

Complements [ADR 0003](0003-calendar-releases.md).

## Context

The server handles upstream credentials. A compiler and package manager
would add software to maintain in the runtime image. Operators also need to
identify the exact image tested for their platform.

## Decision

Pin the build and runtime bases by digest in the [Dockerfile][adr14-1].
Build with the Cargo lockfile and copy the executable and lockfile into a
non-root distroless image. The lockfile keeps dependency versions available
to scanners. Exercise the image with a read-only filesystem, no network, no
Linux capabilities and no privilege escalation in the [smoke test][adr14-2].

The [Rust workflow][adr14-3] uses Trivy to block fixable critical
vulnerabilities on both architectures. For an approved release it pushes
platform images by digest with provenance and a software bill of materials,
then pulls and checks those exact images. Verify the combined index's
attestation against the source commit, tag and workflow before assigning the
calendar tag. Pin deployments to the verified index digest. Use GitHub rules
to restrict creation of `v*` Git tags to repository administrators and block
updates and deletion even for administrators.

## Consequences

The small runtime limits in-container troubleshooting. Operators supply
runtime restrictions and network access for the intended providers. The scan
can pass with lower-severity or unfixed findings. A failed release can leave
untagged images or a temporary build tag in the registry. The
[release instructions][adr14-4] cover verification and retry.

[adr14-1]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/Dockerfile
[adr14-2]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/scripts/smoke-image.py
[adr14-3]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/.github/workflows/rust.yml
[adr14-4]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/docs/releases.md
