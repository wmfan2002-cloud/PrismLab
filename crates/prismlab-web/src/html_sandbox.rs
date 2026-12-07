//! Frozen, bounded HTML snapshots rendered in an isolated document route.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};

use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Path, State, rejection::JsonRejection},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};

use crate::error::ApiError;

pub(crate) const MAX_HTML_BYTES: usize = 512 * 1024;
const MAX_SNAPSHOTS: usize = 128;
// JSON may encode each HTML byte as a six-byte `\u00XX` escape. The additional
// space covers the JSON envelope and an optional title.
pub(crate) const MAX_JSON_BODY_BYTES: usize = MAX_HTML_BYTES * 6 + 64 * 1024;
const DOCUMENT_CSP: &str = "sandbox allow-scripts allow-forms; default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; connect-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'self' http://tauri.localhost https://tauri.localhost tauri://localhost";
const HEIGHT_AND_LINK_BOOTSTRAP: &str = r#"<script>(function(){var pending=false;function measure(){pending=false;var root=document.documentElement,body=document.body;var height=Math.max(root?root.scrollHeight:0,root?root.offsetHeight:0,body?body.scrollHeight:0,body?body.offsetHeight:0);window.parent.postMessage({type:'prismlab.html-height',height:height},'*');}function schedule(){if(!pending){pending=true;window.requestAnimationFrame(measure);}}function observeBody(){if(observer&&document.body){observer.observe(document.body);}}var observer=null;if(window.ResizeObserver){observer=new ResizeObserver(schedule);if(document.documentElement){observer.observe(document.documentElement);}observeBody();}document.addEventListener('DOMContentLoaded',function(){observeBody();measure();},{once:true});window.addEventListener('load',function(){observeBody();measure();},{once:true});setTimeout(measure,0);function forwardLink(event){if(!event.isTrusted)return;var target=event.target;var link=target&&target.closest?target.closest('a[href]'):null;if(!link){return;}event.preventDefault();window.parent.postMessage({type:'prismlab.html-link',href:link.href},'*');}document.addEventListener('click',forwardLink,true);document.addEventListener('auxclick',forwardLink,true);})();</script>"#;

#[derive(Clone)]
pub(crate) struct HtmlSandboxStore {
    state: Arc<Mutex<StoreState>>,
}

#[derive(Default)]
struct StoreState {
    snapshots: HashMap<String, Arc<[u8]>>,
    insertion_order: VecDeque<String>,
}

impl HtmlSandboxStore {
    pub(crate) fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(StoreState::default())),
        }
    }

    fn publish(&self, html: String) -> Result<(String, usize), ApiError> {
        validate_html(&html)?;
        let bytes = html.into_bytes();
        let byte_count = bytes.len();
        let snapshot: Arc<[u8]> = Arc::from(bytes);
        let mut state = self.state.lock().map_err(|_| ApiError::storage())?;

        let render_id = loop {
            let candidate = fresh_render_id()?;
            if !state.snapshots.contains_key(&candidate) {
                break candidate;
            }
        };

        if state.snapshots.len() >= MAX_SNAPSHOTS {
            if let Some(oldest) = state.insertion_order.pop_front() {
                state.snapshots.remove(&oldest);
            }
        }
        state.snapshots.insert(render_id.clone(), snapshot);
        state.insertion_order.push_back(render_id.clone());
        Ok((render_id, byte_count))
    }

    fn get(&self, render_id: &str) -> Result<Option<Arc<[u8]>>, ApiError> {
        let state = self.state.lock().map_err(|_| ApiError::storage())?;
        Ok(state.snapshots.get(render_id).cloned())
    }
}

#[derive(Deserialize)]
struct PublishRequest {
    html: String,
    #[serde(default)]
    title: Option<String>,
}

#[derive(Serialize)]
struct PublishResponse {
    render_id: String,
    url: String,
    bytes: usize,
}

pub(crate) fn routes(store: HtmlSandboxStore) -> Router {
    Router::new()
        .route("/api/v1/html-sandbox", post(publish))
        .route("/sandbox/html/{render_id}", get(render))
        .layer(DefaultBodyLimit::max(MAX_JSON_BODY_BYTES))
        .with_state(store)
}

async fn publish(
    State(store): State<HtmlSandboxStore>,
    body: Result<Json<PublishRequest>, JsonRejection>,
) -> Result<Json<PublishResponse>, Response> {
    let Json(PublishRequest { html, title }) = body.map_err(|error| error.into_response())?;
    let _title = title;
    let (render_id, bytes) = store.publish(html).map_err(|error| error.into_response())?;
    Ok(Json(PublishResponse {
        url: format!("/sandbox/html/{render_id}"),
        render_id,
        bytes,
    }))
}

async fn render(
    State(store): State<HtmlSandboxStore>,
    Path(render_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if headers
        .get_all("sec-fetch-dest")
        .iter()
        .any(|destination| !destination.as_bytes().eq_ignore_ascii_case(b"iframe"))
    {
        return ApiError::forbidden().into_response();
    }
    if !is_valid_render_id(&render_id) {
        return ApiError::not_found().into_response();
    }
    let snapshot = match store.get(&render_id) {
        Ok(Some(snapshot)) => snapshot,
        Ok(None) => return ApiError::not_found().into_response(),
        Err(error) => return error.into_response(),
    };

    let mut response = Response::new(Body::from(inject_bootstrap(&snapshot)));
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(
        "content-security-policy",
        HeaderValue::from_static(DOCUMENT_CSP),
    );
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    headers.insert("x-dns-prefetch-control", HeaderValue::from_static("off"));
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert(
        "permissions-policy",
        HeaderValue::from_static("camera=(), microphone=(), geolocation=()"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        "x-prismlab-document-policy",
        HeaderValue::from_static("sandbox"),
    );
    response
}

fn validate_html(html: &str) -> Result<(), ApiError> {
    if html.is_empty() {
        return Err(ApiError::invalid());
    }
    if html.len() > MAX_HTML_BYTES {
        return Err(ApiError {
            status: StatusCode::PAYLOAD_TOO_LARGE,
            code: "html_too_large",
            message: "HTML 文档不能超过 512 KiB。",
        });
    }

    if contains_base_tag(html)
        || contains_meta_refresh(html)
        || html.to_ascii_lowercase().contains("allow-same-origin")
    {
        return Err(ApiError::invalid());
    }
    Ok(())
}

fn fresh_render_id() -> Result<String, ApiError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| ApiError::storage())?;
    let mut render_id = String::with_capacity(32);
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for byte in bytes {
        render_id.push(HEX[usize::from(byte >> 4)] as char);
        render_id.push(HEX[usize::from(byte & 0x0f)] as char);
    }
    Ok(render_id)
}

fn is_valid_render_id(render_id: &str) -> bool {
    render_id.len() == 32
        && render_id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn inject_bootstrap(snapshot: &[u8]) -> Vec<u8> {
    let insertion_index = bootstrap_insertion_index(snapshot);
    let mut rendered = Vec::with_capacity(snapshot.len() + HEIGHT_AND_LINK_BOOTSTRAP.len());
    rendered.extend_from_slice(&snapshot[..insertion_index]);
    rendered.extend_from_slice(HEIGHT_AND_LINK_BOOTSTRAP.as_bytes());
    rendered.extend_from_slice(&snapshot[insertion_index..]);
    rendered
}

fn bootstrap_insertion_index(snapshot: &[u8]) -> usize {
    let mut index = if snapshot.starts_with(b"\xEF\xBB\xBF") {
        3
    } else {
        0
    };
    while snapshot
        .get(index)
        .is_some_and(|byte| byte.is_ascii_whitespace())
    {
        index += 1;
    }

    const DOCTYPE: &[u8] = b"<!doctype";
    let Some(token) = snapshot.get(index..index + DOCTYPE.len()) else {
        return index;
    };
    if !token.eq_ignore_ascii_case(DOCTYPE)
        || !snapshot
            .get(index + DOCTYPE.len())
            .is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b'>')
    {
        return index;
    }

    // In WHATWG HTML5 DOCTYPE tokenization, the first literal `>` ends the
    // DOCTYPE token even if quotes appear inside it.
    match snapshot[index + DOCTYPE.len()..]
        .iter()
        .position(|byte| *byte == b'>')
    {
        Some(offset) => index + DOCTYPE.len() + offset + 1,
        None => index,
    }
}

fn contains_base_tag(html: &str) -> bool {
    let bytes = html.as_bytes();
    bytes
        .windows(b"<base".len())
        .enumerate()
        .any(|(index, token)| {
            token.eq_ignore_ascii_case(b"<base")
                && bytes.get(index + b"<base".len()).is_some_and(|next| {
                    next.is_ascii_whitespace() || *next == b'/' || *next == b'>'
                })
        })
}

fn contains_meta_refresh(html: &str) -> bool {
    let bytes = html.as_bytes();
    let mut search_from = 0;
    while search_from + b"<meta".len() <= bytes.len() {
        let Some(offset) = bytes[search_from..]
            .windows(b"<meta".len())
            .position(|window| window.eq_ignore_ascii_case(b"<meta"))
        else {
            return false;
        };
        let start = search_from + offset;
        let mut index = start + b"<meta".len();
        if !bytes
            .get(index)
            .is_some_and(|next| next.is_ascii_whitespace() || *next == b'/' || *next == b'>')
        {
            search_from = index;
            continue;
        }

        while index < bytes.len() {
            while bytes
                .get(index)
                .is_some_and(|byte| byte.is_ascii_whitespace())
            {
                index += 1;
            }
            if index >= bytes.len() {
                break;
            }
            if bytes[index] == b'>' {
                search_from = index + 1;
                break;
            }
            if bytes[index] == b'/' {
                index += 1;
                continue;
            }

            let name_start = index;
            while bytes.get(index).is_some_and(|byte| {
                !byte.is_ascii_whitespace() && *byte != b'/' && *byte != b'>' && *byte != b'='
            }) {
                index += 1;
            }
            if name_start == index {
                index += 1;
                continue;
            }
            let name = &bytes[name_start..index];
            while bytes
                .get(index)
                .is_some_and(|byte| byte.is_ascii_whitespace())
            {
                index += 1;
            }

            let mut value = &[][..];
            if bytes.get(index) == Some(&b'=') {
                index += 1;
                while bytes
                    .get(index)
                    .is_some_and(|byte| byte.is_ascii_whitespace())
                {
                    index += 1;
                }
                if let Some(quote @ (b'"' | b'\'')) = bytes.get(index).copied() {
                    index += 1;
                    let value_start = index;
                    while bytes.get(index).is_some_and(|byte| *byte != quote) {
                        index += 1;
                    }
                    value = &bytes[value_start..index];
                    if bytes.get(index).is_some() {
                        index += 1;
                    }
                } else {
                    let value_start = index;
                    while bytes
                        .get(index)
                        .is_some_and(|byte| !byte.is_ascii_whitespace() && *byte != b'>')
                    {
                        index += 1;
                    }
                    value = &bytes[value_start..index];
                }
            }
            let trimmed_value = value.trim_ascii();
            if name.eq_ignore_ascii_case(b"http-equiv")
                && (trimmed_value.eq_ignore_ascii_case(b"refresh") || trimmed_value.contains(&b'&'))
            {
                return true;
            }
        }
        if index >= bytes.len() {
            return false;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use axum::{
        Router,
        body::Body,
        http::{HeaderValue, Request, StatusCode, header},
        middleware,
        response::{IntoResponse, Response},
        routing::get,
    };
    use http_body_util::BodyExt;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use super::{
        DOCUMENT_CSP, HEIGHT_AND_LINK_BOOTSTRAP, HtmlSandboxStore, MAX_HTML_BYTES, MAX_SNAPSHOTS,
        inject_bootstrap, is_valid_render_id, validate_html,
    };

    const HOST: &str = "127.0.0.1:3847";
    const TOKEN: &str = "test-connection-token";
    const MAIN_CSP: &str = "default-src 'none'; script-src 'self'; worker-src 'self'; style-src 'self'; img-src 'self' data: blob:; frame-src 'self'; font-src 'self' data: blob:; connect-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";
    const EXPECTED_DOCUMENT_CSP: &str = "sandbox allow-scripts allow-forms; default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; connect-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'self' http://tauri.localhost https://tauri.localhost tauri://localhost";

    fn test_security() -> crate::security::Security {
        crate::security::Security {
            host: HOST.to_owned(),
            origin: format!("http://{HOST}"),
            token: Arc::new(TOKEN.to_owned()),
        }
    }

    fn protected_routes(store: HtmlSandboxStore) -> Router {
        super::routes(store).layer(middleware::from_fn_with_state(
            test_security(),
            crate::security::protect,
        ))
    }

    fn post_request(payload: Vec<u8>, with_bearer: bool) -> Request<Body> {
        let mut builder = Request::builder()
            .method("POST")
            .uri("/api/v1/html-sandbox")
            .header("host", HOST)
            .header("content-type", "application/json");
        if with_bearer {
            builder = builder.header("authorization", format!("Bearer {TOKEN}"));
        }
        builder.body(Body::from(payload)).unwrap()
    }

    fn get_request(uri: &str) -> Request<Body> {
        Request::builder()
            .uri(uri)
            .header("host", HOST)
            .body(Body::empty())
            .unwrap()
    }

    #[test]
    fn render_ids_are_strict_lowercase_hex() {
        assert!(is_valid_render_id("0123456789abcdef0123456789abcdef"));
        assert!(!is_valid_render_id("0123456789ABCDEF0123456789ABCDEF"));
        assert!(!is_valid_render_id("0123456789abcdef0123456789abcde"));
        assert!(!is_valid_render_id("0123456789abcdef0123456789abcdef0"));
        assert!(!is_valid_render_id("0123456789abcdef0123456789abcdeg"));
    }

    #[test]
    fn html_validation_rejects_empty_static_violations_and_over_limit() {
        assert!(validate_html("").is_err());
        assert!(validate_html("<BASE href='https://example.test'>").is_err());
        assert!(validate_html("<meta HTTP-EQUIV=\"REFRESH\" content='0;url=x'>").is_err());
        assert!(validate_html("<meta http-equiv='refresh' content='0;url=x'>").is_err());
        assert!(validate_html("<!-- ALLOW-SAME-ORIGIN -->").is_err());
        assert!(validate_html(&"x".repeat(MAX_HTML_BYTES)).is_ok());
        assert!(validate_html(&"x".repeat(MAX_HTML_BYTES + 1)).is_err());
    }

    #[test]
    fn html_validation_matches_base_tag_boundary_and_meta_refresh_forms() {
        assert!(validate_html("a<baseline").is_ok());
        assert!(validate_html("<meta ").is_ok());
        assert!(validate_html("<meta charset='utf-8' ").is_ok());
        for html in [
            "<base href=\"/\">",
            "<meta http-equiv=refresh content=\"0;url=...\">",
            "<meta http-equiv = \"refresh\" content=\"0;url=...\">",
            "<meta HTTP-EQUIV = 'REFRESH' content=\"0;url=...\">",
            "<meta http-equiv=\" refresh \" content=\"0;url=...\">",
            "<meta http-equiv=\"&#114;efresh\" content=\"0;url=...\">",
        ] {
            assert!(validate_html(html).is_err(), "{html}");
        }
    }

    #[test]
    fn bootstrap_follows_doctype_before_untrusted_markup() {
        let original = "\u{FEFF} \r\n<!DOCTYPE html><html><head></head><body>chart</body></html>";
        let rendered = String::from_utf8(inject_bootstrap(original.as_bytes())).unwrap();
        assert!(rendered.starts_with(&format!(
            "\u{FEFF} \r\n<!DOCTYPE html>{HEIGHT_AND_LINK_BOOTSTRAP}<html>"
        )));
    }

    #[test]
    fn bootstrap_stops_doctype_at_first_closing_bracket_ignoring_quotes() {
        let original = r#"<!DOCTYPE "><script>window.__early = true;</script>"#;
        let rendered = String::from_utf8(inject_bootstrap(original.as_bytes())).unwrap();
        assert!(rendered.starts_with(&format!("<!DOCTYPE \">{HEIGHT_AND_LINK_BOOTSTRAP}<script>")));
    }

    #[test]
    fn bootstrap_precedes_script_containing_body_close_and_unclosed_comment() {
        for original in [
            r#"<script>var end = "</body>";</script><p>fragment</p>"#,
            "<!-- unclosed fragment comment",
        ] {
            let rendered = String::from_utf8(inject_bootstrap(original.as_bytes())).unwrap();
            assert!(rendered.starts_with(HEIGHT_AND_LINK_BOOTSTRAP));
            assert!(rendered.ends_with(original));
        }
    }

    #[test]
    fn store_evicts_oldest_snapshot_at_capacity() {
        let store = HtmlSandboxStore::new();
        let mut ids = Vec::new();
        for index in 0..=MAX_SNAPSHOTS {
            let (render_id, _) = store.publish(format!("<p>{index}</p>")).unwrap();
            ids.push(render_id);
        }

        assert!(store.get(&ids[0]).unwrap().is_none());
        assert!(store.get(&ids[1]).unwrap().is_some());
        assert!(store.get(ids.last().unwrap()).unwrap().is_some());
        assert_eq!(store.state.lock().unwrap().snapshots.len(), MAX_SNAPSHOTS);
    }

    #[tokio::test]
    async fn post_requires_bearer_and_returns_opaque_snapshot_location() {
        let store = HtmlSandboxStore::new();
        let app = protected_routes(store);
        let payload = serde_json::to_vec(&json!({
            "html": "<!doctype html><html><body><p>Chart</p></body></html>",
            "title": "Chart"
        }))
        .unwrap();

        let unauthorized = app
            .clone()
            .oneshot(post_request(payload.clone(), false))
            .await
            .unwrap();
        assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

        let response = app.oneshot(post_request(payload, true)).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let body = response.into_body().collect().await.unwrap().to_bytes();
        let result: Value = serde_json::from_slice(&body).unwrap();
        let render_id = result["render_id"].as_str().unwrap();
        assert!(is_valid_render_id(render_id));
        let expected_url = format!("/sandbox/html/{render_id}");
        assert_eq!(result["url"].as_str(), Some(expected_url.as_str()));
        assert_eq!(
            result["bytes"].as_u64(),
            Some("<!doctype html><html><body><p>Chart</p></body></html>".len() as u64)
        );
    }

    #[tokio::test]
    async fn post_rejects_html_larger_than_512_kib_with_payload_too_large() {
        let app = protected_routes(HtmlSandboxStore::new());
        let payload =
            serde_json::to_vec(&json!({ "html": "x".repeat(MAX_HTML_BYTES + 1) })).unwrap();
        let response = app.oneshot(post_request(payload, true)).await.unwrap();
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn sandbox_response_keeps_its_csp_injects_bootstrap_and_preserves_snapshot() {
        let store = HtmlSandboxStore::new();
        let original = "<!doctype html><html><body><a href=\"https://example.test/chart\">open</a><p>chart</p></body></html>";
        let (render_id, _) = store.publish(original.to_owned()).unwrap();
        let app = protected_routes(store.clone());
        let response = app
            .oneshot(get_request(&format!("/sandbox/html/{render_id}")))
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let headers = response.headers();
        assert_eq!(headers[header::CONTENT_TYPE], "text/html; charset=utf-8");
        assert_eq!(headers["content-security-policy"], EXPECTED_DOCUMENT_CSP);
        assert_eq!(DOCUMENT_CSP, EXPECTED_DOCUMENT_CSP);
        assert!(DOCUMENT_CSP.contains("connect-src 'none'"));
        assert!(!DOCUMENT_CSP.contains("allow-same-origin"));
        assert_eq!(headers["x-content-type-options"], "nosniff");
        assert_eq!(headers["x-dns-prefetch-control"], "off");
        assert_eq!(headers["referrer-policy"], "no-referrer");
        assert_eq!(
            headers["permissions-policy"],
            "camera=(), microphone=(), geolocation=()"
        );
        assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        assert!(!headers.contains_key("x-frame-options"));
        assert!(!headers.contains_key("x-prismlab-document-policy"));

        let body = response.into_body().collect().await.unwrap().to_bytes();
        let rendered = String::from_utf8(body.to_vec()).unwrap();
        assert!(rendered.contains("prismlab.html-height"));
        assert!(rendered.contains("ResizeObserver"));
        assert!(rendered.contains("prismlab.html-link"));
        assert!(rendered.contains("function forwardLink(event){if(!event.isTrusted)return;"));
        assert!(rendered.contains("event.preventDefault()"));
        assert!(rendered.contains("DOMContentLoaded"));
        assert!(rendered.contains("window.addEventListener('load'"));
        assert!(rendered.contains("setTimeout(measure,0)"));
        assert!(rendered.contains("document.addEventListener('click'"));
        assert!(rendered.contains("document.addEventListener('auxclick'"));
        assert!(rendered.starts_with("<!doctype html><script>"));
        assert_eq!(
            &*store.get(&render_id).unwrap().unwrap(),
            original.as_bytes()
        );
    }

    #[tokio::test]
    async fn sandbox_route_rejects_non_iframe_fetch_dest_but_allows_iframe() {
        let store = HtmlSandboxStore::new();
        let (render_id, _) = store.publish("<p>chart</p>".to_owned()).unwrap();
        let app = protected_routes(store);

        let mut document = get_request(&format!("/sandbox/html/{render_id}"));
        document
            .headers_mut()
            .insert("sec-fetch-dest", HeaderValue::from_static("document"));
        let response = app.clone().oneshot(document).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        let mut iframe = get_request(&format!("/sandbox/html/{render_id}"));
        iframe
            .headers_mut()
            .insert("sec-fetch-dest", HeaderValue::from_static("IFRAME"));
        let response = app.oneshot(iframe).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn ordinary_route_cannot_use_sandbox_marker_to_weaken_security() {
        async fn rogue_policy() -> Response {
            let mut response = "ordinary".into_response();
            let headers = response.headers_mut();
            headers.insert(
                "content-security-policy",
                HeaderValue::from_static(DOCUMENT_CSP),
            );
            headers.insert(
                "x-prismlab-document-policy",
                HeaderValue::from_static("sandbox"),
            );
            response
        }

        let app = Router::new().route("/ordinary", get(rogue_policy)).layer(
            middleware::from_fn_with_state(test_security(), crate::security::protect),
        );
        let response = app.oneshot(get_request("/ordinary")).await.unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        let headers = response.headers();
        assert_eq!(headers["content-security-policy"], MAIN_CSP);
        assert!(
            headers["content-security-policy"]
                .to_str()
                .unwrap()
                .contains("script-src 'self'")
        );
        assert!(
            headers["content-security-policy"]
                .to_str()
                .unwrap()
                .contains("style-src 'self'")
        );
        assert!(
            headers["content-security-policy"]
                .to_str()
                .unwrap()
                .contains("frame-src 'self'")
        );
        assert_eq!(headers["x-frame-options"], "DENY");
        assert!(!headers.contains_key("x-prismlab-document-policy"));
    }

    #[tokio::test]
    async fn malformed_and_unknown_render_ids_return_not_found() {
        let app = protected_routes(HtmlSandboxStore::new());
        for uri in [
            "/sandbox/html/not-an-id",
            "/sandbox/html/0123456789ABCDEF0123456789ABCDEF",
            "/sandbox/html/00000000000000000000000000000000",
        ] {
            let response = app.clone().oneshot(get_request(uri)).await.unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{uri}");
        }
    }
}
