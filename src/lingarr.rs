use std::num::NonZeroU16;

use serde_json::{Value, json};

use crate::{probe::Registry, safe::utc_date};

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "invalid_response";
const PAGE_SIZE: u64 = 10;

pub async fn lingarr_queue(registry: &Registry, page: NonZeroU16) -> Result<Value> {
    let response = registry
        .read(
            "lingarr",
            "/api/TranslationRequest/requests",
            &[
                ("orderBy", "CreatedAt"),
                // Lingarr 1.5.0 interprets true as newest first for CreatedAt.
                ("ascending", "true"),
                ("pageSize", &PAGE_SIZE.to_string()),
                ("pageNumber", &page.to_string()),
            ],
        )
        .await?;
    summarize_queue(&response, u64::from(page.get()))
}

fn summarize_queue(response: &Value, page: u64) -> Result<Value> {
    // Lingarr counts before selecting the page. A new job can arrive in between.
    let total = response["totalCount"].as_u64().ok_or(INVALID)?;
    let rows = response["items"].as_array().ok_or(INVALID)?;
    let count = rows.len() as u64;
    if response["pageNumber"].as_u64() != Some(page)
        || response["pageSize"].as_u64() != Some(PAGE_SIZE)
        || count > PAGE_SIZE
    {
        return Err(INVALID);
    }
    let items = rows.iter().map(queue_item).collect::<Result<Vec<_>>>()?;
    Ok(json!({
        "page": page,
        "page_size": PAGE_SIZE,
        "total": total,
        "has_more": total > page * PAGE_SIZE,
        "items": items,
    }))
}

fn queue_item(row: &Value) -> Result<Value> {
    let request_id = row["id"].as_u64().filter(|id| *id != 0).ok_or(INVALID)?;
    let status = match row["status"].as_str() {
        Some("Pending") => "pending",
        Some("InProgress") => "in_progress",
        Some("Completed") => "completed",
        Some("Failed") => "failed",
        Some("Cancelled") => "cancelled",
        Some("Interrupted") => "interrupted",
        _ => return Err(INVALID),
    };
    let media_type = match row["mediaType"].as_str() {
        Some("Movie") => Some("movie"),
        Some("Show") => Some("show"),
        Some("Season") => Some("season"),
        Some("Episode") => Some("episode"),
        _ => None,
    };
    let job_type = match row["jobType"].as_str() {
        Some("Translation") => Some("translation"),
        Some("Proofread") => Some("proofread"),
        _ => None,
    };
    Ok(json!({
        "request_id": request_id,
        "media_id": row["mediaId"].as_u64().filter(|id| *id != 0),
        "media_type": media_type,
        "job_type": job_type,
        "status": status,
        "created_at": utc_date(&row["createdAt"]),
        "updated_at": utc_date(&row["updatedAt"]),
        "completed_at": utc_date(&row["completedAt"]),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_jobs_inserted_after_the_count_query() {
        let response = json!({
            "pageNumber": 1, "pageSize": 10, "totalCount": 0,
            "items": [{"id": 13, "status": "Pending"}]
        });
        let page = summarize_queue(&response, 1).unwrap();
        assert_eq!(page["total"], 0);
        assert_eq!(page["items"][0]["request_id"], 13);
    }
}
