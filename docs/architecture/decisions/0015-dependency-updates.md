# 15. Separate routine updates from security fixes

Date: 2026-12-13

## Status

Accepted

## Context

Routine version bumps compete for review time. An available security fix may
need attention before the next maintenance window. Two bots responding to
the same advisory would create duplicate work.

## Decision

Schedule [Renovate][adr15-1] for the first day of each month in the
Europe/Budapest time zone. Group related changes such as GitHub Actions and
documentation tools. Keep lockfile maintenance on the same schedule. Use
custom readers for pins outside standard manifests.

Keep Dependabot alerts and security updates enabled in GitHub so eligible
fixes can arrive throughout the month. Disable Renovate's vulnerability
alert handling. Both paths use reviewed pull requests and the repository's
required checks. Merge approval stays with the owner.

## Consequences

Grouped updates reduce review volume but can complicate failure diagnosis.
[Reader tests][adr15-2] cover known pin formats. A new format may require
both a reader and a test. GitHub settings need separate verification when
moving or recreating the repository. An advisory without an automatic fix
still requires manual assessment.

[adr15-1]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/.github/renovate.json
[adr15-2]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/tests/test_renovate_config.py
