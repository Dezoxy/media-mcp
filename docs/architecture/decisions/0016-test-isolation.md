# 16. Test the MCP contract with synthetic upstreams

Date: 2026-12-13

## Status

Accepted

## Context

A live media library changes during a test. Recording its API traffic could
expose viewer identities, credentials, private paths or invitations in a
public repository. Failure cases such as a reused library key are also
difficult to reproduce safely against a running server.

## Decision

Use Rust tests for parsing and validation. Exercise the compiled server over
[stdio][adr16-1] and [Streamable HTTP][adr16-2] with local synthetic
providers. Check requests reaching each upstream as well as responses
reaching the MCP client. Use invented sensitive values to detect leaks and
deliberate identity conflicts to test [trace behavior][adr16-3].

Run the [container smoke test][adr16-4] without network access. Check the
user, version, MCP handshake, tool list and read-only annotations for its
test configuration. Keep live verification separate and retain only
sanitized outcomes outside the fixtures.

## Consequences

CI needs no live media credentials. A passing fixture can drift from a
provider's actual API. Verify access, version compatibility and expected
results against the intended services before relying on them. A public
health check alone cannot establish access to a protected endpoint.

[adr16-1]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/tests/test_stdio.py
[adr16-2]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/tests/test_http.py
[adr16-3]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/tests/test_media_trace.py
[adr16-4]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/scripts/smoke-image.py
