//! Authenticated, process-local desktop update status, changelog, SHA-256 verified
//! download, and release-manifest checks.

use std::{
    cmp::Ordering,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering as AtomicOrdering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    http::StatusCode,
    routing::{get, post},
};
use hyper::Uri;
use ring::digest::{Context as DigestContext, SHA256};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::error::ApiError;

const DEFAULT_MANIFEST_URL: &str = "https://prismlab.wmxs.tech/updates/latest.json";
const DEFAULT_CHANGELOG_URL: &str = "https://prismlab.wmxs.tech/updates/changelog.json";
const DEFAULT_RELEASE_PAGE_URL: &str = "https://github.com/wmfan2002-cloud/PrismLab/releases";
const LOCAL_MANIFEST_SOURCE: &str = "file://local-manifest";
const MANIFEST_LIMIT: usize = 256 * 1024;
const INSTALLER_LIMIT: u64 = 512 * 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);
const MAX_CHANGELOG_ENTRIES: usize = 24;
const STALE_PART_AGE: Duration = Duration::from_secs(10 * 60);
const STALE_INSTALLER_AGE: Duration = Duration::from_secs(24 * 60 * 60);
#[cfg(not(test))]
const STARTUP_CLEANUP_RETRY_ATTEMPTS: usize = 5;
#[cfg(not(test))]
const STARTUP_CLEANUP_RETRY_DELAY: Duration = Duration::from_secs(2);
const REAPER_CLEANUP_RETRY_ATTEMPTS: usize = 6;
const REAPER_CLEANUP_RETRY_DELAY: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
struct ChangelogEntry {
    version: String,
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    title: Option<String>,
    notes: String,
    #[serde(default)]
    release_page_url: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum DownloadPhase {
    Idle,
    Downloading,
    Verifying,
    Ready,
    Installing,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum InstallAction {
    #[cfg_attr(not(windows), allow(dead_code))]
    RunInstaller,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    OpenDmg,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
struct AppUpdateDownloadState {
    phase: DownloadPhase,
    version: Option<String>,
    downloaded_bytes: u64,
    total_bytes: Option<u64>,
    progress_percent: Option<u8>,
    verified_sha256: Option<String>,
    file_name: Option<String>,
    error: Option<String>,
}

impl Default for AppUpdateDownloadState {
    fn default() -> Self {
        Self {
            phase: DownloadPhase::Idle,
            version: None,
            downloaded_bytes: 0,
            total_bytes: None,
            progress_percent: None,
            verified_sha256: None,
            file_name: None,
            error: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
struct AppUpdateView {
    current_version: String,
    status: UpdateStatus,
    latest_version: Option<String>,
    release_notes: Option<String>,
    release_date: Option<String>,
    download_url: Option<String>,
    download_sha256: Option<String>,
    can_in_app_install: bool,
    install_action: Option<InstallAction>,
    release_page_url: Option<String>,
    changelog_url: Option<String>,
    changelog: Vec<ChangelogEntry>,
    download: AppUpdateDownloadState,
    manifest_url: String,
    configured: bool,
    checked_at_ms: Option<u64>,
    error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum UpdateStatus {
    Idle,
    Checking,
    UpToDate,
    Available,
    Unconfigured,
    Error,
}

#[derive(Clone, Debug)]
struct VerifiedInstaller {
    version: String,
    sha256: String,
    path: PathBuf,
    file_name: String,
}

#[derive(Clone)]
struct AppUpdateState {
    view: Arc<Mutex<AppUpdateView>>,
    verified_installer: Arc<Mutex<Option<VerifiedInstaller>>>,
}

#[derive(Debug, Deserialize)]
struct Manifest {
    version: String,
    #[serde(default)]
    pub_date: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    release_page_url: Option<String>,
    #[serde(default)]
    changelog_url: Option<String>,
    #[serde(default)]
    changelog: Option<Vec<ChangelogEntry>>,
    #[serde(default)]
    platforms: Option<std::collections::HashMap<String, Platform>>,
    #[serde(default)]
    download_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Platform {
    url: String,
    #[serde(default)]
    sha256: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ChangelogPayload {
    List(Vec<ChangelogEntry>),
    Wrapped { entries: Vec<ChangelogEntry> },
}

pub(crate) fn routes() -> Router {
    #[cfg(not(test))]
    spawn_startup_cleanup();
    let state = AppUpdateState {
        view: Arc::new(Mutex::new(initial_view())),
        verified_installer: Arc::new(Mutex::new(None)),
    };
    Router::new()
        .route("/api/v1/app/update", get(get_update))
        .route("/api/v1/app/update/check", post(check_update))
        .route("/api/v1/app/update/download", post(start_download))
        .route("/api/v1/app/update/install", post(install_update))
        .route("/api/v1/app/update/open-download", post(open_download))
        .with_state(state)
}

fn bundled_changelog() -> Vec<ChangelogEntry> {
    vec![ChangelogEntry {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        date: Some("2026-12-07".to_owned()),
        title: Some("多 Agent 协作升级、渐进光谱思考滑块与工作区零污染".to_owned()),
        notes: [
            "### 核心亮点",
            "- **全量 Agent 思考等级适配**：支持读取上游模型元数据与自定义思考档位；现代 Claude Code 全模型放开 `ultracode` 与 Fast 模式。",
            "- **DeepSeek Harness & Grok Build 接入**：补齐自定义 API 渠道、本地模型发现与 ACP 双角色协作。",
            "- **工作区零污染锁迁移**：工作区独占锁迁移至私有应用数据目录，打开桌面或项目文件夹不再生成 `.prismlab-owner.*`。",
            "- **内置工具与应用内更新**：设置页新增「内置浏览器与工具」面板、渐进光谱思考滑块、可选界面视觉特效及 SHA-256 校验的应用内更新。",
        ]
        .join("\n"),
        release_page_url: Some(format!(
            "{DEFAULT_RELEASE_PAGE_URL}/tag/v{}",
            env!("CARGO_PKG_VERSION")
        )),
    }]
}

fn resolved_manifest_url() -> String {
    std::env::var("PRISMLAB_UPDATE_MANIFEST_URL")
        .unwrap_or_else(|_| DEFAULT_MANIFEST_URL.to_owned())
        .trim()
        .to_owned()
}

fn initial_view() -> AppUpdateView {
    let manifest_url = resolved_manifest_url();
    let configured = !is_placeholder_url(&manifest_url) && safe_web_url(&manifest_url).is_some();
    let changelog = bundled_changelog();
    AppUpdateView {
        current_version: env!("CARGO_PKG_VERSION").to_owned(),
        status: UpdateStatus::Idle,
        latest_version: None,
        release_notes: changelog.first().map(|entry| entry.notes.clone()),
        release_date: changelog.first().and_then(|entry| entry.date.clone()),
        download_url: None,
        download_sha256: None,
        can_in_app_install: false,
        install_action: None,
        release_page_url: Some(DEFAULT_RELEASE_PAGE_URL.to_owned()),
        changelog_url: Some(DEFAULT_CHANGELOG_URL.to_owned()),
        changelog,
        download: AppUpdateDownloadState::default(),
        manifest_url: manifest_label(&manifest_url),
        configured,
        checked_at_ms: None,
        error: None,
    }
}

async fn get_update(
    axum::extract::State(state): axum::extract::State<AppUpdateState>,
) -> Result<Json<AppUpdateView>, ApiError> {
    state
        .view
        .lock()
        .map(|view| Json(view.clone()))
        .map_err(|_| ApiError::storage())
}

async fn check_update(
    axum::extract::State(state): axum::extract::State<AppUpdateState>,
) -> Result<Json<AppUpdateView>, ApiError> {
    {
        let mut view = state.view.lock().map_err(|_| ApiError::storage())?;
        view.status = UpdateStatus::Checking;
        view.error = None;
    }

    let mut next = resolve_update().await;
    let mut view = state.view.lock().map_err(|_| ApiError::storage())?;
    let same_target = view.download.phase != DownloadPhase::Idle
        && view.download.version.as_deref() == next.latest_version.as_deref()
        && view.download_sha256.as_deref() == next.download_sha256.as_deref();
    if same_target
        || matches!(
            view.download.phase,
            DownloadPhase::Downloading | DownloadPhase::Verifying
        )
    {
        next.download = view.download.clone();
    } else if let Ok(mut verified) = state.verified_installer.lock() {
        *verified = None;
    }
    *view = next.clone();
    Ok(Json(next))
}

async fn resolve_update() -> AppUpdateView {
    let local_file =
        std::env::var_os("PRISMLAB_UPDATE_MANIFEST_FILE").filter(|value| !value.is_empty());
    if let Some(path) = local_file {
        let path = PathBuf::from(path);
        let raw = tokio::task::spawn_blocking(move || read_bounded_file(&path)).await;
        return match raw {
            Ok(Ok(bytes)) => manifest_view(&bytes, LOCAL_MANIFEST_SOURCE, true, now_ms()),
            _ => error_view(LOCAL_MANIFEST_SOURCE, true, "无法读取本机更新清单。"),
        };
    }

    let configured_url = resolved_manifest_url();
    let manifest_url = configured_url.as_str();
    if is_placeholder_url(manifest_url) {
        return unconfigured_view(manifest_url);
    }

    if safe_web_url(manifest_url).is_none() {
        return error_view(
            manifest_url,
            true,
            "更新清单地址须使用 HTTPS，或本机回环 HTTP。",
        );
    }

    let url = manifest_url.to_owned();
    let fetched = tokio::task::spawn_blocking(move || fetch_bounded(&url)).await;
    let mut view = match fetched {
        Ok(Ok(bytes)) => manifest_view(&bytes, manifest_url, true, now_ms()),
        _ => return error_view(manifest_url, true, "无法在 10 秒内取得有效更新清单。"),
    };

    if view.status != UpdateStatus::Error && view.changelog.len() <= 1 {
        let changelog_url = view
            .changelog_url
            .clone()
            .or_else(|| derive_sibling_changelog_url(manifest_url));
        if let Some(remote_changelog_url) = changelog_url
            && safe_web_url(&remote_changelog_url).is_some()
        {
            let fetch_url = remote_changelog_url.clone();
            if let Ok(Ok(bytes)) =
                tokio::task::spawn_blocking(move || fetch_bounded(&fetch_url)).await
                && let Some(entries) = parse_changelog_bytes(&bytes)
            {
                view.changelog = entries;
                view.changelog_url = Some(remote_changelog_url);
            }
        }
    }
    view
}

fn derive_sibling_changelog_url(manifest_url: &str) -> Option<String> {
    let parsed = safe_web_url(manifest_url)?;
    let scheme = parsed.scheme_str()?;
    let authority = parsed.authority()?.as_str();
    let path = parsed.path();
    let prefix = path.rsplit_once('/').map_or("", |(dir, _)| dir);
    let candidate = format!("{scheme}://{authority}{prefix}/changelog.json");
    safe_web_url(&candidate).map(|_| candidate)
}

fn sanitize_changelog(entries: Vec<ChangelogEntry>) -> Vec<ChangelogEntry> {
    entries
        .into_iter()
        .filter(|entry| !entry.version.trim().is_empty() && !entry.notes.trim().is_empty())
        .take(MAX_CHANGELOG_ENTRIES)
        .map(|mut entry| {
            entry.version = entry.version.trim().trim_start_matches('v').to_owned();
            entry.release_page_url = entry
                .release_page_url
                .as_deref()
                .filter(|url| safe_web_url(url).is_some())
                .map(str::to_owned);
            entry
        })
        .collect()
}

fn parse_changelog_bytes(bytes: &[u8]) -> Option<Vec<ChangelogEntry>> {
    if bytes.len() > MANIFEST_LIMIT {
        return None;
    }
    let payload = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let parsed = serde_json::from_slice::<ChangelogPayload>(payload).ok()?;
    let entries = match parsed {
        ChangelogPayload::List(entries) => entries,
        ChangelogPayload::Wrapped { entries } => entries,
    };
    let clean = sanitize_changelog(entries);
    (!clean.is_empty()).then_some(clean)
}

fn current_platform_key() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some("windows-x86_64"),
        ("linux", "x86_64") => Some("linux-x86_64"),
        ("linux", "aarch64") => Some("linux-aarch64"),
        ("macos", "aarch64") => Some("macos-aarch64"),
        ("macos", "x86_64") => Some("macos-x86_64"),
        _ if cfg!(windows) => Some("windows-x86_64"),
        _ => None,
    }
}

fn manifest_view(
    bytes: &[u8],
    manifest_url: &str,
    configured: bool,
    checked_at_ms: u64,
) -> AppUpdateView {
    manifest_view_for_platform(
        bytes,
        manifest_url,
        configured,
        checked_at_ms,
        current_platform_key(),
    )
}

fn manifest_view_for_platform(
    bytes: &[u8],
    manifest_url: &str,
    configured: bool,
    checked_at_ms: u64,
    platform_key: Option<&str>,
) -> AppUpdateView {
    let mut view = initial_view();
    view.manifest_url = manifest_label(manifest_url);
    view.configured = configured;
    view.checked_at_ms = Some(checked_at_ms);

    if bytes.len() > MANIFEST_LIMIT {
        return fail_view(view, "更新清单超过 256 KiB。".to_owned());
    }
    let payload = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let Ok(manifest) = serde_json::from_slice::<Manifest>(payload) else {
        return fail_view(view, "更新清单格式无效。".to_owned());
    };
    let Some(version_order) = compare_versions(&manifest.version, &view.current_version) else {
        return fail_view(view, "更新清单中的版本号无效。".to_owned());
    };

    let platform_entry = platform_key
        .and_then(|key| {
            manifest
                .platforms
                .as_ref()
                .and_then(|platforms| platforms.get(key))
        })
        .filter(|platform| platform.sha256.as_deref().is_some_and(valid_sha256))
        .filter(|platform| safe_web_url(&platform.url).is_some());
    let platform_download = platform_entry.map(|platform| platform.url.clone());
    let download_sha256 = platform_entry
        .and_then(|platform| platform.sha256.as_deref())
        .map(str::to_ascii_lowercase);
    let fallback_download = if manifest.platforms.is_none() {
        manifest
            .download_url
            .as_deref()
            .filter(|url| safe_web_url(url).is_some())
            .map(str::to_owned)
    } else {
        None
    };
    let release_page_url = manifest
        .release_page_url
        .as_deref()
        .filter(|url| safe_web_url(url).is_some())
        .map(str::to_owned)
        .or_else(|| Some(DEFAULT_RELEASE_PAGE_URL.to_owned()));
    let changelog_url = manifest
        .changelog_url
        .as_deref()
        .filter(|url| safe_web_url(url).is_some())
        .map(str::to_owned)
        .or_else(|| derive_sibling_changelog_url(manifest_url));

    let download_url = platform_download.or(fallback_download);
    view.status = if version_order == Ordering::Greater {
        UpdateStatus::Available
    } else {
        UpdateStatus::UpToDate
    };
    view.latest_version = Some(manifest.version.clone());
    view.release_notes = manifest.notes.clone();
    view.release_date = manifest.pub_date.clone();
    view.download_url = download_url.clone();
    view.download_sha256 = download_sha256.clone();
    let install_action = (platform_key == current_platform_key())
        .then(current_install_action)
        .flatten()
        .filter(|_| download_url.is_some() && download_sha256.is_some());
    view.can_in_app_install = install_action.is_some();
    view.install_action = install_action;
    view.release_page_url = release_page_url.clone();
    view.changelog_url = changelog_url;

    if let Some(entries) = manifest.changelog {
        let clean = sanitize_changelog(entries);
        if !clean.is_empty() {
            view.changelog = clean;
        }
    } else if let Some(notes) = manifest.notes.filter(|text| !text.trim().is_empty()) {
        let clean_ver = manifest.version.trim().trim_start_matches('v').to_owned();
        if !view.changelog.iter().any(|item| item.version == clean_ver) {
            view.changelog.insert(
                0,
                ChangelogEntry {
                    version: clean_ver,
                    date: manifest.pub_date,
                    title: None,
                    notes,
                    release_page_url,
                },
            );
            view.changelog.truncate(MAX_CHANGELOG_ENTRIES);
        }
    }
    view
}

async fn start_download(
    axum::extract::State(state): axum::extract::State<AppUpdateState>,
) -> Result<Json<AppUpdateView>, ApiError> {
    if current_install_action().is_none() {
        return Err(ApiError {
            status: StatusCode::CONFLICT,
            code: "app_update_in_app_unsupported",
            message: "当前平台暂不支持打开应用更新包，请使用浏览器下载更新。",
        });
    }

    let (version, url, expected_sha256, file_name) = {
        let mut view = state.view.lock().map_err(|_| ApiError::storage())?;
        if matches!(
            view.download.phase,
            DownloadPhase::Downloading | DownloadPhase::Verifying
        ) {
            return Ok(Json(view.clone()));
        }
        if view.status != UpdateStatus::Available {
            return Err(ApiError {
                status: StatusCode::CONFLICT,
                code: "app_update_not_available",
                message: "当前没有可下载的新版本，请先检查更新。",
            });
        }
        let version = view
            .latest_version
            .clone()
            .and_then(|v| sanitize_version_for_filename(&v))
            .ok_or(ApiError {
                status: StatusCode::CONFLICT,
                code: "app_update_download_unavailable",
                message: "更新清单版本号无效，无法在应用内下载。",
            })?;
        let url = view
            .download_url
            .as_deref()
            .filter(|raw| safe_web_url(raw).is_some())
            .map(str::to_owned)
            .ok_or(ApiError {
                status: StatusCode::CONFLICT,
                code: "app_update_download_unavailable",
                message: "尚无可验证的更新下载地址，请先检查更新。",
            })?;
        let expected_sha256 = view
            .download_sha256
            .as_deref()
            .filter(|hash| valid_sha256(hash))
            .map(str::to_ascii_lowercase)
            .ok_or(ApiError {
                status: StatusCode::CONFLICT,
                code: "app_update_sha256_missing",
                message: "该版本缺少 SHA-256 校验值，请改用浏览器下载。",
            })?;

        if view.download.phase == DownloadPhase::Ready
            && view.download.version.as_deref() == Some(version.as_str())
            && view.download.verified_sha256.as_deref() == Some(expected_sha256.as_str())
            && state
                .verified_installer
                .lock()
                .ok()
                .and_then(|guard| guard.as_ref().map(|item| item.path.is_file()))
                .unwrap_or(false)
        {
            return Ok(Json(view.clone()));
        }

        let file_name = update_file_name(&version);
        view.download = AppUpdateDownloadState {
            phase: DownloadPhase::Downloading,
            version: Some(version.clone()),
            downloaded_bytes: 0,
            total_bytes: None,
            progress_percent: Some(0),
            verified_sha256: None,
            file_name: Some(file_name.clone()),
            error: None,
        };
        (version, url, expected_sha256, file_name)
    };

    let worker_state = state.clone();
    let worker_version = version.clone();
    let worker_file_name = file_name.clone();
    let spawn_result = thread::Builder::new()
        .name("prismlab-update-download".to_owned())
        .spawn(move || {
            run_verified_download(
                worker_state,
                worker_version,
                url,
                expected_sha256,
                worker_file_name,
            );
        });
    if spawn_result.is_err() {
        let mut view = state.view.lock().map_err(|_| ApiError::storage())?;
        view.download.phase = DownloadPhase::Error;
        view.download.error = Some("无法启动更新下载任务，请稍后重试。".to_owned());
        return Err(ApiError::storage());
    }

    let snapshot = state
        .view
        .lock()
        .map(|view| view.clone())
        .map_err(|_| ApiError::storage())?;
    Ok(Json(snapshot))
}

fn run_verified_download(
    state: AppUpdateState,
    version: String,
    url: String,
    expected_sha256: String,
    file_name: String,
) {
    let dir = match ensure_updates_directory() {
        Ok(dir) => dir,
        Err(message) => {
            set_download_error(&state, message);
            return;
        }
    };
    let final_path = dir.join(&file_name);
    let part_name = format!("{file_name}.part");
    let headers_name = format!("{file_name}.headers");
    let part_path = dir.join(&part_name);
    let headers_path = dir.join(&headers_name);

    // Sweep older installer artifacts before writing the new download so the
    // updates cache never accumulates stale installers across upgrades.
    cleanup_stale_files_except(
        &dir,
        &[
            file_name.as_str(),
            part_name.as_str(),
            headers_name.as_str(),
        ],
    );

    let _ = fs::remove_file(&part_path);
    let _ = fs::remove_file(&headers_path);

    let outcome = stream_download_and_verify(
        &state,
        &url,
        &part_path,
        &headers_path,
        &final_path,
        &expected_sha256,
    );
    let _ = fs::remove_file(&headers_path);

    match outcome {
        Ok((bytes_written, verified_hash)) => {
            if let Ok(mut verified) = state.verified_installer.lock() {
                *verified = Some(VerifiedInstaller {
                    version: version.clone(),
                    sha256: verified_hash.clone(),
                    path: final_path,
                    file_name: file_name.clone(),
                });
            }
            if let Ok(mut view) = state.view.lock() {
                view.download = AppUpdateDownloadState {
                    phase: DownloadPhase::Ready,
                    version: Some(version),
                    downloaded_bytes: bytes_written,
                    total_bytes: Some(bytes_written),
                    progress_percent: Some(100),
                    verified_sha256: Some(verified_hash),
                    file_name: Some(file_name),
                    error: None,
                };
            }
        }
        Err(message) => {
            let _ = fs::remove_file(&part_path);
            set_download_error(&state, message);
        }
    }
}

fn set_download_error(state: &AppUpdateState, message: String) {
    if let Ok(mut view) = state.view.lock() {
        view.download.phase = DownloadPhase::Error;
        view.download.error = Some(message);
    }
}

fn stream_download_and_verify(
    state: &AppUpdateState,
    url: &str,
    part_path: &Path,
    headers_path: &Path,
    final_path: &Path,
    expected_sha256: &str,
) -> Result<(u64, String), String> {
    let mut part_file =
        File::create(part_path).map_err(|_| "无法在本地更新目录创建临时安装包文件。".to_owned())?;
    let mut command = curl_command();
    let mut child = command
        .args([
            "--disable",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--max-redirs",
            "5",
            "--proto",
            "=http,https",
            "--proto-redir",
            "=https",
            "--max-time",
            "600",
            "--max-filesize",
            "536870912",
            "--dump-header",
        ])
        .arg(headers_path)
        .args(["--url", url])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "无法启动系统下载工具，请改用浏览器下载。".to_owned())?;

    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "无法读取下载流，请改用浏览器下载。".to_owned())?;

    let mut digest = DigestContext::new(&SHA256);
    let mut buffer = [0u8; 64 * 1024];
    let mut downloaded: u64 = 0;
    let mut last_reported: u64 = 0;
    let mut total_bytes: Option<u64> = None;
    let deadline = Instant::now() + DOWNLOAD_TIMEOUT;

    loop {
        if Instant::now() >= deadline {
            stop_child(&mut child);
            return Err("下载超时，请重试或改用浏览器下载。".to_owned());
        }
        let read = stdout.read(&mut buffer).map_err(|_| {
            stop_child(&mut child);
            "下载连接中断，请重试。".to_owned()
        })?;
        if read == 0 {
            break;
        }
        downloaded = downloaded.saturating_add(read as u64);
        if downloaded > INSTALLER_LIMIT {
            stop_child(&mut child);
            return Err("安装包体积超出安全上限（512 MiB）。".to_owned());
        }
        part_file.write_all(&buffer[..read]).map_err(|_| {
            stop_child(&mut child);
            "写入安装包文件失败，请检查磁盘空间。".to_owned()
        })?;
        digest.update(&buffer[..read]);

        if total_bytes.is_none() {
            total_bytes = parse_last_content_length(headers_path);
        }
        if downloaded.saturating_sub(last_reported) >= 128 * 1024 {
            last_reported = downloaded;
            let pct = total_bytes
                .filter(|total| *total > 0)
                .map(|total| ((downloaded.saturating_mul(100)) / total).min(99) as u8);
            if let Ok(mut view) = state.view.lock() {
                view.download.downloaded_bytes = downloaded;
                view.download.total_bytes = total_bytes;
                view.download.progress_percent = pct;
            }
        }
    }

    let status = child
        .wait()
        .map_err(|_| "下载进程异常终止，请重试。".to_owned())?;
    if !status.success() {
        return Err("无法从更新服务器下载安装包，请稍后重试或改用浏览器下载。".to_owned());
    }
    if downloaded == 0 {
        return Err("下载到的安装包为空，请稍后重试。".to_owned());
    }

    if let Ok(mut view) = state.view.lock() {
        view.download.phase = DownloadPhase::Verifying;
        view.download.downloaded_bytes = downloaded;
        view.download.total_bytes = total_bytes.or(Some(downloaded));
        view.download.progress_percent = Some(99);
    }

    part_file
        .sync_all()
        .map_err(|_| "刷新安装包缓存失败，请重试。".to_owned())?;
    drop(part_file);

    let actual_sha256 = hex_digest(digest.finish().as_ref());
    if actual_sha256 != expected_sha256 {
        return Err(
            "安装包 SHA-256 校验未通过，已自动删除损坏文件，请重试或改用浏览器下载。".to_owned(),
        );
    }

    if final_path.exists() {
        let _ = fs::remove_file(final_path);
    }
    fs::rename(part_path, final_path).map_err(|_| "无法保存已校验的安装包文件。".to_owned())?;
    Ok((downloaded, actual_sha256))
}

async fn install_update(
    axum::extract::State(state): axum::extract::State<AppUpdateState>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let action = current_install_action().ok_or(ApiError {
        status: StatusCode::CONFLICT,
        code: "app_update_in_app_unsupported",
        message: "当前平台暂不支持打开应用更新包，请使用浏览器下载更新。",
    })?;

    let verified = state
        .verified_installer
        .lock()
        .map_err(|_| ApiError::storage())?
        .clone()
        .ok_or(ApiError {
            status: StatusCode::CONFLICT,
            code: "app_update_installer_not_ready",
            message: "请先完成安装包下载与 SHA-256 校验。",
        })?;

    let launch_item = verified.clone();
    let launched =
        tokio::task::spawn_blocking(move || verify_and_open_update_package(&launch_item))
            .await
            .map_err(|_| ApiError::storage())?
            .map_err(|message| ApiError {
                status: StatusCode::CONFLICT,
                code: "app_update_install_failed",
                message,
            })?;

    if let Ok(mut view) = state.view.lock() {
        view.download.phase = DownloadPhase::Installing;
        view.download.error = None;
    }

    if action == InstallAction::RunInstaller {
        let reaper_state = state.clone();
        let reaper_version = verified.version.clone();
        let reaper_sha256 = verified.sha256.clone();
        let _ = thread::Builder::new()
            .name("prismlab-update-installer-reaper".to_owned())
            .spawn(move || {
                reap_and_cleanup_installer(
                    launched,
                    reaper_state,
                    &reaper_version,
                    &reaper_sha256,
                    REAPER_CLEANUP_RETRY_ATTEMPTS,
                    REAPER_CLEANUP_RETRY_DELAY,
                );
            });
    } else {
        let reaper_state = state.clone();
        let reaper_version = verified.version.clone();
        let _ = thread::Builder::new()
            .name("prismlab-update-package-reaper".to_owned())
            .spawn(move || {
                reap_update_package(launched, reaper_state, &reaper_version);
            });
    }

    Ok(Json(json!({
        "launched": true,
        "version": verified.version,
        "file_name": verified.file_name,
    })))
}

struct LaunchedInstaller {
    child: Child,
    canonical_dir: PathBuf,
    canonical_file: PathBuf,
}

fn verify_and_open_update_package(
    item: &VerifiedInstaller,
) -> Result<LaunchedInstaller, &'static str> {
    let dir = ensure_updates_directory().map_err(|_| "更新目录不可用，请重新下载。")?;
    let canonical_dir = fs::canonicalize(&dir).map_err(|_| "更新目录不可用，请重新下载。")?;
    let metadata =
        fs::symlink_metadata(&item.path).map_err(|_| "未找到已下载的安装包，请重新下载。")?;
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return Err("安装包文件类型异常，已拒绝执行。");
    }
    let canonical_file =
        fs::canonicalize(&item.path).map_err(|_| "未找到已下载的安装包，请重新下载。")?;
    if !canonical_file.starts_with(&canonical_dir) {
        return Err("安装包路径不在私有更新目录内，已拒绝执行。");
    }
    let expected_name = update_file_name(&item.version);
    if item.file_name != expected_name
        || canonical_file.file_name().and_then(|name| name.to_str()) != Some(expected_name.as_str())
    {
        return Err("更新包名称与当前平台不匹配，已拒绝打开。");
    }
    let actual_hash =
        sha256_file(&canonical_file).map_err(|_| "无法重新校验安装包完整性，请重新下载。")?;
    if actual_hash != item.sha256 {
        let _ = fs::remove_file(&canonical_file);
        return Err("安装包完整性校验失败，已拒绝执行，请重新下载。");
    }

    #[cfg(windows)]
    let mut command = Command::new(&canonical_file);
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("/usr/bin/open");
        command.arg(&canonical_file);
        command
    };
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let mut command = {
        let mut command = Command::new("xdg-open");
        command.arg(&canonical_file);
        command
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let child = command
        .spawn()
        .map_err(|_| "无法打开更新包，请尝试在浏览器中手动下载安装。")?;
    Ok(LaunchedInstaller {
        child,
        canonical_dir,
        canonical_file,
    })
}

fn current_install_action() -> Option<InstallAction> {
    #[cfg(windows)]
    {
        Some(InstallAction::RunInstaller)
    }
    #[cfg(target_os = "macos")]
    {
        match current_platform_key() {
            Some("macos-aarch64" | "macos-x86_64") => Some(InstallAction::OpenDmg),
            _ => None,
        }
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        None
    }
}

fn update_file_name(version: &str) -> String {
    #[cfg(windows)]
    {
        format!("PrismLab_{version}_x64-setup.exe")
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        format!("PrismLab_{version}_aarch64.dmg")
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        format!("PrismLab_{version}_x86_64.dmg")
    }
    #[cfg(all(
        target_os = "macos",
        not(any(target_arch = "aarch64", target_arch = "x86_64"))
    ))]
    {
        format!("PrismLab_{version}_unsupported.dmg")
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        format!("PrismLab_{version}_unsupported")
    }
}

fn reap_and_cleanup_installer(
    mut launched: LaunchedInstaller,
    state: AppUpdateState,
    version: &str,
    sha256: &str,
    retry_attempts: usize,
    retry_delay: Duration,
) {
    let _ = launched.child.wait();
    for attempt in 0..retry_attempts.max(1) {
        if remove_managed_installer_file(&launched.canonical_dir, &launched.canonical_file)
            || !launched.canonical_file.exists()
        {
            break;
        }
        if attempt + 1 < retry_attempts && !retry_delay.is_zero() {
            thread::sleep(retry_delay);
        }
    }
    if let Ok(mut verified) = state.verified_installer.lock()
        && verified
            .as_ref()
            .is_some_and(|item| item.sha256 == sha256 && item.version == version)
    {
        *verified = None;
    }
    if let Ok(mut view) = state.view.lock()
        && view.download.phase == DownloadPhase::Installing
        && view.download.version.as_deref() == Some(version)
    {
        view.download = AppUpdateDownloadState::default();
    }
}

fn reap_update_package(mut launched: LaunchedInstaller, state: AppUpdateState, version: &str) {
    let wait_result = launched.child.wait();
    if let Ok(mut view) = state.view.lock()
        && view.download.phase == DownloadPhase::Installing
        && view.download.version.as_deref() == Some(version)
    {
        if matches!(wait_result, Ok(status) if status.success()) {
            view.download.phase = DownloadPhase::Ready;
            view.download.error = None;
        } else {
            view.download.phase = DownloadPhase::Error;
            view.download.error =
                Some("无法打开磁盘映像，请重试或在浏览器中手动下载安装。".to_owned());
        }
    }
}

#[cfg(not(test))]
fn spawn_startup_cleanup() {
    let _ = thread::Builder::new()
        .name("prismlab-update-cleanup".to_owned())
        .spawn(|| {
            let root = default_updates_root();
            for attempt in 0..STARTUP_CLEANUP_RETRY_ATTEMPTS {
                let remaining_installed = cleanup_updates_directory_in(
                    &root,
                    env!("CARGO_PKG_VERSION"),
                    SystemTime::now(),
                );
                if remaining_installed == 0 || attempt + 1 >= STARTUP_CLEANUP_RETRY_ATTEMPTS {
                    break;
                }
                thread::sleep(STARTUP_CLEANUP_RETRY_DELAY);
            }
        });
}

fn is_managed_temp_artifact(file_name: &str) -> bool {
    file_name.starts_with("PrismLab_")
        && (file_name.ends_with(".part") || file_name.ends_with(".headers"))
}

fn is_managed_installer_artifact(file_name: &str) -> bool {
    file_name.starts_with("PrismLab_")
        && (file_name.ends_with(".exe")
            || file_name.ends_with(".msi")
            || file_name.ends_with(".dmg")
            || file_name.ends_with(".deb")
            || file_name.ends_with(".AppImage")
            || file_name.ends_with(".tar.gz"))
}

fn is_managed_update_artifact(file_name: &str) -> bool {
    is_managed_temp_artifact(file_name) || is_managed_installer_artifact(file_name)
}

fn parse_artifact_version(file_name: &str) -> Option<String> {
    let rest = file_name.strip_prefix("PrismLab_")?;
    let raw_version = rest.split('_').next()?;
    sanitize_version_for_filename(raw_version)
}

fn remove_managed_installer_file(canonical_dir: &Path, path: &Path) -> bool {
    let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if !is_managed_update_artifact(file_name) {
        return false;
    }
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return false;
    };
    if metadata.file_type().is_symlink() || !metadata.is_file() {
        return false;
    }
    let Ok(canonical_file) = fs::canonicalize(path) else {
        return false;
    };
    if !canonical_file.starts_with(canonical_dir) {
        return false;
    }
    fs::remove_file(&canonical_file).is_ok()
}

/// Removes already-installed (`<= current_version`) and stale/orphaned update
/// files from `dir` without following symlinks or touching unrelated files.
/// Returns the number of already-installed installers that could not yet be
/// removed (for example, while an NSIS installer process is still exiting).
fn cleanup_updates_directory_in(dir: &Path, current_version: &str, now: SystemTime) -> usize {
    let Ok(dir_meta) = fs::symlink_metadata(dir) else {
        return 0;
    };
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
        return 0;
    }
    let Ok(canonical_dir) = fs::canonicalize(dir) else {
        return 0;
    };
    let Ok(entries) = fs::read_dir(&canonical_dir) else {
        return 0;
    };

    let mut remaining_installed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if !is_managed_update_artifact(file_name) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            continue;
        }
        let age = meta
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok());

        if is_managed_temp_artifact(file_name) {
            if age.is_none_or(|elapsed| elapsed >= STALE_PART_AGE) {
                let _ = remove_managed_installer_file(&canonical_dir, &path);
            }
            continue;
        }

        let already_installed = parse_artifact_version(file_name)
            .and_then(|ver| compare_versions(&ver, current_version))
            .is_some_and(|order| order != Ordering::Greater);

        if already_installed {
            if !remove_managed_installer_file(&canonical_dir, &path) && path.exists() {
                remaining_installed += 1;
            }
        } else if age.is_none_or(|elapsed| elapsed >= STALE_INSTALLER_AGE) {
            let _ = remove_managed_installer_file(&canonical_dir, &path);
        }
    }
    remaining_installed
}

fn cleanup_stale_files_except(dir: &Path, keep_names: &[&str]) {
    let Ok(dir_meta) = fs::symlink_metadata(dir) else {
        return;
    };
    if dir_meta.file_type().is_symlink() || !dir_meta.is_dir() {
        return;
    }
    let Ok(canonical_dir) = fs::canonicalize(dir) else {
        return;
    };
    let Ok(entries) = fs::read_dir(&canonical_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if keep_names.contains(&file_name) || !is_managed_update_artifact(file_name) {
            continue;
        }
        let _ = remove_managed_installer_file(&canonical_dir, &path);
    }
}

fn ensure_updates_directory() -> Result<PathBuf, String> {
    let base = default_updates_root();
    fs::create_dir_all(&base).map_err(|_| "无法创建本地更新缓存目录。".to_owned())?;
    let metadata =
        fs::symlink_metadata(&base).map_err(|_| "无法读取本地更新目录状态。".to_owned())?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err("本地更新目录路径不安全。".to_owned());
    }
    Ok(base)
}

fn default_updates_root() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA")
            && !local_app_data.is_empty()
        {
            let path = PathBuf::from(local_app_data);
            if path.is_absolute() {
                return path.join("PrismLab").join("updates");
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            let path = PathBuf::from(home);
            if path.is_absolute() {
                return path
                    .join("Library")
                    .join("Caches")
                    .join("org.prismlab.desktop")
                    .join("updates");
            }
        }
    }
    std::env::temp_dir().join("prismlab-updates")
}

fn parse_last_content_length(headers_path: &Path) -> Option<u64> {
    let raw = fs::read_to_string(headers_path).ok()?;
    let mut found = None;
    for line in raw.lines() {
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
            && let Ok(parsed) = value.trim().parse::<u64>()
            && parsed > 0
            && parsed <= INSTALLER_LIMIT
        {
            found = Some(parsed);
        }
    }
    found
}

fn sanitize_version_for_filename(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('v');
    let mut parts = trimmed.split('.');
    for _ in 0..3 {
        let segment = parts.next()?;
        if segment.is_empty() || !segment.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
    }
    if parts.next().is_some() {
        return None;
    }
    Some(trimmed.to_owned())
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut context = DigestContext::new(&SHA256);
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        context.update(&buffer[..read]);
    }
    Ok(hex_digest(context.finish().as_ref()))
}

fn hex_digest(bytes: &[u8]) -> String {
    let mut hex = String::with_capacity(bytes.len() * 2);
    use std::fmt::Write as _;
    for byte in bytes {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn fail_view(mut view: AppUpdateView, message: String) -> AppUpdateView {
    view.status = UpdateStatus::Error;
    view.checked_at_ms = Some(now_ms());
    view.error = Some(message);
    view
}

fn error_view(manifest_url: &str, configured: bool, message: &str) -> AppUpdateView {
    let mut view = initial_view();
    view.manifest_url = manifest_label(manifest_url);
    view.configured = configured;
    fail_view(view, message.to_owned())
}

fn unconfigured_view(manifest_url: &str) -> AppUpdateView {
    let mut view = initial_view();
    view.manifest_url = manifest_label(manifest_url);
    view.configured = false;
    view.status = UpdateStatus::Unconfigured;
    view.checked_at_ms = Some(now_ms());
    view
}

fn manifest_label(raw: &str) -> String {
    if raw == LOCAL_MANIFEST_SOURCE {
        return LOCAL_MANIFEST_SOURCE.to_owned();
    }
    if raw.trim().is_empty() {
        return String::new();
    }
    let Some(uri) = safe_web_url(raw) else {
        return "invalid update URL".to_owned();
    };
    let scheme = uri.scheme_str().unwrap_or_default();
    let Some(authority) = uri.authority() else {
        return "invalid update URL".to_owned();
    };
    // Query parameters may contain signed or otherwise private values.
    format!("{scheme}://{}{path}", authority.as_str(), path = uri.path())
}

fn is_placeholder_url(raw: &str) -> bool {
    if raw.trim().is_empty() {
        return true;
    }
    let raw = raw.trim();
    let host = raw
        .parse::<Uri>()
        .ok()
        .and_then(|uri| uri.authority().map(|authority| authority.host().to_owned()))
        .or_else(|| {
            let authority = raw
                .split_once("://")
                .map_or(raw, |(_, authority)| authority)
                .split(['/', '?', '#'])
                .next()?;
            let host = authority.rsplit('@').next()?.split(':').next()?;
            (!host.is_empty()).then(|| host.to_owned())
        });
    let Some(host) = host else {
        return false;
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host == "updates.prismlab.local" || host.ends_with(".local")
}

fn safe_web_url(raw: &str) -> Option<Uri> {
    if raw.is_empty()
        || raw.len() > 8192
        || raw
            .bytes()
            .any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
        || raw.contains('#')
    {
        return None;
    }
    let uri = raw.parse::<Uri>().ok()?;
    let scheme = uri.scheme_str()?.to_ascii_lowercase();
    let authority = uri.authority()?;
    if authority.as_str().contains('@')
        || authority
            .port()
            .is_some_and(|_| authority.port_u16().is_none())
    {
        return None;
    }
    let host = authority
        .host()
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    match scheme.as_str() {
        "https" => Some(uri),
        "http" if matches!(host.as_str(), "127.0.0.1" | "localhost") => Some(uri),
        _ => None,
    }
}

fn compare_versions(left: &str, right: &str) -> Option<Ordering> {
    fn components(version: &str) -> Option<[u64; 3]> {
        let version = version.strip_prefix('v').unwrap_or(version);
        let mut parts = version.split('.');
        let mut values = [0; 3];
        for value in &mut values {
            let raw = parts.next()?;
            if raw.is_empty()
                || (raw.len() > 1 && raw.starts_with('0'))
                || !raw.bytes().all(|byte| byte.is_ascii_digit())
            {
                return None;
            }
            *value = raw.parse().ok()?;
        }
        if parts.next().is_some() {
            return None;
        }
        Some(values)
    }
    Some(components(left)?.cmp(&components(right)?))
}

fn valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn read_bounded_file(path: &Path) -> std::io::Result<Vec<u8>> {
    let file = File::open(path)?;
    let mut bytes = Vec::with_capacity(MANIFEST_LIMIT.min(8192));
    file.take((MANIFEST_LIMIT + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MANIFEST_LIMIT {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "manifest too large",
        ));
    }
    Ok(bytes)
}

fn fetch_bounded(url: &str) -> std::io::Result<Vec<u8>> {
    const TOO_LARGE: &str = "manifest too large";
    let mut command = curl_command();
    let mut child = command
        .args([
            "--disable",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--max-redirs",
            "5",
            "--max-time",
            "10",
            "--max-filesize",
            "262144",
            "--proto",
            "=http,https",
            "--proto-redir",
            "=https",
            "--url",
            url,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("manifest transport unavailable"))?;
    let too_large = Arc::new(AtomicBool::new(false));
    let reader_too_large = too_large.clone();
    let (send, receive) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::with_capacity(MANIFEST_LIMIT.min(8192));
        let result = stdout
            .take((MANIFEST_LIMIT + 1) as u64)
            .read_to_end(&mut bytes);
        if bytes.len() > MANIFEST_LIMIT {
            reader_too_large.store(true, AtomicOrdering::Release);
        }
        let _ = send.send((result, bytes));
    });

    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let status = loop {
        if too_large.load(AtomicOrdering::Acquire) {
            stop_child(&mut child);
            let _ = receive.recv_timeout(Duration::from_secs(1));
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                TOO_LARGE,
            ));
        }
        let polled = match child.try_wait() {
            Ok(status) => status,
            Err(error) => {
                stop_child(&mut child);
                return Err(error);
            }
        };
        if let Some(status) = polled {
            break status;
        }
        if Instant::now() >= deadline {
            stop_child(&mut child);
            let _ = receive.recv_timeout(Duration::from_secs(1));
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "manifest request timed out",
            ));
        }
        thread::sleep(Duration::from_millis(10));
    };
    let (read_result, bytes) = receive.recv_timeout(Duration::from_secs(1)).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "manifest body unavailable")
    })?;
    read_result?;
    if bytes.len() > MANIFEST_LIMIT {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            TOO_LARGE,
        ));
    }
    if !status.success() {
        return Err(std::io::Error::other("manifest request failed"));
    }
    Ok(bytes)
}

#[cfg(windows)]
fn curl_command() -> Command {
    let windows = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    let bundled = windows.join("System32").join("curl.exe");
    let mut command = Command::new(if bundled.is_file() {
        bundled
    } else {
        PathBuf::from("curl.exe")
    });
    use std::os::windows::process::CommandExt;
    command.creation_flags(0x0800_0000);
    command
}

#[cfg(target_os = "macos")]
fn curl_command() -> Command {
    Command::new("/usr/bin/curl")
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn curl_command() -> Command {
    Command::new("curl")
}

fn stop_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or(0)
}

async fn open_download(
    axum::extract::State(state): axum::extract::State<AppUpdateState>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let url = {
        let view = state.view.lock().map_err(|_| ApiError::storage())?;
        view.download_url
            .as_deref()
            .filter(|url| safe_web_url(url).is_some())
            .or_else(|| {
                view.release_page_url
                    .as_deref()
                    .filter(|url| safe_web_url(url).is_some())
            })
            .map(str::to_owned)
    }
    .ok_or(ApiError {
        status: StatusCode::CONFLICT,
        code: "app_update_download_unavailable",
        message: "尚无可验证的更新下载地址，请先检查更新。",
    })?;

    let open_url = url.clone();
    tokio::task::spawn_blocking(move || open_in_system_browser(&open_url))
        .await
        .map_err(|_| ApiError::storage())?
        .map_err(|_| ApiError {
            status: StatusCode::BAD_GATEWAY,
            code: "app_update_browser_open_failed",
            message: "无法打开系统浏览器，请稍后重试。",
        })?;
    Ok(Json(json!({"opened": true, "url": url})))
}

pub(crate) fn open_in_system_browser(url: &str) -> std::io::Result<()> {
    #[cfg(windows)]
    let mut command = {
        let windows = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
        let mut command = Command::new(windows.join("System32").join("rundll32.exe"));
        command.arg("url.dll,FileProtocolHandler").arg(url);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("open");
        command.arg(url);
        command
    };
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let mut command = {
        let mut command = Command::new("xdg-open");
        command.arg(url);
        command
    };
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let _ = thread::Builder::new()
        .name("prismlab-update-browser-reaper".to_owned())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        DEFAULT_CHANGELOG_URL, DEFAULT_MANIFEST_URL, DEFAULT_RELEASE_PAGE_URL, UpdateStatus,
        compare_versions, current_install_action, current_platform_key,
        derive_sibling_changelog_url, initial_view, is_placeholder_url, manifest_view,
        manifest_view_for_platform, parse_changelog_bytes, safe_web_url,
        sanitize_version_for_filename, unconfigured_view, update_file_name,
    };

    #[test]
    fn compares_numeric_semver_components_and_optional_v_prefix() {
        assert_eq!(
            compare_versions("v0.1.32", "0.1.31"),
            Some(std::cmp::Ordering::Greater)
        );
        assert_eq!(
            compare_versions("0.10.0", "0.9.99"),
            Some(std::cmp::Ordering::Greater)
        );
        assert_eq!(
            compare_versions("0.1.31", "v0.1.31"),
            Some(std::cmp::Ordering::Equal)
        );
        assert_eq!(compare_versions("1.0", "0.9.9"), None);
    }

    #[test]
    fn default_production_manifest_is_configured_while_local_placeholders_stay_unconfigured() {
        assert_eq!(
            DEFAULT_MANIFEST_URL,
            "https://prismlab.wmxs.tech/updates/latest.json"
        );
        assert_eq!(
            DEFAULT_CHANGELOG_URL,
            "https://prismlab.wmxs.tech/updates/changelog.json"
        );
        assert!(!is_placeholder_url(DEFAULT_MANIFEST_URL));
        assert!(is_placeholder_url(
            "https://releases.example.local/latest.json"
        ));
        assert!(is_placeholder_url("updates.prismlab.local"));
        assert!(is_placeholder_url(""));

        let initial = initial_view();
        assert_eq!(initial.status, UpdateStatus::Idle);
        assert!(initial.configured);
        assert_eq!(
            initial.changelog_url.as_deref(),
            Some("https://prismlab.wmxs.tech/updates/changelog.json")
        );
        assert!(!initial.changelog.is_empty());

        let view = unconfigured_view("https://updates.prismlab.local/latest.json");
        assert_eq!(view.status, UpdateStatus::Unconfigured);
        assert!(!view.configured);
        assert!(view.checked_at_ms.is_some());
        assert!(view.error.is_none());
    }

    #[test]
    fn parses_available_and_up_to_date_manifests_with_sha256_and_changelog() {
        let available = br###"{"version":"9.9.9","pub_date":"2026-11-26T00:00:00Z","notes":"## Fixes","platforms":{"windows-x86_64":{"url":"https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_x64-setup.exe","sha256":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"},"linux-x86_64":{"url":"https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_linux_x86_64-cli.tar.gz","sha256":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"},"linux-aarch64":{"url":"https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_linux_aarch64-cli.tar.gz","sha256":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"},"macos-aarch64":{"url":"https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_aarch64.dmg","sha256":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"},"macos-x86_64":{"url":"https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_x86_64.dmg","sha256":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}}}"###;
        let view = manifest_view(available, DEFAULT_MANIFEST_URL, true, 7);
        assert_eq!(view.status, UpdateStatus::Available);
        assert_eq!(view.latest_version.as_deref(), Some("9.9.9"));
        assert_eq!(view.release_notes.as_deref(), Some("## Fixes"));
        assert!(view.download_url.is_some());
        assert_eq!(
            view.download_sha256.as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert_eq!(view.can_in_app_install, current_install_action().is_some());
        assert_eq!(view.install_action, current_install_action());
        assert_eq!(
            view.changelog_url.as_deref(),
            Some("https://prismlab.wmxs.tech/updates/changelog.json")
        );

        let current =
            br#"{"version":"v0.1.0","download_url":"https://updates.example/installer.exe"}"#;
        let view = manifest_view(current, "https://updates.example/latest.json", true, 8);
        assert_eq!(view.status, UpdateStatus::UpToDate);
        assert_eq!(
            view.download_url.as_deref(),
            Some("https://updates.example/installer.exe")
        );
        assert!(!view.can_in_app_install);
    }

    #[test]
    fn selects_linux_platforms_and_never_falls_back_when_platform_is_missing() {
        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        assert_eq!(current_platform_key(), Some("windows-x86_64"));
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        assert_eq!(current_platform_key(), Some("linux-x86_64"));
        #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
        assert_eq!(current_platform_key(), Some("linux-aarch64"));
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        assert_eq!(current_platform_key(), Some("macos-aarch64"));
        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        assert_eq!(current_platform_key(), Some("macos-x86_64"));

        let multi = br###"{
            "version":"9.9.9",
            "download_url":"https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_x64-setup.exe",
            "platforms":{
                "windows-x86_64":{"url":"https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_x64-setup.exe","sha256":"1111111111111111111111111111111111111111111111111111111111111111"},
                "linux-x86_64":{"url":"https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_linux_x86_64-cli.tar.gz","sha256":"BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB"},
                "linux-aarch64":{"url":"https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_linux_aarch64-cli.tar.gz","sha256":"CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC"},
                "macos-aarch64":{"url":"https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_aarch64.dmg","sha256":"DDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDDD"},
                "macos-x86_64":{"url":"https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_x86_64.dmg","sha256":"EEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEEE"}
            }
        }"###;

        let x64 = manifest_view_for_platform(
            multi,
            "https://prismlab.wmxs.tech/updates/latest.json",
            true,
            10,
            Some("linux-x86_64"),
        );
        assert_eq!(x64.status, UpdateStatus::Available);
        assert_eq!(
            x64.download_url.as_deref(),
            Some("https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_linux_x86_64-cli.tar.gz")
        );
        assert_eq!(
            x64.download_sha256.as_deref(),
            Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb")
        );
        #[cfg(not(windows))]
        assert!(!x64.can_in_app_install);

        let arm64 = manifest_view_for_platform(
            multi,
            "https://prismlab.wmxs.tech/updates/latest.json",
            true,
            11,
            Some("linux-aarch64"),
        );
        assert_eq!(arm64.status, UpdateStatus::Available);
        assert_eq!(
            arm64.download_url.as_deref(),
            Some("https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_linux_aarch64-cli.tar.gz")
        );
        assert_eq!(
            arm64.download_sha256.as_deref(),
            Some("cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc")
        );

        let mac_arm64 = manifest_view_for_platform(
            multi,
            "https://prismlab.wmxs.tech/updates/latest.json",
            true,
            12,
            Some("macos-aarch64"),
        );
        assert_eq!(
            mac_arm64.download_url.as_deref(),
            Some("https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_aarch64.dmg")
        );
        assert_eq!(
            mac_arm64.download_sha256.as_deref(),
            Some("dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd")
        );

        let mac_intel = manifest_view_for_platform(
            multi,
            "https://prismlab.wmxs.tech/updates/latest.json",
            true,
            13,
            Some("macos-x86_64"),
        );
        assert_eq!(
            mac_intel.download_url.as_deref(),
            Some("https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_x86_64.dmg")
        );

        let windows_only = br###"{
            "version":"9.9.9",
            "download_url":"https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_x64-setup.exe",
            "platforms":{
                "windows-x86_64":{"url":"https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_x64-setup.exe","sha256":"1111111111111111111111111111111111111111111111111111111111111111"}
            }
        }"###;
        for target in [
            Some("linux-x86_64"),
            Some("linux-aarch64"),
            Some("macos-aarch64"),
            Some("macos-x86_64"),
            None,
        ] {
            let view = manifest_view_for_platform(
                windows_only,
                "https://prismlab.wmxs.tech/updates/latest.json",
                true,
                12,
                target,
            );
            assert_eq!(view.status, UpdateStatus::Available);
            assert_eq!(view.download_url, None);
            assert_eq!(view.download_sha256, None);
            assert!(!view.can_in_app_install);
            assert_eq!(
                view.release_page_url.as_deref(),
                Some(DEFAULT_RELEASE_PAGE_URL)
            );
        }
    }

    #[test]
    fn parses_changelog_payloads_and_sibling_urls() {
        assert_eq!(
            derive_sibling_changelog_url("https://prismlab.wmxs.tech/updates/latest.json")
                .as_deref(),
            Some("https://prismlab.wmxs.tech/updates/changelog.json")
        );
        let wrapped = br#"{"entries":[{"version":"v0.2.11","date":"2026-12-07","title":"Public Release","notes":"- Added updater","release_page_url":"https://github.com/wmfan2002-cloud/PrismLab/releases/tag/v0.2.11"}]}"#;
        let parsed = parse_changelog_bytes(wrapped).expect("wrapped changelog");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].version, "0.2.11");
        assert_eq!(
            sanitize_version_for_filename("v0.2.11").as_deref(),
            Some("0.2.11")
        );
        assert_eq!(sanitize_version_for_filename("../evil"), None);
    }

    #[test]
    fn validates_external_and_staging_urls() {
        assert!(safe_web_url("https://updates.example/latest.json").is_some());
        assert!(safe_web_url("http://127.0.0.1:3847/latest.json").is_some());
        assert!(safe_web_url("http://localhost:3000/latest.json").is_some());
        assert!(safe_web_url("http://example.com/latest.json").is_none());
        assert!(safe_web_url("file:///tmp/latest.json").is_none());
        assert!(safe_web_url("https://user@example.com/latest.json").is_none());
        assert!(safe_web_url("https://updates.example/latest.json#fragment").is_none());
    }

    #[test]
    fn startup_cleanup_removes_installed_and_stale_installers_only() {
        let root =
            std::env::temp_dir().join(format!("prismlab-update-cleanup-test-{}", super::now_ms()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let installed_same = root.join("PrismLab_0.2.12_x64-setup.exe");
        let installed_older = root.join("PrismLab_0.2.11_x64-setup.exe");
        let installed_linux = root.join("PrismLab_0.2.12_amd64.deb");
        let newer_fresh = root.join("PrismLab_0.2.13_x64-setup.exe");
        let fresh_part = root.join("PrismLab_0.2.13_x64-setup.exe.part");
        let unrelated = root.join("user-notes.txt");
        let nested_dir = root.join("PrismLab_0.2.12_x64-setup.exe-dir");

        for path in [
            &installed_same,
            &installed_older,
            &installed_linux,
            &newer_fresh,
            &fresh_part,
            &unrelated,
        ] {
            std::fs::write(path, b"payload").unwrap();
        }
        std::fs::create_dir_all(&nested_dir).unwrap();

        let now = std::time::SystemTime::now();
        let remaining = super::cleanup_updates_directory_in(&root, "0.2.12", now);
        assert_eq!(remaining, 0);
        assert!(!installed_same.exists());
        assert!(!installed_older.exists());
        assert!(!installed_linux.exists());
        // Fresh future download and active part file are preserved during immediate startup.
        assert!(newer_fresh.exists());
        assert!(fresh_part.exists());
        // Unrelated user files and directories are never touched.
        assert!(unrelated.exists());
        assert!(nested_dir.exists());

        // Once stale (> 24h), abandoned future installers and orphaned .part files are cleaned up.
        let future = now + std::time::Duration::from_secs(25 * 60 * 60);
        let remaining = super::cleanup_updates_directory_in(&root, "0.2.12", future);
        assert_eq!(remaining, 0);
        assert!(!newer_fresh.exists());
        assert!(!fresh_part.exists());
        assert!(unrelated.exists());
        assert!(nested_dir.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn pre_download_sweep_removes_previous_versions_and_keeps_active_targets() {
        let root =
            std::env::temp_dir().join(format!("prismlab-update-sweep-test-{}", super::now_ms()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let old_exe = root.join("PrismLab_0.2.11_x64-setup.exe");
        let old_part = root.join("PrismLab_0.2.11_x64-setup.exe.part");
        let current_part = root.join("PrismLab_0.2.13_x64-setup.exe.part");
        let unrelated = root.join("keep.txt");
        for path in [&old_exe, &old_part, &current_part, &unrelated] {
            std::fs::write(path, b"payload").unwrap();
        }

        super::cleanup_stale_files_except(
            &root,
            &[
                "PrismLab_0.2.13_x64-setup.exe",
                "PrismLab_0.2.13_x64-setup.exe.part",
                "PrismLab_0.2.13_x64-setup.exe.headers",
            ],
        );
        assert!(!old_exe.exists());
        assert!(!old_part.exists());
        assert!(current_part.exists());
        assert!(unrelated.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn installer_reaper_deletes_installer_and_resets_state_after_exit() {
        let root =
            std::env::temp_dir().join(format!("prismlab-update-reaper-test-{}", super::now_ms()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let canonical_dir = std::fs::canonicalize(&root).unwrap();
        let installer_path = canonical_dir.join("PrismLab_0.2.13_x64-setup.exe");
        std::fs::write(&installer_path, b"fake installer").unwrap();
        let canonical_file = std::fs::canonicalize(&installer_path).unwrap();

        let mut child_cmd = if cfg!(windows) {
            let mut cmd = std::process::Command::new("cmd.exe");
            cmd.args(["/C", "exit", "0"]);
            cmd
        } else {
            let mut cmd = std::process::Command::new("sh");
            cmd.args(["-c", "exit 0"]);
            cmd
        };
        let child = child_cmd
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();

        let mut view = initial_view();
        view.download.phase = super::DownloadPhase::Installing;
        view.download.version = Some("0.2.13".to_owned());
        view.download.file_name = Some("PrismLab_0.2.13_x64-setup.exe".to_owned());
        let state = super::AppUpdateState {
            view: std::sync::Arc::new(std::sync::Mutex::new(view)),
            verified_installer: std::sync::Arc::new(std::sync::Mutex::new(Some(
                super::VerifiedInstaller {
                    version: "0.2.13".to_owned(),
                    sha256: "a".repeat(64),
                    path: canonical_file.clone(),
                    file_name: "PrismLab_0.2.13_x64-setup.exe".to_owned(),
                },
            ))),
        };

        super::reap_and_cleanup_installer(
            super::LaunchedInstaller {
                child,
                canonical_dir,
                canonical_file: canonical_file.clone(),
            },
            state.clone(),
            "0.2.13",
            &"a".repeat(64),
            3,
            std::time::Duration::from_millis(10),
        );

        assert!(!canonical_file.exists());
        assert!(state.verified_installer.lock().unwrap().is_none());
        assert_eq!(
            state.view.lock().unwrap().download.phase,
            super::DownloadPhase::Idle
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn update_file_name_and_install_action_match_current_platform() {
        #[cfg(windows)]
        {
            assert_eq!(update_file_name("0.2.13"), "PrismLab_0.2.13_x64-setup.exe");
            assert_eq!(
                current_install_action(),
                Some(super::InstallAction::RunInstaller)
            );
        }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        {
            assert_eq!(update_file_name("0.2.13"), "PrismLab_0.2.13_aarch64.dmg");
            assert_eq!(
                current_install_action(),
                Some(super::InstallAction::OpenDmg)
            );
        }
        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        {
            assert_eq!(update_file_name("0.2.13"), "PrismLab_0.2.13_x86_64.dmg");
            assert_eq!(
                current_install_action(),
                Some(super::InstallAction::OpenDmg)
            );
        }
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            assert_eq!(update_file_name("0.2.13"), "PrismLab_0.2.13_unsupported");
            assert_eq!(current_install_action(), None);
        }

        let manifest = br###"{
            "version":"9.9.9",
            "platforms":{
                "windows-x86_64":{"url":"https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_x64-setup.exe","sha256":"1111111111111111111111111111111111111111111111111111111111111111"},
                "linux-x86_64":{"url":"https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_linux_x86_64-cli.tar.gz","sha256":"2222222222222222222222222222222222222222222222222222222222222222"},
                "linux-aarch64":{"url":"https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_linux_aarch64-cli.tar.gz","sha256":"3333333333333333333333333333333333333333333333333333333333333333"},
                "macos-aarch64":{"url":"https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_aarch64.dmg","sha256":"4444444444444444444444444444444444444444444444444444444444444444"},
                "macos-x86_64":{"url":"https://prismlab.wmxs.tech/releases/PrismLab_9.9.9_x86_64.dmg","sha256":"5555555555555555555555555555555555555555555555555555555555555555"}
            }
        }"###;
        let current = manifest_view_for_platform(
            manifest,
            DEFAULT_MANIFEST_URL,
            true,
            20,
            current_platform_key(),
        );
        assert_eq!(current.install_action, current_install_action());
        assert_eq!(
            current.can_in_app_install,
            current_install_action().is_some()
        );

        let other_platform = if current_platform_key() == Some("macos-aarch64") {
            "windows-x86_64"
        } else {
            "macos-aarch64"
        };
        let foreign = manifest_view_for_platform(
            manifest,
            DEFAULT_MANIFEST_URL,
            true,
            21,
            Some(other_platform),
        );
        assert_eq!(foreign.install_action, None);
        assert!(!foreign.can_in_app_install);
    }

    #[test]
    fn startup_cleanup_handles_macos_dmg_artifacts_by_version_and_age() {
        let root = std::env::temp_dir().join(format!(
            "prismlab-update-dmg-cleanup-test-{}-{}",
            std::process::id(),
            super::now_ms()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let installed_arm64 = root.join("PrismLab_0.2.12_aarch64.dmg");
        let installed_x64 = root.join("PrismLab_0.2.12_x86_64.dmg");
        let older_arm64 = root.join("PrismLab_0.2.11_aarch64.dmg");
        let newer_arm64 = root.join("PrismLab_0.2.13_aarch64.dmg");
        let newer_x64 = root.join("PrismLab_0.2.13_x86_64.dmg");
        let unrelated = root.join("other.dmg");

        for path in [
            &installed_arm64,
            &installed_x64,
            &older_arm64,
            &newer_arm64,
            &newer_x64,
            &unrelated,
        ] {
            std::fs::write(path, b"dmg-payload").unwrap();
        }

        let now = std::time::SystemTime::now();
        let remaining = super::cleanup_updates_directory_in(&root, "0.2.12", now);
        assert_eq!(remaining, 0);
        assert!(!installed_arm64.exists());
        assert!(!installed_x64.exists());
        assert!(!older_arm64.exists());
        assert!(newer_arm64.exists());
        assert!(newer_x64.exists());
        assert!(unrelated.exists());

        let future = now + std::time::Duration::from_secs(25 * 60 * 60);
        let remaining = super::cleanup_updates_directory_in(&root, "0.2.12", future);
        assert_eq!(remaining, 0);
        assert!(!newer_arm64.exists());
        assert!(!newer_x64.exists());
        assert!(unrelated.exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn package_reaper_updates_download_phase_on_success_and_error() {
        let root = std::env::temp_dir().join(format!(
            "prismlab-update-pkg-reaper-test-{}-{}",
            std::process::id(),
            super::now_ms()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let canonical_dir = std::fs::canonicalize(&root).unwrap();
        let dmg_path = canonical_dir.join("PrismLab_0.2.13_aarch64.dmg");
        std::fs::write(&dmg_path, b"fake dmg").unwrap();
        let canonical_file = std::fs::canonicalize(&dmg_path).unwrap();

        let spawn_exit = |code: &str| {
            let mut cmd = if cfg!(windows) {
                let mut cmd = std::process::Command::new("cmd.exe");
                cmd.args(["/C", "exit", code]);
                cmd
            } else {
                let mut cmd = std::process::Command::new("sh");
                cmd.args(["-c", &format!("exit {code}")]);
                cmd
            };
            cmd.stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap()
        };

        let mut view = initial_view();
        view.download.phase = super::DownloadPhase::Installing;
        view.download.version = Some("0.2.13".to_owned());
        view.download.file_name = Some("PrismLab_0.2.13_aarch64.dmg".to_owned());
        let state = super::AppUpdateState {
            view: std::sync::Arc::new(std::sync::Mutex::new(view)),
            verified_installer: std::sync::Arc::new(std::sync::Mutex::new(Some(
                super::VerifiedInstaller {
                    version: "0.2.13".to_owned(),
                    sha256: "b".repeat(64),
                    path: canonical_file.clone(),
                    file_name: "PrismLab_0.2.13_aarch64.dmg".to_owned(),
                },
            ))),
        };

        super::reap_update_package(
            super::LaunchedInstaller {
                child: spawn_exit("0"),
                canonical_dir: canonical_dir.clone(),
                canonical_file: canonical_file.clone(),
            },
            state.clone(),
            "0.2.13",
        );

        assert!(canonical_file.exists());
        assert!(state.verified_installer.lock().unwrap().is_some());
        {
            let guard = state.view.lock().unwrap();
            assert_eq!(guard.download.phase, super::DownloadPhase::Ready);
            assert_eq!(guard.download.error, None);
        }

        state.view.lock().unwrap().download.phase = super::DownloadPhase::Installing;
        super::reap_update_package(
            super::LaunchedInstaller {
                child: spawn_exit("1"),
                canonical_dir,
                canonical_file: canonical_file.clone(),
            },
            state.clone(),
            "0.2.13",
        );
        {
            let guard = state.view.lock().unwrap();
            assert_eq!(guard.download.phase, super::DownloadPhase::Error);
            assert_eq!(
                guard.download.error.as_deref(),
                Some("无法打开磁盘映像，请重试或在浏览器中手动下载安装。")
            );
        }

        let _ = std::fs::remove_dir_all(&root);
    }
}
