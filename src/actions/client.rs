use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use reqwest::{
    Client, Method,
    header::{CONTENT_TYPE, HeaderValue},
};
use serde::Deserialize;
use serde_json::Value;

use super::Result;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProviderSettings {
    url: String,
    api_key_file: PathBuf,
    quality_profile_id: Option<i32>,
    root_folder_id: Option<i32>,
}

// Never log this object, its requests, or upstream errors.
pub(super) struct Provider {
    pub url: String,
    pub token: String,
    client: Client,
    defaults: Option<(i64, i64)>,
}

impl Provider {
    pub fn defaults(&self) -> Result<(i64, i64)> {
        self.defaults
            .ok_or("provider has no configured add defaults")
    }

    pub fn new(base: &Path, config: ProviderSettings, adds: bool) -> Result<Self> {
        let defaults = match (adds, config.quality_profile_id, config.root_folder_id) {
            (false, None, None) => None,
            (true, Some(quality), Some(root)) if quality > 0 && root > 0 => {
                Some((quality.into(), root.into()))
            }
            _ => return Err("positive profile and root IDs are required only for add operations"),
        };
        crate::config::validate_origin(&config.url)?;
        let token = crate::config::read_token(&base.join(config.api_key_file))?;
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|_| "action HTTP client unavailable")?;
        Ok(Self {
            url: config.url.trim_end_matches('/').to_owned(),
            token,
            client,
            defaults,
        })
    }

    pub async fn get(&self, path: &str, query: &[(&str, String)]) -> Result<Value> {
        let (status, data) = self.send(Method::GET, path, query, None).await?;
        if status != 200 || data.is_null() {
            return Err("unavailable provider evidence");
        }
        Ok(data)
    }

    // Only the typed provider adapters supply routes and bodies.
    pub async fn request(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<reqwest::Response> {
        let mut key = HeaderValue::from_str(&self.token).map_err(|_| "invalid credential")?;
        key.set_sensitive(true);
        let mut url = reqwest::Url::parse(&format!("{}{path}", self.url))
            .map_err(|_| "invalid provider route")?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let mut request = self.client.request(method, url).header("X-Api-Key", key);
        if let Some(value) = body {
            let bytes = serde_json::to_vec(value).map_err(|_| "invalid provider request")?;
            if bytes.len() > 64 * 1024 {
                return Err("provider request too large");
            }
            request = request.header(CONTENT_TYPE, "application/json").body(bytes);
        }
        request.send().await.map_err(|_| "provider unavailable")
    }

    pub async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<(u16, Value)> {
        const LIMIT: usize = 2 * 1024 * 1024;
        let mut response = self.request(method, path, query, body).await?;
        let status = response.status().as_u16();
        if !response.status().is_success() {
            return Ok((status, Value::Null));
        }
        if response
            .content_length()
            .is_some_and(|size| size > LIMIT as u64)
        {
            return Err("provider response too large");
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "incomplete provider response")?
        {
            if bytes.len() + chunk.len() > LIMIT {
                return Err("provider response too large");
            }
            bytes.extend_from_slice(&chunk);
        }
        let data = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).map_err(|_| "invalid provider response")?
        };
        Ok((status, data))
    }
}
