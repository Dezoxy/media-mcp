<!-- The title: what is true after the merge, as one sentence, naming the
step. This description is the record of the change: the plan keeps no
change log (docs/plan.md, Part A, "The pull request's description"). -->

## What

<!-- The step in docs/plan.md, e.g. S002, and what changed, by area. Update
the step's file under docs/plan/steps/ in this pull request; when its
status line changes, run make plan-progress. -->

## Decisions

<!-- Each decision that was the owner's, in the owner's words and with
its date; each you took alone, with the alternative you rejected. -->

## Evidence

<!-- What each check printed and its exit status; name what was not run. -->

- [ ] `make docs` passes
- [ ] `make test` passes
- [ ] `make check` passes (model or ADR changes)
- [ ] `make mermaid` passes (views or Mermaid changes)
- [ ] The step's "done when" criterion is met; evidence below
- [ ] docs-sync: the docs this branch falsified are fixed, or "docs audited
      against the diff, no drift"

## Left open

<!-- What this change did not do, and the row of docs/plan/backlog.md
that carries each; "nothing" when nothing. -->
