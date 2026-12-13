//! An explicit listener with its own credentials, tool routes and configuration.
mod advisory;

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

pub(super) async fn serve() -> Result<()> {
    reject_mixed_config(true)?;
    let path = env::var_os("MEDIA_MCP_ACTIONS_CONFIG")
        .map(PathBuf::from)
        .ok_or("missing action config")?;
    let contents = crate::config::read_regular(&path, 64 * 1024, "could not read action config")?;
    let settings: Settings = toml::from_str(&contents).map_err(|_| "invalid action config")?;
    let mut server = Actions {
        operations: Vec::new(),
        tool_router: Actions::tool_router(),
    };
    let mut seen = BTreeSet::new();
    for name in &settings.allow {
        if !seen.insert(name) {
            return Err("duplicate operation");
        }
        advisory::register(&mut server, name)?;
    }
    crate::http::serve_actions(server).await
}

#[derive(Clone)]
pub(crate) struct Actions {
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
