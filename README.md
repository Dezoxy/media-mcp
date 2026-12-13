# media-mcp

A Rust Model Context Protocol server for media diagnostics. The first
integration will query Flodni using read-only access.

This baseline contains development tooling only. Run `make help` to see the
documentation and architecture checks. Start with the [plan](docs/plan.md),
[architecture](docs/architecture/README.md) and [contributor instructions](AGENTS.md).

The agent tools are optional. Review their settings, hooks and the Chrome
DevTools MCP configuration before enabling them. See the [tooling
provenance](.claude/UPSTREAM.md) and [upstream license](.claude/UPSTREAM-LICENSE).
