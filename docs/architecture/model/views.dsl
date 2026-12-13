systemContext media "SystemContext" "Which systems take part in read-only diagnostics?" {
    include owner client portal media providers flodni
    exclude "relationship.tag==Target"
    autoLayout lr
}

container media "OwnerActionsTarget" "How does the owner grant and run an exact provider action in the target design?" {
    title "Media MCP - Owner-only actions (target)"
    include actionOwner client actionPortal connector media.actions media.approval media.journal providers flodni readiness recovery
    exclude "relationship.tag!=Target"
    autoLayout tb 150 380
}
