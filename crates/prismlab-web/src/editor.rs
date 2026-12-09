//! Explicit user handoff to local desktop tools (editor, file manager,
//! terminal) and read-only workspace Git inspection. External desktop windows
//! are not Agents, task processes, or Lab-managed sessions.

use std::{
    fs,
    path::{Component, Path as FsPath, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::StatusCode,
    routing::{get, post},
};
use prismlab_collaboration::{WorkspaceFileReadError, workspace_path_protected};
use prismlab_runtime::process::{CaptureError, ProcessSpec, capture_output};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    error::ApiError,
    projects::Projects,
    workspace_index::{WorkspaceContext, path_text, project_scope},
};

const GIT_STATUS_TIMEOUT: Duration = Duration::from_secs(3);
const GIT_STATUS_MAX_BYTES: usize = 1024 * 1024;
const GIT_STATUS_MAX_FILES: usize = 500;
const GIT_DIFF_TIMEOUT: Duration = Duration::from_secs(4);
const GIT_DIFF_MAX_BYTES: usize = 512 * 1024;
const GIT_LOG_TIMEOUT: Duration = Duration::from_secs(4);
const GIT_LOG_MAX_BYTES: usize = 512 * 1024;
const GIT_LOG_DEFAULT_LIMIT: usize = 30;
const GIT_LOG_MAX_LIMIT: usize = 80;
const GIT_LOG_MAX_FILES_PER_COMMIT: usize = 200;
const GIT_FALLBACK_TIMEOUT: Duration = Duration::from_secs(2);
const GIT_FALLBACK_MAX_BYTES: usize = 64 * 1024;
#[cfg(windows)]
const TERMINAL_HANDOFF_RECEIPT: &str = "PRISMLAB_TERMINAL_HANDOFF_V1_REQUESTED";

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route("/api/v1/projects/{project}/files/editors", get(editors))
        .route("/api/v1/projects/{project}/files/open-editor", post(open))
        .route("/api/v1/projects/{project}/files/reveal", post(reveal))
        .route(
            "/api/v1/projects/{project}/files/open-terminal",
            post(open_terminal),
        )
        .route("/api/v1/projects/{project}/git-status", get(git_status))
        .route("/api/v1/projects/{project}/git-diff", get(git_diff))
        .route("/api/v1/projects/{project}/git-log", get(git_log))
}

#[cfg(target_os = "macos")]
fn macos_editor_bundle_candidates(id: &str) -> Vec<PathBuf> {
    let (bundle, commands): (&'static str, &'static [&'static str]) = match id {
        "code" => ("Visual Studio Code.app", &["code"]),
        "code-insiders" => (
            "Visual Studio Code - Insiders.app",
            &["code-insiders", "code"],
        ),
        "cursor" => ("Cursor.app", &["cursor"]),
        "windsurf" => ("Windsurf.app", &["windsurf"]),
        "codium" => ("VSCodium.app", &["codium"]),
        _ => return Vec::new(),
    };
    let mut applications = vec![PathBuf::from("/Applications")];
    if let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
        && home.is_absolute()
    {
        applications.push(home.join("Applications"));
    }
    applications
        .into_iter()
        .flat_map(|root| {
            let bin_dir = root
                .join(bundle)
                .join("Contents")
                .join("Resources")
                .join("app")
                .join("bin");
            commands.iter().map(move |command| bin_dir.join(command))
        })
        .collect()
}

#[derive(Debug, Clone)]
struct Editor {
    id: &'static str,
    label: &'static str,
    #[cfg(windows)]
    scheme: &'static str,
    #[cfg(not(windows))]
    executable: PathBuf,
}

fn installed() -> Vec<Editor> {
    let mut roots: Vec<PathBuf> =
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
    for variable in ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(root) = std::env::var_os(variable) {
            let root = PathBuf::from(root);
            roots.extend([root.clone(), root.join("Programs")]);
        }
    }
    let choices = [
        (
            "code",
            "Visual Studio Code",
            "vscode",
            "Microsoft VS Code",
            if cfg!(windows) { "Code.exe" } else { "code" },
        ),
        (
            "code-insiders",
            "VS Code Insiders",
            "vscode-insiders",
            "Microsoft VS Code Insiders",
            if cfg!(windows) {
                "Code - Insiders.exe"
            } else {
                "code-insiders"
            },
        ),
        (
            "cursor",
            "Cursor",
            "cursor",
            "cursor",
            if cfg!(windows) {
                "Cursor.exe"
            } else {
                "cursor"
            },
        ),
        (
            "windsurf",
            "Windsurf",
            "windsurf",
            "Windsurf",
            if cfg!(windows) {
                "Windsurf.exe"
            } else {
                "windsurf"
            },
        ),
        (
            "codium",
            "VSCodium",
            "vscodium",
            "VSCodium",
            if cfg!(windows) {
                "VSCodium.exe"
            } else {
                "codium"
            },
        ),
    ];
    choices
        .into_iter()
        .filter_map(|(id, label, scheme, directory, command)| {
            let executable = roots
                .iter()
                .flat_map(|root| {
                    [
                        root.join(command),
                        root.join(directory).join(command),
                        root.parent().unwrap_or(root).join(command),
                    ]
                })
                .find(|path| path.is_file());
            #[cfg(target_os = "macos")]
            let executable = executable.or_else(|| {
                macos_editor_bundle_candidates(id)
                    .into_iter()
                    .find(|path| path.is_file())
            });
            executable.map(|executable| {
                #[cfg(windows)]
                let _ = executable;
                #[cfg(not(windows))]
                let _ = scheme;
                Editor {
                    id,
                    label,
                    #[cfg(windows)]
                    scheme,
                    #[cfg(not(windows))]
                    executable,
                }
            })
        })
        .collect()
}

async fn editors(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
) -> Result<Json<Value>, ApiError> {
    manager.any_opened_context(&project)?;
    let entries = installed();
    Ok(Json(
        json!({"items": entries.iter().map(|editor| json!({"id":editor.id,"label":editor.label})).collect::<Vec<_>>(), "default_editor": entries.first().map(|editor|editor.id)}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    path: String,
    line: Option<u32>,
    editor: Option<String>,
}

async fn open(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<Open>,
) -> Result<Json<Value>, ApiError> {
    if body.line == Some(0) {
        return Err(ApiError::invalid());
    }
    let controller = manager.any_opened_context(&project)?;
    let (context, relative) = controller
        .inspect(move |owner| {
            let relative = if body.path.trim().is_empty() || body.path == "." {
                if body.line.is_some() {
                    return Err(ApiError::invalid());
                }
                None
            } else {
                Some(
                    owner
                        .workspace_file_read_path(&body.path)
                        .map_err(crate::workspace_files::read_error)?,
                )
            };
            Ok((WorkspaceContext::capture(owner)?, relative))
        })
        .await?;
    let (registration, identities) = project_scope(&manager, &project)?;
    let line = body.line;
    let requested = body.editor;
    controller.prepare_evidence(move || {
        let context = context.protect_project(&registration, &identities)?;
        let path = match relative {
            Some(path) => {
                context.check_file(&path)?;
                prismlab_collaboration::resolve_workspace_file(&context.workspace, &context.private_state, &path).map_err(crate::workspace_files::read_error)?
            }
            None => context.workspace,
        };
        let entries = installed();
        let editor = entries.iter().find(|editor| requested.as_deref().is_none_or(|id| id == editor.id)).ok_or(ApiError {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "editor_unavailable",
            message: "未找到所选编辑器。请安装 Visual Studio Code、VS Code Insiders、Cursor、Windsurf 或 VSCodium，或复制文件路径在本机打开。",
        })?;
        launch(editor, &path, line)?;
        Ok(Json(json!({"opened":true,"editor":editor.label,"message":format!("已发送到 {}。",editor.label)})))
    }).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkspacePathRequest {
    #[serde(default)]
    path: Option<String>,
}

#[derive(Debug, Clone)]
enum WorkspaceTarget {
    File(PathBuf),
    Directory(PathBuf),
}

impl WorkspaceTarget {
    fn path(&self) -> &FsPath {
        match self {
            Self::File(path) | Self::Directory(path) => path,
        }
    }
}

fn is_workspace_root_path(workspace: &FsPath, raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || matches!(trimmed, "." | "./" | ".\\") {
        return true;
    }
    let normalized_raw = path_text(FsPath::new(trimmed));
    let normalized_raw = normalized_raw.trim_end_matches('/');
    let normalized_root = path_text(workspace);
    let normalized_root = normalized_root.trim_end_matches('/');
    if cfg!(windows) {
        normalized_raw.eq_ignore_ascii_case(normalized_root)
    } else {
        normalized_raw == normalized_root
    }
}

async fn reveal(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<WorkspacePathRequest>,
) -> Result<Json<Value>, ApiError> {
    let controller = manager.any_opened_context(&project)?;
    let raw = body.path;
    let (context, relative) = controller
        .inspect(move |owner| {
            let relative = match raw {
                Some(path) if !is_workspace_root_path(&owner.registration.workspace, &path) => {
                    Some(
                        owner
                            .workspace_file_read_path(&path)
                            .map_err(crate::workspace_files::read_error)?,
                    )
                }
                _ => None,
            };
            Ok((WorkspaceContext::capture(owner)?, relative))
        })
        .await?;
    let (registration, identities) = project_scope(&manager, &project)?;
    controller
        .prepare_evidence(move || {
            let context = context.protect_project(&registration, &identities)?;
            let target = resolve_workspace_target(&context, relative.as_deref())?;
            let display = path_text(target.path());
            launch_reveal(&target)?;
            Ok(Json(json!({"opened": true, "path": display})))
        })
        .await
}

async fn open_terminal(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<WorkspacePathRequest>,
) -> Result<Json<Value>, ApiError> {
    let controller = manager.any_opened_context(&project)?;
    let raw = body.path;
    let (context, relative) = controller
        .inspect(move |owner| {
            let relative = match raw {
                Some(path) if !is_workspace_root_path(&owner.registration.workspace, &path) => {
                    Some(
                        owner
                            .workspace_file_read_path(&path)
                            .map_err(crate::workspace_files::read_error)?,
                    )
                }
                _ => None,
            };
            Ok((WorkspaceContext::capture(owner)?, relative))
        })
        .await?;
    let (registration, identities) = project_scope(&manager, &project)?;
    controller
        .prepare_evidence(move || {
            let context = context.protect_project(&registration, &identities)?;
            let canonical_workspace = canonical_workspace_root(&context.workspace)?;
            let target = resolve_workspace_target(&context, relative.as_deref())?;
            let directory = match target {
                WorkspaceTarget::Directory(dir) => dir,
                WorkspaceTarget::File(file) => {
                    let parent = file.parent().ok_or_else(|| {
                        crate::workspace_files::read_error(WorkspaceFileReadError::Forbidden)
                    })?;
                    if !parent.starts_with(&canonical_workspace) || !parent.is_dir() {
                        return Err(crate::workspace_files::read_error(
                            WorkspaceFileReadError::Forbidden,
                        ));
                    }
                    parent.to_path_buf()
                }
            };
            let terminal = launch_terminal(&directory)?;
            let display = path_text(&directory);
            Ok(Json(json!({
                "opened": true,
                "directory": display,
                "terminal": terminal,
            })))
        })
        .await
}

#[derive(Debug, Clone, Serialize)]
struct GitFileStatus {
    path: String,
    staged: Option<String>,
    unstaged: Option<String>,
    untracked: bool,
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum GitStatusResponse {
    NotRepo {
        is_git_repo: bool,
    },
    Repo {
        is_git_repo: bool,
        branch: Option<String>,
        detached: bool,
        dirty_count: usize,
        staged_count: usize,
        untracked_count: usize,
        ahead: u32,
        behind: u32,
        truncated: bool,
        files: Vec<GitFileStatus>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GitDiffQuery {
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    oid: Option<String>,
}

#[derive(Debug, Serialize)]
struct GitDiffResponse {
    is_git_repo: bool,
    scope: String,
    path: Option<String>,
    oid: Option<String>,
    diff: String,
    truncated: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GitLogQuery {
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Debug, Serialize)]
struct GitLogFile {
    status: String,
    path: String,
}

#[derive(Debug, Serialize)]
struct GitLogCommit {
    oid: String,
    short_oid: String,
    subject: String,
    author: String,
    date: String,
    refs: Vec<String>,
    files: Vec<GitLogFile>,
}

#[derive(Debug, Serialize)]
struct GitLogResponse {
    is_git_repo: bool,
    commits: Vec<GitLogCommit>,
}

fn git_base_spec(git: &FsPath, cwd: &FsPath) -> ProcessSpec {
    ProcessSpec::new(git, cwd)
        .arg("-C")
        .arg(cwd)
        .arg("--no-pager")
        .arg("-c")
        .arg("core.quotepath=false")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
}

fn is_git_repository(git: &FsPath, cwd: &FsPath) -> bool {
    let spec = git_base_spec(git, cwd)
        .arg("rev-parse")
        .arg("--is-inside-work-tree");
    let Ok(captured) = capture_output(spec, GIT_FALLBACK_TIMEOUT, 4096) else {
        return false;
    };
    captured.exit.code == Some(0) && String::from_utf8_lossy(&captured.stdout).trim() == "true"
}

fn sanitize_git_relative_path(raw: &str) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 1024
        || trimmed.chars().any(|c| c.is_control() || c == '\0')
    {
        return Err(ApiError::invalid());
    }
    let normalized = trimmed.replace('\\', "/");
    let normalized = normalized.strip_prefix("./").unwrap_or(&normalized);
    if normalized.is_empty()
        || normalized.starts_with('-')
        || normalized.starts_with('/')
        || normalized.starts_with('~')
        || normalized.contains(':')
    {
        return Err(ApiError::invalid());
    }
    if normalized
        .split('/')
        .any(|seg| seg.is_empty() || seg == "." || seg == "..")
    {
        return Err(ApiError::invalid());
    }
    if workspace_path_protected(normalized) {
        return Err(crate::workspace_files::read_error(
            WorkspaceFileReadError::Forbidden,
        ));
    }
    Ok(normalized.to_owned())
}

fn sanitize_git_oid(raw: &str) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    if !(4..=40).contains(&trimmed.len()) || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ApiError::invalid());
    }
    Ok(trimmed.to_owned())
}

async fn git_status(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
) -> Result<Json<GitStatusResponse>, ApiError> {
    let controller = manager.any_opened_context(&project)?;
    let context = controller
        .inspect(|owner| WorkspaceContext::capture(owner))
        .await?;
    controller
        .prepare_evidence(move || Ok(Json(inspect_git_status(&context.workspace))))
        .await
}

async fn git_diff(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Query(query): Query<GitDiffQuery>,
) -> Result<Json<GitDiffResponse>, ApiError> {
    let scope = query
        .scope
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("working");
    if !matches!(scope, "working" | "staged" | "commit") {
        return Err(ApiError::invalid());
    }
    let scope = scope.to_owned();
    let oid = match query
        .oid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(raw) => {
            if scope != "commit" {
                return Err(ApiError::invalid());
            }
            Some(sanitize_git_oid(raw)?)
        }
        None => {
            if scope == "commit" {
                return Err(ApiError::invalid());
            }
            None
        }
    };
    let path = query
        .path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(sanitize_git_relative_path)
        .transpose()?;

    let controller = manager.any_opened_context(&project)?;
    let context = controller
        .inspect(|owner| WorkspaceContext::capture(owner))
        .await?;
    let (registration, identities) = project_scope(&manager, &project)?;
    controller
        .prepare_evidence(move || {
            let context = context.protect_project(&registration, &identities)?;
            if let Some(ref rel) = path {
                context.check_file(rel)?;
            }
            inspect_git_diff(&context.workspace, &scope, path, oid).map(Json)
        })
        .await
}

async fn git_log(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Query(query): Query<GitLogQuery>,
) -> Result<Json<GitLogResponse>, ApiError> {
    let limit = query.limit.unwrap_or(GIT_LOG_DEFAULT_LIMIT);
    if !(1..=GIT_LOG_MAX_LIMIT).contains(&limit) {
        return Err(ApiError::invalid());
    }
    let controller = manager.any_opened_context(&project)?;
    let context = controller
        .inspect(|owner| WorkspaceContext::capture(owner))
        .await?;
    controller
        .prepare_evidence(move || Ok(Json(inspect_git_log(&context.workspace, limit))))
        .await
}

fn inspect_git_status(workspace: &FsPath) -> GitStatusResponse {
    let not_repo = || GitStatusResponse::NotRepo { is_git_repo: false };
    let Some(git) = find_git_executable() else {
        return not_repo();
    };
    let Ok(canonical_workspace) = canonical_workspace_root(workspace) else {
        return not_repo();
    };
    let cwd = native_process_path(&canonical_workspace);
    let spec = git_base_spec(&git, &cwd)
        .arg("status")
        .arg("--porcelain=v2")
        .arg("--branch");
    match capture_output(spec, GIT_STATUS_TIMEOUT, GIT_STATUS_MAX_BYTES) {
        Ok(captured) => {
            if captured.exit.code != Some(0) {
                return not_repo();
            }
            let text = String::from_utf8_lossy(&captured.stdout);
            parse_git_porcelain_v2(&text, false)
        }
        Err(CaptureError::TimedOut | CaptureError::OutputLimit) => {
            inspect_git_status_fallback(&git, &cwd)
        }
        Err(_) => not_repo(),
    }
}

fn inspect_git_status_fallback(git: &FsPath, cwd: &FsPath) -> GitStatusResponse {
    let not_repo = || GitStatusResponse::NotRepo { is_git_repo: false };
    let tracked_spec = git_base_spec(git, cwd)
        .arg("status")
        .arg("--porcelain=v2")
        .arg("--branch")
        .arg("-uno");
    if let Ok(captured) = capture_output(tracked_spec, GIT_STATUS_TIMEOUT, GIT_STATUS_MAX_BYTES)
        && captured.exit.code == Some(0)
    {
        let text = String::from_utf8_lossy(&captured.stdout);
        return parse_git_porcelain_v2(&text, true);
    }

    let sym_spec = git_base_spec(git, cwd)
        .arg("symbolic-ref")
        .arg("--short")
        .arg("HEAD");
    if let Ok(captured) = capture_output(sym_spec, GIT_FALLBACK_TIMEOUT, 4096)
        && captured.exit.code == Some(0)
    {
        let branch = String::from_utf8_lossy(&captured.stdout).trim().to_owned();
        return GitStatusResponse::Repo {
            is_git_repo: true,
            branch: (!branch.is_empty()).then_some(branch),
            detached: false,
            dirty_count: 0,
            staged_count: 0,
            untracked_count: 0,
            ahead: 0,
            behind: 0,
            truncated: true,
            files: Vec::new(),
        };
    }

    let rev_spec = git_base_spec(git, cwd)
        .arg("rev-parse")
        .arg("--short")
        .arg("HEAD");
    if let Ok(captured) = capture_output(rev_spec, GIT_FALLBACK_TIMEOUT, 4096)
        && captured.exit.code == Some(0)
    {
        let short = String::from_utf8_lossy(&captured.stdout).trim().to_owned();
        return GitStatusResponse::Repo {
            is_git_repo: true,
            branch: (!short.is_empty())
                .then_some(short)
                .or_else(|| Some("HEAD".to_owned())),
            detached: true,
            dirty_count: 0,
            staged_count: 0,
            untracked_count: 0,
            ahead: 0,
            behind: 0,
            truncated: true,
            files: Vec::new(),
        };
    }

    if is_git_repository(git, cwd) {
        return GitStatusResponse::Repo {
            is_git_repo: true,
            branch: None,
            detached: false,
            dirty_count: 0,
            staged_count: 0,
            untracked_count: 0,
            ahead: 0,
            behind: 0,
            truncated: true,
            files: Vec::new(),
        };
    }

    not_repo()
}

fn porcelain_xy(xy: &str) -> (Option<String>, Option<String>) {
    let mut chars = xy.chars();
    let x = chars.next().filter(|&c| c != '.').map(|c| c.to_string());
    let y = chars.next().filter(|&c| c != '.').map(|c| c.to_string());
    (x, y)
}

fn clean_git_output_path(raw: &str) -> String {
    let trimmed = raw.trim();
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(trimmed);
    unquoted.replace('\\', "/")
}

fn parse_git_porcelain_v2(output: &str, initial_truncated: bool) -> GitStatusResponse {
    let mut oid: Option<String> = None;
    let mut branch: Option<String> = None;
    let mut detached = false;
    let mut dirty_count = 0usize;
    let mut staged_count = 0usize;
    let mut untracked_count = 0usize;
    let mut ahead = 0u32;
    let mut behind = 0u32;
    let mut truncated = initial_truncated;
    let mut files: Vec<GitFileStatus> = Vec::new();

    for raw_line in output.lines() {
        let line = raw_line.trim_end_matches('\r');
        if let Some(value) = line.strip_prefix("# branch.oid ") {
            let trimmed = value.trim();
            if !trimmed.is_empty() && trimmed != "(initial)" {
                oid = Some(trimmed.to_owned());
            }
        } else if let Some(value) = line.strip_prefix("# branch.head ") {
            let trimmed = value.trim();
            if trimmed == "(detached)" {
                detached = true;
                branch = None;
            } else if !trimmed.is_empty() {
                detached = false;
                branch = Some(trimmed.to_owned());
            }
        } else if let Some(value) = line.strip_prefix("# branch.ab ") {
            let mut parts = value.split_whitespace();
            if let Some(a) = parts.next().and_then(|part| part.strip_prefix('+'))
                && let Ok(parsed) = a.parse::<u32>()
            {
                ahead = parsed;
            }
            if let Some(b) = parts.next().and_then(|part| part.strip_prefix('-'))
                && let Ok(parsed) = b.parse::<u32>()
            {
                behind = parsed;
            }
        } else if line.starts_with("1 ") {
            dirty_count += 1;
            let mut parts = line.splitn(9, ' ');
            let _tag = parts.next();
            let xy = parts.next().unwrap_or("..");
            let (staged, unstaged) = porcelain_xy(xy);
            if staged.is_some() {
                staged_count += 1;
            }
            if let Some(raw_path) = parts.nth(6) {
                let path = clean_git_output_path(raw_path);
                if !path.is_empty() && !workspace_path_protected(&path) {
                    if files.len() < GIT_STATUS_MAX_FILES {
                        files.push(GitFileStatus {
                            path,
                            staged,
                            unstaged,
                            untracked: false,
                        });
                    } else {
                        truncated = true;
                    }
                }
            }
        } else if line.starts_with("2 ") {
            dirty_count += 1;
            let mut parts = line.splitn(10, ' ');
            let _tag = parts.next();
            let xy = parts.next().unwrap_or("..");
            let (staged, unstaged) = porcelain_xy(xy);
            if staged.is_some() {
                staged_count += 1;
            }
            if let Some(raw_paths) = parts.nth(7) {
                let current = raw_paths.split('\t').next().unwrap_or(raw_paths);
                let path = clean_git_output_path(current);
                if !path.is_empty() && !workspace_path_protected(&path) {
                    if files.len() < GIT_STATUS_MAX_FILES {
                        files.push(GitFileStatus {
                            path,
                            staged,
                            unstaged,
                            untracked: false,
                        });
                    } else {
                        truncated = true;
                    }
                }
            }
        } else if line.starts_with("u ") {
            dirty_count += 1;
            let mut parts = line.splitn(11, ' ');
            let _tag = parts.next();
            let xy = parts.next().unwrap_or("UU");
            let (staged, unstaged) = porcelain_xy(xy);
            if let Some(raw_path) = parts.nth(8) {
                let path = clean_git_output_path(raw_path);
                if !path.is_empty() && !workspace_path_protected(&path) {
                    if files.len() < GIT_STATUS_MAX_FILES {
                        files.push(GitFileStatus {
                            path,
                            staged: staged.or_else(|| Some("U".to_owned())),
                            unstaged: unstaged.or_else(|| Some("U".to_owned())),
                            untracked: false,
                        });
                    } else {
                        truncated = true;
                    }
                }
            }
        } else if let Some(raw_path) = line.strip_prefix("? ") {
            dirty_count += 1;
            untracked_count += 1;
            let path = clean_git_output_path(raw_path);
            if !path.is_empty() && !workspace_path_protected(&path) {
                if files.len() < GIT_STATUS_MAX_FILES {
                    files.push(GitFileStatus {
                        path,
                        staged: None,
                        unstaged: None,
                        untracked: true,
                    });
                } else {
                    truncated = true;
                }
            }
        }
    }

    if detached && branch.is_none() {
        branch = oid
            .as_deref()
            .map(|value| value.chars().take(7).collect::<String>())
            .filter(|short| !short.is_empty())
            .or_else(|| Some("HEAD".to_owned()));
    }

    GitStatusResponse::Repo {
        is_git_repo: true,
        branch,
        detached,
        dirty_count,
        staged_count,
        untracked_count,
        ahead,
        behind,
        truncated,
        files,
    }
}

fn build_git_diff_spec(
    git: &FsPath,
    cwd: &FsPath,
    scope: &str,
    path: Option<&str>,
    oid: Option<&str>,
    stat_only: bool,
) -> ProcessSpec {
    let mut spec = git_base_spec(git, cwd);
    match scope {
        "staged" => {
            spec = spec
                .arg("diff")
                .arg("--cached")
                .arg("--no-color")
                .arg("--no-ext-diff");
            if stat_only {
                spec = spec.arg("--stat");
            }
        }
        "commit" => {
            spec = spec
                .arg("show")
                .arg("--format=")
                .arg("--no-color")
                .arg("--no-ext-diff");
            if stat_only {
                spec = spec.arg("--stat");
            } else {
                spec = spec.arg("--patch");
            }
            if let Some(commit_oid) = oid {
                spec = spec.arg(commit_oid);
            }
        }
        _ => {
            spec = spec.arg("diff").arg("--no-color").arg("--no-ext-diff");
            if stat_only {
                spec = spec.arg("--stat");
            }
        }
    }
    if let Some(rel) = path {
        spec = spec.arg("--").arg(rel);
    }
    spec
}

fn inspect_git_diff(
    workspace: &FsPath,
    scope: &str,
    path: Option<String>,
    oid: Option<String>,
) -> Result<GitDiffResponse, ApiError> {
    let not_repo = || {
        Ok(GitDiffResponse {
            is_git_repo: false,
            scope: scope.to_owned(),
            path: path.clone(),
            oid: oid.clone(),
            diff: String::new(),
            truncated: false,
        })
    };
    let Some(git) = find_git_executable() else {
        return not_repo();
    };
    let Ok(canonical_workspace) = canonical_workspace_root(workspace) else {
        return not_repo();
    };
    let cwd = native_process_path(&canonical_workspace);
    let spec = build_git_diff_spec(&git, &cwd, scope, path.as_deref(), oid.as_deref(), false);

    match capture_output(spec, GIT_DIFF_TIMEOUT, GIT_DIFF_MAX_BYTES) {
        Ok(captured) if captured.exit.code == Some(0) => Ok(GitDiffResponse {
            is_git_repo: true,
            scope: scope.to_owned(),
            path,
            oid,
            diff: String::from_utf8_lossy(&captured.stdout).into_owned(),
            truncated: false,
        }),
        Ok(_) => {
            if !is_git_repository(&git, &cwd) {
                return not_repo();
            }
            if scope == "commit" {
                return Err(ApiError::not_found());
            }
            Ok(GitDiffResponse {
                is_git_repo: true,
                scope: scope.to_owned(),
                path,
                oid,
                diff: String::new(),
                truncated: false,
            })
        }
        Err(CaptureError::OutputLimit) => {
            let stat_spec =
                build_git_diff_spec(&git, &cwd, scope, path.as_deref(), oid.as_deref(), true);
            let stat_text = capture_output(stat_spec, GIT_FALLBACK_TIMEOUT, GIT_FALLBACK_MAX_BYTES)
                .ok()
                .filter(|c| c.exit.code == Some(0))
                .map(|c| String::from_utf8_lossy(&c.stdout).into_owned())
                .unwrap_or_default();
            let diff = if stat_text.trim().is_empty() {
                String::new()
            } else {
                format!("# Diff exceeded 512 KiB limit; showing --stat summary:\n\n{stat_text}")
            };
            Ok(GitDiffResponse {
                is_git_repo: true,
                scope: scope.to_owned(),
                path,
                oid,
                diff,
                truncated: true,
            })
        }
        Err(CaptureError::TimedOut) => {
            if !is_git_repository(&git, &cwd) {
                return not_repo();
            }
            Ok(GitDiffResponse {
                is_git_repo: true,
                scope: scope.to_owned(),
                path,
                oid,
                diff: String::new(),
                truncated: true,
            })
        }
        Err(_) => not_repo(),
    }
}

fn inspect_git_log(workspace: &FsPath, limit: usize) -> GitLogResponse {
    let not_repo = || GitLogResponse {
        is_git_repo: false,
        commits: Vec::new(),
    };
    let Some(git) = find_git_executable() else {
        return not_repo();
    };
    let Ok(canonical_workspace) = canonical_workspace_root(workspace) else {
        return not_repo();
    };
    let cwd = native_process_path(&canonical_workspace);
    let format_arg = "--format=%x1e%H%x1f%h%x1f%s%x1f%an%x1f%aI%x1f%D";
    let limit_str = limit.to_string();

    let spec = git_base_spec(&git, &cwd)
        .arg("log")
        .arg("-n")
        .arg(&limit_str)
        .arg("--name-status")
        .arg("--date=iso-strict")
        .arg(format_arg);

    match capture_output(spec, GIT_LOG_TIMEOUT, GIT_LOG_MAX_BYTES) {
        Ok(captured) if captured.exit.code == Some(0) => {
            let text = String::from_utf8_lossy(&captured.stdout);
            GitLogResponse {
                is_git_repo: true,
                commits: parse_git_log(&text),
            }
        }
        Err(CaptureError::OutputLimit) => {
            // Fall back to commit headers without --name-status when a commit touches thousands of files.
            let header_spec = git_base_spec(&git, &cwd)
                .arg("log")
                .arg("-n")
                .arg(&limit_str)
                .arg("--date=iso-strict")
                .arg(format_arg);
            if let Ok(captured) =
                capture_output(header_spec, GIT_FALLBACK_TIMEOUT, GIT_LOG_MAX_BYTES)
                && captured.exit.code == Some(0)
            {
                let text = String::from_utf8_lossy(&captured.stdout);
                return GitLogResponse {
                    is_git_repo: true,
                    commits: parse_git_log(&text),
                };
            }
            if is_git_repository(&git, &cwd) {
                GitLogResponse {
                    is_git_repo: true,
                    commits: Vec::new(),
                }
            } else {
                not_repo()
            }
        }
        Ok(_) | Err(CaptureError::TimedOut) => {
            if is_git_repository(&git, &cwd) {
                GitLogResponse {
                    is_git_repo: true,
                    commits: Vec::new(),
                }
            } else {
                not_repo()
            }
        }
        Err(_) => not_repo(),
    }
}

fn parse_git_log(output: &str) -> Vec<GitLogCommit> {
    let mut commits = Vec::new();
    for record in output.split('\x1e') {
        let trimmed = record.trim_start_matches(['\r', '\n']);
        if trimmed.is_empty() {
            continue;
        }
        let mut lines = trimmed.lines();
        let Some(header_line) = lines.next() else {
            continue;
        };
        let header = header_line.trim_end_matches('\r');
        let fields: Vec<&str> = header.split('\x1f').collect();
        if fields.len() < 5 {
            continue;
        }
        let oid = fields[0].trim().to_owned();
        if oid.is_empty() {
            continue;
        }
        let short_oid = fields[1].trim().to_owned();
        let subject = fields[2].to_owned();
        let author = fields[3].to_owned();
        let date = fields[4].trim().to_owned();
        let refs = fields
            .get(5)
            .map(|raw| {
                raw.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        let mut files = Vec::new();
        for raw_file_line in lines {
            if files.len() >= GIT_LOG_MAX_FILES_PER_COMMIT {
                break;
            }
            let file_line = raw_file_line.trim_end_matches('\r');
            if file_line.is_empty() {
                continue;
            }
            let mut cols = file_line.split('\t');
            let Some(raw_status) = cols.next().map(str::trim).filter(|s| !s.is_empty()) else {
                continue;
            };
            let status_char = raw_status.chars().next().unwrap_or('M');
            let status = status_char.to_string();
            let raw_path = if matches!(status_char, 'R' | 'C') {
                let first = cols.next();
                let second = cols.next();
                second.or(first)
            } else {
                cols.next()
            };
            let Some(raw_path) = raw_path else {
                continue;
            };
            let path = clean_git_output_path(raw_path);
            if !path.is_empty() && !workspace_path_protected(&path) {
                files.push(GitLogFile { status, path });
            }
        }

        commits.push(GitLogCommit {
            oid,
            short_oid,
            subject,
            author,
            date,
            refs,
            files,
        });
    }
    commits
}

fn resolve_workspace_target(
    context: &WorkspaceContext,
    relative: Option<&str>,
) -> Result<WorkspaceTarget, ApiError> {
    let canonical_workspace = canonical_workspace_root(&context.workspace)?;
    let Some(rel) = relative else {
        return Ok(WorkspaceTarget::Directory(canonical_workspace));
    };
    if rel.is_empty() || rel.chars().any(char::is_control) {
        return Err(crate::workspace_files::read_error(
            WorkspaceFileReadError::InvalidPath,
        ));
    }
    context.check_file(rel)?;
    let rel_path = FsPath::new(rel);
    if rel_path
        .components()
        .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(crate::workspace_files::read_error(
            WorkspaceFileReadError::InvalidPath,
        ));
    }

    let mut current = context.workspace.clone();
    for component in rel_path.components() {
        current.push(component);
        let meta = fs::symlink_metadata(&current)
            .map_err(|error| crate::workspace_files::read_error(io_read_error(error)))?;
        if is_linked(&meta) {
            return Err(crate::workspace_files::read_error(
                WorkspaceFileReadError::Forbidden,
            ));
        }
    }

    let final_meta = fs::symlink_metadata(&current)
        .map_err(|error| crate::workspace_files::read_error(io_read_error(error)))?;
    if is_linked(&final_meta) {
        return Err(crate::workspace_files::read_error(
            WorkspaceFileReadError::Forbidden,
        ));
    }
    if final_meta.is_file() {
        let resolved = prismlab_collaboration::resolve_workspace_file(
            &context.workspace,
            &context.private_state,
            rel,
        )
        .map_err(crate::workspace_files::read_error)?;
        let canonical = fs::canonicalize(&resolved)
            .map_err(|error| crate::workspace_files::read_error(io_read_error(error)))?;
        if !canonical.starts_with(&canonical_workspace) {
            return Err(crate::workspace_files::read_error(
                WorkspaceFileReadError::Forbidden,
            ));
        }
        return Ok(WorkspaceTarget::File(canonical));
    }
    if final_meta.is_dir() {
        let canonical = fs::canonicalize(&current)
            .map_err(|error| crate::workspace_files::read_error(io_read_error(error)))?;
        if !canonical.starts_with(&canonical_workspace) {
            return Err(crate::workspace_files::read_error(
                WorkspaceFileReadError::Forbidden,
            ));
        }
        if let Ok(canonical_private) = fs::canonicalize(&context.private_state)
            && canonical.starts_with(&canonical_private)
        {
            return Err(crate::workspace_files::read_error(
                WorkspaceFileReadError::Forbidden,
            ));
        }
        let canonical_rel = canonical
            .strip_prefix(&canonical_workspace)
            .map_err(|_| crate::workspace_files::read_error(WorkspaceFileReadError::Forbidden))?;
        if !canonical_rel.as_os_str().is_empty() {
            let rel_text = path_text(canonical_rel);
            context.check_file(&rel_text)?;
            if workspace_path_protected(&rel_text) {
                return Err(crate::workspace_files::read_error(
                    WorkspaceFileReadError::Forbidden,
                ));
            }
        }
        return Ok(WorkspaceTarget::Directory(canonical));
    }
    Err(crate::workspace_files::read_error(
        WorkspaceFileReadError::Forbidden,
    ))
}

fn canonical_workspace_root(workspace: &FsPath) -> Result<PathBuf, ApiError> {
    let meta = fs::symlink_metadata(workspace)
        .map_err(|error| crate::workspace_files::read_error(io_read_error(error)))?;
    if is_linked(&meta) || !meta.is_dir() {
        return Err(crate::workspace_files::read_error(
            WorkspaceFileReadError::Forbidden,
        ));
    }
    fs::canonicalize(workspace)
        .map_err(|error| crate::workspace_files::read_error(io_read_error(error)))
}

fn io_read_error(error: std::io::Error) -> WorkspaceFileReadError {
    match error.kind() {
        std::io::ErrorKind::NotFound => WorkspaceFileReadError::NotFound,
        _ => WorkspaceFileReadError::Unreadable,
    }
}

fn is_linked(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x0000_0400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn native_process_path(path: &FsPath) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(path_text(path).replace('/', "\\"))
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .map(|root| root.join(name))
        .find(|candidate| candidate.is_absolute() && is_existing_executable_entry(candidate))
}

fn is_existing_executable_entry(path: &FsPath) -> bool {
    if path.is_file() {
        return true;
    }
    #[cfg(windows)]
    {
        fs::symlink_metadata(path)
            .map(|meta| !meta.is_dir())
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn find_git_executable() -> Option<PathBuf> {
    let binary = if cfg!(windows) { "git.exe" } else { "git" };
    if let Some(found) = find_on_path(binary) {
        return Some(found);
    }
    #[cfg(windows)]
    {
        for variable in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(root) = std::env::var_os(variable) {
                let root = PathBuf::from(root);
                for candidate in [
                    root.join("Git").join("cmd").join("git.exe"),
                    root.join("Git").join("bin").join("git.exe"),
                    root.join("Programs")
                        .join("Git")
                        .join("cmd")
                        .join("git.exe"),
                ] {
                    if candidate.is_absolute() && candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
        }
    }
    None
}

fn launch_reveal(target: &WorkspaceTarget) -> Result<(), ApiError> {
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let win_path = path_text(target.path()).replace('/', "\\");
        if win_path.contains('"') || win_path.chars().any(char::is_control) {
            return Err(ApiError::invalid());
        }
        let windows = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
        let mut command = Command::new(windows.join("explorer.exe"));
        match target {
            WorkspaceTarget::File(_) => {
                command.raw_arg(format!("/select,\"{win_path}\""));
            }
            WorkspaceTarget::Directory(_) => {
                if win_path.contains(',') && !win_path.ends_with('\\') {
                    command.raw_arg(format!("\"{win_path}\""));
                } else {
                    command.arg(&win_path);
                }
            }
        }
        command.creation_flags(0x0800_0000);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("open");
        match target {
            WorkspaceTarget::File(path) => {
                command.arg("-R").arg(path);
            }
            WorkspaceTarget::Directory(path) => {
                command.arg(path);
            }
        }
        command
    };
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let mut command = {
        let mut command = Command::new("xdg-open");
        let directory = match target {
            WorkspaceTarget::File(path) => path.parent().unwrap_or(path),
            WorkspaceTarget::Directory(path) => path.as_path(),
        };
        command.arg(directory);
        command
    };
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ApiError {
            status: StatusCode::BAD_GATEWAY,
            code: "reveal_launch_failed",
            message: "文件管理器打开请求没有送出，请检查本机文件管理器后重试。",
        })?;
    std::thread::spawn(move || {
        let mut child = child;
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(windows)]
fn encoded_command(script: &str) -> String {
    use base64::Engine;
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[cfg(windows)]
fn windows_powershell_executable() -> Option<PathBuf> {
    std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|root| root.is_absolute())
        .map(|root| root.join("System32/WindowsPowerShell/v1.0/powershell.exe"))
        .filter(|program| program.is_file())
}

#[cfg(windows)]
fn discover_windows_terminal() -> Option<(PathBuf, &'static str, bool)> {
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        let wt = PathBuf::from(local_app_data)
            .join("Microsoft")
            .join("WindowsApps")
            .join("wt.exe");
        if wt.is_absolute() && is_existing_executable_entry(&wt) {
            return Some((wt, "Windows Terminal", true));
        }
    }
    if let Some(wt) = find_on_path("wt.exe") {
        return Some((wt, "Windows Terminal", true));
    }
    if let Some(pwsh) = find_on_path("pwsh.exe") {
        return Some((pwsh, "PowerShell 7", false));
    }
    for variable in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(root) = std::env::var_os(variable) {
            let candidate = PathBuf::from(root)
                .join("PowerShell")
                .join("7")
                .join("pwsh.exe");
            if candidate.is_absolute() && candidate.is_file() {
                return Some((candidate, "PowerShell 7", false));
            }
        }
    }
    windows_powershell_executable().map(|path| (path, "Windows PowerShell", false))
}

#[cfg(windows)]
fn format_wt_directory_args(win_dir: &str) -> Result<String, ApiError> {
    if win_dir.contains('"') || win_dir.chars().any(char::is_control) {
        return Err(ApiError::invalid());
    }
    // ShellExecute receives the working directory separately. A fixed relative
    // argument never enters Windows Terminal's semicolon command grammar.
    Ok("-d .".to_owned())
}

#[cfg(all(test, target_os = "macos"))]
mod macos_editor_tests {
    use super::{PathBuf, macos_editor_bundle_candidates};

    #[test]
    fn code_insiders_bundle_candidates_include_both_cli_names() {
        let candidates = macos_editor_bundle_candidates("code-insiders");
        assert!(candidates.contains(&PathBuf::from(
            "/Applications/Visual Studio Code - Insiders.app/Contents/Resources/app/bin/code-insiders"
        )));
        assert!(candidates.contains(&PathBuf::from(
            "/Applications/Visual Studio Code - Insiders.app/Contents/Resources/app/bin/code"
        )));
    }
}

#[cfg(all(test, windows))]
mod terminal_directory_tests {
    #[test]
    fn shell_execute_directory_never_enters_wt_subcommand_grammar() {
        for directory in [
            r"C:\project;new-tab calc",
            r"C:\project\;new-tab calc",
            r"C:\project\\;new-tab calc",
            r"C:\project with spaces\",
        ] {
            assert_eq!(super::format_wt_directory_args(directory).unwrap(), "-d .");
        }
        assert!(super::format_wt_directory_args("C:\\bad\"name").is_err());
        assert!(super::format_wt_directory_args("C:\\bad\nname").is_err());
    }
}

#[cfg(windows)]
fn launch_terminal(directory: &FsPath) -> Result<&'static str, ApiError> {
    use prismlab_runtime::process::{TransportError, capture_output_and_errors};

    let broker = windows_powershell_executable().ok_or(ApiError {
        status: StatusCode::UNPROCESSABLE_ENTITY,
        code: "terminal_unavailable",
        message: "未找到 Windows PowerShell，请复制工作区路径在本机终端中打开。",
    })?;
    let (program, label, is_wt) = discover_windows_terminal().ok_or(ApiError {
        status: StatusCode::UNPROCESSABLE_ENTITY,
        code: "terminal_unavailable",
        message: "未找到可用的本机终端，请安装 Windows Terminal 或 PowerShell 后重试。",
    })?;
    let win_dir = path_text(directory).replace('/', "\\");
    let program_text = program
        .to_str()
        .map(str::to_owned)
        .ok_or_else(ApiError::invalid)?;
    let arguments = if is_wt {
        format_wt_directory_args(&win_dir)?
    } else {
        "-NoExit".to_owned()
    };
    let desktop_data = serde_json::to_string(&json!({
        "program": program_text,
        "arguments": arguments,
        "directory": win_dir,
    }))
    .map_err(|_| ApiError::storage())?;

    // Delegate through the desktop Explorer Shell.Application COM object so the
    // terminal starts in Explorer's session outside PrismLab's kill-on-close Job.
    // All dynamic values travel strictly via environment JSON (never script text).
    let outer = format!(
        r#"$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$requested = $false
try {{
    $p = ConvertFrom-Json ([Environment]::GetEnvironmentVariable('PRISMLAB_TERMINAL_HANDOFF_DATA', 'Process'))
    $shell = New-Object -ComObject Shell.Application
    $handle = 0
    $desktop = $shell.Windows().FindWindowSW(0, $null, 8, [ref]$handle, 1)
    if ($null -eq $desktop) {{ exit 31 }}
    $application = $desktop.Document.Application
    if ($null -eq $application) {{ exit 32 }}
    $requested = $true
    $application.ShellExecute($p.program, $p.arguments, $p.directory, 'open', 1)
    [Console]::Out.WriteLine('{TERMINAL_HANDOFF_RECEIPT}')
    exit 0
}} catch {{ if ($requested) {{ exit 34 }}; exit 33 }}
"#
    );
    let outer_command = encoded_command(&outer);
    if outer_command.len() > 28_000 || desktop_data.encode_utf16().count() > 28_000 {
        return Err(ApiError {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "terminal_path_too_long",
            message: "工作区目录路径超过 Windows 命令行限制，请复制路径在本机终端中打开。",
        });
    }
    let cwd = native_process_path(directory);
    let result = capture_output_and_errors(
        ProcessSpec::new(&broker, &cwd)
            .arg("-NoProfile")
            .arg("-NonInteractive")
            .arg("-EncodedCommand")
            .arg(outer_command)
            .env("PRISMLAB_TERMINAL_HANDOFF_DATA", desktop_data),
        Duration::from_secs(10),
        4096,
    )
    .map_err(|error| match error {
        CaptureError::InvalidLimit
        | CaptureError::Transport(
            TransportError::InvalidLimit
            | TransportError::ProgramMustBeAbsolute
            | TransportError::WorkingDirectoryMustBeAbsolute
            | TransportError::UnsupportedProgram
            | TransportError::Spawn(_)
            | TransportError::StartupIdentityUnavailable,
        ) => ApiError {
            status: StatusCode::BAD_GATEWAY,
            code: "terminal_launch_failed",
            message: "终端启动请求没有送出，请检查 Windows 桌面与 PowerShell 后重试。",
        },
        _ => ApiError {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code: "terminal_launch_unconfirmed",
            message: "终端启动交接未能在时限内确认完成，请核对本机桌面是否已打开终端。",
        },
    })?;
    match result.exit.code {
        Some(0) if result.stdout.as_slice().trim_ascii() == TERMINAL_HANDOFF_RECEIPT.as_bytes() => {
            Ok(label)
        }
        Some(31 | 32) => Err(ApiError {
            status: StatusCode::BAD_GATEWAY,
            code: "terminal_desktop_unavailable",
            message: "未取得当前 Explorer 桌面接口，终端打开请求没有送出。",
        }),
        Some(33) => Err(ApiError {
            status: StatusCode::BAD_GATEWAY,
            code: "terminal_broker_failed",
            message: "终端桌面委托未能执行，请检查本机终端配置后重试。",
        }),
        _ => Err(ApiError {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code: "terminal_launch_unconfirmed",
            message: "终端桌面交接没有返回确认回执，请核对是否已打开终端。",
        }),
    }
}

#[cfg(target_os = "macos")]
fn launch_terminal(directory: &FsPath) -> Result<&'static str, ApiError> {
    let child = Command::new("open")
        .arg("-a")
        .arg("Terminal")
        .arg(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ApiError {
            status: StatusCode::BAD_GATEWAY,
            code: "terminal_launch_failed",
            message: "终端打开请求没有送出，请检查 Terminal 应用后重试。",
        })?;
    std::thread::spawn(move || {
        let mut child = child;
        let _ = child.wait();
    });
    Ok("Terminal")
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn launch_terminal(directory: &FsPath) -> Result<&'static str, ApiError> {
    const LINUX_TERMINALS: [(&str, &str); 8] = [
        ("x-terminal-emulator", "System Terminal"),
        ("gnome-terminal", "GNOME Terminal"),
        ("konsole", "Konsole"),
        ("xfce4-terminal", "XFCE Terminal"),
        ("alacritty", "Alacritty"),
        ("kitty", "kitty"),
        ("wezterm", "WezTerm"),
        ("xterm", "xterm"),
    ];
    let Some((executable, label)) = LINUX_TERMINALS
        .into_iter()
        .find_map(|(binary, label)| find_on_path(binary).map(|path| (path, label)))
    else {
        return Err(ApiError {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "terminal_unavailable",
            message: "未找到可用的系统终端，请复制工作区路径在本机终端中打开。",
        });
    };
    let child = Command::new(executable)
        .current_dir(directory)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ApiError {
            status: StatusCode::BAD_GATEWAY,
            code: "terminal_launch_failed",
            message: "终端打开请求没有送出，请检查本机终端配置后重试。",
        })?;
    std::thread::spawn(move || {
        let mut child = child;
        let _ = child.wait();
    });
    Ok(label)
}

fn launch(editor: &Editor, path: &FsPath, line: Option<u32>) -> Result<(), ApiError> {
    // Windows delegates the registered editor URI to Explorer's desktop
    // broker. A new user editor window must not inherit Lab's kill-on-close
    // Agent Job and disappear when the Lab service closes.
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let path = path_text(path);
        let encoded = path
            .split('/')
            .map(|part| {
                percent_encoding::utf8_percent_encode(part, percent_encoding::NON_ALPHANUMERIC)
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("/");
        let location = format!(
            "{}://file/{}{}",
            editor.scheme,
            encoded,
            line.map(|line| format!(":{line}")).unwrap_or_default()
        );
        let windows = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
        let mut command = Command::new(windows.join("explorer.exe"));
        command.arg(location).creation_flags(0x0800_0000);
        command
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut command = Command::new(&editor.executable);
        if let Some(line) = line {
            command
                .arg("--goto")
                .arg(format!("{}:{line}", path.display()));
        } else {
            command.arg(path);
        }
        command
    };
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ApiError {
            status: StatusCode::BAD_GATEWAY,
            code: "editor_launch_failed",
            message: "编辑器启动请求没有送出，请检查本机编辑器和文件关联后重试。",
        })?;
    // The desktop broker owns the GUI lifetime. Reap only this short-lived
    // launcher, without waiting in a request or retaining it as an Agent.
    std::thread::spawn(move || {
        let mut child = child;
        let _ = child.wait();
    });
    Ok(())
}
