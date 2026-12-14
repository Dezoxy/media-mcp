use crate::{
    alerts,
    metrics::{Source, count, number, sample, unsigned, vector},
    probe::{CLOUD_PROMETHEUS_QUERY, Registry},
};
use rmcp::schemars;
use serde::Serialize;
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "invalid_response";
// Allow two-minute Exportarr scrapes and time for ingestion. Keep target
// identity bounded to the labels retained by the remote-write allowlist.
const CLOUD_TARGETS: &str = r#"count_values("health", min by (job, app, probe) (
  up{instance="pilot", job=~"node|cadvisor|alloy|flodni|flaresolverr|cloudflared|exportarr|blackbox"}
  and (time() - timestamp(up{instance="pilot"}) < 180)
))"#;
const CLOUD_ALERTS: &str = r#"count by (alertstate, severity) (GRAFANA_ALERTS{macmini_pilot="true", alertstate=~"firing|pending"} == 1)"#;
const HOST_FRESH: &str =
    r#"max(present_over_time(node_boot_time_seconds{instance="pilot",job="node"}[2m]))"#;

pub async fn prometheus_targets(registry: &Registry) -> Result<Value> {
    if let Some(cloud) = registry.cloud_prometheus() {
        let response = registry
            .read(
                "prometheus",
                CLOUD_PROMETHEUS_QUERY,
                &[("query", CLOUD_TARGETS)],
            )
            .await?;
        return cloud_targets(&response, cloud.expected_targets);
    }
    let response = registry
        .read("prometheus", "/api/v1/targets", &[("state", "active")])
        .await?;
    alerts::targets(&response)
}

fn cloud_targets(response: &Value, total: u64) -> Result<Value> {
    let mut up = None;
    let mut down = None;
    for row in vector(response)? {
        let counter = match row["metric"]["health"].as_str() {
            Some("1") => &mut up,
            Some("0") => &mut down,
            _ => return Err(INVALID),
        };
        if counter.replace(unsigned(number(row)?)?).is_some() {
            return Err(INVALID);
        }
    }
    let (up, down) = (up.unwrap_or_default(), down.unwrap_or_default());
    let unknown = total.checked_sub(up + down).ok_or(INVALID)?;
    Ok(json!({ "total": total, "up": up, "down": down, "unknown": unknown }))
}

pub async fn prometheus_alerts(registry: &Registry) -> Result<Value> {
    if registry.cloud_prometheus().is_some() {
        let (response, fresh) = tokio::join!(
            registry.read(
                "prometheus",
                CLOUD_PROMETHEUS_QUERY,
                &[("query", CLOUD_ALERTS)]
            ),
            sample(registry, Source::Prometheus, HOST_FRESH)
        );
        return cloud_alerts(&response?, fresh? == Some(1.0));
    }
    let response = registry.read("prometheus", "/api/v1/alerts", &[]).await?;
    alerts::prometheus(&response)
}

fn cloud_alerts(response: &Value, host_metrics_fresh: bool) -> Result<Value> {
    let mut firing = 0u64;
    let mut pending = 0u64;
    let mut critical = 0u64;
    let mut warning = 0u64;
    let rows = vector(response)?;
    if rows.is_empty() && !host_metrics_fresh {
        return Err("no_data");
    }
    let mut groups = std::collections::BTreeSet::new();
    for row in rows {
        let count = unsigned(number(row)?)?;
        let labels = row["metric"].as_object().ok_or(INVALID)?;
        let alertstate = labels.get("alertstate").and_then(Value::as_str);
        let severity = labels
            .get("severity")
            .map(|value| value.as_str().ok_or(INVALID))
            .transpose()?;
        if !groups.insert((alertstate, severity)) {
            return Err(INVALID);
        }
        let state = match alertstate {
            Some("firing") => &mut firing,
            Some("pending") => &mut pending,
            _ => return Err(INVALID),
        };
        *state = state.checked_add(count).ok_or(INVALID)?;
        let severity = match severity {
            Some("critical") => &mut critical,
            Some("warning") => &mut warning,
            _ => continue,
        };
        *severity = severity.checked_add(count).ok_or(INVALID)?;
    }
    let total = firing.checked_add(pending).ok_or(INVALID)?;
    Ok(json!({
        "total": total, "firing": firing, "pending": pending,
        "firing_watchdogs": null, "critical": critical, "warning": warning,
        "source": "grafana_cloud", "host_metrics_fresh": host_metrics_fresh,
    }))
}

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
    let queries = if registry.cloud_prometheus().is_some() {
        [
            r#"sum(increase(flodni_fuse_read_timeouts_total{job="flodni",instance="pilot"}[30m]))"#,
            r#"sum(increase(flodni_read_stalls_total{job="flodni",instance="pilot",confirmed="true"}[30m]))"#,
            r#"max(flodni_fuse_oldest_in_flight_read_seconds{job="flodni",instance="pilot"})"#,
            r#"sum(flodni_warmup_cache_bytes{job="flodni",instance="pilot"})"#,
            r#"sum(flodni_warmup_cache_quota_bytes{job="flodni",instance="pilot"})"#,
        ]
    } else {
        [
            "sum(increase(flodni_fuse_read_timeouts_total[30m]))",
            r#"sum(increase(flodni_read_stalls_total{confirmed="true"}[30m]))"#,
            "max(flodni_fuse_oldest_in_flight_read_seconds)",
            "sum(flodni_warmup_cache_bytes)",
            "sum(flodni_warmup_cache_quota_bytes)",
        ]
    };
    let (timeouts, stalls, oldest, used, quota) = tokio::join!(
        prom(queries[0]),
        prom(queries[1]),
        prom(queries[2]),
        prom(queries[3]),
        prom(queries[4]),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn result(rows: Value) -> Value {
        json!({"status":"success","data":{"resultType":"vector","result":rows}})
    }

    #[test]
    fn cloud_targets_count_absent_targets_as_unknown() {
        assert_eq!(
            cloud_targets(&result(json!([])), 22),
            Ok(json!({"total":22,"up":0,"down":0,"unknown":22}))
        );
        let up = json!({"metric":{"health":"1"},"value":[1,"10"]});
        let down = json!({"metric":{"health":"0"},"value":[1,"1"]});
        assert_eq!(
            cloud_targets(&result(json!([up, down])), 22),
            Ok(json!({"total":22,"up":10,"down":1,"unknown":11}))
        );
        assert_eq!(cloud_targets(&result(json!([up, down])), 9), Err(INVALID));
        assert_eq!(cloud_targets(&result(json!([up, up])), 22), Err(INVALID));
        let other = json!({"metric":{"health":"2"},"value":[1,"1"]});
        assert_eq!(cloud_targets(&result(json!([other])), 22), Err(INVALID));
    }

    #[test]
    fn cloud_alerts_keep_host_freshness_separate_from_cloud_state() {
        let empty = result(json!([]));
        assert_eq!(cloud_alerts(&empty, false), Err("no_data"));
        assert_eq!(
            cloud_alerts(&empty, true),
            Ok(json!({
                "total":0,"firing":0,"pending":0,"firing_watchdogs":null,
                "critical":0,"warning":0,"source":"grafana_cloud","host_metrics_fresh":true
            }))
        );
        let two = result(json!([
            {"metric":{"severity":"critical","alertstate":"firing","alertname":"private"},"value":[1,"2"]},
            {"metric":{"severity":"warning","alertstate":"pending"},"value":[1,"1"]},
        ]));
        assert_eq!(
            cloud_alerts(&two, false),
            Ok(json!({
                "total":3,"firing":2,"pending":1,"firing_watchdogs":null,"critical":2,
                "warning":1,"source":"grafana_cloud","host_metrics_fresh":false,
            }))
        );
        assert_eq!(
            cloud_alerts(&result(json!([{"metric":{},"value":[1,"1"]}])), true),
            Err(INVALID)
        );
    }
}
