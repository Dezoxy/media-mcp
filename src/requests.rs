use std::num::NonZeroU16;

use serde_json::{Value, json};

use crate::{
    probe::Registry,
    safe::{choice, number, utc_date},
};

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "invalid_response";
const PAGE_SIZE: usize = 10;
const SEASON_LIMIT: usize = 20;

pub async fn seerr_status(registry: &Registry) -> Result<Value> {
    let response = registry.read("seerr", "/api/v1/request/count", &[]).await?;
    summarize_count(&response)
}

pub async fn seerr_requests(
    registry: &Registry,
    page: NonZeroU16,
    pending_only: bool,
    season_filter: Option<u16>,
) -> Result<Value> {
    let skip = (usize::from(page.get()) - 1) * PAGE_SIZE;
    let filter = if pending_only { "pending" } else { "all" };
    let response = registry
        .read(
            "seerr",
            "/api/v1/request",
            &[
                ("take", &PAGE_SIZE.to_string()),
                ("skip", &skip.to_string()),
                ("filter", filter),
                ("sort", "added"),
            ],
        )
        .await?;
    summarize_requests(&response, page, pending_only, season_filter)
}

fn summarize_count(response: &Value) -> Result<Value> {
    Ok(json!({
        "total": number(&response["total"]).ok_or(INVALID)?,
        "movie": number(&response["movie"]),
        "tv": number(&response["tv"]),
        "pending": number(&response["pending"]).ok_or(INVALID)?,
        "approved": number(&response["approved"]).ok_or(INVALID)?,
        "declined": number(&response["declined"]),
        // Both counters are subsets of the upstream approved count.
        "processing": number(&response["processing"]),
        "available": number(&response["available"]),
        "completed": number(&response["completed"]),
    }))
}

fn summarize_requests(
    response: &Value,
    page: NonZeroU16,
    pending_only: bool,
    season_filter: Option<u16>,
) -> Result<Value> {
    let page_info = &response["pageInfo"];
    let total = number(&page_info["results"]).ok_or(INVALID)?;
    let rows = response["results"].as_array().ok_or(INVALID)?;
    let page = u64::from(page.get());
    let page_size = PAGE_SIZE as u64;
    if page_info
        .get("page")
        .is_some_and(|value| number(value) != Some(page))
        || page_info
            .get("pageSize")
            .is_some_and(|value| number(value) != Some(page_size))
        || (!rows.is_empty() && total < (page - 1) * page_size + rows.len() as u64)
    {
        return Err(INVALID);
    }
    let items = rows
        .iter()
        .take(PAGE_SIZE)
        .map(|row| request_item(row, pending_only, season_filter))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!({
        "page": page, "total": total, "has_more": total > page * page_size,
        "pending_only": pending_only, "items": items,
    }))
}

fn request_item(row: &Value, pending_only: bool, season_filter: Option<u16>) -> Result<Value> {
    let request_id = positive_id(&row["id"]).ok_or(INVALID)?;
    let status = request_status(&row["status"]);
    if pending_only && status != Some("pending") {
        return Err(INVALID);
    }
    let media = &row["media"];
    let is_4k = row["is4k"].as_bool();
    let availability_standard = media_status(&media["status"]);
    let availability_4k = media_status(&media["status4k"]);
    let availability = is_4k.and_then(|is_4k| {
        if is_4k {
            availability_4k
        } else {
            availability_standard
        }
    });
    let seasons = match &row["seasons"] {
        Value::Array(seasons) => seasons.as_slice(),
        Value::Null => &[],
        _ => return Err(INVALID),
    };
    // Trace an arbitrary season, including one beyond the display limit.
    let included = seasons
        .iter()
        .filter(|s| season_filter.is_none_or(|n| number(&s["seasonNumber"]) == Some(n.into())));
    let season_count = included.clone().count();
    let season_rows: Vec<_> = included
        .take(SEASON_LIMIT)
        .map(|season| {
            json!({
                "season_number": number(&season["seasonNumber"]),
                "request_status": request_status(&season["status"]),
            })
        })
        .collect();
    Ok(json!({
        "request_id": request_id,
        "request_status": status,
        "media_type": choice(&row["type"], &["movie", "tv"])
            .or_else(|| choice(&media["mediaType"], &["movie", "tv"])),
        "tmdb_id": positive_id(&media["tmdbId"]),
        "tvdb_id": positive_id(&media["tvdbId"]),
        "is_4k": is_4k,
        "availability": availability,
        "availability_standard": availability_standard,
        "availability_4k": availability_4k,
        "created_at": utc_date(&row["createdAt"]),
        "updated_at": utc_date(&row["updatedAt"]),
        "seasons_total": seasons.len(),
        "seasons_truncated": season_count > season_rows.len(),
        "seasons": season_rows,
    }))
}

fn positive_id(value: &Value) -> Option<u64> {
    number(value).filter(|id| *id != 0)
}

fn request_status(value: &Value) -> Option<&'static str> {
    match number(value)? {
        1 => Some("pending"),
        2 => Some("approved"),
        3 => Some("declined"),
        4 => Some("failed"),
        5 => Some("completed"),
        _ => None,
    }
}

fn media_status(value: &Value) -> Option<&'static str> {
    match number(value)? {
        1 => Some("unknown"),
        2 => Some("pending"),
        3 => Some("processing"),
        4 => Some("partially_available"),
        5 => Some("available"),
        6 => Some("blocklisted"),
        7 => Some("deleted"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_keep_server_defined_states_and_drop_other_fields() {
        let response = json!({
            "total":21,"movie":11,"tv":10,"pending":6,"approved":7,"declined":2,
            "processing":3,"available":4,"completed":5,"user":"private-user",
        });
        assert_eq!(
            summarize_count(&response),
            Ok(json!({
                "total":21,"movie":11,"tv":10,"pending":6,"approved":7,"declined":2,
                "processing":3,"available":4,"completed":5,
            }))
        );
        assert_eq!(
            summarize_count(&json!({"total":0,"approved":0})),
            Err(INVALID)
        );
    }

    #[test]
    fn separates_request_status_from_the_requested_variant_availability() {
        let item = json!({
            "id":42,"type":"tv","status":2,"is4k":true,
            "media":{"mediaType":"tv","tmdbId":100,"tvdbId":101,"status":5,"status4k":4,
                     "downloadStatus":["private-download"],"externalServiceUrl":"https://private.example.test/"},
            "createdAt":"2026-03-26T14:00:00.001Z","updatedAt":"2026-03-28T15:00:00Z",
            "requestedBy":{"email":"private@example.test","username":"private-user","id":1},
            "modifiedBy":{"displayName":"private-display-name"},"profileName":"private-profile",
            "notes":"private-notes","seasons":[{"seasonNumber":0,"status":2,"path":"/secret/season"}],
        });
        let report = request_item(&item, false, None).unwrap();
        assert_eq!(report["request_id"], 42);
        assert_eq!(report["request_status"], "approved");
        assert_eq!(report["media_type"], "tv");
        assert_eq!(report["tmdb_id"], 100);
        assert_eq!(report["tvdb_id"], 101);
        assert_eq!(report["availability"], "partially_available");
        assert_eq!(report["availability_standard"], "available");
        assert_eq!(
            report["seasons"],
            json!([{"season_number":0,"request_status":"approved"}])
        );
        assert_eq!(report["created_at"], "2026-03-26T14:00:00.001Z");
        assert!(!report.to_string().contains("private"));
        assert!(!report.to_string().contains("/secret"));
        assert_eq!(request_item(&item, true, None), Err(INVALID));
    }

    #[test]
    fn bounds_requests_and_seasons_with_server_total_for_the_active_filter() {
        let season_rows = vec![json!({"seasonNumber":1,"status":1}); SEASON_LIMIT + 1];
        let rows = vec![json!({"id":9,"status":1,"seasons":season_rows}); PAGE_SIZE + 1];
        let response = json!({"pageInfo":{"page":2,"pageSize":10,"results":30},"results":rows});
        let page = NonZeroU16::new(2).unwrap();
        let report = summarize_requests(&response, page, true, None).unwrap();
        assert_eq!(report["items"].as_array().unwrap().len(), PAGE_SIZE);
        assert_eq!(report["pending_only"], true);
        assert_eq!(report["total"], 30);
        assert_eq!(report["has_more"], true);
        assert_eq!(report["items"][0]["seasons_total"], SEASON_LIMIT + 1);
        assert_eq!(report["items"][0]["seasons_truncated"], true);
        assert_eq!(
            report["items"][0]["seasons"].as_array().unwrap().len(),
            SEASON_LIMIT
        );
        assert_eq!(
            summarize_requests(&response, NonZeroU16::MIN, false, None),
            Err(INVALID)
        );
    }

    #[test]
    fn preserves_boolean_unknowns_and_safe_statuses_on_partial_media_rows() {
        let item = json!({
            "id":7,"status":5,"media":{"mediaType":"movie","status":6,"status4k":7},
            "updatedAt":"secret-date",
        });
        let report = request_item(&item, false, None).unwrap();
        assert_eq!(report["media_type"], "movie");
        assert_eq!(report["request_status"], "completed");
        assert_eq!(report["availability_standard"], "blocklisted");
        assert_eq!(report["availability_4k"], "deleted");
        assert!(report["availability"].is_null());
        assert!(report["updated_at"].is_null());
        assert_eq!(report["seasons"], json!([]));
    }
}
