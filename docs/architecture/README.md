# Architecture

The model describes the server and optional portal. See the [overview](overview/01-overview.md)
for scope. The [threat model](security/threat-model.md) covers the actions
service and the trust boundaries of its approval modes.

## View register

| Key | Audience | Question | Scope and selection | Update trigger | Visual verification |
|---|---|---|---|---|---|
| SystemContext | Operator, developer | Which systems take part in diagnostics? | Operator, MCP client, optional portal, Media MCP and upstream integrations. Deployment is omitted. | An integration or relationship changes | Reviewed in Structurizr Local |
| OwnerActionsTarget | Owner, operator, engineer | How does the owner grant and run an exact provider action? | Owner portal and connector, actions instance, default local approval CLI, optional ChatGPT confirmation, SQLite journal, local readiness reporter, recovery helper and provider APIs. Diagnostics and deployment placement omitted. | Action access, approval, readiness, journal or provider boundary changes | Reviewed in the pinned Structurizr renderer |

## Decisions

These records capture decisions at the time they were made. For the
implemented action coverage and remaining deployment work see the
[readiness checklist](../action-readiness.md).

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
- [0017. Optional provider actions](decisions/0017-optional-actions.md)
- [0018. Separate runtime instances](decisions/0018-separate-instances.md)
- [0019. Action risk and authorization](decisions/0019-action-authorization.md)
- [0020. Plan approval and single-use execution](decisions/0020-action-lifecycle.md)
- [0021. Private action journal](decisions/0021-action-journal.md)
- [0022. Asynchronous job verification](decisions/0022-job-verification.md)
- [0023. Resource and spending limits](decisions/0023-action-limits.md)
- [0024. Independent readiness evidence](decisions/0024-readiness-evidence.md)
- [0025. Separate Seerr requester and management roles](decisions/0025-seerr-requesters.md)
- [0026. Limits on subtitle operations](decisions/0026-subtitle-effects.md)
- [0027. Exact-plan confirmation through trusted ChatGPT](decisions/0027-chatgpt-action-confirmation.md)
- [0028. Select higher-risk operations individually](decisions/0028-explicit-high-risk-operations.md)
- [0029. Use Lingarr's configured OpenAI model for subtitle translation](decisions/0029-lingarr-openai.md)
- [0030. Use the native Wizarr invitation API](decisions/0030-native-wizarr.md)
- [0031. Use native Bazarr for subtitle writes and translation](decisions/0031-native-subtitles.md)
- [0032. Preserve streaming links and metadata](decisions/0032-preserve-streaming-links.md)
- [0033. Prepare one streaming link on demand](decisions/0033-prepare-one-streaming-link-on-demand.md)
- [0034. Read Grafana Cloud metrics with a scoped credential](decisions/0034-read-grafana-cloud-metrics.md)
