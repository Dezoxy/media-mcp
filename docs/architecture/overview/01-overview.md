## Overview

Media MCP is planned as a separate Rust service for media diagnostics. The
first integration will read Flodni status and session metadata over its
control API with a scoped credential. Diagnostic requests will have deadlines
and bounded responses. The service will keep no media files or database.

![](embed:SystemContext)
