# Architecture

The model describes the planned first release. See the [overview](overview/01-overview.md)
for scope.

## View register

| Key | Audience | Question | Scope and selection | Update trigger | Visual verification |
|---|---|---|---|---|---|
| SystemContext | Operator, developer | Which systems take part in diagnostics? | Operator, MCP client, Media MCP and Flodni. Transport and deployment are omitted. | An integration or relationship changes | Pending visual review |

## Decisions

- [0001. Rust and read-only Flodni](decisions/0001-rust-and-read-only-flodni.md)
