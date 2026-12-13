## Overview

An MCP client launches Media MCP over stdio. The Rust process reads health,
session, library and torrent reports from Flodni over HTTP. The operator
configures the origin and supplies a scoped read token. Fixed routes, response
limits and deadlines bound requests. Tools return summaries and do not read
media files or maintain a database.

![](embed:SystemContext)
