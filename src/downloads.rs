use std::{collections::BTreeMap, num::NonZeroU16};

use jiff::Timestamp;
use serde_json::{Value, json};

use crate::{
    arr::{self, App, List},
    probe::Registry,
    safe::{choice, number, utc_date},
};

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "invalid_response";
const PAGE_SIZE: usize = 10;

pub async fn prowlarr_status(registry: &Registry) -> Result<Value> {
    let (status, health) = tokio::join!(
        registry.read("prowlarr", "/api/v1/indexerstatus", &[]),
        registry.read("prowlarr", "/api/v1/health", &[]),
    );
    summarize_prowlarr_status(&status?, &health?, Timestamp::now())
}

pub async fn prowlarr_history(registry: &Registry, page: NonZeroU16) -> Result<Value> {
    let response = registry
        .read(
            "prowlarr",
            "/api/v1/history",
            &[
                ("page", &page.to_string()),
                ("pageSize", &PAGE_SIZE.to_string()),
                ("sortKey", "date"),
                ("sortDirection", "descending"),
            ],
        )
        .await?;
    summarize_prowlarr_history(&response, page)
}

pub async fn ncore_list_status(registry: &Registry) -> Result<Value> {
    let (healthy, response) = registry.read_health("ncore-list").await?;
    let now = Timestamp::now().as_nanosecond() as f64 / 1_000_000_000.0;
    summarize_ncore(&response, healthy, now)
}

pub async fn cloud_bridge_status(registry: &Registry) -> Result<Value> {
    let (health, sonarr, radarr) = tokio::join!(
        registry.read("cloud-bridge", "/health", &[]),
        cloud_queue(registry, "sonarr", App::Sonarr),
        cloud_queue(registry, "radarr", App::Radarr),
    );
    let health = match health {
        Ok(body) if body == "ok" => "ok",
        Err("disabled") => "disabled",
        _ => "unavailable",
    };
    let partial =
        health != "ok" || sonarr["status"] == "unavailable" || radarr["status"] == "unavailable";
    Ok(json!({
        "health": health, "partial": partial, "attribution": "unverified",
        "queues": {"sonarr": sonarr, "radarr": radarr},
    }))
}

fn summarize_prowlarr_status(status: &Value, health: &Value, now: Timestamp) -> Result<Value> {
    let statuses = status.as_array().ok_or(INVALID)?;
    let health = health.as_array().ok_or(INVALID)?;
    let mut disabled_now = 0;
    let mut blocked = Vec::new();
    let mut past_failures = 0;
    let mut unknown_status_timestamps = 0;
    for row in statuses {
        if !row.is_object() {
            return Err(INVALID);
        }
        let until = timestamp(&row["disabledTill"]);
        let failure = timestamp(&row["mostRecentFailure"]);
        if until.is_some_and(|until| until > now) {
            disabled_now += 1;
            if blocked.len() < PAGE_SIZE {
                blocked.push(json!({
                    "indexer_id": number(&row["indexerId"]),
                    "disabled_until": utc_date(&row["disabledTill"]),
                    "last_failure": utc_date(&row["mostRecentFailure"]),
                }));
            }
        } else if (until.is_some() || row["disabledTill"].is_null())
            && failure.is_some_and(|failure| failure <= now)
        {
            past_failures += 1;
        } else {
            unknown_status_timestamps += 1;
        }
    }
    let mut health_counts = [0; 5];
    for row in health {
        if !row.is_object() {
            return Err(INVALID);
        }
        let index = match row["type"].as_str() {
            Some("ok") => 0,
            Some("notice") => 1,
            Some("warning") => 2,
            Some("error") => 3,
            _ => 4,
        };
        health_counts[index] += 1;
    }
    // Prowlarr returns blocked indexers here, rather than a full inventory.
    Ok(json!({
        "status_rows": statuses.len(),
        "disabled_now": disabled_now,
        "blocked": blocked,
        "blocked_truncated": disabled_now > blocked.len(),
        "past_failures": past_failures,
        "unknown_status_timestamps": unknown_status_timestamps,
        "health": {
            "total": health.len(), "ok": health_counts[0], "notice": health_counts[1],
            "warning": health_counts[2], "error": health_counts[3], "unknown": health_counts[4],
        },
    }))
}

fn timestamp(value: &Value) -> Option<Timestamp> {
    utc_date(value)?.parse().ok()
}

fn summarize_prowlarr_history(response: &Value, page: NonZeroU16) -> Result<Value> {
    const EVENTS: &[&str] = &[
        "unknown",
        "releaseGrabbed",
        "indexerQuery",
        "indexerRss",
        "indexerAuth",
        "indexerInfo",
    ];
    let page = u64::from(page.get());
    let page_size = PAGE_SIZE as u64;
    let records = response["records"].as_array().ok_or(INVALID)?;
    let total = number(&response["totalRecords"]).ok_or(INVALID)?;
    if number(&response["page"]) != Some(page)
        || number(&response["pageSize"]) != Some(page_size)
        || (!records.is_empty() && total < (page - 1) * page_size + records.len() as u64)
    {
        return Err(INVALID);
    }
    let items = records
        .iter()
        .take(PAGE_SIZE)
        .map(|row| {
            if !row.is_object() {
                return Err(INVALID);
            }
            let data = &row["data"];
            Ok(json!({
                "history_id": number(&row["id"]),
                "indexer_id": number(&row["indexerId"]),
                "event_type": choice(&row["eventType"], EVENTS),
                "date": utc_date(&row["date"]),
                "successful": row["successful"].as_bool(),
                "duration_ms": number(&data["ElapsedTime"]).or_else(|| number(&data["elapsedTime"])),
            }))
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({"page": page, "total": total, "has_more": page * page_size < total, "items": items}))
}

fn summarize_ncore(response: &Value, healthy: bool, now: f64) -> Result<Value> {
    let movies = response["movies"].as_u64().ok_or(INVALID)?;
    let last_success = response["last_success"]
        .as_f64()
        .filter(|value| value.is_finite() && *value >= 0.0)
        .ok_or(INVALID)?;
    let age = (last_success > 0.0 && last_success <= now).then_some(now - last_success);
    Ok(json!({
        "healthy": healthy, "movies": movies, "last_success": last_success,
        "last_success_age_seconds": age,
    }))
}

async fn cloud_queue(registry: &Registry, service: &'static str, app: App) -> Value {
    if !registry.enabled(service) {
        return json!({"status": "disabled"});
    }
    match arr::page(registry, app, List::Queue, NonZeroU16::MIN).await {
        Ok(page) => summarize_queue(&page),
        Err(_) => json!({"status": "unavailable"}),
    }
}

fn summarize_queue(page: &Value) -> Value {
    let Some(rows) = page["items"].as_array() else {
        return json!({"status": "unavailable"});
    };
    if rows.is_empty() && number(&page["total"]) != Some(0) {
        return json!({"status":"unavailable"});
    }
    let counts = |key| {
        let mut counts = BTreeMap::new();
        for row in rows.iter().take(PAGE_SIZE) {
            // These values come from the queue's enum and static reason projections.
            if let Some(value) = row[key].as_str() {
                *counts.entry(value).or_insert(0_u32) += 1;
            }
        }
        counts
    };
    json!({
        "status": if rows.is_empty() { "empty" } else { "ok" },
        "total": number(&page["total"]),
        "sampled": rows.len().min(PAGE_SIZE),
        "has_more": page["has_more"].as_bool(),
        "status_counts": counts("status"),
        "reason_counts": counts("reason"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_separates_active_cooldowns_from_expired_or_uncertain_evidence() {
        let now = "2026-01-03T08:00:00Z".parse().unwrap();
        let status = json!([
            {"disabledTill":"2026-01-03T08:00:00.001Z","mostRecentFailure":"2026-01-02T08:00:00Z"},
            {"disabledTill":"2026-01-03T08:00:00Z","mostRecentFailure":"2026-01-02T08:00:00Z"},
            {"disabledTill":"not-a-date","mostRecentFailure":"2026-01-02T08:00:00Z"},
            {"mostRecentFailure":"2026-01-04T08:00:00Z"},
        ]);
        let health = json!([
            {"type":"warning", "message":"private-health-message", "source":"private-host"},
            {"type":"error", "wikiUrl":"https://private.example.test/"},
            {"type":"private-type"},
        ]);
        let report = summarize_prowlarr_status(&status, &health, now).unwrap();
        assert_eq!(report["status_rows"], 4);
        assert_eq!(report["disabled_now"], 1);
        assert_eq!(report["past_failures"], 1);
        assert_eq!(report["unknown_status_timestamps"], 2);
        assert_eq!(
            report["health"],
            json!({
                "total":3,"ok":0,"notice":0,"warning":1,"error":1,"unknown":1,
            })
        );
        assert!(!report.to_string().contains("private"));
    }

    #[test]
    fn no_status_rows_or_health_findings_are_reported_as_empty_counts() {
        let now = "2026-04-02T08:00:00Z".parse().unwrap();
        let report = summarize_prowlarr_status(&json!([]), &json!([]), now).unwrap();
        assert_eq!(report["status_rows"], 0);
        assert_eq!(report["disabled_now"], 0);
        assert_eq!(report["health"]["total"], 0);
        assert_eq!(
            summarize_prowlarr_status(&json!({}), &json!([]), now),
            Err(INVALID)
        );
    }

    #[test]
    fn history_exposes_only_ids_times_event_outcomes_and_paginated_counts() {
        let rows = vec![
            json!({
                "id":7,"indexerId":3,"eventType":"indexerQuery","successful":false,
                "date":"2026-04-02T08:00:00Z","downloadId":"secret-download-id",
                "data":{
                    "ElapsedTime":"301","Query":"secret query","Host":"secret-host",
                    "GrabTitle":"secret title","Url":"https://secret-host.example.test/",
                },
            });
            PAGE_SIZE + 1
        ];
        let response = json!({"page":2,"pageSize":10,"totalRecords":30,"records":rows});
        let page = NonZeroU16::new(2).unwrap();
        let report = summarize_prowlarr_history(&response, page).unwrap();
        assert_eq!(report["page"], 2);
        assert_eq!(report["total"], 30);
        assert_eq!(report["has_more"], true);
        assert_eq!(report["items"].as_array().unwrap().len(), PAGE_SIZE);
        assert_eq!(
            report["items"][0],
            json!({
                "history_id":7,"indexer_id":3,"event_type":"indexerQuery","successful":false,
                "date":"2026-04-02T08:00:00Z","duration_ms":301,
            })
        );
        assert!(!report.to_string().contains("secret"));
        assert_eq!(
            summarize_prowlarr_history(&response, NonZeroU16::MIN),
            Err(INVALID)
        );
    }

    #[test]
    fn ncore_uses_health_response_and_ages_real_success_timestamps() {
        let stale = json!({"movies":5, "last_success":123.5,"error":"secret"});
        let report = summarize_ncore(&stale, false, 150.0).unwrap();
        assert_eq!(report["healthy"], false);
        assert_eq!(report["movies"], 5);
        assert_eq!(report["last_success_age_seconds"], 26.5);
        assert!(!report.to_string().contains("secret"));
        for timestamp in [0, 151] {
            let report =
                summarize_ncore(&json!({"movies":0,"last_success":timestamp}), false, 150.0)
                    .unwrap();
            assert!(report["last_success_age_seconds"].is_null());
        }
        assert_eq!(
            summarize_ncore(&json!({"movies":0,"last_success":"unknown"}), true, 150.0),
            Err(INVALID)
        );
    }

    #[test]
    fn cloud_queue_evidence_distinguishes_empty_from_unavailable() {
        let page = json!({"total":15,"has_more":true,"items":[
            {"status":"completed","reason":"import_blocked","title":"secret title"},
            {"status":"completed","reason":"awaiting_import"},
            {"status":"failed","reason":"download_failed"},
        ]});
        let report = summarize_queue(&page);
        assert_eq!(report["status"], "ok");
        assert_eq!(report["sampled"], 3);
        assert_eq!(report["status_counts"], json!({"completed":2,"failed":1}));
        assert_eq!(report["reason_counts"]["import_blocked"], 1);
        assert_eq!(report["has_more"], true);
        assert!(!report.to_string().contains("secret"));
        assert_eq!(
            summarize_queue(&json!({"total":0,"items":[]}))["status"],
            "empty"
        );
        assert_eq!(summarize_queue(&json!({}))["status"], "unavailable");
        assert_eq!(
            summarize_queue(&json!({"total":4,"items":[]}))["status"],
            "unavailable"
        );
    }
}
