use super::Page;
use crate::{Media, downloads};
use rmcp::{handler::server::wrapper::Parameters, model::CallToolResult, tool, tool_router};

#[tool_router(router = download_tools, vis = "pub(crate)")]
impl Media {
    #[tool(
        description = "Count Prowlarr blocked status records and system health warnings. No active indexer tests. An empty list does not guarantee all indexers work.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn prowlarr_status(&self) -> CallToolResult {
        self.run(downloads::prowlarr_status(&self.registry)).await
    }

    #[tool(
        description = "Inspect recent Prowlarr indexer events, durations and failures without exposing queries or releases.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn prowlarr_history(&self, Parameters(input): Parameters<Page>) -> CallToolResult {
        self.run(downloads::prowlarr_history(&self.registry, input.number()))
            .await
    }

    #[tool(
        description = "Check Cloud Bridge health alongside the first ten queue rows from each configured Sonarr and Radarr. Queue events are not attributed to a client.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn cloud_bridge_status(&self) -> CallToolResult {
        self.run(downloads::cloud_bridge_status(&self.registry))
            .await
    }

    #[tool(
        description = "Read nCore List health, movie count and last successful refresh time. Does not refresh the feed.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn ncore_list_status(&self) -> CallToolResult {
        self.run(downloads::ncore_list_status(&self.registry)).await
    }
}
