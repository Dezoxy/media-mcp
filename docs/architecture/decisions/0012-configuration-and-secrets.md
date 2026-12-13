# 12. Load operator-supplied configuration and credentials

Date: 2026-12-13

## Status

Accepted

## Context

Installations run different subsets of the supported services and use
different upstream credentials. Existing stdio clients configure Flodni
through environment variables. Remote access also requires a dedicated
credential for the portal connection.

## Decision

Load integrations at startup from per-service environment settings or from
the TOML file named by `MEDIA_MCP_CONFIG`. Select one source per integration
and reject overlapping settings, including an environment setting for a
disabled TOML entry. Require enabled services to use bare HTTP or HTTPS
origins and validate the credential requirements for each service. See the
[configuration loader][adr12-1].

Allow a token value or credential file in the environment. Use file
references for credentials in TOML and resolve relative paths from the TOML
file's directory. When HTTP mode is enabled, require a dedicated
`MEDIA_MCP_HTTP_TOKEN` and reject reuse of any configured upstream token.
See the [HTTP listener][adr12-2].

## Consequences

Operators supply origins and credentials through their runtime environment
or trusted files and restart the process after changing them. Invalid
configuration prevents startup. Provisioning secrets, configuring the portal
and proxy, and deploying the server belong to the installation. A deployment
can mount a file from its own secret manager without giving the process
vault access. Operators must protect both the file and the configuration
that points to it. See the [operator setup][adr12-3].

[adr12-1]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/src/config.rs
[adr12-2]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/src/http.rs
[adr12-3]: https://github.com/Dezoxy/media-mcp/blob/0134d8b01263efe42e39fb9e3fa0c980403560cf/README.md
