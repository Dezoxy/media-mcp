## Overview

A diagnostic client launches Media MCP over stdio. The Rust process reads health,
session, library and torrent reports from Flodni over HTTP. The operator
can enable Flodni and other upstream services independently and supplies
service-specific credentials. Fixed routes, response limits and deadlines
bound requests. The integration list and capability tools work without
contacting upstream services. Diagnostic tools return summaries and do not read
media files or maintain a database. Playback tools can return selected
titles, media identifiers and viewer labels to trusted operators. Clients
must treat all labels as untrusted data.

The movie and episode traces combine selected records in memory for one
call. A library title can be sent to the configured Plex server as a search
term. Numeric IDs identify the catalogue item. The server checks Plex
and Tautulli server and item identities before linking viewer history.
Import identifiers and filenames are compared locally with recent Flodni
session metadata. Private join fields stay out of MCP results.
A source failure leaves the other sections
available, and system-wide metrics remain separate from per-item evidence.

![](embed:SystemContext)

For remote clients a portal can enforce OAuth and present a dedicated
credential to the optional loopback HTTP listener. The portal and local
connector are external deployment dependencies. The server shares concurrency
limits across HTTP calls and accepts no browser origins.

### Owner-only actions target

An optional actions instance uses the same Rust
binary as diagnostics. A dedicated owner-only portal route and local
connector reach its separate loopback HTTP listener with a dedicated bearer
credential. MCP clients request plans and ask the actions instance to
execute approved plans. Approval is available only through the local owner
CLI, which grants the exact plan in the private SQLite journal shared
with the actions instance.

The actions instance claims the approved plan and rechecks policy, provider
origin and preconditions before dispatching an allowlisted action to a
media provider, including Flodni. A separate local reporter supplies
fresh readiness evidence for disruptive operations. If the evidence is
missing, those operations are blocked. Place the operator CLI and owner
instance under private OS permissions. Diagnostic clients and agents
must have no access to that account, journal or provider keys.

The target view includes the external infrastructure needed to run
the optional service. The binary includes the listener, local review,
provider adapters, journal, bounded follow-up and summary. The portal,
reporter and provider permissions require independent verification.
See the [actions guide](../../actions.md) and
[readiness checklist](../../action-readiness.md).

![Owner-only actions target](embed:OwnerActionsTarget)
