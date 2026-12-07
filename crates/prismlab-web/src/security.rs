use std::{fmt, sync::Arc};

use axum::{
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

use crate::error::ApiError;

const DESKTOP_ORIGINS: [&str; 3] = [
    "http://tauri.localhost",
    "https://tauri.localhost",
    "tauri://localhost",
];
const CORS_METHODS: &str = "GET, POST, PUT, DELETE, HEAD, OPTIONS";
const CORS_HEADERS: &str =
    "Authorization, Content-Type, Accept, Last-Event-ID, If-Match, If-None-Match";
const CORS_EXPOSE: &str = "Content-Disposition, Content-Length, ETag, X-PrismLab-File-Path, X-PrismLab-File-Name, X-PrismLab-Read-At-Ms";

fn api_path(path: &str) -> bool {
    path == "/api/v1" || path.starts_with("/api/v1/")
}

fn desktop_origin(headers: &HeaderMap) -> Result<Option<&'static str>, ApiError> {
    let origin = single_header(headers, "origin")?;
    Ok(DESKTOP_ORIGINS
        .into_iter()
        .find(|allowed| Some(*allowed) == origin))
}

#[allow(deprecated)]
fn token_matches(actual: &str, expected: &str) -> bool {
    ring::constant_time::verify_slices_are_equal(actual.as_bytes(), expected.as_bytes()).is_ok()
}

fn desktop_preflight(security: &Security, request: &Request) -> Result<Option<Response>, ApiError> {
    if request.method() != Method::OPTIONS {
        return Ok(None);
    }
    if single_header(request.headers(), "host")? != Some(security.host.as_str())
        || !api_path(request.uri().path())
    {
        return Err(ApiError::forbidden());
    }
    let origin = desktop_origin(request.headers())?.ok_or_else(ApiError::forbidden)?;
    if !matches!(
        single_header(request.headers(), "access-control-request-method")?,
        Some("GET" | "POST" | "PUT" | "DELETE" | "HEAD")
    ) || single_header(request.headers(), "sec-fetch-site")?
        .is_some_and(|site| !matches!(site, "cross-site" | "same-origin" | "none"))
    {
        return Err(ApiError::forbidden());
    }
    if let Some(headers) = single_header(request.headers(), "access-control-request-headers")?
        && headers.split(',').any(|name| {
            !CORS_HEADERS
                .split(',')
                .any(|allowed| allowed.trim().eq_ignore_ascii_case(name.trim()))
        })
    {
        return Err(ApiError::forbidden());
    }
    let private_network =
        single_header(request.headers(), "access-control-request-private-network")? == Some("true");
    let mut response = StatusCode::NO_CONTENT.into_response();
    let headers = response.headers_mut();
    headers.insert(
        "access-control-allow-origin",
        HeaderValue::from_static(origin),
    );
    headers.insert(
        "access-control-allow-methods",
        HeaderValue::from_static(CORS_METHODS),
    );
    headers.insert(
        "access-control-allow-headers",
        HeaderValue::from_static(CORS_HEADERS),
    );
    headers.insert("access-control-max-age", HeaderValue::from_static("600"));
    headers.insert(
        header::VARY,
        HeaderValue::from_static(
            "Origin, Access-Control-Request-Method, Access-Control-Request-Headers",
        ),
    );
    if private_network {
        headers.insert(
            "access-control-allow-private-network",
            HeaderValue::from_static("true"),
        );
    }
    Ok(Some(response))
}

#[derive(Clone)]
pub(crate) struct Security {
    pub host: String,
    pub origin: String,
    pub token: Arc<String>,
}

impl fmt::Debug for Security {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Security").finish_non_exhaustive()
    }
}

fn single_header<'a>(headers: &'a HeaderMap, name: &str) -> Result<Option<&'a str>, ApiError> {
    let mut values = headers.get_all(name).iter();
    let first = values.next();
    if values.next().is_some() {
        return Err(ApiError::forbidden());
    }
    first
        .map(|value| value.to_str().map_err(|_| ApiError::forbidden()))
        .transpose()
}

fn validate(security: &Security, request: &Request) -> Result<(), ApiError> {
    if single_header(request.headers(), "host")? != Some(security.host.as_str()) {
        return Err(ApiError::forbidden());
    }
    let desktop = desktop_origin(request.headers())?;
    let sandbox_iframe = request.method() == Method::GET
        && request.uri().path().starts_with("/sandbox/html/")
        && single_header(request.headers(), "sec-fetch-dest")?
            .is_some_and(|dest| dest.eq_ignore_ascii_case("iframe"));
    let desktop_api = api_path(request.uri().path()) && desktop.is_some();
    if single_header(request.headers(), "origin")?.is_some_and(|origin| {
        origin != security.origin && !(desktop.is_some() && (desktop_api || sandbox_iframe))
    }) {
        return Err(ApiError::forbidden());
    }
    if single_header(request.headers(), "sec-fetch-site")?.is_some_and(|site| {
        !matches!(site, "same-origin" | "none")
            && !(site == "cross-site" && (desktop_api || sandbox_iframe))
    }) {
        return Err(ApiError::forbidden());
    }
    if request.method() == Method::OPTIONS
        || request
            .headers()
            .contains_key("access-control-request-method")
    {
        return Err(ApiError::forbidden());
    }
    if (request.uri().path().starts_with("/api/") || request.uri().path() == "/api")
        && request.uri().path() != "/api/bridge/v1"
    {
        let value = single_header(request.headers(), "authorization")?
            .and_then(|value| value.strip_prefix("Bearer "));
        if !value.is_some_and(|value| token_matches(value, security.token.as_str())) {
            return Err(ApiError::authentication());
        }
    }
    if request
        .uri()
        .query()
        .is_some_and(|query| query.len() > 8192)
    {
        return Err(ApiError::invalid());
    }
    Ok(())
}

pub(crate) async fn protect(
    State(security): State<Security>,
    request: Request,
    next: Next,
) -> Response {
    let is_sandbox_path = request.uri().path().starts_with("/sandbox/html/");
    let cors = if api_path(request.uri().path())
        && single_header(request.headers(), "host").ok().flatten() == Some(security.host.as_str())
    {
        desktop_origin(request.headers()).ok().flatten()
    } else {
        None
    };
    let preflight = request.method() == Method::OPTIONS;
    // Preflight terminates here, outside service admission and every handler.
    let mut response = match desktop_preflight(&security, &request) {
        Ok(Some(response)) => response,
        Ok(None) => match validate(&security, &request) {
            Ok(()) => next.run(request).await,
            Err(error) => error.into_response(),
        },
        Err(error) => error.into_response(),
    };
    let headers = response.headers_mut();
    if !preflight && let Some(origin) = cors {
        headers.insert(
            "access-control-allow-origin",
            HeaderValue::from_static(origin),
        );
        headers.insert(
            "access-control-expose-headers",
            HeaderValue::from_static(CORS_EXPOSE),
        );
        headers.append(header::VARY, HeaderValue::from_static("Origin"));
    }
    let sandbox_marker = headers
        .remove("x-prismlab-document-policy")
        .is_some_and(|value| value.as_bytes() == b"sandbox");
    let is_sandbox_document =
        is_sandbox_path && sandbox_marker && headers.contains_key("content-security-policy");
    if is_sandbox_document {
        headers.remove("x-frame-options");
    } else {
        headers.insert(
            "content-security-policy",
            HeaderValue::from_static(
                "default-src 'none'; script-src 'self'; worker-src 'self'; style-src 'self'; img-src 'self' data: blob:; frame-src 'self'; font-src 'self' data: blob:; connect-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'",
            ),
        );
        headers.insert("x-frame-options", HeaderValue::from_static("DENY"));
    }
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert(
        "permissions-policy",
        HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
#[path = "tests/security_desktop.rs"]
mod tests;
