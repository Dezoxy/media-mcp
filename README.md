# media-mcp

A Rust MCP server for read-only Flodni diagnostics. An MCP client launches
the executable over standard input and output. It opens no listening port,
stores no database and does not request media bytes.

## HTTP development status

The HTTP transport is under review. The executable rejects `--http` before
binding a socket until an authentication verifier is configured in the code.
There is no production HTTP credential setting or portal deployment yet.
The intended endpoint is a stateless `/mcp` route restricted to loopback.
It shares the stdio tool handlers and limits. It rejects browser origins
and query strings, and caps request bodies at 64 KiB.

## Run locally

Build with stable Rust, a C toolchain and CMake for the TLS dependency.

```sh
cargo build --release --locked
```

Set your MCP client's command to the absolute path of
`target/release/media-mcp`, with no arguments. Supply these environment
variables through the client's secret manager or inherited environment.

| Variable | Value |
|---|---|
| `FLODNI_URL` | Control API origin, e.g. `http://127.0.0.1:9080`. No path, credentials or query. |
| `FLODNI_TOKEN` | Dedicated Flodni bearer token with only the `read` scope. Omit the Bearer prefix. |

Use HTTPS across networks. Plain HTTP sends the token in cleartext.
The operator chooses the origin and provisions the token. The server cannot
verify the scopes on a supplied credential. Redirects and HTTP proxies are
disabled. Keep secrets out of command arguments and shared client settings.

## Tools

Call each tool with an empty object. Results contain aggregate counts and
flags. Library paths, torrent identifiers and upstream error bodies stay
out of tool output.

| Tool | What to look for |
|---|---|
| `flodni_status` | Health and startup checks. If startup fails, check `startup_error`. Unknown fields are null. |
| `flodni_sessions` | Open sessions, confirmed playback and failure counts for up to 25 recent closed sessions. |
| `flodni_library_audit` | Full metadata scan for mismatches, orphan records and unreadable stubs. Does not test playback. |
| `flodni_torrent_health` | Torrents with consecutive failures. A failure count alone cannot establish that a swarm is dead. |

Each process accepts up to four concurrent calls, including at most one
audit and one torrent report. Ordinary GET requests time out after five
seconds each. Status uses two requests. Audits have a 30-second timeout.
Flodni may continue a scan after the client disconnects. Avoid immediate
retries. Response limits are 64 KiB for health and startup, 2 MiB for
sessions, 4 MiB for audits and 32 MiB for torrent reports.

## Verify

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --locked
MEDIA_MCP_BIN=target/debug/media-mcp python3 -m unittest discover -s tests -p test_stdio.py
```

The smoke tests run a local synthetic HTTP server and a real MCP subprocess.
See [documentation](docs/README.md), [contributor instructions](AGENTS.md)
and [security reporting](SECURITY.md). Review optional agent settings and
hooks before enabling them. See [tooling provenance](.claude/UPSTREAM.md)
and [upstream license](.claude/UPSTREAM-LICENSE).

## License

Media MCP uses the [MIT license](LICENSE). Vendored agent tooling retains
its [upstream copyright and license](.claude/UPSTREAM-LICENSE).
