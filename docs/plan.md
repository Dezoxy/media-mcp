# Project plan

## Part A — How a session works

Use one focused feature branch and one pull request per step. Record design
decisions and verification alongside the change. Keep bootstrap tooling and
product changes in separate commits.

## Part B — Roadmap and step list

| ID | Step | Done when | Depends |
|---|---|---|---|
| S000 | Establish the public repository base | The shared checks pass and main contains the harness | — |
| S001 | Add the read-only Flodni tools | An MCP client can exercise the tools against a test upstream | S000 |

### Follow-up backlog

- [Open follow-ups](plan/backlog.md)
- [Closed follow-ups](plan/backlog-closed.md)

## Part C — Step details

The first product step will implement a small set of bounded metadata
requests to Flodni. Its verification will exercise the MCP entry point.

## Part D — Open questions

The first transport and public project license are owner decisions.

## Part E — Where the steps stand

### Where the project stands

This baseline establishes repository tooling for the first product step.

<!-- plan-progress: begin (written by "make plan-progress", never by hand) -->

### Finished steps

| Finished | Step | Title | File |
|---|---|---|---|

### In flight

| Started | Step | Title | Status | File |
|---|---|---|---|---|

<!-- plan-progress: end -->
