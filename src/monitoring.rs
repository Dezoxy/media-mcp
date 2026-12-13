use crate::{
    metrics::{Source, count, sample},
    probe::Registry,
};
use rmcp::schemars;
use serde::Serialize;
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, &'static str>;

// Each input is independent. A failed or empty query must never become
// zero, particularly for read timeouts and cache capacity.
fn summary<T: Serialize, const N: usize>(rows: [(&str, Result<Option<T>>); N]) -> Value {
    let mut report = json!({});
    let mut no_data = vec![];
    let mut unavailable = vec![];
    for (field, value) in rows {
        match &value {
            Ok(Some(_)) => (),
            Ok(None) => no_data.push(field),
            Err(_) => unavailable.push(field),
        }
        report[field] = json!(value.ok().flatten());
    }
    report["partial"] = json!(!no_data.is_empty() || !unavailable.is_empty());
    report["no_data"] = json!(no_data);
    report["unavailable"] = json!(unavailable);
    report
}

pub async fn media_health(registry: &Registry) -> Result<Value> {
    let prom = |query| sample(registry, Source::Prometheus, query);
    let (timeouts, stalls, oldest, used, quota) = tokio::join!(
        prom("sum(increase(flodni_fuse_read_timeouts_total[30m]))"),
        prom(r#"sum(increase(flodni_read_stalls_total{confirmed="true"}[30m]))"#),
        prom("max(flodni_fuse_oldest_in_flight_read_seconds)"),
        prom("sum(flodni_warmup_cache_bytes)"),
        prom("sum(flodni_warmup_cache_quota_bytes)"),
    );
    Ok(summary([
        ("timeouts_30m", timeouts),
        ("confirmed_stalls_30m", stalls),
        ("oldest_read_seconds", oldest),
        ("cache_used_bytes", used),
        ("cache_quota_bytes", quota),
    ]))
}

#[derive(Clone, Copy, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum LogService {
    Flodni,
    Plex,
    Tautulli,
    Sonarr,
    Radarr,
    Prowlarr,
    Bazarr,
    CloudBridge,
    NcoreList,
    Seerr,
    Lingarr,
    Kometa,
    Wizarr,
}
impl LogService {
    fn name(self) -> &'static str {
        match self {
            Self::Flodni => "flodni",
            Self::Plex => "plex",
            Self::Tautulli => "tautulli",
            Self::Sonarr => "sonarr",
            Self::Radarr => "radarr",
            Self::Prowlarr => "prowlarr",
            Self::Bazarr => "bazarr",
            Self::CloudBridge => "cloud-bridge",
            Self::NcoreList => "ncore-list",
            Self::Seerr => "seerr",
            Self::Lingarr => "lingarr",
            Self::Kometa => "kometa",
            Self::Wizarr => "wizarr",
        }
    }
}

pub async fn log_counts(registry: &Registry, service: LogService, minutes: u8) -> Result<Value> {
    if !matches!(minutes, 5 | 30 | 60) {
        return Err("invalid_window");
    }
    let service = service.name();
    let selector = format!(r#"{{compose_service="{service}"}}"#);
    let lines = format!("sum(count_over_time({selector}[{minutes}m]))");
    // A filtered Loki vector can be empty even when logs exist. Supply
    // zero only if the same unfiltered window has an observation.
    let matches = format!(
        r#"sum(count_over_time({selector} |~ "(?i)error|timeout|fatal|panic" [{minutes}m])) or on() ({lines} * 0)"#
    );
    let (total, pattern) = tokio::join!(
        sample(registry, Source::Loki, &lines),
        sample(registry, Source::Loki, &matches),
    );
    let mut report = summary([("lines", count(total)), ("pattern_matches", count(pattern))]);
    report["service"] = json!(service);
    report["window_minutes"] = json!(minutes);
    Ok(report)
}
