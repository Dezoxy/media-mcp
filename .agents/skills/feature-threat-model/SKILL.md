---
name: feature-threat-model
description: Write a one-page threat-model note before building a security-relevant feature - anything that crosses a trust boundary, handles a credential or personal data, calls something the repository does not own, spends a budget, or changes who may do what. Produces T-IDs in docs/architecture/security/threat-model.md so risks surface before code.
---

<!-- Canonical copy: development-base. A consumer repository copies this file
     and rewrites the two lists marked "for this repository" for its own
     assets and invariants. -->

# feature-threat-model

A lightweight, written threat model done *before* coding. One page. The
repository numbers its trust boundaries (`TB-1`, `TB-2`…) in
`docs/architecture/security/`, each tied to relationships in the
architecture model; name the ones the feature crosses. If no boundary is
numbered yet, number the ones this feature crosses first: a threat with no
boundary has no place to put its mitigation.

## Produce these sections

1. **Feature and data flow**: what it does; the path of any personal data,
   credential, untrusted content or budget through the boundaries it
   crosses.
2. **Assets**: what is worth protecting here. For this repository: *list
   them once, for example credentials and tokens, personal data, the audit
   trail's integrity, budgets and quotas, decisions a person must take, the
   configuration that grants access.*
3. **Threats (STRIDE-lite)**, per boundary crossed. Always consider:
   spoofing a caller or a service; tampering with a request, a record or a
   log; an action nobody can be held to; exposure of data or a secret,
   including into logs and traces; exhausting a quota, a budget or a queue;
   doing more than the caller may. Where a model reads content it did not
   write, add injection through that content and misuse of the tools it may
   call. Skip categories that do not apply, and say which you skipped.
4. **Invariant check** against the hard rules in `AGENTS.md`. For this
   repository: *name the invariants a feature most often strains.* Note any
   tension.
5. **Decision and mitigations**: what you will do; which reviewer gates it
   (`security-reviewer`, and the repository's own reviewers); which tests
   prove it. A mitigation with no test is a hope: name the test, or say
   that there is none and why.
6. **Residual risk**: what remains and why it is acceptable for this
   milestone.

## Output

- Add or refresh rows in `docs/architecture/security/threat-model.md`, one
  `T-NN` per threat, with boundary, threat, mitigation, status and evidence.
  The status is one of: implemented, implemented in part, designed, open,
  accepted. "Accepted" names who accepted it and when; a session does not
  accept a risk for the owner.
- If the file does not exist, create it with that register table, title it
  with `##`, and symlink it into `docs/architecture/overview/` as
  `NN-threat-model.md` so it reaches the Documentation tab and the PDF.
- An ID is never reused. When steps run in parallel sessions, take the next
  free `T-NN` after merging the default branch, right before the pull
  request.
- Summarise the must-fix mitigations in the reply.
- If the feature conflicts with an invariant, stop and surface the conflict
  for an explicit decision before coding.
