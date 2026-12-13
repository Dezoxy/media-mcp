workspace "Media MCP" "Read-only diagnostics for self-hosted media." {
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
        client = softwareSystem "MCP client" "Requests media diagnostics for the operator." "External"
        portal = softwareSystem "MCP portal" "Optional OAuth gateway controlling operator access." "External"
        media = softwareSystem "Media MCP" "Rust service exposing read-only media diagnostics."
        providers = softwareSystem "Optional upstream services" "Expose media and monitoring status through service APIs." "External"
        flodni = softwareSystem "Flodni" "Serves media and exposes library, health and session metadata." "External"

        owner -> client "Asks about media health and availability" "Client interface"
        client -> media "Requests diagnostics" "MCP over stdio"
        client -> portal "Requests remote diagnostics" "OAuth over HTTPS"
        portal -> media "Requests diagnostics through a local connector" "Streamable HTTP with a dedicated bearer token"
        media -> providers "Checks configured service health, versions and connectivity" "Allowlisted HTTP GET with service credentials where required"
        media -> flodni "Reads health, session, library and torrent metadata" "HTTP with a scoped read token"
    }

    views {
        !include model/views.dsl
        !include model/styles.dsl
    }
}
