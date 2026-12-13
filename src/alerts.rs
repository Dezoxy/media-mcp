use serde_json::{Value, json};

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "invalid_response";

pub fn grafana(response: &Value) -> Result<Value> {
    let groups = successful_data(response)?["groups"]
        .as_array()
        .ok_or(INVALID)?;
    let mut total = 0;
    let mut inactive = 0;
    let mut pending = 0;
    let mut firing = 0;
    let mut recovering = 0;
    let mut unknown = 0;
    let mut unhealthy = 0;
    let mut health_unknown = 0;
    for group in groups {
        let rules = group["rules"].as_array().ok_or(INVALID)?;
        total += rules.len();
        for rule in rules {
            if !rule.is_object() {
                return Err(INVALID);
            }
            match rule["state"].as_str() {
                Some("inactive" | "normal") => inactive += 1,
                Some("pending") => pending += 1,
                Some("firing" | "alerting") => firing += 1,
                Some("recovering") => recovering += 1,
                _ => unknown += 1,
            }
            match rule["health"].as_str() {
                Some("ok") => (),
                Some("error" | "nodata") => unhealthy += 1,
                _ => health_unknown += 1,
            }
        }
    }
    Ok(json!({
        "groups": groups.len(), "total": total, "inactive": inactive, "pending": pending,
        "firing": firing, "recovering": recovering, "unknown": unknown,
        "unhealthy": unhealthy, "health_unknown": health_unknown,
    }))
}

pub fn targets(response: &Value) -> Result<Value> {
    let targets = successful_data(response)?["activeTargets"]
        .as_array()
        .ok_or(INVALID)?;
    let mut up = 0;
    let mut down = 0;
    let mut unknown = 0;
    for target in targets {
        if !target.is_object() {
            return Err(INVALID);
        }
        match target["health"].as_str() {
            Some("up") => up += 1,
            Some("down") => down += 1,
            _ => unknown += 1,
        }
    }
    Ok(json!({"total": targets.len(), "up": up, "down": down, "unknown": unknown}))
}

pub fn alertmanager(response: &Value) -> Result<Value> {
    let alerts = response.as_array().ok_or(INVALID)?;
    let mut active = 0;
    let mut active_watchdogs = 0;
    let mut suppressed = 0;
    let mut unprocessed = 0;
    let mut unknown = 0;
    let mut critical = 0;
    let mut warning = 0;
    for alert in alerts {
        if !alert.is_object() {
            return Err(INVALID);
        }
        match alert["status"]["state"].as_str() {
            Some("active") => {
                active += 1;
                if alert["labels"]["alertname"] == "Watchdog" {
                    active_watchdogs += 1;
                }
            }
            Some("suppressed") => suppressed += 1,
            Some("unprocessed") => unprocessed += 1,
            _ => unknown += 1,
        }
        match alert["labels"]["severity"].as_str() {
            Some("critical") => critical += 1,
            Some("warning") => warning += 1,
            _ => (),
        }
    }
    Ok(json!({
        "total": alerts.len(), "active": active, "active_watchdogs": active_watchdogs,
        "suppressed": suppressed, "unprocessed": unprocessed,
        "unknown": unknown, "critical": critical, "warning": warning,
    }))
}

fn successful_data(response: &Value) -> Result<&Value> {
    if response["status"] == "success" && response["data"].is_object() {
        Ok(&response["data"])
    } else {
        Err(INVALID)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grafana_counts_rule_states_and_health_independently() {
        let response = json!({"status":"success","data":{"groups":[{
            "name":"private group","rules":[
                {"state":"inactive","health":"ok"},
                {"state":"normal","health":"ok"},
                {"state":"pending","health":"error"},
            ],
        },{
            "rules":[
                {"state":"firing","health":"nodata","name":"private rule"},
                {"state":"alerting","health":"ok"},
                {"state":"recovering","health":"ok"},
                {"state":"private state","health":"private detail"},
                {},
            ],
        }]}});
        assert_eq!(
            grafana(&response),
            Ok(json!({
                "groups":2,"total":8,"inactive":2,"pending":1,"firing":2,"recovering":1,"unknown":2,
                "unhealthy":2,"health_unknown":2,
            }))
        );
    }

    #[test]
    fn prometheus_counts_active_targets_and_ignores_dropped_targets() {
        let response = json!({"status":"success","data":{
            "activeTargets":[
                {"health":"up","scrapeUrl":"https://private.example.test/"},
                {"health":"down","lastError":"private error"},
                {"health":"unknown"},
                {"health":"private state"},
            ],
            "droppedTargets":[{"health":"up"}],
        }});
        assert_eq!(
            targets(&response),
            Ok(json!({"total":4,"up":1,"down":1,"unknown":2}))
        );
    }

    #[test]
    fn alertmanager_severity_counts_include_suppressed_alerts() {
        let response = json!([
            {"status":{"state":"active"},"labels":{"severity":"critical","job":"private job"}},
            {"status":{"state":"active"},"labels":{"alertname":"Watchdog"}},
            {"status":{"state":"suppressed"},"labels":{"severity":"critical","alertname":"Watchdog"}},
            {"status":{"state":"unprocessed"},"labels":{"severity":"warning"}},
            {"status":{"state":"private state"},"annotations":{"description":"private text"}},
        ]);
        assert_eq!(
            alertmanager(&response),
            Ok(json!({
                "total":5,"active":2,"active_watchdogs":1,"suppressed":1,"unprocessed":1,
                "unknown":1,"critical":2,"warning":1,
            }))
        );
    }

    #[test]
    fn empty_successful_lists_are_distinct_from_malformed_envelopes() {
        assert_eq!(
            grafana(&json!({"status":"success","data":{"groups":[]}})).unwrap()["total"],
            0
        );
        assert_eq!(
            targets(&json!({"status":"success","data":{"activeTargets":[]}})).unwrap()["total"],
            0
        );
        assert_eq!(alertmanager(&json!([])).unwrap()["total"], 0);
        assert_eq!(
            grafana(&json!({"status":"error","error":"private error"})),
            Err(INVALID)
        );
        assert_eq!(
            grafana(&json!({"status":"success","data":{"groups":[{}]}})),
            Err(INVALID)
        );
        assert_eq!(
            targets(&json!({"status":"success","data":{"activeTargets":[null]}})),
            Err(INVALID)
        );
        assert_eq!(
            alertmanager(&json!({"error":"private error"})),
            Err(INVALID)
        );
    }
}
