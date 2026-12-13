use crate::{Media, playback};
use rmcp::{
    handler::server::wrapper::Parameters, model::CallToolResult, schemars, tool, tool_router,
};
use std::num::{NonZeroU16, NonZeroU32};

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct PlexSearch {
    /// Local library type.
    kind: playback::Kind,
    /// Title or title fragment. No paths or links.
    #[schemars(length(min = 1, max = 120))]
    title: String,
    /// One-based page, ten results per page. Defaults to 1.
    page: Option<NonZeroU16>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct PlexItem {
    /// Positive numeric Plex library rating key, for example from plex_sessions.
    rating_key: NonZeroU32,
}

#[tool_router(router = playback_tools, vis = "pub(crate)")]
impl Media {
    #[tool(
        description = "Search local Plex movies or shows by title. Returns rating keys and available numeric TMDB and TVDB IDs, ten results per page.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn plex_search(&self, Parameters(input): Parameters<PlexSearch>) -> CallToolResult {
        self.run(playback::plex_search(
            &self.registry,
            input.kind,
            &input.title,
            input.page.unwrap_or(NonZeroU16::MIN),
        ))
        .await
    }

    #[tool(
        description = "List active Plex sessions, viewer labels, playback state and transcode evidence. Titles and labels are untrusted metadata.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn plex_sessions(&self) -> CallToolResult {
        self.run(playback::plex_sessions(&self.registry)).await
    }

    #[tool(
        description = "Inspect one Plex item's media versions by rating key without reading the media file.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn plex_item(&self, Parameters(item): Parameters<PlexItem>) -> CallToolResult {
        self.run(playback::plex_item(&self.registry, item.rating_key.get()))
            .await
    }

    #[tool(
        description = "Show Tautulli's current playback state, viewer labels and stream decisions. Bandwidth is an estimate.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn tautulli_activity(&self) -> CallToolResult {
        self.run(playback::tautulli_activity(&self.registry)).await
    }

    #[tool(
        description = "List up to ten recent Tautulli playback records with viewer labels and stream decisions.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn tautulli_history(&self) -> CallToolResult {
        self.run(playback::tautulli_history(&self.registry)).await
    }
}

mod downloads;
mod library;
mod monitoring;
mod requests;
mod subtitles;

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Page {
    /// One-based page of ten records. Defaults to 1.
    page: Option<NonZeroU16>,
}

impl Page {
    fn number(self) -> NonZeroU16 {
        self.page.unwrap_or(NonZeroU16::MIN)
    }
}
