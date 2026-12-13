use serde_json::{Value, json};

use crate::probe::Registry;

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "invalid_response";

pub async fn status(registry: &Registry) -> Result<Value> {
    let response = registry.read("wizarr", "/api/status", &[]).await?;
    Ok(json!({
        "users": response["users"].as_u64().ok_or(INVALID)?,
        "invites": response["invites"].as_u64().ok_or(INVALID)?,
        "pending": response["pending"].as_u64().ok_or(INVALID)?,
        "expired": response["expired"].as_u64().ok_or(INVALID)?,
    }))
}
