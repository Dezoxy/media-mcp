use crate::{Media, alerts, monitoring};
use rmcp::{
    handler::server::wrapper::Parameters, model::CallToolResult, schemars, tool, tool_router,
};

fn default_window() -> u8 {
    30
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct LogWindow {
    /// An allowlisted Compose service. Queries only logs indexed by Loki.
    service: monitoring::LogService,
    /// Last 5, 30 (default) or 60 minutes.
    #[serde(default = "default_window")]
    #[schemars(extend("enum" = [5,30,60]))]
    window_minutes: u8,
}

#[tool_router(router = monitoring_tools, vis = "pub(crate)")]
impl Media {
    #[tool(
        description = "Check Grafana health and read access to data sources, dashboards (first 100) and rule groups without exposing names or URLs.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn grafana_overview(&self) -> CallToolResult {
        self.run(self.registry.grafana_overview()).await
    }

    #[tool(
        description = "Count visible Grafana rules by state and health without exposing labels, annotations or rule expressions.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn grafana_alerts(&self) -> CallToolResult {
        self.run(async {
            let response = self
                .registry
                .read("grafana", crate::probe::GRAFANA_RULES, &[])
                .await?;
            alerts::grafana(&response)
        })
        .await
    }

    #[tool(
        description = "Count active Prometheus scrape targets by health. A successful scrape does not establish application health.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn prometheus_targets(&self) -> CallToolResult {
        self.run(async {
            let response = self
                .registry
                .read("prometheus", "/api/v1/targets", &[("state", "active")])
                .await?;
            alerts::targets(&response)
        })
        .await
    }

    #[tool(
        description = "Count local Prometheus alert instances by state and severity. Firing watchdogs are a subset of firing alerts. Counts cover local rule evaluation. Use Grafana Cloud for Cloud rules, notification delivery and silences.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn prometheus_alerts(&self) -> CallToolResult {
        self.run(async {
            let response = self
                .registry
                .read("prometheus", "/api/v1/alerts", &[])
                .await?;
            alerts::prometheus(&response)
        })
        .await
    }

    #[tool(
        description = "Report estimated Flodni read timeouts and confirmed playback stalls over 30 minutes, oldest current read and cache usage in bytes. Missing samples stay unknown.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn prometheus_media_health(&self) -> CallToolResult {
        self.run(monitoring::media_health(&self.registry)).await
    }

    #[tool(
        description = "Count Loki lines and case-insensitive matches for error, timeout, fatal or panic. Matches are hints only. Returns no log text. Missing samples stay unknown.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn loki_media_summary(&self, Parameters(input): Parameters<LogWindow>) -> CallToolResult {
        self.run(monitoring::log_counts(
            &self.registry,
            input.service,
            input.window_minutes,
        ))
        .await
    }

    #[tool(
        description = "Count Alertmanager alerts by state. Active watchdogs are a subset of active alerts. Severity totals include suppressed alerts. No annotations or contact details.",
        annotations(read_only_hint = true, destructive_hint = false)
    )]
    async fn alertmanager_status(&self) -> CallToolResult {
        self.run(async {
            let response = self
                .registry
                .read("alertmanager", "/api/v2/alerts", &[])
                .await?;
            alerts::alertmanager(&response)
        })
        .await
    }
}
