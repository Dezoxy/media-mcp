use crate::{
    Media,
    subtitles::{self, Kind},
};
use rmcp::{
    handler::server::wrapper::Parameters, model::CallToolResult, schemars, tool, tool_router,
};
use std::num::{NonZeroU16, NonZeroU32};

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Movie {
    /// Local Radarr movie ID, distinct from TMDB.
    radarr_id: NonZeroU32,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Episode {
    /// Local Sonarr episode ID, distinct from series and TVDB IDs.
    sonarr_episode_id: NonZeroU32,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Wanted {
    /// One-based page of ten wanted items. Defaults to 1.
    page: Option<NonZeroU16>,
    /// Optional two-letter lowercase language code such as hu. Filters only this page.
    #[schemars(regex(pattern = "^[a-z]{2}$"))]
    language: Option<String>,
}

#[tool_router(router = subtitle_tools, vis = "pub(crate)")]
impl Media {
    #[tool(
        description = "Read ten Lingarr translation requests per page, including finished jobs. Page one is the newest. Job counts include history.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn lingarr_queue(&self, Parameters(input): Parameters<super::Page>) -> CallToolResult {
        self.run(crate::lingarr::lingarr_queue(
            &self.registry,
            input.number(),
        ))
        .await
    }

    #[tool(
        description = "Read available and missing subtitle variants recorded by Bazarr for a local Radarr movie ID. Does not read files.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn bazarr_movie(&self, Parameters(input): Parameters<Movie>) -> CallToolResult {
        self.run(subtitles::item(
            &self.registry,
            Kind::Movies,
            input.radarr_id,
        ))
        .await
    }

    #[tool(
        description = "Read available and missing subtitle variants recorded by Bazarr for a local Sonarr episode ID. Does not read files.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn bazarr_episode(&self, Parameters(input): Parameters<Episode>) -> CallToolResult {
        self.run(subtitles::item(
            &self.registry,
            Kind::Episodes,
            input.sonarr_episode_id,
        ))
        .await
    }

    #[tool(
        description = "List movies missing subtitles in Bazarr. Language filtering applies only to this page. Total counts all languages.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn bazarr_missing_movies(&self, Parameters(input): Parameters<Wanted>) -> CallToolResult {
        self.run(subtitles::wanted(
            &self.registry,
            Kind::Movies,
            input.page.unwrap_or(NonZeroU16::MIN),
            input.language.as_deref(),
        ))
        .await
    }

    #[tool(
        description = "List episodes missing subtitles in Bazarr. Language filtering applies only to this page. Total counts all languages.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn bazarr_missing_episodes(
        &self,
        Parameters(input): Parameters<Wanted>,
    ) -> CallToolResult {
        self.run(subtitles::wanted(
            &self.registry,
            Kind::Episodes,
            input.page.unwrap_or(NonZeroU16::MIN),
            input.language.as_deref(),
        ))
        .await
    }

    #[tool(
        description = "Count Bazarr system health issues without returning provider messages or triggering subtitle searches.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn bazarr_health(&self) -> CallToolResult {
        self.run(subtitles::health(&self.registry)).await
    }
}
