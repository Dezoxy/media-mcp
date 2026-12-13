use rmcp::{
    handler::server::{router::tool::ToolRoute, tool::schema_for_input},
    model::{Tool, ToolAnnotations},
    schemars,
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Actions, Result,
    engine::Engine,
    journal::{Record, State},
};

// Keep each public tool name and its dispatch key together. Only this
// catalogue can supply operation names to the journal and MCP router.
macro_rules! operations {
    ($($kind:ident, $name:literal, $provider:literal, $risk:literal, $impact:literal;)+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(super) enum Op { $($kind,)+ }
        impl Op {
            pub fn parse(name:&str)->Option<Self> {
                match name { $($name => Some(Self::$kind),)+ _ => None }
            }
            pub fn name(self)->&'static str { match self { $(Self::$kind => $name,)+ } }
            pub fn provider(self)->&'static str { match self { $(Self::$kind => $provider,)+ } }
            pub fn risk(self)->&'static str { match self { $(Self::$kind => $risk,)+ } }
            pub fn impact(self)->&'static str { match self { $(Self::$kind => $impact,)+ } }
        }
    };
}

operations! {
    EpisodeMonitor, "sonarr_set_episode_monitored", "sonarr", "L1",
        "Change one episode's automatic acquisition eligibility. The parent series and existing files stay unchanged.";
    SeriesMonitor, "sonarr_set_series_monitored", "sonarr", "L1",
        "Change automatic acquisition eligibility for a series. Sonarr can recalculate automatic tags.";
    MovieMonitor, "radarr_set_movie_monitored", "radarr", "L1",
        "Change automatic acquisition eligibility for a movie. Radarr can recalculate automatic tags.";
    SeriesRefresh, "sonarr_refresh_series", "sonarr", "L2",
        "Refresh one series. May rescan files, reconcile folders, change metadata or trigger acquisition. Requires idle playback and healthy storage.";
    MovieRefresh, "radarr_refresh_movie", "radarr", "L2",
        "Refresh one movie. May rescan files, reconcile folders or change metadata. Requires idle playback and healthy storage.";
    EpisodeSearch, "sonarr_search_episode", "sonarr", "L2",
        "Search for a missing episode. Sonarr may grab releases immediately, including multi-episode releases.";
    SeasonSearch, "sonarr_search_season", "sonarr", "L2",
        "Search for one entirely missing season. Sonarr may grab multiple releases immediately.";
    MovieSearch, "radarr_search_movie", "radarr", "L2",
        "Search for a missing movie. Radarr may immediately grab a release.";
    SeriesAdd, "sonarr_add_series", "sonarr", "L2",
        "Add one standard series and monitor all episodes. The initial scan may import files. Automatic acquisition can follow.";
    MovieAdd, "radarr_add_movie", "radarr", "L2",
        "Add and monitor one movie. The initial scan may import files. Automatic acquisition can follow.";
    RequestMovie, "seerr_request_movie", "seerr", "L2",
        "Request one TMDb movie as the configured limited requester. A request can notify others and lead to acquisition.";
    RequestSeason, "seerr_request_season", "seerr", "L2",
        "Request one numbered season of a TMDb series as the limited requester. Acquisition and notifications may follow.";
    RequestApprove, "seerr_approve_request", "seerr", "L2",
        "Approve the entire pending Seerr request as the management actor. This can acquire content immediately using server defaults.";
    RequestDecline, "seerr_decline_request", "seerr", "L2",
        "Decline the entire pending Seerr request as the management actor. The requester may be notified.";
    SubtitleMovie, "bazarr_search_movie_subtitles", "bazarr", "L2",
        "Search subtitle providers for one Radarr movie ID. Can reindex files and consume provider quota. No download.";
    SubtitleEpisode, "bazarr_search_episode_subtitles", "bazarr", "L2",
        "Search subtitle providers for one Sonarr episode ID. Can reindex files and consume provider quota. No download.";
    CancelTranslation, "lingarr_cancel_translation", "lingarr", "L2",
        "Cancel one pending translation. A racing worker may finish, write a file or incur charges. A completed job can be relabeled cancelled.";
    ProbeMovie, "flodni_probe_movie", "flodni", "L2",
        "Read up to 1 MiB from one linked Radarr movie. Updates health evidence used by automatic repair.";
    ProbeEpisode, "flodni_probe_episode", "flodni", "L2",
        "Read up to 1 MiB from one linked Sonarr episode. Updates health evidence used by automatic repair.";
    ScrapeMovie, "flodni_scrape_movie", "flodni", "L2",
        "Contact trackers for one Radarr movie torrent. Health evidence can affect every file in that torrent.";
    ScrapeEpisode, "flodni_scrape_episode", "flodni", "L2",
        "Contact trackers for one Sonarr episode torrent. Health evidence can affect every episode in a pack.";
    PlexRefresh, "plex_refresh_metadata", "plex", "L2",
        "Refresh metadata for one Plex movie or episode. Checks local assets and can change metadata and artwork. Plex reports acceptance only.";
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Spec {
    pub op: Op,
    pub target: i64,
    pub param: Option<i64>,
}

// Evidence lives in memory for one check. Only a digest and bounded numeric
// scope survive in the journal. Dispatch receives only freshly resolved data.
pub(super) struct Prepared {
    pub scope: Vec<i64>,
    pub evidence: Value,
}

pub(super) struct Outcome {
    pub state: State,
    pub job: Option<i64>,
    pub job_started_at: Option<i64>,
    pub note: &'static str,
}

impl Outcome {
    pub fn new(state: State, note: &'static str) -> Self {
        Self {
            state,
            job: None,
            job_started_at: None,
            note,
        }
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Monitor {
    /// Local provider ID.
    #[schemars(range(min = 1))]
    target_id: i32,
    monitored: bool,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Target {
    /// Local provider ID. For adds use a TVDB series ID or TMDb movie ID.
    #[schemars(range(min = 1))]
    target_id: i32,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Season {
    /// Local Sonarr series ID.
    #[schemars(range(min = 1))]
    target_id: i32,
    /// Sonarr season number. Zero selects specials.
    #[schemars(range(min = 0))]
    season: i32,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct RequestSeason {
    /// TMDb TV ID.
    #[schemars(range(min = 1))]
    target_id: i32,
    /// Single ordinary season, excluding specials.
    #[schemars(range(min = 1))]
    season: i32,
}

impl Op {
    pub fn preparation_timeout(self) -> std::time::Duration {
        std::time::Duration::from_secs(match self {
            Self::ScrapeMovie | Self::ScrapeEpisode => 40,
            Self::ProbeMovie | Self::ProbeEpisode => 30,
            _ => 18,
        })
    }

    pub fn submission_timeout(self) -> std::time::Duration {
        std::time::Duration::from_secs(if matches!(self, Self::ProbeMovie | Self::ProbeEpisode) {
            85
        } else {
            15
        })
    }

    pub fn needs_readiness(self) -> bool {
        matches!(
            self,
            Self::PlexRefresh
                | Self::ProbeMovie
                | Self::ProbeEpisode
                | Self::SubtitleMovie
                | Self::SubtitleEpisode
                | Self::RequestMovie
                | Self::RequestSeason
                | Self::RequestApprove
                | Self::SeriesRefresh
                | Self::MovieRefresh
                | Self::EpisodeSearch
                | Self::SeasonSearch
                | Self::MovieSearch
                | Self::SeriesAdd
                | Self::MovieAdd
        )
    }
    pub fn read_back(self) -> bool {
        matches!(
            self,
            Self::CancelTranslation
                | Self::RequestMovie
                | Self::RequestSeason
                | Self::RequestApprove
                | Self::RequestDecline
                | Self::EpisodeMonitor
                | Self::SeriesMonitor
                | Self::MovieMonitor
                | Self::SeriesAdd
                | Self::MovieAdd
        )
    }

    pub fn register(self, server: &mut Actions) -> Result<()> {
        let schema = match self {
            Self::PlexRefresh => schema_for_input::<Target>(),

            Self::ProbeMovie | Self::ProbeEpisode | Self::ScrapeMovie | Self::ScrapeEpisode => {
                schema_for_input::<Target>()
            }

            Self::CancelTranslation => schema_for_input::<Target>(),

            Self::SubtitleMovie | Self::SubtitleEpisode => schema_for_input::<Target>(),

            Self::RequestSeason => schema_for_input::<RequestSeason>(),
            Self::RequestMovie | Self::RequestApprove | Self::RequestDecline => {
                schema_for_input::<Target>()
            }

            Self::EpisodeMonitor | Self::SeriesMonitor | Self::MovieMonitor => {
                schema_for_input::<Monitor>()
            }
            Self::SeasonSearch => schema_for_input::<Season>(),
            Self::EpisodeSearch
            | Self::MovieSearch
            | Self::SeriesAdd
            | Self::MovieAdd
            | Self::SeriesRefresh
            | Self::MovieRefresh => schema_for_input::<Target>(),
        }
        .map_err(|_| "invalid action schema")?;
        let attr = Tool::new(
            self.name(),
            format!(
                "Plan only. {} {}",
                self.impact(),
                match server.approval {
                    super::Approval::Local => "Requires separate local approval and execution.",
                    super::Approval::ChatGpt => "Review in ChatGPT before action_confirm_execute.",
                }
            ),
            schema,
        )
        .with_annotations(
            ToolAnnotations::new()
                .read_only(false)
                .destructive(false)
                .idempotent(false)
                .open_world(true),
        );
        server.operations.push(json!({"name":self.name(),"risk":self.risk(),"impact":self.impact(),"executable":true,"requires_local_approval":server.approval == super::Approval::Local}));
        server
            .tool_router
            .add_route(ToolRoute::<Actions>::new_dyn(attr, move |call| {
                Box::pin(async move {
                    let input = Value::Object(call.arguments.unwrap_or_default());
                    let result = match self.parse_spec(input) {
                        Ok(spec) => {
                            call.service
                                .apply(move |engine| async move { engine.propose(spec).await })
                                .await
                        }
                        Err(_) => super::invalid(),
                    };
                    Ok(result.into())
                })
            }));
        Ok(())
    }

    fn parse_spec(self, value: Value) -> Result<Spec> {
        let (id, param) = match self {
            Self::PlexRefresh => {
                let input: Target =
                    serde_json::from_value(value).map_err(|_| "invalid arguments")?;
                (input.target_id, None)
            }

            Self::ProbeMovie | Self::ProbeEpisode | Self::ScrapeMovie | Self::ScrapeEpisode => {
                let input: Target =
                    serde_json::from_value(value).map_err(|_| "invalid arguments")?;
                (input.target_id, None)
            }

            Self::CancelTranslation => {
                let input: Target =
                    serde_json::from_value(value).map_err(|_| "invalid arguments")?;
                (input.target_id, None)
            }

            Self::SubtitleMovie | Self::SubtitleEpisode => {
                let input: Target =
                    serde_json::from_value(value).map_err(|_| "invalid arguments")?;
                (input.target_id, None)
            }

            Self::RequestSeason => {
                let input: RequestSeason =
                    serde_json::from_value(value).map_err(|_| "invalid arguments")?;
                if input.season <= 0 {
                    return Err("invalid season number");
                }
                (input.target_id, Some(input.season.into()))
            }
            Self::RequestMovie | Self::RequestApprove | Self::RequestDecline => {
                let input: Target =
                    serde_json::from_value(value).map_err(|_| "invalid arguments")?;
                (input.target_id, None)
            }

            Self::SeasonSearch => {
                let input: Season =
                    serde_json::from_value(value).map_err(|_| "invalid arguments")?;
                if input.season < 0 {
                    return Err("invalid season number");
                }
                (input.target_id, Some(input.season.into()))
            }
            Self::EpisodeSearch
            | Self::MovieSearch
            | Self::SeriesAdd
            | Self::MovieAdd
            | Self::SeriesRefresh
            | Self::MovieRefresh => {
                let input: Target =
                    serde_json::from_value(value).map_err(|_| "invalid arguments")?;
                (input.target_id, None)
            }
            Self::EpisodeMonitor | Self::SeriesMonitor | Self::MovieMonitor => {
                let input: Monitor =
                    serde_json::from_value(value).map_err(|_| "invalid arguments")?;
                (input.target_id, Some(i64::from(input.monitored)))
            }
        };
        if id <= 0 {
            return Err("invalid target");
        }
        Ok(Spec {
            op: self,
            target: id.into(),
            param,
        })
    }
}

impl Spec {
    pub fn summary(self, scope: &[i64]) -> Result<Value> {
        match (self.op, scope) {
            (Op::PlexRefresh, [1, section]) if self.param.is_none() => Ok(json!({
                "media_type":"movie","rating_key":self.target,"section_id":section
            })),
            (Op::PlexRefresh, [4, section, parent, grandparent, season, episode])
                if self.param.is_none() =>
            {
                Ok(json!({
                    "media_type":"episode","rating_key":self.target,"section_id":section,
                    "parent_rating_key":parent,"grandparent_rating_key":grandparent,"season_number":season,"episode_number":episode
                }))
            }

            (Op::ProbeMovie | Op::ScrapeMovie, [tmdb, file, index]) if self.param.is_none() => {
                Ok(json!({
                  "radarr_id":self.target,"tmdb_id":tmdb,"file_id":file,"file_index":index
                }))
            }
            (Op::ProbeEpisode | Op::ScrapeEpisode, [series, season, episode, file, index])
                if self.param.is_none() =>
            {
                Ok(json!({
                   "sonarr_episode_id":self.target,"series_id":series,"season":season,"episode":episode,"file_id":file,"file_index":index
                }))
            }

            (Op::CancelTranslation, [media, kind, _, _, _, _])
                if self.param.is_none() && matches!(kind, 0 | 1) =>
            {
                Ok(json!({
                    "media_id":media, "media_type":if *kind==0{"movie"}else{"episode"},
                    "expected_status":"pending","job_type":"translation"
                }))
            }

            (Op::SubtitleMovie, [profile]) if self.param.is_none() => {
                Ok(json!({"radarr_id":self.target,"subtitle_profile_id":profile}))
            }
            (Op::SubtitleEpisode, [series, season, episode, profile]) if self.param.is_none() => {
                Ok(json!({
                    "sonarr_episode_id":self.target,"sonarr_series_id":series,"season":season,"episode":episode,"subtitle_profile_id":profile
                }))
            }

            (Op::RequestMovie, [tmdb, 0]) if self.param.is_none() && *tmdb == self.target => {
                Ok(json!({
                    "tmdb_id":tmdb, "media_type":"movie","limited_requester":true,"acquisition_risk":true,"is_4k":false
                }))
            }
            (Op::RequestSeason, [tmdb, season])
                if self.param == Some(*season) && *season > 0 && *tmdb == self.target =>
            {
                Ok(json!({
                    "tmdb_id":tmdb,"media_type":"tv","season":season,"limited_requester":true,"acquisition_risk":true,"is_4k":false
                }))
            }
            (
                Op::RequestApprove | Op::RequestDecline,
                [_requester, media, tmdb, kind, quality, seasons @ ..],
            ) if self.param.is_none() && matches!(quality, 0 | 1) && matches!(kind, 1 | 2) => {
                Ok(json!({
                    "media_id":media,"tmdb_id":tmdb,"media_type":if *kind==1{"movie"}else{"tv"},"is_4k":*quality==1,"seasons":seasons,
                    "entire_request":true,"acquisition_risk":self.op==Op::RequestApprove
                }))
            }

            (Op::EpisodeMonitor, [series, season, episode, prior])
                if matches!(self.param, Some(0 | 1)) =>
            {
                Ok(json!({
                    "series_id":series,"season":season,"episode":episode,
                    "previously_monitored":*prior==1,"monitored":self.param==Some(1),
                }))
            }
            (Op::SeriesMonitor | Op::MovieMonitor, [external, prior])
                if matches!(self.param, Some(0 | 1)) =>
            {
                Ok(json!({
                    "provider_id":external,"previously_monitored":*prior==1,"monitored":self.param==Some(1),
                }))
            }
            (Op::SeriesRefresh | Op::MovieRefresh, [external]) if self.param.is_none() => {
                Ok(json!({
                    "provider_id":external,"single_title":true,"requires_readiness":true
                }))
            }
            (Op::EpisodeSearch, [series, tvdb, season, episode, tvdb_episode])
                if self.param.is_none() =>
            {
                Ok(json!({
                    "series_id":series,"tvdb_series_id":tvdb,"season":season,"episode":episode,"tvdb_episode_id":tvdb_episode
                }))
            }
            (Op::SeasonSearch, [tvdb, season, episodes @ ..])
                if self.param == Some(*season) && (1..=100).contains(&episodes.len()) =>
            {
                Ok(json!({
                    "tvdb_series_id":tvdb,"season":season,"episode_ids":episodes
                }))
            }
            (Op::MovieSearch, [tmdb]) if self.param.is_none() => Ok(json!({"tmdb_id":tmdb})),
            (Op::MovieAdd | Op::SeriesAdd, [profile, root]) if self.param.is_none() => Ok(json!({
                "external_id_type":if self.op==Op::MovieAdd {"tmdb"}else{"tvdb"},
                "quality_profile_id":profile,"root_folder_id":root,"monitored":true,"search_on_add":false
            })),
            _ => Err("invalid approval scope"),
        }
    }

    pub async fn prepare(self, engine: &Engine) -> Result<Prepared> {
        match self.op {
            Op::PlexRefresh => super::plex::prepare(self, engine).await,
            Op::ProbeMovie | Op::ProbeEpisode | Op::ScrapeMovie | Op::ScrapeEpisode => {
                super::active::prepare(self, engine).await
            }
            Op::CancelTranslation => super::cancel::prepare(self, engine).await,
            Op::SubtitleMovie | Op::SubtitleEpisode => {
                super::subtitles::prepare(self, engine).await
            }
            Op::RequestMovie | Op::RequestSeason | Op::RequestApprove | Op::RequestDecline => {
                super::seerr::prepare(self, engine).await
            }
            Op::EpisodeSearch
            | Op::SeasonSearch
            | Op::MovieSearch
            | Op::SeriesAdd
            | Op::MovieAdd => super::acquire::prepare(self, engine).await,
            Op::EpisodeMonitor
            | Op::SeriesMonitor
            | Op::MovieMonitor
            | Op::SeriesRefresh
            | Op::MovieRefresh => super::arr::prepare(self, engine).await,
        }
    }
    pub async fn dispatch(self, engine: &Engine, fresh: Prepared) -> Result<Outcome> {
        match self.op {
            Op::PlexRefresh => super::plex::dispatch(self, engine, fresh).await,
            Op::ProbeMovie | Op::ProbeEpisode | Op::ScrapeMovie | Op::ScrapeEpisode => {
                super::active::dispatch(self, engine, fresh).await
            }
            Op::CancelTranslation => super::cancel::dispatch(self, engine, fresh).await,
            Op::SubtitleMovie | Op::SubtitleEpisode => {
                super::subtitles::dispatch(self, engine, fresh).await
            }
            Op::RequestMovie | Op::RequestSeason | Op::RequestApprove | Op::RequestDecline => {
                super::seerr::dispatch(self, engine, fresh).await
            }
            Op::EpisodeSearch
            | Op::SeasonSearch
            | Op::MovieSearch
            | Op::SeriesAdd
            | Op::MovieAdd => super::acquire::dispatch(self, engine, fresh).await,
            Op::EpisodeMonitor
            | Op::SeriesMonitor
            | Op::MovieMonitor
            | Op::SeriesRefresh
            | Op::MovieRefresh => super::arr::dispatch(self, engine, fresh).await,
        }
    }
    pub async fn verify(self, engine: &Engine, record: &Record) -> Result<Outcome> {
        match self.op {
            Op::PlexRefresh => super::plex::verify(self, engine, record).await,
            Op::ProbeMovie | Op::ProbeEpisode | Op::ScrapeMovie | Op::ScrapeEpisode => {
                super::active::verify(self, engine, record).await
            }
            Op::CancelTranslation => super::cancel::verify(self, engine, record).await,
            Op::SubtitleMovie | Op::SubtitleEpisode => {
                super::subtitles::verify(self, engine, record).await
            }
            Op::RequestMovie | Op::RequestSeason | Op::RequestApprove | Op::RequestDecline => {
                super::seerr::verify(self, engine, record).await
            }
            Op::EpisodeSearch
            | Op::SeasonSearch
            | Op::MovieSearch
            | Op::SeriesAdd
            | Op::MovieAdd => super::acquire::verify(self, engine, record).await,
            Op::EpisodeMonitor
            | Op::SeriesMonitor
            | Op::MovieMonitor
            | Op::SeriesRefresh
            | Op::MovieRefresh => super::arr::verify(self, engine, record).await,
        }
    }
}
