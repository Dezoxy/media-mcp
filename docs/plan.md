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

The first product step implements bounded metadata
requests to Flodni. The tests exercise the MCP entry point.

## Part D — Open questions

The project uses the MIT license. Authenticated Streamable HTTP will follow in a separate PR.

## Part E — Where the steps stand

### Where the project stands

Four read-only tools are available over stdio.

<!-- plan-progress: begin (written by "make plan-progress", never by hand) -->

### Finished steps

| Finished | Step | Title | File |
|---|---|---|---|
| 2026-12-13 | S000 | Establish the public repository base | [S000.md](plan/steps/S000-S019/S000.md) |
| 2026-12-13 | S001 | Add the read-only Flodni tools | [S001.md](plan/steps/S000-S019/S001.md) |

### In flight

| Started | Step | Title | Status | File |
|---|---|---|---|---|

<!-- plan-progress: end -->
