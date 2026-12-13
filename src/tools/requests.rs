use crate::{Media, collections, requests};
use rmcp::{
    handler::server::wrapper::Parameters, model::CallToolResult, schemars, tool, tool_router,
};
use std::num::NonZeroU16;

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Requests {
    /// One-based page of ten requests. Defaults to 1.
    page: Option<NonZeroU16>,
    /// Ask Seerr for pending requests only. Defaults to false.
    pending_only: Option<bool>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct WizarrStatus {}

#[tool_router(router = request_tools, vis = "pub(crate)")]
impl Media {
    #[tool(
        description = "Read aggregate Wizarr user, invitation, pending and expired counts without listing accounts or invite codes.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn wizarr_status(&self, Parameters(_): Parameters<WizarrStatus>) -> CallToolResult {
        self.run(crate::wizarr::status(&self.registry)).await
    }

    #[tool(
        description = "Read Seerr request counts. Status counts overlap. Processing means approved but unavailable and does not prove a download is active.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn seerr_status(&self) -> CallToolResult {
        self.run(requests::seerr_status(&self.registry)).await
    }

    #[tool(
        description = "List a page of Seerr requests by numeric media ID with approval and variant-specific availability, excluding requester details.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn seerr_requests(&self, Parameters(input): Parameters<Requests>) -> CallToolResult {
        self.run(requests::seerr_requests(
            &self.registry,
            input.page.unwrap_or(NonZeroU16::MIN),
            input.pending_only.unwrap_or(false),
            None,
        ))
        .await
    }

    #[tool(
        description = "Check indirect Kometa signals. Container observation age, scheduled or full run markers over 24 hours and total Plex collections do not prove a successful refresh or ownership.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn kometa_status(&self) -> CallToolResult {
        self.run(collections::kometa(&self.registry)).await
    }
}
