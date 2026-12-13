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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Op {
    EpisodeMonitor,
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

impl Op {
    pub fn parse(name: &str) -> Option<Self> {
        [Self::EpisodeMonitor]
            .into_iter()
            .find(|op| op.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::EpisodeMonitor => "sonarr_set_episode_monitored",
        }
    }
    pub fn provider(self) -> &'static str {
        match self {
            Self::EpisodeMonitor => "sonarr",
        }
    }
    pub fn risk(self) -> &'static str {
        match self {
            Self::EpisodeMonitor => "L1",
        }
    }
    pub fn impact(self) -> &'static str {
        match self {
            Self::EpisodeMonitor => {
                "Change one episode's automatic acquisition eligibility. The parent series and existing files stay unchanged."
            }
        }
    }

    pub fn register(self, server: &mut Actions) -> Result<()> {
        let schema = match self {
            Self::EpisodeMonitor => schema_for_input::<Monitor>(),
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
            Self::EpisodeMonitor => {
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
            _ => Err("invalid approval scope"),
        }
    }

    pub async fn prepare(self, engine: &Engine) -> Result<Prepared> {
        match self.op {
            Op::EpisodeMonitor => super::arr::prepare(self, engine).await,
        }
    }
    pub async fn dispatch(self, engine: &Engine, fresh: Prepared) -> Result<Outcome> {
        match self.op {
            Op::EpisodeMonitor => super::arr::dispatch(self, engine, fresh).await,
        }
    }
    pub async fn verify(self, engine: &Engine, record: &Record) -> Result<Outcome> {
        match self.op {
            Op::EpisodeMonitor => super::arr::verify(self, engine, record).await,
        }
    }
}
