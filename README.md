# media-mcp

A Rust MCP server for read-only Flodni diagnostics. By default an MCP
client launches the executable over stdio without a listener. An optional
Streamable HTTP transport serves the same tools. Neither mode stores a
database or requests media bytes.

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

## Streamable HTTP for a trusted portal

Use the same Flodni settings as above and supply a separate secret in
`MEDIA_MCP_HTTP_TOKEN`. Generate 32 random bytes, for example with
`openssl rand -hex 32`, and store the result in a secret manager. The server
accepts 32–256 ASCII letters, digits, underscores or hyphens. It refuses to
start with a missing or invalid portal credential or if the two tokens match.

Run `target/release/media-mcp --http`. The default endpoint is
`http://127.0.0.1:8080/mcp`. To change the listening address, set
`MEDIA_MCP_BIND` to a numeric loopback address and nonzero port.

Configure the portal to authenticate users with OAuth and inject
`Authorization: Bearer <portal-token>` on every upstream request. Only the
server needs the Flodni token. The portal controls which users can access
all four tools. Media MCP cannot distinguish individual portal users.

The local HTTP hop is plaintext. A remote portal needs a trusted proxy or
tunnel connector with access to the same loopback interface. In containers,
loopback is local to the network namespace. Secure the remote hop and set
Host to the bound address and port or localhost with that port. The server
rejects Origin headers and query strings. Use the exact `/mcp` path and
stateless JSON responses. Request bodies are limited to 64 KiB.
No portal, proxy or deployment is provisioned by this repository.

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
MEDIA_MCP_BIN=target/debug/media-mcp python3 -m unittest discover -s tests -p test_http.py
```

The smoke tests run a local synthetic HTTP server and a real MCP subprocess.
See [documentation](docs/README.md), [contributor instructions](AGENTS.md)
and [security reporting](SECURITY.md). Review optional agent settings and
hooks before enabling them. See [tooling provenance](.claude/UPSTREAM.md)
and [upstream license](.claude/UPSTREAM-LICENSE).

## License

Media MCP uses the [MIT license](LICENSE). Vendored agent tooling retains
its [upstream copyright and license](.claude/UPSTREAM-LICENSE).

## Container

Build and exercise an isolated local image with Docker and Python 3.

```sh
docker build --build-arg APP_VERSION=dev -t media-mcp:local .
python3 scripts/smoke-image.py media-mcp:local dev
```

For stdio use the following command after supplying the Flodni settings
in your environment. Keep stdin open without allocating a terminal.

```sh
docker run --rm -i --read-only --cap-drop ALL --security-opt no-new-privileges \
  -e FLODNI_URL -e FLODNI_TOKEN media-mcp:local
```

The container runs as UID and GID 65532. Choose a Flodni origin reachable
from its network namespace. The HTTP listener still binds only to loopback.
Publishing a Docker port alone will not make it reachable from a portal.
Use a trusted connector sharing its network namespace for HTTP.

## Releases

A release uses `vYYYY.M.N`, with the month unpadded and an independent
counter starting at zero each month. The git tag, image version,
`--version` and MCP handshake agree. Untagged builds default to `dev`.
Cargo package metadata is internal and the crate is unpublished.

See [release instructions](docs/releases.md) and the [calendar version
decision](docs/architecture/decisions/0003-calendar-releases.md).
