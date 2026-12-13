use super::Page;
use crate::{
    Media,
    arr::{self, App, List},
    trace,
};
use rmcp::{
    handler::server::wrapper::Parameters, model::CallToolResult, schemars, tool, tool_router,
};
use std::num::{NonZeroU16, NonZeroU32};

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Episode {
    /// TVDB series identifier, not the internal Sonarr ID.
    #[schemars(range(max = 2147483647))]
    tvdb_id: NonZeroU32,
    /// Sonarr season number. Zero selects specials.
    season: u16,
    /// Positive Sonarr episode number in this season.
    episode: NonZeroU16,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Movie {
    /// TMDB movie identifier, not the internal Radarr ID.
    #[schemars(range(max = 2147483647))]
    tmdb_id: NonZeroU32,
}

#[tool_router(router = library_tools, vis = "pub(crate)")]
impl Media {
    #[tool(
        description = "Trace a local Radarr movie by TMDB ID through recent requests, imports, subtitle records, Plex and playback. Service metrics are global. Evidence is sampled and does not prove present readability.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn media_trace_movie(&self, Parameters(input): Parameters<Movie>) -> CallToolResult {
        self.run(trace::diagnose(
            &self.registry,
            self.upstream.as_ref(),
            trace::Target::Movie {
                tmdb_id: input.tmdb_id.get(),
            },
        ))
        .await
    }

    #[tool(
        description = "Trace one Sonarr episode by TVDB series ID and Sonarr numbering. Check the episode GUID before joining playback. Service metrics are global. Missing samples cannot establish absence.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn media_trace_episode(&self, Parameters(input): Parameters<Episode>) -> CallToolResult {
        self.run(trace::diagnose(
            &self.registry,
            self.upstream.as_ref(),
            trace::Target::Episode {
                tvdb_id: input.tvdb_id.get(),
                season: input.season,
                episode: input.episode.get(),
            },
        ))
        .await
    }

    #[tool(
        description = "List Sonarr's wanted episodes without files. Check monitoring and release information separately.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn sonarr_missing(&self, Parameters(input): Parameters<Page>) -> CallToolResult {
        self.run(arr::page(
            &self.registry,
            App::Sonarr,
            List::Missing,
            input.number(),
        ))
        .await
    }

    #[tool(
        description = "Inspect Sonarr's download queue for waiting, import and failure states. No raw messages or release names.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn sonarr_queue(&self, Parameters(input): Parameters<Page>) -> CallToolResult {
        self.run(arr::page(
            &self.registry,
            App::Sonarr,
            List::Queue,
            input.number(),
        ))
        .await
    }

    #[tool(
        description = "Read Sonarr's recent episode events in descending date order. No download identifiers or source titles.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn sonarr_history(&self, Parameters(input): Parameters<Page>) -> CallToolResult {
        self.run(arr::page(
            &self.registry,
            App::Sonarr,
            List::History,
            input.number(),
        ))
        .await
    }

    #[tool(
        description = "List Radarr's wanted movies without files. Check monitoring and release information separately.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn radarr_missing(&self, Parameters(input): Parameters<Page>) -> CallToolResult {
        self.run(arr::page(
            &self.registry,
            App::Radarr,
            List::Missing,
            input.number(),
        ))
        .await
    }

    #[tool(
        description = "Inspect Radarr's download queue for waiting, import and failure states. No raw messages or release names.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn radarr_queue(&self, Parameters(input): Parameters<Page>) -> CallToolResult {
        self.run(arr::page(
            &self.registry,
            App::Radarr,
            List::Queue,
            input.number(),
        ))
        .await
    }

    #[tool(
        description = "Read Radarr's recent movie events in descending date order. No download identifiers or source titles.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn radarr_history(&self, Parameters(input): Parameters<Page>) -> CallToolResult {
        self.run(arr::page(
            &self.registry,
            App::Radarr,
            List::History,
            input.number(),
        ))
        .await
    }

    #[tool(
        description = "Check file and monitoring status for a specific episode by TVDB series ID and Sonarr episode numbering. Local library only.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn sonarr_episode(&self, Parameters(input): Parameters<Episode>) -> CallToolResult {
        self.run(arr::episode(
            &self.registry,
            input.tvdb_id.get(),
            input.season,
            input.episode.get(),
        ))
        .await
    }

    #[tool(
        description = "Check Radarr file, monitoring and release status by TMDB movie ID. Local library only.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn radarr_movie(&self, Parameters(input): Parameters<Movie>) -> CallToolResult {
        self.run(arr::movie(&self.registry, input.tmdb_id.get()))
            .await
    }
}
