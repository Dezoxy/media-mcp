//! An explicit listener with its own credentials, tool routes and configuration.
mod acquire;
mod active;
mod advisory;
mod arr;
mod cancel;
mod client;
mod download;
mod engine;
mod followup;
mod guarded;
mod journal;
mod local;
mod operation;
mod plex;
mod plex_high;
mod plex_targets;
mod readiness;
mod restricted;
mod seerr;
mod subtitles;
mod translation;
mod wizarr;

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

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Approval {
    #[default]
    Local,
    ChatGpt,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    #[serde(default)]
    approval: Approval,
    #[serde(default)]
    allow: Vec<String>,
    // Existing installations already list the entire preview catalogue in allow.
    // Replacing the binary alone must not grant new write permissions.
    #[serde(default)]
    execute_l3: Vec<String>,
    state_dir: Option<PathBuf>,
    readiness_file: Option<PathBuf>,
    #[serde(default)]
    providers: BTreeMap<String, client::ProviderSettings>,
}

impl Settings {
    fn routes(&self) -> Result<Vec<(&str, Option<Op>)>> {
        let mut selected = BTreeSet::new();
        for name in &self.execute_l3 {
            if !selected.insert(name) || !Op::parse(name).is_some_and(|op| op.risk() == "L3") {
                return Err("invalid high-risk execution selection");
            }
        }
        let mut seen = BTreeSet::new();
        let mut routes = Vec::new();
        for name in &self.allow {
            if !seen.insert(name) {
                return Err("duplicate operation");
            }
            let operation = Op::parse(name).filter(|op| op.risk() != "L3" || selected.remove(name));
            routes.push((name.as_str(), operation));
        }
        if !selected.is_empty() {
            return Err("high-risk execution requires an allowed operation");
        }
        Ok(routes)
    }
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
        approval: settings.approval,
        operations: Vec::new(),
        tool_router: Actions::tool_router(),
    };
    let automatic_links = settings
        .providers
        .get("recovery")
        .and_then(|provider| provider.automatic_links)
        .unwrap_or(false);
    let mut enabled = Vec::new();
    for (name, operation) in settings.routes()? {
        if let Some(op) = operation {
            op.register(&mut server, automatic_links)?;
            enabled.push(op);
        } else {
            advisory::register(&mut server, name)?;
        }
    }
    if !enabled.is_empty() {
        server.engine = Some(Engine::open(&base, settings, &contents, enabled)?);
        server.tool_router += Actions::lifecycle();
        server.tool_router += match server.approval {
            Approval::Local => Actions::local_execution(),
            Approval::ChatGpt => Actions::chat_execution(),
        };
    } else if !settings.providers.is_empty() {
        return Err("unnecessary provider credentials");
    }
    crate::http::serve_actions(server).await
}

#[derive(Clone)]
pub(crate) struct Actions {
    approval: Approval,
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
            .with_instructions(if self.approval == Approval::ChatGpt && self.engine.is_some() {
                "Owner actions. Show the exact pending review to the owner. Use action_confirm_execute only for an owner-requested exact change. Connector permissions may allow both steps without a click. Never retry. Advisory tools never grant permission or change a provider."
            } else {
                "Owner actions. Advisory tools never grant permission or change a provider. Approval is unavailable over MCP."
            })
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
    /// Exact ID from an action plan.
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

#[derive(Deserialize, serde::Serialize, schemars::JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
struct Review {
    operation: String,
    target_id: i64,
    scope: Value,
    risk: String,
    impact: String,
    expires_at: i64,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Confirmation {
    #[schemars(regex(pattern = "^[0-9a-f]{32}$"))]
    plan_id: String,
    /// Exact review from the pending plan. Display all fields before confirmation.
    review: Review,
}

#[tool_router(router=chat_execution)]
impl Actions {
    #[tool(
        description = "Confirm and execute this exact change once. May change a provider or start acquisition. Use only for an owner-requested change with this exact review. Never retry.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    async fn action_confirm_execute(
        &self,
        Parameters(input): Parameters<Confirmation>,
    ) -> CallToolResult {
        self.apply(
            move |engine| async move { engine.execute(input.plan_id, Some(input.review)).await },
        )
        .await
    }
}

#[tool_router(router=local_execution)]
impl Actions {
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
        self.apply(move |engine| async move { engine.execute(input.plan_id, None).await })
            .await
    }
}

#[cfg(test)]
mod policy_tests {
    use super::*;

    #[test]
    fn upgrading_preserves_preview_permissions() {
        let settings: Settings = toml::from_str(
            r#"allow = ["plex_refresh_metadata", "plex_stop_session", "media_delete_item"]"#,
        )
        .unwrap();
        let routes = settings.routes().unwrap();
        assert_eq!(routes[0].1, Some(Op::PlexRefresh));
        assert!(routes[1].1.is_none() && routes[2].1.is_none());
    }

    #[test]
    fn reject_unknown_duplicate_unlisted_or_lower_risk_opt_ins() {
        for selected in [
            r#"["unknown"]"#,
            r#"["plex_refresh_metadata"]"#,
            r#"["plex_stop_session"]"#,
            r#"["media_delete_item","media_delete_item"]"#,
        ] {
            let config = format!(
                "allow = [\"media_delete_item\", \"plex_refresh_metadata\"]\nexecute_l3 = {selected}"
            );
            let settings: Settings = toml::from_str(&config).unwrap();
            assert!(settings.routes().is_err());
        }
    }
}
