## Overview

An MCP client launches Media MCP over stdio. The Rust process reads health,
session, library and torrent reports from Flodni over HTTP. The operator
can enable Flodni and other upstream services independently and supplies
service-specific credentials. Fixed routes, response limits and deadlines
bound requests. The integration list and capability tools work without
contacting upstream services. Tools return summaries and do not read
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
