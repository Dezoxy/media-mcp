#![forbid(unsafe_code)]
mod flodni;
mod http;

use flodni::Flodni;
use rmcp::{
    ServerHandler, ServiceExt,
    handler::server::router::tool::ToolRouter,
    model::{CallToolResult, Implementation, ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router,
    transport::stdio,
};
use serde_json::{Value, json};
use std::{env, process::ExitCode, sync::Arc};
use tokio::sync::Semaphore;

const APP_VERSION: &str = match option_env!("APP_VERSION") {
    Some(version) => version,
    None => "dev",
};

#[derive(Clone)]
struct Media {
    upstream: Flodni,
    slots: Arc<Semaphore>,
    tool_router: ToolRouter<Self>,
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Media {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new(env!("CARGO_PKG_NAME"), APP_VERSION))
    }
}

#[tool_router]
impl Media {
    async fn run(
        &self,
        request: impl Future<Output = Result<Value, &'static str>>,
    ) -> CallToolResult {
        let Ok(_permit) = self.slots.try_acquire() else {
            return CallToolResult::structured_error(json!({"error":"diagnostics busy"}));
        };
        match request.await {
            Ok(data) => CallToolResult::structured(data),
            Err(message) => CallToolResult::structured_error(json!({"error":message})),
        }
    }

    #[tool(
        description = "Summarize Flodni health, startup, mount and invalid stubs.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn flodni_status(&self) -> CallToolResult {
        self.run(self.upstream.status()).await
    }

    #[tool(
        description = "Count open sessions, confirmed playback and issues in the last 25 closed sessions.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn flodni_sessions(&self) -> CallToolResult {
        self.run(self.upstream.sessions()).await
    }

    #[tool(
        description = "Run a full metadata audit and count library inconsistencies. Can be expensive. Does not test playback.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn flodni_library_audit(&self) -> CallToolResult {
        self.run(self.upstream.audit()).await
    }

    #[tool(
        description = "Summarize recorded torrent failures. No active probes. Failures alone do not prove a dead swarm.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn flodni_torrent_health(&self) -> CallToolResult {
        self.run(self.upstream.torrent_health()).await
    }
}

async fn serve() -> Result<(), &'static str> {
    let mut args = env::args_os().skip(1);
    let http = match (args.next(), args.next()) {
        (None, None) => false,
        (Some(mode), None) if mode == "--http" => true,
        (Some(mode), None) if mode == "--version" => {
            println!("{APP_VERSION}");
            return Ok(());
        }
        _ => return Err("usage: media-mcp [--http|--version]"),
    };
    let url = env::var("FLODNI_URL").map_err(|_| "set FLODNI_URL")?;
    let token =
        env::var("FLODNI_TOKEN").map_err(|_| "set FLODNI_TOKEN to a dedicated read token")?;
    let server = Media {
        upstream: Flodni::new(&url, &token)?,
        slots: Arc::new(Semaphore::new(4)),
        tool_router: Media::tool_router(),
    };
    if http {
        return http::serve(server, &token).await;
    }
    server
        .serve(stdio())
        .await
        .map_err(|_| "MCP initialization failed")?
        .waiting()
        .await
        .map_err(|_| "MCP task failed")?;
    Ok(())
}

#[tokio::main(worker_threads = 2)]
async fn main() -> ExitCode {
    match serve().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("media-mcp: {message}");
            ExitCode::FAILURE
        }
    }
}
