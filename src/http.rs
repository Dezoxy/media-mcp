use crate::Media;
use axum::{
    Router,
    extract::{Request, State},
    http::{StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
};
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use std::sync::Arc;
use std::{env, net::SocketAddr, time::Duration};
use subtle::ConstantTimeEq;
use tokio::net::TcpListener;

fn bind_address(key: &str, default: &str) -> Result<SocketAddr, &'static str> {
    let addr: SocketAddr = match env::var(key) {
        Ok(value) => value.parse().map_err(|_| "invalid loopback bind address")?,
        Err(env::VarError::NotPresent) => default.parse().map_err(|_| "invalid default address")?,
        Err(_) => return Err("invalid loopback bind address"),
    };
    if !addr.ip().is_loopback() || addr.port() == 0 {
        return Err("expected loopback address and nonzero port");
    }
    Ok(addr)
}

#[derive(Clone)]
struct PortalToken(Arc<str>);

impl PortalToken {
    fn load<'a>(key: &str, upstream: impl Iterator<Item = &'a str>) -> Result<Self, &'static str> {
        let value = env::var(key).map_err(|_| "HTTP authentication is not configured")?;
        if !(32..=256).contains(&value.len())
            || !value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || upstream.into_iter().any(|token| token == value)
        {
            return Err("invalid HTTP credential");
        }
        Ok(Self(value.into()))
    }

    fn accepts(&self, presented: &str) -> bool {
        self.0.as_bytes().ct_eq(presented.as_bytes()).into()
    }
}

fn credential(headers: &axum::http::HeaderMap) -> Option<&str> {
    let mut values = headers.get_all(header::AUTHORIZATION).iter();
    let (scheme, token) = values.next()?.to_str().ok()?.split_once(' ')?;
    (values.next().is_none()
        && scheme.eq_ignore_ascii_case("Bearer")
        && !token.is_empty()
        && token.bytes().all(|b| b.is_ascii_graphic()))
    .then_some(token)
}

async fn boundary(
    State((portal, deadline)): State<(PortalToken, Duration)>,
    mut request: Request,
    next: Next,
) -> Response {
    if request.headers().contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if request.uri().query().is_some() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    if !credential(request.headers()).is_some_and(|presented| portal.accepts(presented)) {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
        )
            .into_response();
    }
    request.headers_mut().remove(header::AUTHORIZATION);
    match tokio::time::timeout(deadline, next.run(request)).await {
        Ok(mut response) => {
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                header::HeaderValue::from_static("no-store"),
            );
            response
        }
        Err(_) => StatusCode::GATEWAY_TIMEOUT.into_response(),
    }
}

pub async fn serve(media: Media) -> Result<(), &'static str> {
    let addr = bind_address("MEDIA_MCP_BIND", "127.0.0.1:8080")?;
    let portal = PortalToken::load(
        "MEDIA_MCP_HTTP_TOKEN",
        media
            .registry
            .endpoints
            .iter()
            .filter_map(|e| e.token.as_deref()),
    )?;
    listen(media, addr, portal, Duration::from_secs(40)).await
}

pub(crate) async fn serve_actions(server: crate::actions::Actions) -> Result<(), &'static str> {
    let addr = bind_address("MEDIA_MCP_ACTIONS_BIND", "127.0.0.1:8081")?;
    let portal = PortalToken::load("MEDIA_MCP_ACTIONS_HTTP_TOKEN", server.tokens())?;
    listen(server, addr, portal, Duration::from_secs(125)).await
}

async fn listen<S: rmcp::ServerHandler + Clone + 'static>(
    server: S,
    addr: SocketAddr,
    portal: PortalToken,
    deadline: Duration,
) -> Result<(), &'static str> {
    let config = StreamableHttpServerConfig::default()
        .with_allowed_hosts([addr.to_string(), format!("localhost:{}", addr.port())])
        .with_legacy_session_mode(false)
        .with_json_response(true)
        .with_max_request_body_bytes(64 * 1024);
    let service: StreamableHttpService<S, LocalSessionManager> =
        StreamableHttpService::new(move || Ok(server.clone()), Default::default(), config);
    let app = Router::new()
        .route_service("/mcp", service)
        .route_layer(middleware::from_fn_with_state((portal, deadline), boundary));
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|_| "could not bind MCP listener")?;
    axum::serve(listener, app)
        .await
        .map_err(|_| "MCP listener failed")
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderMap;

    #[test]
    fn only_a_single_bearer_credential_is_accepted() {
        let mut h = HeaderMap::new();
        assert_eq!(credential(&h), None);
        for value in ["Basic value", "Bearer ", "Bearer a b", "Bearer  a"] {
            h.insert(header::AUTHORIZATION, value.parse().unwrap());
            assert_eq!(credential(&h), None);
        }
        h.insert(header::AUTHORIZATION, "bearer abc".parse().unwrap());
        assert_eq!(credential(&h), Some("abc"));
        h.append(header::AUTHORIZATION, "Bearer other".parse().unwrap());
        assert_eq!(credential(&h), None);
    }
}
