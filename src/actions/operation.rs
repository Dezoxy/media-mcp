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
    pub note: &'static str,
}

impl Outcome {
    pub fn new(state: State, note: &'static str) -> Self {
        Self {
            state,
            job: None,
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
    /// Local provider ID.
    #[schemars(range(min = 1))]
    target_id: i32,
}

impl Op {
    pub fn needs_readiness(self) -> bool {
        matches!(self, Self::SeriesRefresh | Self::MovieRefresh)
    }
    pub fn read_back(self) -> bool {
        matches!(
            self,
            Self::EpisodeMonitor | Self::SeriesMonitor | Self::MovieMonitor
        )
    }

    pub fn register(self, server: &mut Actions) -> Result<()> {
        let schema = match self {
            Self::EpisodeMonitor | Self::SeriesMonitor | Self::MovieMonitor => {
                schema_for_input::<Monitor>()
            }
            Self::SeriesRefresh | Self::MovieRefresh => schema_for_input::<Target>(),
        }
        .map_err(|_| "invalid action schema")?;
        let attr = Tool::new(
            self.name(),
            format!(
                "Plan only. {} Requires separate local approval and execution.",
                self.impact()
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
        server.operations.push(json!({"name":self.name(),"risk":self.risk(),"impact":self.impact(),"executable":true,"requires_local_approval":true}));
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
            Self::SeriesRefresh | Self::MovieRefresh => {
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
            _ => Err("invalid approval scope"),
        }
    }

    pub async fn prepare(self, engine: &Engine) -> Result<Prepared> {
        match self.op {
            Op::EpisodeMonitor
            | Op::SeriesMonitor
            | Op::MovieMonitor
            | Op::SeriesRefresh
            | Op::MovieRefresh => super::arr::prepare(self, engine).await,
        }
    }
    pub async fn dispatch(self, engine: &Engine, fresh: Prepared) -> Result<Outcome> {
        match self.op {
            Op::EpisodeMonitor
            | Op::SeriesMonitor
            | Op::MovieMonitor
            | Op::SeriesRefresh
            | Op::MovieRefresh => super::arr::dispatch(self, engine, fresh).await,
        }
    }
    pub async fn verify(self, engine: &Engine, record: &Record) -> Result<Outcome> {
        match self.op {
            Op::EpisodeMonitor
            | Op::SeriesMonitor
            | Op::MovieMonitor
            | Op::SeriesRefresh
            | Op::MovieRefresh => super::arr::verify(self, engine, record).await,
        }
    }
}
