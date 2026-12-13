//! An explicit listener with its own credentials, tool routes and configuration.
mod acquire;
mod active;
mod advisory;
mod arr;
mod cancel;
mod client;
mod engine;
mod followup;
mod journal;
mod local;
mod operation;
mod plex;
mod readiness;
mod seerr;
mod subtitles;

use engine::Engine;
use operation::{Op, Spec};
use std::{collections::BTreeMap, path::Path, sync::Arc};

use rmcp::{
    ServerHandler,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{CallToolResult, Implementation, ServerCapabilities, ServerConfig},
    schemars, tool, tool_handler, tool_router,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeSet, env, path::PathBuf};

type Result<T, E = &'static str> = std::result::Result<T, E>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    #[serde(default)]
    allow: Vec<String>,
    state_dir: Option<PathBuf>,
    readiness_file: Option<PathBuf>,
    #[serde(default)]
    providers: BTreeMap<String, client::ProviderSettings>,
}

pub(super) fn reject_mixed_config(actions: bool) -> Result<()> {
    let conflict = env::vars_os().any(|(key, _)| {
        let Some(key) = key.to_str() else {
            return false;
        };
        if actions {
            matches!(
                key,
                "MEDIA_MCP_CONFIG" | "MEDIA_MCP_BIND" | "MEDIA_MCP_HTTP_TOKEN"
            ) || crate::probe::SERVICES.iter().any(|service| {
                let prefix = service.replace('-', "_").to_ascii_uppercase();
                key.strip_prefix(&prefix)
                    .is_some_and(|suffix| matches!(suffix, "_TOKEN" | "_TOKEN_FILE" | "_URL"))
            })
        } else {
            key.starts_with("MEDIA_MCP_ACTIONS_")
        }
    });
    if conflict {
        return Err("keep diagnostics and action settings separate");
    }
    Ok(())
}

fn load() -> Result<(PathBuf, Settings, String)> {
    let path = env::var_os("MEDIA_MCP_ACTIONS_CONFIG")
        .map(PathBuf::from)
        .ok_or("missing action config")?;
    let contents = crate::config::read_regular(&path, 64 * 1024, "could not read action config")?;
    let settings: Settings = toml::from_str(&contents).map_err(|_| "invalid action config")?;
    Ok((
        path.parent().unwrap_or(Path::new(".")).to_owned(),
        settings,
        contents,
    ))
}

pub(super) fn local_review(id: &str, resolve: bool) -> Result<()> {
    reject_mixed_config(true)?;
    local::review(id, resolve)
}

pub(super) async fn serve() -> Result<()> {
    reject_mixed_config(true)?;
    let (base, settings, contents) = load()?;
    let mut server = Actions {
        engine: None,
        operations: Vec::new(),
        tool_router: Actions::tool_router(),
    };
    let mut seen = BTreeSet::new();
    let mut enabled = Vec::new();
    for name in &settings.allow {
        if !seen.insert(name) {
            return Err("duplicate operation");
        }
        if let Some(op) = Op::parse(name) {
            op.register(&mut server)?;
            enabled.push(op);
        } else {
            advisory::register(&mut server, name)?;
        }
    }
    if !enabled.is_empty() {
        server.engine = Some(Engine::open(&base, settings, &contents, enabled)?);
        server.tool_router += Actions::lifecycle();
    } else if !settings.providers.is_empty() {
        return Err("unnecessary provider credentials");
    }
    crate::http::serve_actions(server).await
}

#[derive(Clone)]
pub(crate) struct Actions {
    engine: Option<Arc<Engine>>,
    operations: Vec<Value>,
    tool_router: ToolRouter<Self>,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}

fn invalid() -> CallToolResult {
    CallToolResult::structured_error(json!({"error":"invalid arguments"}))
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Actions {
    async fn call_tool(
        &self,
        request: rmcp::model::CallToolRequestParams,
        context: rmcp::service::RequestContext<rmcp::RoleServer>,
    ) -> std::result::Result<rmcp::model::CallToolResponse, rmcp::ErrorData> {
        use rmcp::{handler::server::tool::ToolCallContext, model::CallToolResponse};
        let call = ToolCallContext::new(self, request, context);
        // Unknown tool names and SDK validation errors can echo attacker input.
        match self.tool_router.call(call).await {
            Ok(CallToolResponse::Complete(result)) if result.structured_content.is_some() => {
                Ok(result.into())
            }
            Ok(_) => Ok(invalid().into()),
            Err(_) => Err(rmcp::ErrorData::invalid_params(
                "invalid action request",
                None,
            )),
        }
    }

    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions("Owner actions. Advisory tools never grant permission or change a provider. Approval is unavailable over MCP.")
            .with_server_info(Implementation::new("media-mcp-actions", crate::APP_VERSION))
    }
}

#[tool_router]
impl Actions {
    #[tool(
        description = "List operations enabled on this owner instance and their risks.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn action_catalogue(&self, Parameters(_): Parameters<Empty>) -> CallToolResult {
        CallToolResult::structured(json!({"operations":self.operations}))
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct PlanId {
    /// Exact ID from a local action plan.
    #[schemars(regex(pattern = "^[0-9a-f]{32}$"))]
    plan_id: String,
}

impl Actions {
    pub(crate) fn tokens(&self) -> impl Iterator<Item = &str> {
        self.engine.iter().flat_map(|engine| engine.tokens())
    }

    async fn apply<F, Fut>(&self, call: F) -> CallToolResult
    where
        F: FnOnce(Arc<Engine>) -> Fut + Send + 'static,
        Fut: Future<Output = Result<Value>> + Send + 'static,
    {
        let run = async {
            let engine = self.engine.clone().ok_or("execution disabled")?;
            let permit = engine
                .slots
                .clone()
                .try_acquire_owned()
                .map_err(|_| "action service busy")?;
            engine.admit()?;
            // A dropped HTTP response must not strand a claimed plan. The
            // bounded task keeps its capacity permit until the journal update.
            tokio::spawn(async move {
                let _permit = permit;
                call(engine).await
            })
            .await
            .map_err(|_| "action task interrupted")?
        };
        match run.await {
            Ok(value) => CallToolResult::structured(value),
            Err(error) => CallToolResult::structured_error(json!({"error":error})),
        }
    }
}

#[tool_router(router=lifecycle)]
impl Actions {
    #[tool(
        description = "Read aggregate counts of recent transitions, unresolved plans and durable quota usage in the private owner journal. No targets or provider calls.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn action_summary(&self, Parameters(_): Parameters<Empty>) -> CallToolResult {
        self.apply(|engine| async move { engine.summary().await })
            .await
    }

    #[tool(
        description = "Review the next safe step for an existing plan and independent checks to run on the separate diagnostic connection. No approvals, dispatch or provider reads. Never infer repair or repeat an uncertain action.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn action_follow_up(&self, Parameters(input): Parameters<PlanId>) -> CallToolResult {
        self.apply(move |engine| async move { engine.follow_up(input.plan_id).await })
            .await
    }

    #[tool(
        description = "Look up the private journal state of a plan. Does not contact a provider.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            open_world_hint = false
        )
    )]
    async fn action_status(&self, Parameters(input): Parameters<PlanId>) -> CallToolResult {
        self.apply(move |engine| async move { engine.status(input.plan_id).await })
            .await
    }

    #[tool(
        description = "Submit one locally approved, unexpired action once. May change a provider or start acquisition. Never retry after an uncertain outcome.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    async fn action_execute(&self, Parameters(input): Parameters<PlanId>) -> CallToolResult {
        self.apply(move |engine| async move { engine.execute(input.plan_id).await })
            .await
    }

    #[tool(
        description = "Check provider evidence once and record an observed outcome. Never resubmit the action.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn action_verify(&self, Parameters(input): Parameters<PlanId>) -> CallToolResult {
        self.apply(move |engine| async move { engine.verify(input.plan_id).await })
            .await
    }
}
