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
        media = softwareSystem "Media MCP" "Rust service exposing read-only media diagnostics."
        flodni = softwareSystem "Flodni" "Serves media and exposes library, health and session metadata." "External"

        owner -> client "Asks about media health and availability" "Client interface"
        client -> media "Requests diagnostics" "MCP over stdio"
        media -> flodni "Reads health, session, library and torrent metadata" "HTTP with a scoped read token"
    }

    views {
        !include model/views.dsl
        !include model/styles.dsl
    }
}
