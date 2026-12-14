workspace "Media MCP" "Read-only diagnostics and optional, owner-approved media actions." {
    !identifiers hierarchical

    configuration {
        scope softwaresystem
    }

    !docs overview
    !adrs decisions

    properties {
        "structurizr.inspection.model.softwaresystem.documentation" "ignore"
        "structurizr.inspection.model.softwaresystem.decisions" "ignore"
    }

    model {
        owner = person "Media operator" "Investigates the state of a self-hosted media library."
        client = softwareSystem "MCP client" "Sends tool requests on behalf of the operator." "External"
        portal = softwareSystem "MCP portal" "Optional OAuth gateway controlling operator access." "External"
        actionOwner = person "Media owner" "Reviews and authorizes exact provider action plans." "Target"
        actionPortal = softwareSystem "Owner-only action portal" "Restricts remote action tools to the media owner." "External,Target"
        connector = softwareSystem "Local action connector" "Forwards requests to the loopback actions listener." "External,Target"
        recovery = softwareSystem "Recovery helper" "Preserves metadata and changes one streaming link in manual or automatic mode." "External,Target"
        readiness = softwareSystem "Local readiness reporter" "Checks playback, storage and maintenance for the owner. Required for gated actions." "External,Target"
        media = softwareSystem "Media MCP" "Provides media tools through a Rust MCP server." {
            actions = container "Actions instance" "Plans and executes provider actions with local approval or opt-in ChatGPT confirmation." "Media MCP Rust binary, loopback HTTP" "Target"
            approval = container "Owner approval CLI" "Grants exact plans in local mode and resolves uncertain outcomes." "Media MCP Rust binary, local CLI" "Target"
            journal = container "Private action journal" "Stores plans, approvals, execution claims and outcomes." "SQLite" "Target,Database"
        }
        providers = softwareSystem "Optional upstream services" "Expose media and monitoring APIs. Some media APIs support approved actions." "External"
        flodni = softwareSystem "Flodni" "Serves media and exposes library, health and session metadata." "External"

        owner -> client "Asks about media health and availability" "Client interface"
        client -> media "Requests diagnostics" "MCP over stdio"
        client -> portal "Requests remote diagnostics" "OAuth over HTTPS"
        portal -> media "Requests diagnostics through a local connector" "Streamable HTTP with a dedicated bearer token"
        media -> providers "Reads library, playback, automation and monitoring metadata" "Allowlisted HTTP GET with service credentials where required"
        media -> flodni "Reads health, session, library and torrent metadata" "HTTP with a scoped read token"

        actionOwner -> client "Reviews exact plans and requests execution" "Client interface" "Target"
        client -> actionPortal "Calls owner-only action tools" "OAuth over HTTPS" "Target"
        actionPortal -> connector "Forwards owner requests" "Authenticated portal route" "Target"
        connector -> media.actions "Requests plans and execution, with exact review in ChatGPT mode" "MCP over Streamable HTTP with a separate bearer" "Target"
        actionOwner -> media.approval "Grants an exact plan in local mode" "CLI" "Target"
        media.approval -> media.journal "Reads plans and grants approvals" "Local SQLite" "Target"
        media.actions -> media.journal "Stores exact plans and claims each execution once" "Local SQLite" "Target"
        readiness -> media.actions "Supplies fresh readiness evidence" "Private local JSON file" "Target"
        media.actions -> recovery "Submits one confirmed link change" "Loopback HTTP" "Target"
        recovery -> flodni "Checks existing stub metadata in automatic mode" "Read-only HTTP" "Target"
        recovery -> providers "Checks Arr item, file and import provenance" "Read-only HTTP" "Target"
        media.actions -> flodni "Checks or updates one scoped target" "Allowlisted HTTP" "Target,Flodni action API"
        media.actions -> providers "Submits approved operations" "Allowlisted HTTP" "Target"
    }

    views {
        !include model/views.dsl
        !include model/styles.dsl
        styles {
            relationship "Flodni action API" {
                routing Orthogonal
                position 78
            }
        }
    }
}
