## Media actions threat model

### Feature and data flow

TB-1 crosses from an untrusted client through the owner-only portal and
connector into the actions listener. TB-2 crosses from the local operator
to the approval command and private SQLite journal. TB-3 crosses from
the actions service to configured providers. Protect the owner's decision,
provider credentials, stored state, private metadata, media availability,
external service quotas and spending. TB-4 crosses from a trusted
local health reporter to the actions service through a private file.
In opt-in ChatGPT mode, TB-1 also carries confirmation. The trusted ChatGPT
app can submit both steps without a human click under **Always Allow**. The
listener trusts the
dedicated bearer and cannot attest to a human click.
A private loopback recovery helper alone sees the operator manifest,
read-only metadata, Arr credentials and scoped library paths. The helper uses
GET requests only. Keep streaming targets outside its mounts. Restoration
depends on the original torrent remaining available. Enforce exclusive
writer access and preserve claims after any failure. A successful Wizarr
creation returns a one-time link in the owner chat. Protect chat history
and disable URL logging in the redemption path. Native Wizarr also lists
the link. The saved library scope is unverified. Redemption can fall back
to all enabled libraries or race revocation. See
[ADR 30](../decisions/0030-native-wizarr.md).
No production environment is assumed.

### Threats and mitigations

| ID | Boundary | Threat | Mitigation | Status | Evidence and remaining checks |
|---|---|---|---|---|---|
| T-01 | TB-1 | Spoofed client or reused portal token | Separate loopback service, dedicated key, owner-only routing, exact bearer check | listener tested | HTTP process tests cover distinct credentials and isolation. Owner portal routing still needs verification |
| T-02 | TB-1, TB-2 | A model or injected title grants itself authority | In local mode, independent local confirmation. In ChatGPT mode, trusted app permission plus an exact review match and single-use claim | local mode tested | Verify that ChatGPT prompts for each confirmation. Reject changed reviews, expired plans and replay |
| T-03 | TB-2 | Tampering or replay after timeout, concurrent calls or a crash | Private journal, single atomic claim, bind policy and preconditions, leave uncertain outcomes unresolved | tested locally | Race two callers and reopen a journal after interrupted dispatch |
| T-04 | TB-2 | Repudiation or excessive retention | Record sanitized state transitions and expire journal history after 30 days | tested locally | Check terminal events and retention without storing raw requests |
| T-05 | TB-3 | Secret disclosure, wrong origin or hostile response | Fixed routes, service-specific credentials, no redirects or ambient proxies, bounded bodies and selected output | tested locally | Check headers, redaction and malformed provider replies |
| T-06 | TB-1, TB-3 | Resource exhaustion or unbounded spending | Limit concurrency, time, call volume and scope. Bazarr uses its configured translator without a per-job cost cap. Stale indexes and concurrent writers can allow overwrites ([ADR 31](../decisions/0031-native-subtitles.md)) | tested locally | Exercise quotas, oversize replies and unavailable operations |
| T-07 | TB-3 | Wrong target or collateral effects | Revalidate identity and readiness. No path input. Bind one replacement to enrolled evidence or corroborated import history and a freshly checked link. Disallow broad retries | tested locally | Change identity, queue or readiness between preview and execution |
| T-08 | TB-3 | False claim of success after provider acceptance | Separate submission, verification and uncertainty | tested locally | Simulate stale job IDs, ambiguous responses and provider errors |
| T-09 | TB-4 | Missing, stale or caller-controlled readiness | Private single-link file, trusted owner and ancestors, strict format, 30-second validity and recheck before dispatch | consumer tested | Exercise stale, future, malformed, unsafe and busy samples. Verify the actual reporter independently |

See the [readiness checklist](../../action-readiness.md) for executable
checks and the remaining environment-specific evidence.

### Invariants and review

All six STRIDE categories apply. Keep diagnostic server permissions
unchanged. Treat upstream text and ordinary chat messages as data.
Use synthetic fixtures and review both the Rust implementation and the
security boundary before rollout. The register tracks design and evidence
separately. No test can establish the identity of a remote user from a
shared bearer or guarantee that another operator cannot race an upstream
write.

### Residual risks

The local account and its journal are trusted. A compromised host can
forge approvals. In ChatGPT mode, any caller with access to the authenticated
actions route can read a pending plan's review and submit a matching
confirmation. Exact matching constrains what executes but cannot distinguish
a human approval from a direct request. A change to app permissions, routing
or credential access warrants review. See
[ADR 0027](../decisions/0027-chatgpt-action-confirmation.md). API keys may have broader powers than their assigned
routes. An upstream can complete work after a timeout or accept a request
without doing useful work. Reconcile with the provider before retrying.
A fresh readiness signal narrows a race window without closing it.
