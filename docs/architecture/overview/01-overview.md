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

![](embed:SystemContext)

For remote clients a portal can enforce OAuth and present a dedicated
credential to the optional loopback HTTP listener. The portal and local
connector are external deployment dependencies. The server shares concurrency
limits across HTTP calls and accepts no browser origins.
