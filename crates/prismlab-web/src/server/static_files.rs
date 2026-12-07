//! Built web assets, served from the same handle that passed validation.
//!
//! Threat model: a process that can write `web_dir` can already replace
//! index.html or the bundled JS, so these checks are defense in depth. Their
//! goal is one resolution per request: the file that is validated is the file
//! that is sent, instead of validating one path and letting a second open
//! follow a link swapped in afterwards. Residual window: a link swapped into
//! the canonical path between `canonicalize` and `open` is still followed;
//! the handle checks (regular file, one link, size cap) then apply to it.
//!
//! Range and conditional requests are not handled: every response is
//! `Cache-Control: no-store` and no client issues ranges for these assets.

use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    http::{HeaderValue, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use tokio::io::AsyncReadExt;
use tokio_util::io::ReaderStream;

use crate::error::ApiError;

/// The largest bundled asset is ~3.2 MB; far larger files are not build output.
pub(super) const MAX_ASSET_BYTES: u64 = 64 * 1024 * 1024;

pub(super) fn routes(root: PathBuf) -> Router {
    Router::new()
        .fallback(serve)
        .with_state(Arc::<Path>::from(root))
}

pub(super) enum Asset {
    NotFound,
    /// A directory with a valid index.html, requested without a trailing slash.
    Redirect,
    File(Opened),
}

pub(super) struct Opened {
    pub(super) file: File,
    pub(super) len: u64,
    modified: Option<SystemTime>,
    content_type: &'static str,
}

async fn serve(State(root): State<Arc<Path>>, request: Request) -> Response {
    let Some(relative) = relative_path(request.uri().path()) else {
        return ApiError::not_found().into_response();
    };
    let slash = request.uri().path().ends_with('/');
    let asset =
        tokio::task::spawn_blocking(move || open_asset(&root, &relative, slash, MAX_ASSET_BYTES))
            .await
            .unwrap_or(Asset::NotFound);
    // As before, the path is validated first: unknown paths stay 404 for any method.
    let get = request.method() == Method::GET;
    let head = request.method() == Method::HEAD;
    match asset {
        Asset::NotFound => ApiError::not_found().into_response(),
        _ if !get && !head => method_not_allowed(),
        Asset::Redirect => redirect(request.uri()),
        Asset::File(opened) => respond(opened, head),
    }
}

/// Rejects traversal, separators and Windows drive or stream syntax before
/// anything touches the filesystem.
fn relative_path(path: &str) -> Option<String> {
    let decoded = percent_encoding::percent_decode_str(path)
        .decode_utf8()
        .ok()?;
    if decoded.split('/').any(|part| matches!(part, "." | ".."))
        || decoded.contains(['\\', '\0', ':'])
    {
        return None;
    }
    Some(decoded.trim_start_matches('/').to_owned())
}

/// Resolves the request once, opens that canonical path once and checks only
/// the handle afterwards, so the checked file is the served file.
pub(super) fn open_asset(root: &Path, relative: &str, slash: bool, limit: u64) -> Asset {
    let mut path = root.join(relative);
    let directory = path.is_dir();
    if directory {
        path.push("index.html");
    }
    let Ok(canonical) = std::fs::canonicalize(&path) else {
        return Asset::NotFound;
    };
    // Canonical containment keeps a linked asset outside the build directory out.
    if !canonical.starts_with(root) {
        return Asset::NotFound;
    }
    let Ok(file) = File::open(&canonical) else {
        return Asset::NotFound;
    };
    // From here on only the handle is consulted, never the path.
    let Ok(metadata) = file.metadata() else {
        return Asset::NotFound;
    };
    if !metadata.is_file() || metadata.len() > limit || !super::single_link_handle(&file) {
        return Asset::NotFound;
    }
    if directory && !slash {
        return Asset::Redirect;
    }
    Asset::File(Opened {
        file,
        len: metadata.len(),
        modified: metadata.modified().ok(),
        // Named after the requested path, as `ServeDir` did.
        content_type: content_type(&path),
    })
}

fn respond(opened: Opened, head: bool) -> Response {
    let Opened {
        file,
        len,
        modified,
        content_type,
    } = opened;
    let body = if head {
        Body::empty()
    } else {
        // Never send more than the validated length, even if the file grows.
        let reader = tokio::fs::File::from_std(file).take(len);
        Body::from_stream(ReaderStream::with_capacity(reader, 64 * 1024))
    };
    let mut response = Response::new(body);
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    if let Some(value) = modified.and_then(http_date) {
        headers.insert(header::LAST_MODIFIED, value);
    }
    response
}

fn method_not_allowed() -> Response {
    let mut response = StatusCode::METHOD_NOT_ALLOWED.into_response();
    response
        .headers_mut()
        .insert(header::ALLOW, HeaderValue::from_static("GET,HEAD"));
    response
}

fn redirect(uri: &Uri) -> Response {
    let location = match uri.query() {
        Some(query) => format!("{}/?{query}", uri.path()),
        None => format!("{}/", uri.path()),
    };
    let Ok(location) = HeaderValue::from_str(&location) else {
        return ApiError::not_found().into_response();
    };
    let mut response = StatusCode::TEMPORARY_REDIRECT.into_response();
    response.headers_mut().insert(header::LOCATION, location);
    response
}

/// The values `mime_guess` 2.0.5 gave the previous `ServeDir` for what a web
/// build emits; anything else is opaque bytes (never sniffed, see nosniff).
fn content_type(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("html" | "htm") => "text/html",
        Some("css") => "text/css",
        Some("js") => "text/javascript",
        Some("mjs") => "application/javascript",
        Some("json") => "application/json",
        Some("webmanifest") => "application/manifest+json",
        Some("map" | "txt") => "text/plain",
        Some("md") => "text/markdown",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("wasm") => "application/wasm",
        Some("woff") => "application/font-woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("otf") => "application/font-sfnt",
        Some("icc") => "application/vnd.iccprofile",
        _ => "application/octet-stream",
    }
}

/// IMF-fixdate (RFC 9110 §5.6.7), e.g. `Sun, 06 Nov 1994 08:49:37 GMT`.
/// Times before 1970 or after 9999 get no header.
pub(super) fn http_date(time: SystemTime) -> Option<HeaderValue> {
    const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let seconds = time.duration_since(UNIX_EPOCH).ok()?.as_secs();
    let (days, second_of_day) = (seconds / 86_400, seconds % 86_400);
    // Civil date from days since 1970-01-01 (H. Hinnant's `civil_from_days`).
    let shifted = days + 719_468;
    let era = shifted / 146_097;
    let day_of_era = shifted % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    if year > 9999 {
        return None;
    }
    let text = format!(
        "{}, {day:02} {} {year} {:02}:{:02}:{:02} GMT",
        WEEKDAYS[(days % 7) as usize],
        MONTHS[(month - 1) as usize],
        second_of_day / 3_600,
        second_of_day / 60 % 60,
        second_of_day % 60,
    );
    HeaderValue::from_str(&text).ok()
}
