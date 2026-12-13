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
    invitation_origin: Option<String>,
    requester_id: Option<i32>,
    quality_profile_id: Option<i32>,
    root_folder_id: Option<i32>,
}

// Never log this object, its requests, or upstream errors.
pub(super) struct Provider {
    pub url: String,
    pub token: String,
    pub invitation_origin: Option<String>,
    client: Client,
    service: String,
    requester: Option<i64>,
    management: bool,
    defaults: Option<(i64, i64)>,
}

impl Provider {
    pub fn defaults(&self) -> Result<(i64, i64)> {
        self.defaults
            .ok_or("provider has no configured add defaults")
    }

    pub fn requester(&self) -> Result<i64> {
        self.requester.ok_or("limited requester required")
    }

    pub fn new(
        base: &Path,
        config: ProviderSettings,
        service: &str,
        allowed: &[super::Op],
    ) -> Result<Self> {
        use super::Op;
        let adds = allowed
            .iter()
            .any(|op| op.provider() == service && matches!(op, Op::MovieAdd | Op::SeriesAdd));
        let create = service == "seerr"
            && allowed
                .iter()
                .any(|op| matches!(op, Op::RequestMovie | Op::RequestSeason));
        let management = service == "seerr"
            && allowed
                .iter()
                .any(|op| matches!(op, Op::RequestApprove | Op::RequestDecline));
        let requester = match (create, config.requester_id) {
            (true, Some(id)) if id > 1 => Some(i64::from(id)),
            (false, None) => None,
            _ => return Err("configure a limited Seerr requester only when creating requests"),
        };
        let defaults = match (adds, config.quality_profile_id, config.root_folder_id) {
            (false, None, None) => None,
            (true, Some(quality), Some(root)) if quality > 0 && root > 0 => {
                Some((quality.into(), root.into()))
            }
            _ => return Err("positive profile and root IDs are required only for add operations"),
        };
        crate::config::validate_origin(&config.url)?;
        let invitation_origin = match (
            service == "wizarr" && allowed.contains(&Op::WizCreate),
            config.invitation_origin,
        ) {
            (true, Some(origin)) if origin.starts_with("https://") => {
                crate::config::validate_origin(&origin)?;
                Some(origin.trim_end_matches('/').to_owned())
            }
            (false, None) => None,
            _ => return Err("configure HTTPS invitation origin only for invitation creation"),
        };
        if service == "recovery"
            && reqwest::Url::parse(&config.url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                .as_deref()
                != Some("127.0.0.1")
        {
            return Err("recovery requires IPv4 loopback");
        }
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
            invitation_origin,
            client,
            defaults,
            service: service.to_owned(),
            requester,
            management,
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
        if self.service == "seerr" {
            return Err("explicit Seerr actor required");
        }
        self.build(method, path, query, body)?
            .send()
            .await
            .map_err(|_| "provider unavailable")
    }

    pub async fn seerr(
        &self,
        actor: i64,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<(u16, Value)> {
        if self.service != "seerr"
            || !(self.requester == Some(actor) || (actor == 1 && self.management))
        {
            return Err("unauthorized Seerr actor");
        }
        let response = self
            .build(method, path, &[], body)?
            .header("X-API-User", actor.to_string())
            .send()
            .await
            .map_err(|_| "Seerr unavailable")?;
        Self::decode(response, false).await
    }

    fn build(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<reqwest::RequestBuilder> {
        let mut key = HeaderValue::from_str(&self.token).map_err(|_| "invalid credential")?;
        key.set_sensitive(true);
        let mut url = reqwest::Url::parse(&format!("{}{path}", self.url))
            .map_err(|_| "invalid provider route")?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let request = self.client.request(method, url);
        let mut request = if self.service == "flodni" {
            let request = request.bearer_auth(&self.token);
            match path {
                "/api/library/list" | "/api/torrents/health" => {
                    request.timeout(Duration::from_secs(15))
                }
                "/api/library/probe" | "/api/library/file-action/repair" => {
                    request.timeout(Duration::from_secs(80))
                }
                _ => request,
            }
        } else if self.service == "plex" {
            request
                .header("X-Plex-Token", key)
                .header("Accept", "application/json")
        } else {
            let request = request.header("X-Api-Key", key);
            let request = if self.service == "recovery" {
                request.timeout(Duration::from_secs(12))
            } else if self.service == "bazarr" && path.ends_with("/guarded") {
                request.timeout(Duration::from_secs(65))
            } else {
                request
            };
            if self.service == "lingarr"
                && matches!(
                    path,
                    "/api/GuardedTranslation/start" | "/api/GuardedTranslation/retry"
                )
            {
                request.timeout(Duration::from_secs(80))
            } else {
                request
            }
        };
        if let Some(value) = body {
            let bytes = serde_json::to_vec(value).map_err(|_| "invalid provider request")?;
            if bytes.len() > 64 * 1024 {
                return Err("provider request too large");
            }
            request = request.header(CONTENT_TYPE, "application/json").body(bytes);
        }
        Ok(request)
    }

    pub async fn send(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
    ) -> Result<(u16, Value)> {
        let bulk = self.service == "flodni"
            && matches!(path, "/api/library/list" | "/api/torrents/health");
        Self::decode(self.request(method, path, query, body).await?, bulk).await
    }

    async fn decode(mut response: reqwest::Response, bulk: bool) -> Result<(u16, Value)> {
        let limit: usize = if bulk {
            32 * 1024 * 1024
        } else {
            2 * 1024 * 1024
        };
        let status = response.status().as_u16();
        if !response.status().is_success() {
            return Ok((status, Value::Null));
        }
        if response
            .content_length()
            .is_some_and(|size| size > limit as u64)
        {
            return Err("provider response too large");
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "incomplete provider response")?
        {
            if bytes.len() + chunk.len() > limit {
                return Err("provider response too large");
            }
            bytes.extend_from_slice(&chunk);
        }
        let data = if bytes.is_empty() {
            Value::Null
        } else if bulk {
            tokio::task::spawn_blocking(move || serde_json::from_slice(&bytes))
                .await
                .map_err(|_| "provider decoding failed")?
                .map_err(|_| "invalid provider response")?
        } else {
            serde_json::from_slice(&bytes).map_err(|_| "invalid provider response")?
        };
        Ok((status, data))
    }
}
