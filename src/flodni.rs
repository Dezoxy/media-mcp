use std::{collections::BTreeMap, sync::Arc, time::Duration};

use reqwest::{Client, StatusCode, Url, header::HeaderValue};
use serde::{
    Deserialize,
    de::{DeserializeOwned, IgnoredAny},
};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

const SHORT_TIMEOUT: Duration = Duration::from_secs(5);
const AUDIT_TIMEOUT: Duration = Duration::from_secs(30);
const SMALL_BODY: usize = 64 * 1024;
const SESSION_BODY: usize = 2 * 1024 * 1024;
const AUDIT_BODY: usize = 4 * 1024 * 1024;
const TORRENT_BODY: usize = 32 * 1024 * 1024;
const CLOSED_SESSION_LIMIT: &str = "25";

type Result<T> = std::result::Result<T, &'static str>;

#[derive(Clone)]
pub struct Flodni {
    origin: Url,
    client: Client,
    authorization: HeaderValue,
    audits: Arc<Semaphore>,
    reports: Arc<Semaphore>,
}

impl Flodni {
    pub fn new(base: &str, token: &str) -> Result<Self> {
        let origin = validate_origin(base)?;
        if token.is_empty()
            || token.len() > 4096
            || !token.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err("invalid Flodni read token");
        }
        let mut authorization = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| "invalid Flodni read token")?;
        authorization.set_sensitive(true);
        let client = Client::builder()
            .connect_timeout(Duration::from_secs(2))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .build()
            .map_err(|_| "could not initialize Flodni HTTP client")?;
        Ok(Self {
            origin,
            client,
            authorization,
            audits: Arc::new(Semaphore::new(1)),
            reports: Arc::new(Semaphore::new(1)),
        })
    }

    pub async fn status(&self) -> Result<Value> {
        let health: Health = self.get(Route::Health).await?.decode()?;
        // A startup failure must not hide an unhealthy public health report.
        let (startup, startup_error) = match self.get(Route::Startup).await {
            Ok(reply) if reply.status == StatusCode::SERVICE_UNAVAILABLE => (None, None),
            Ok(reply) => match reply.decode::<Startup>() {
                Ok(data) => (Some(data), None),
                Err(message) => (None, Some(message)),
            },
            Err(message) => (None, Some(message)),
        };
        Ok(json!({
            "healthy": health.status == HealthStatus::Ok,
            "failed_checks": health.checks.values().filter(|check| !check.ok).count(),
            "warnings": health.warnings.len(),
            "startup_ready": startup_error.is_none().then_some(startup.is_some()),
            "startup_error": startup_error,
            "mounted": startup.as_ref().map(|report| report.fuse.mounted),
            "invalid_stubs": startup.as_ref().map(|report| report.invalid_stubs),
            "alarms": startup.as_ref().map(|report| report.alarms.len()),
        }))
    }

    pub async fn sessions(&self) -> Result<Value> {
        let report: Sessions = self.get(Route::Sessions).await?.decode()?;
        Ok(json!({
            "open": report.open.len(),
            "confirmed_open": report.open.iter().filter(|session| session.confirmed).count(),
            "closed": report.closed.len(),
            "closed_with_failed_reads": report.closed.iter().filter(|session| session.failed_reads > 0).count(),
            "dead_swarm_sessions": report.closed.iter().filter(|session| session.outcome == "dead_swarm").count(),
        }))
    }

    pub async fn for_import(&self, import: &crate::imports::Import) -> Result<Value> {
        if !import.has_identity() {
            return import.correlate(&Value::Null);
        }
        let sessions = self.get(Route::Sessions).await?.decode()?;
        import.correlate(&sessions)
    }

    pub async fn audit(&self) -> Result<Value> {
        let _slot = self
            .audits
            .try_acquire()
            .map_err(|_| "Flodni audit already running")?;
        let report: Audit = self.get(Route::Audit).await?.decode()?;
        Ok(json!({
            "checked": report.checked,
            "mismatched_total": report.mismatched_total,
            "truncated": report.truncated,
            "unreadable": report.unreadable,
            "stubs_without_file_list": report.no_file_list.stubs,
            "torrents_without_file_list": report.no_file_list.torrents,
            "orphan_records": report.orphan_records.len(),
        }))
    }

    pub async fn torrent_health(&self) -> Result<Value> {
        let _slot = self
            .reports
            .try_acquire()
            .map_err(|_| "torrent report already running")?;
        let report: TorrentHealth = self.get(Route::TorrentHealth).await?.decode()?;
        if report.total != report.torrents.len() {
            return Err("invalid Flodni response");
        }
        Ok(json!({
            "total": report.total,
            "report_rows_with_failures": report.torrents.iter().filter(|row| row.consecutive_failures > 0).count(),
        }))
    }

    async fn get(&self, route: Route) -> Result<Reply> {
        let mut url = self.origin.clone();
        let (path, limit, timeout) = match route {
            Route::Health => ("/api/health", SMALL_BODY, SHORT_TIMEOUT),
            Route::Startup => ("/api/startup", SMALL_BODY, SHORT_TIMEOUT),
            Route::Sessions => ("/api/sessions", SESSION_BODY, SHORT_TIMEOUT),
            Route::Audit => ("/api/library/audit", AUDIT_BODY, AUDIT_TIMEOUT),
            Route::TorrentHealth => ("/api/torrents/health", TORRENT_BODY, SHORT_TIMEOUT),
        };
        url.set_path(path);
        if matches!(route, Route::Sessions) {
            url.query_pairs_mut()
                .append_pair("limit", CLOSED_SESSION_LIMIT);
        }
        let mut request = self.client.get(url).timeout(timeout);
        if !matches!(route, Route::Health) {
            request = request.header(reqwest::header::AUTHORIZATION, self.authorization.clone());
        }
        let mut response = request.send().await.map_err(|_| "Flodni request failed")?;
        let status = response.status();
        if status != StatusCode::OK
            && !(status == StatusCode::SERVICE_UNAVAILABLE
                && matches!(route, Route::Health | Route::Startup))
        {
            return Err("Flodni rejected the request");
        }
        let mut body = Vec::new();
        if status == StatusCode::SERVICE_UNAVAILABLE && matches!(route, Route::Startup) {
            return Ok(Reply { status, body });
        }
        if response
            .content_length()
            .is_some_and(|size| size > limit as u64)
        {
            return Err("Flodni response exceeds size limit");
        }
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "Flodni response read failed")?
        {
            if chunk.len() > limit - body.len() {
                return Err("Flodni response exceeds size limit");
            }
            body.extend_from_slice(&chunk);
        }
        Ok(Reply { status, body })
    }
}

fn validate_origin(base: &str) -> Result<Url> {
    let invalid = "Flodni URL must be a bare HTTP or HTTPS origin";
    let (_, address) = base.split_once("://").ok_or(invalid)?;
    let address = address.strip_suffix('/').unwrap_or(address);
    if address.is_empty()
        || !base.bytes().all(|byte| byte.is_ascii_graphic())
        || address.contains(['@', '/', '\\', '?', '#'])
    {
        return Err(invalid);
    }
    let url = Url::parse(base).map_err(|_| invalid)?;
    if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
        return Err(invalid);
    }
    Ok(url)
}

enum Route {
    Health,
    Startup,
    Sessions,
    Audit,
    TorrentHealth,
}

struct Reply {
    status: StatusCode,
    body: Vec<u8>,
}

impl Reply {
    fn decode<T: DeserializeOwned>(&self) -> Result<T> {
        serde_json::from_slice(&self.body).map_err(|_| "invalid Flodni response")
    }
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum HealthStatus {
    Ok,
    Degraded,
    Down,
}

#[derive(Deserialize)]
struct Health {
    status: HealthStatus,
    checks: BTreeMap<String, HealthCheck>,
    warnings: Vec<IgnoredAny>,
}

#[derive(Deserialize)]
struct HealthCheck {
    ok: bool,
}

#[derive(Deserialize)]
struct Startup {
    fuse: Fuse,
    invalid_stubs: u64,
    alarms: Vec<IgnoredAny>,
}

#[derive(Deserialize)]
struct Fuse {
    mounted: bool,
}

#[derive(Deserialize)]
struct Sessions {
    open: Vec<OpenSession>,
    closed: Vec<ClosedSession>,
}

#[derive(Deserialize)]
struct OpenSession {
    confirmed: bool,
}

#[derive(Deserialize)]
struct ClosedSession {
    failed_reads: u64,
    outcome: String,
}

#[derive(Deserialize)]
struct Audit {
    checked: u64,
    mismatched_total: u64,
    truncated: bool,
    unreadable: u64,
    no_file_list: NoFileList,
    orphan_records: Vec<IgnoredAny>,
}

#[derive(Deserialize)]
struct NoFileList {
    stubs: u64,
    torrents: u64,
}

#[derive(Deserialize)]
struct TorrentHealth {
    total: usize,
    torrents: Vec<TorrentRow>,
}

#[derive(Deserialize)]
struct TorrentRow {
    consecutive_failures: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_accepts_a_bare_http_origin() {
        for origin in [
            "http://localhost:9080",
            "https://example.test/",
            "http://[::1]:9080",
        ] {
            assert!(validate_origin(origin).is_ok(), "{origin}");
        }
        for origin in [
            "https://alice:secret@example.test",
            "https://@example.test/",
            "https://example.test/control",
            "https://example.test/.",
            "https://example.test?token=secret",
            "https://example.test#fragment",
            "https://example.test\\tail",
            "https:////example.test",
            "file://example.test",
            " https://example.test",
        ] {
            assert!(validate_origin(origin).is_err(), "{origin}");
        }
    }

    #[test]
    fn rejects_missing_or_malformed_tokens() {
        for token in ["", "with spaces", "token\r\nAuthorization: stolen", "tökén"] {
            assert!(Flodni::new("http://localhost", token).is_err());
        }
        let client = Flodni::new("http://localhost", "fl_fake").unwrap();
        assert!(client.authorization.is_sensitive());
    }

    #[test]
    fn rejects_missing_and_invalid_counters() {
        let reply = Reply {
            status: StatusCode::OK,
            body: br#"{"open":[{"confirmed":true}],"closed":[{"outcome":"dead_swarm","failed_reads":-1}]}"#.to_vec(),
        };
        assert_eq!(
            reply.decode::<Sessions>().err(),
            Some("invalid Flodni response")
        );
        let reply = Reply {
            status: StatusCode::OK,
            body: br#"{"total":2}"#.to_vec(),
        };
        assert_eq!(
            reply.decode::<TorrentHealth>().err(),
            Some("invalid Flodni response")
        );
    }
}
