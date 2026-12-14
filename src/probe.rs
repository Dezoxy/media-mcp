use crate::config::Endpoint;
use reqwest::{Client, header::HeaderValue};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{sync::Semaphore, task::JoinSet, time::timeout};

// Request summaries without alert instances or rule expressions.
pub const GRAFANA_RULES: &str = "/api/prometheus/grafana/api/v1/rules?limit_alerts=0&compact=true";
pub const CLOUD_PROMETHEUS_QUERY: &str = "/api/prom/api/v1/query";

pub const SERVICES: &[&str] = &[
    "flodni",
    "plex",
    "sonarr",
    "radarr",
    "prowlarr",
    "bazarr",
    "seerr",
    "tautulli",
    "grafana",
    "cloud-bridge",
    "ncore-list",
    "wizarr",
    "lingarr",
    "flaresolverr",
    "browser",
    "rsshub",
    "prometheus",
    "loki",
    "alertmanager",
    "blackbox",
    "cadvisor",
    "alloy",
    "cloudflared",
    "grafana-mcp",
    "exportarr-sonarr",
    "exportarr-radarr",
    "exportarr-prowlarr",
];

fn credential(name: &str) -> Option<&'static str> {
    match name {
        "flodni" | "grafana" => Some("Authorization"),
        "plex" => Some("X-Plex-Token"),
        "sonarr" | "radarr" | "prowlarr" | "bazarr" | "seerr" | "tautulli" => Some("X-Api-Key"),
        _ => None,
    }
}
pub fn optional_key(name: &str) -> bool {
    matches!(name, "lingarr" | "wizarr")
}

pub fn needs_token(name: &str) -> bool {
    credential(name).is_some()
}

fn path(name: &str) -> &'static str {
    match name {
        "flodni" => "/api/startup",
        "plex" => "/library/sections",
        "sonarr" | "radarr" => "/api/v3/system/status",
        "prowlarr" => "/api/v1/system/status",
        "bazarr" => "/api/system/status",
        "seerr" => "/api/v1/auth/me",
        "tautulli" => "/api/v2?cmd=get_activity",
        "grafana" => "/api/org",
        "lingarr" => "/api/version",
        "browser" => "/json/version",
        "prometheus" => "/api/v1/status/buildinfo",
        "loki" => "/loki/api/v1/status/buildinfo",
        "alertmanager" => "/api/v2/status",
        "blackbox" => "/-/healthy",
        "alloy" => "/-/ready",
        "cloudflared" => "/ready",
        "cloud-bridge" | "ncore-list" | "wizarr" | "flaresolverr" => "/health",
        _ => "/healthz",
    }
}

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "invalid_response";
struct Check<'a> {
    client: &'a Client,
    endpoint: &'a Endpoint,
    reachable: bool,
    degraded: bool,
    authenticated: Option<bool>,
    details: Value,
}
impl<'a> Check<'a> {
    fn new(client: &'a Client, endpoint: &'a Endpoint) -> Self {
        Self {
            client,
            endpoint,
            reachable: false,
            degraded: false,
            authenticated: None,
            details: json!({}),
        }
    }

    async fn get(&mut self, path: &str) -> Result<Value> {
        self.fetch(path, &[]).await
    }

    async fn fetch(&mut self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        let e = self.endpoint;
        // The integration chooses the route. User-supplied values are encoded
        // separately and never used to resolve an origin or relative URL.
        let cloud = e.cloud_prometheus.as_ref();
        if !path.starts_with('/') || (cloud.is_some() && path != CLOUD_PROMETHEUS_QUERY) {
            return Err("invalid_route");
        }
        let mut url = reqwest::Url::parse(&format!("{}{path}", e.url.trim_end_matches('/')))
            .map_err(|_| "invalid_route")?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let mut request = self.client.get(url).header("Accept", "application/json");
        // Never attach an optional API key to the public health/version probes.
        let header = match (e.name.as_str(), path) {
            ("wizarr", "/api/status") | ("lingarr", "/api/TranslationRequest/requests") => {
                Some("X-Api-Key")
            }
            _ => credential(&e.name),
        };
        if let Some(cloud) = cloud {
            let token = e.token.as_deref().ok_or("invalid_credential")?;
            request = request.basic_auth(&cloud.tenant, Some(token));
        } else if let Some(key) = header {
            let token = e.token.as_deref().ok_or("invalid_credential")?;
            let mut value = if key == "Authorization" {
                HeaderValue::from_str(&format!("Bearer {token}"))
            } else {
                HeaderValue::from_str(token)
            }
            .map_err(|_| "invalid_credential")?;
            value.set_sensitive(true);
            request = request.header(key, value);
        }
        let mut response = request.send().await.map_err(|err| {
            if err.is_timeout() {
                "timeout"
            } else {
                "unreachable"
            }
        })?;
        self.reachable = true;
        match response.status().as_u16() {
            200 => (),
            // A stale nCore List feed returns its normal summary with 503.
            503 if e.name == "ncore-list" && path == "/health" => self.degraded = true,
            401 => {
                if (header.is_some() || cloud.is_some()) && self.authenticated.is_none() {
                    self.authenticated = Some(false)
                }
                return Err("unauthorized");
            }
            403 => return Err("forbidden"),
            404 => return Err("not_found"),
            429 => return Err("rate_limited"),
            _ => return Err("http_error"),
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| INVALID)? {
            if body.len() + chunk.len() > 512 * 1024 {
                return Err("too_large");
            }
            body.extend_from_slice(&chunk)
        }
        match body.trim_ascii() {
            b"OK" | b"ok" | b"Healthy" | b"Alloy is ready." => Ok(json!("ok")),
            _ => serde_json::from_slice(&body).map_err(|_| INVALID),
        }
    }

    async fn report(mut self, view: View) -> Value {
        let diagnostics = matches!(view, View::Diagnostics);
        let result = timeout(Duration::from_secs(5), self.inspect(diagnostics))
            .await
            .unwrap_or(Err("timeout"));
        let mut row = json!({
            "name": self.endpoint.name,
            "status": result.as_ref().err().copied().unwrap_or("ok")
        });
        if !matches!(view, View::Status) {
            row["version"] = json!(result.ok().flatten());
        }
        if matches!(view, View::Connectivity | View::Diagnostics) {
            row["reachable"] = json!(self.reachable);
            row["authenticated"] = json!(self.authenticated);
        }
        if diagnostics {
            row["details"] = self.details;
        }
        row
    }

    async fn inspect(&mut self, diagnostics: bool) -> Result<Option<String>> {
        if self.endpoint.cloud_prometheus.is_some() {
            let data = self
                .fetch(CLOUD_PROMETHEUS_QUERY, &[("query", "vector(1)")])
                .await?;
            if crate::metrics::extract(&data)? != Some(1.0) {
                return Err(INVALID);
            }
            self.authenticated = Some(true);
            if diagnostics {
                self.details["backend"] = json!("grafana_cloud");
            }
            return Ok(None);
        }
        let name = self.endpoint.name.as_str();
        let data = self.get(path(name)).await?;
        if self.degraded {
            return Err("degraded");
        }
        let field = match name {
            "sonarr" | "radarr" | "prowlarr"
                if data["appName"]
                    .as_str()
                    .is_some_and(|s| s.eq_ignore_ascii_case(name)) =>
            {
                "/version"
            }
            "flodni" if data["fuse"]["mounted"].is_boolean() => {
                if diagnostics {
                    self.details["mounted"] = data["fuse"]["mounted"].clone();
                }
                if data["fuse"]["mounted"] == false {
                    return Err("degraded");
                }
                "/version"
            }
            "bazarr" => "/data/bazarr_version",
            "tautulli" if data["response"]["result"] == "success" => {
                let count = &data["response"]["data"]["stream_count"];
                let count = count
                    .as_u64()
                    .or_else(|| count.as_str()?.parse().ok())
                    .ok_or(INVALID)?;
                if diagnostics {
                    self.details["streams"] = json!(count)
                }
                ""
            }
            "plex" if data["MediaContainer"]["size"].is_number() => "",
            "seerr" | "grafana" if data["id"].is_u64() => "",
            "lingarr" => "/currentVersion",
            "prometheus" if data["status"] == "success" => "/data/version",
            "loki" => "/version",
            "alertmanager" => "/versionInfo/version",
            "browser" if data["Browser"].is_string() => "",
            "cloudflared" if data["status"] == 200 => "",
            "ncore-list" if data["movies"].is_u64() => "",
            "wizarr" | "flaresolverr" if data["status"] == "ok" => "",
            "cloud-bridge" | "blackbox" | "cadvisor" | "alloy" | "rsshub" | "exportarr-sonarr"
            | "exportarr-radarr" | "exportarr-prowlarr" | "grafana-mcp"
                if data == "ok" || data["status"] == "ok" =>
            {
                ""
            }
            _ => return Err(INVALID),
        };
        if !field.is_empty() && !data.pointer(field).is_some_and(Value::is_string) {
            return Err(INVALID);
        }
        if needs_token(name) {
            self.authenticated = Some(true)
        }
        let version = match name {
            "grafana" => {
                let health = self.get("/api/health").await?;
                if health["database"] != "ok" {
                    return Err("degraded");
                }
                if diagnostics {
                    for (label, path) in [
                        ("datasources", "/api/datasources"),
                        ("dashboards_first_100", "/api/search?type=dash-db&limit=100"),
                        ("rule_groups", GRAFANA_RULES),
                    ] {
                        let result = self.get(path).await.and_then(|v| {
                            let array = if label == "rule_groups" {
                                &v["data"]["groups"]
                            } else {
                                &v
                            };
                            let count = array.as_array().ok_or(INVALID)?.len();
                            Ok(json!(if label == "dashboards_first_100" {
                                count.min(100)
                            } else {
                                count
                            }))
                        });
                        self.details[label] = result.unwrap_or_else(|error| json!(error));
                    }
                }
                if self
                    .details
                    .as_object()
                    .is_some_and(|fields| fields.values().any(Value::is_string))
                {
                    return Err("partial");
                }
                health["version"].clone()
            }
            "plex" => self.get("/").await?["MediaContainer"]["version"].clone(),
            "seerr" => self.get("/api/v1/status").await?["version"].clone(),
            _ if field.is_empty() => return Ok(None),
            _ => data.pointer(field).ok_or(INVALID)?.clone(),
        };
        let raw = version.as_str().ok_or(INVALID)?;
        Ok(safe_version(raw))
    }
}

fn safe_version(raw: &str) -> Option<String> {
    let core = raw.trim_start_matches('v').split('-').next()?;
    (core.len() <= 40
        && core.contains('.')
        && core.parse::<std::net::Ipv4Addr>().is_err()
        && core
            .split('.')
            .all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())))
    .then(|| core.to_owned())
}

#[derive(Clone, Copy)]
pub enum View {
    Status,
    Versions,
    Connectivity,
    Diagnostics,
}

#[derive(Clone)]
pub struct Registry {
    pub endpoints: Arc<[Endpoint]>,
    client: Client,
    batch: Arc<Semaphore>,
}
impl Registry {
    pub fn new(endpoints: Vec<Endpoint>) -> Result<Self> {
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|_| "could not initialize diagnostics client")?;
        Ok(Self {
            endpoints: endpoints.into(),
            client,
            batch: Arc::new(Semaphore::new(1)),
        })
    }

    // A compromised upstream could reflect a credential into a display field.
    // Redact before rmcp creates both the text and structured representations.
    pub fn redact_credentials(&self, data: &mut Value) {
        match data {
            Value::String(value) => {
                if self
                    .endpoints
                    .iter()
                    .filter_map(|e| e.token.as_deref())
                    .any(|token| value.contains(token))
                {
                    *data = Value::Null;
                }
            }
            Value::Array(rows) => rows.iter_mut().for_each(|v| self.redact_credentials(v)),
            Value::Object(fields) => fields.values_mut().for_each(|v| self.redact_credentials(v)),
            _ => {}
        }
    }

    pub fn enabled(&self, name: &str) -> bool {
        self.endpoints.iter().any(|e| e.name == name)
    }

    pub fn cloud_prometheus(&self) -> Option<&crate::config::CloudPrometheus> {
        self.endpoints
            .iter()
            .find_map(|e| e.cloud_prometheus.as_ref())
    }

    pub async fn grafana_overview(&self) -> Result<Value> {
        let endpoint = self
            .endpoints
            .iter()
            .find(|e| e.name == "grafana")
            .ok_or("disabled")?;
        Ok(Check::new(&self.client, endpoint)
            .report(View::Diagnostics)
            .await)
    }

    pub async fn read_health(&self, name: &'static str) -> Result<(bool, Value)> {
        let endpoint = self
            .endpoints
            .iter()
            .find(|e| e.name == name)
            .ok_or("disabled")?;
        let mut check = Check::new(&self.client, endpoint);
        let value = timeout(Duration::from_secs(5), check.get("/health"))
            .await
            .map_err(|_| "timeout")??;
        Ok((!check.degraded, value))
    }

    pub async fn read(
        &self,
        name: &'static str,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<Value> {
        let endpoint = self
            .endpoints
            .iter()
            .find(|e| e.name == name)
            .ok_or("disabled")?;
        let mut check = Check::new(&self.client, endpoint);
        timeout(Duration::from_secs(5), check.fetch(path, query))
            .await
            .map_err(|_| "timeout")?
    }

    pub fn inventory(&self, capabilities: bool) -> Value {
        let services: Vec<_> = SERVICES
            .iter()
            .map(|&name| {
                let enabled = self.enabled(name);
                let mut row = json!({"name":name,"enabled":enabled});
                if capabilities {
                    row["credential_header"] = json!(credential(name));
                    row["check"] = json!(path(name));
                    if name == "prometheus" && self.cloud_prometheus().is_some() {
                        row["credential_header"] = json!("Authorization");
                        row["check"] = json!(CLOUD_PROMETHEUS_QUERY);
                    }
                    if optional_key(name) {
                        row["optional_tool_header"] = json!("X-Api-Key");
                    }
                }
                row
            })
            .collect();
        json!({"services":services})
    }

    pub async fn report(&self, view: View) -> Result<Value> {
        let _permit = self.batch.try_acquire().map_err(|_| "diagnostics busy")?;
        let mut tasks = JoinSet::new();
        for index in 0..self.endpoints.len() {
            let endpoints = self.endpoints.clone();
            let client = self.client.clone();
            tasks.spawn(async move {
                let check = Check::new(&client, &endpoints[index]);
                (index, check.report(view).await)
            });
        }
        let mut services = vec![Value::Null; self.endpoints.len()];
        while let Some(result) = tasks.join_next().await {
            let (index, row) = result.map_err(|_| "diagnostic task failed")?;
            services[index] = row;
        }
        Ok(json!({"services":services}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        http::{HeaderMap, Uri},
        routing::get,
    };

    #[tokio::test]
    async fn cloud_prometheus_sends_basic_auth_only_to_the_query_route() {
        // The socket stands in for Grafana after TLS has terminated. The TOML
        // configuration tests independently enforce the HTTPS origin.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let upstream = Router::new().route(
            CLOUD_PROMETHEUS_QUERY,
            get(|headers: HeaderMap, uri: Uri| async move {
                assert_eq!(
                    headers["authorization"],
                    "Basic MTIzNDpzeW50aGV0aWMtdG9rZW4="
                );
                match uri.query() {
                    Some("query=vector%281%29") => r#"{"status":"success","data":{"resultType":"vector","result":[{"value":[1,"1"]}]}}"#,
                    Some(query) if query.starts_with("query=count_values") => r#"{"status":"success","data":{"resultType":"vector","result":[{"metric":{"health":"1"},"value":[1,"21"]}]}}"#,
                    _ => panic!("unexpected diagnostic query"),
                }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, upstream).await });
        let registry = Registry::new(vec![Endpoint {
            name: "prometheus".to_owned(),
            url: format!("http://127.0.0.1:{port}"),
            token: Some("synthetic-token".to_owned()),
            cloud_prometheus: Some(crate::config::CloudPrometheus {
                tenant: "1234".to_owned(),
                expected_targets: 22,
            }),
        }])
        .unwrap();
        assert_eq!(
            registry
                .read("prometheus", "/api/v1/status/buildinfo", &[])
                .await,
            Err("invalid_route")
        );
        let status = registry.report(View::Diagnostics).await.unwrap();
        assert_eq!(
            status["services"][0],
            json!({"status":"ok","name":"prometheus","reachable":true,"authenticated":true,
                   "version":null,"details":{"backend":"grafana_cloud"}})
        );
        assert_eq!(
            crate::monitoring::prometheus_targets(&registry).await,
            Ok(json!({"total":22,"up":21,"down":0,"unknown":1}))
        );
        server.abort();
    }
}
