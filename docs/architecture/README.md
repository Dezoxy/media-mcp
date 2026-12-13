# Architecture

The model describes the server and optional portal. See the [overview](overview/01-overview.md)
for scope.

## View register

| Key | Audience | Question | Scope and selection | Update trigger | Visual verification |
|---|---|---|---|---|---|
| SystemContext | Operator, developer | Which systems take part in diagnostics? | Operator, MCP client, optional portal, Media MCP and upstream integrations. Deployment is omitted. | An integration or relationship changes | Pending visual review |

## Decisions

- [0001. Rust and read-only Flodni](decisions/0001-rust-and-read-only-flodni.md)
- [0002. Delegate sign-in to the portal](decisions/0002-portal-authentication.md)
- [0003. Calendar releases](decisions/0003-calendar-releases.md)
- [0004. Diagnostic metadata](decisions/0004-diagnostic-metadata.md)
- [0005. Rust and Go trade-offs](decisions/0005-rust-and-go-trade-offs.md)
- [0006. Verify identities in traces](decisions/0006-trace-evidence.md)
- [0007. Optional provider keys](decisions/0007-optional-provider-keys.md)
- [0008. One modular server](decisions/0008-single-server.md)
- [0009. Purpose-specific read tools](decisions/0009-purpose-specific-tools.md)
- [0010. On-demand diagnostics](decisions/0010-on-demand-diagnostics.md)
- [0011. Resource limits and upstream failures](decisions/0011-resource-limits.md)
- [0012. Configuration and secret management](decisions/0012-configuration-and-secrets.md)
- [0013. Fixed monitoring queries](decisions/0013-monitoring-queries.md)
- [0014. Container runtime and supply chain](decisions/0014-container-supply-chain.md)
- [0015. Routine and security updates](decisions/0015-dependency-updates.md)
- [0016. Synthetic tests and live verification](decisions/0016-test-isolation.md)
