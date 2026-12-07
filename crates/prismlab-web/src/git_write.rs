//! Explicit, user-confirmed Git writes for a Project workspace.

use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    ffi::OsString,
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, OnceLock, Weak},
    thread,
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State, rejection::JsonRejection},
    http::StatusCode,
    routing::post,
};
use prismlab_runtime::process::{CaptureError, ProcessSpec, capture_output};
use serde::{Deserialize, Serialize};

#[cfg(windows)]
use crate::workspace_index::path_text;
use crate::{error::ApiError, projects::Projects, server::AppState};

const GIT_QUERY_TIMEOUT: Duration = Duration::from_secs(5);
const GIT_COMMIT_TIMEOUT: Duration = Duration::from_secs(30);
const GIT_PUSH_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_GIT_OUTPUT_BYTES: usize = 1024 * 1024;
const MAX_STAGE_PATHS: usize = 256;
const MAX_STAGE_PATH_BYTES: usize = 1024;
const MAX_COMMIT_MESSAGE_CHARS: usize = 4096;

static WORKSPACE_LOCKS: OnceLock<Mutex<BTreeMap<PathBuf, Weak<Mutex<()>>>>> = OnceLock::new();

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum StageAction {
    Stage,
    Unstage,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StageRequest {
    action: StageAction,
    paths: Vec<String>,
}

#[derive(Debug, Serialize)]
struct StageResponse {
    action: StageAction,
    paths: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CommitRequest {
    message: String,
    expected_head: Option<String>,
    confirm: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PushRequest {
    expected_head: String,
    confirm: bool,
    remote: Option<String>,
    branch: Option<String>,
}

#[derive(Debug, Serialize)]
struct CommitResponse {
    head: String,
    summary: String,
    branch: Option<String>,
}

#[derive(Debug, Serialize)]
struct PushResponse {
    head: String,
    remote: String,
    branch: String,
}

#[derive(Debug)]
struct GitOutput {
    code: Option<i32>,
    stdout: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GitFailure {
    Unavailable,
    TimedOut,
    OutputLimit,
    Failed,
    InvalidOutput,
}

#[derive(Debug, Clone, Copy)]
enum GitOperation {
    Stage,
    Commit,
    Push,
}

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route("/api/v1/projects/{project}/git/stage", post(stage))
        .route("/api/v1/projects/{project}/git/commit", post(commit))
        .route("/api/v1/projects/{project}/git/push", post(push))
}

async fn stage(
    State(manager): State<Arc<Projects>>,
    AxumPath(project): AxumPath<String>,
    body: Result<Json<StageRequest>, JsonRejection>,
) -> Result<Json<StageResponse>, ApiError> {
    let Json(body) = body.map_err(|_| {
        invalid_git_request(
            "git_invalid_request",
            "请求格式无效，请检查暂存操作和文件路径。",
        )
    })?;
    let (state, workspace) = opened_workspace(&manager, &project).await?;
    state
        .prepare_evidence(move || {
            let workspace = canonical_workspace_root(&workspace)?;
            with_workspace_lock(&workspace, || {
                require_workspace_repository(&workspace)?;
                stage_paths(&workspace, body)
            })
            .map(Json)
        })
        .await
}

async fn commit(
    State(manager): State<Arc<Projects>>,
    AxumPath(project): AxumPath<String>,
    body: Result<Json<CommitRequest>, JsonRejection>,
) -> Result<Json<CommitResponse>, ApiError> {
    let Json(body) = body.map_err(|_| {
        invalid_git_request(
            "git_invalid_request",
            "请求格式无效，请检查提交说明和确认状态。",
        )
    })?;
    if !body.confirm {
        return Err(invalid_git_request(
            "git_confirmation_required",
            "请确认后再创建提交。",
        ));
    }
    let message = body.message.trim();
    if message.is_empty()
        || message.chars().count() > MAX_COMMIT_MESSAGE_CHARS
        || message.contains('\0')
    {
        return Err(invalid_git_request(
            "git_invalid_commit_message",
            "提交说明不能为空、不能超过 4096 个字符，也不能包含 NUL。",
        ));
    }
    let message = message.to_owned();
    let expected_head = body.expected_head.map(validate_oid).transpose()?;
    let (state, workspace) = opened_workspace(&manager, &project).await?;
    state
        .prepare_evidence(move || {
            let workspace = canonical_workspace_root(&workspace)?;
            with_workspace_lock(&workspace, || {
                require_workspace_repository(&workspace)?;
                commit_staged(&workspace, &message, expected_head.as_deref())
            })
            .map(Json)
        })
        .await
}

async fn push(
    State(manager): State<Arc<Projects>>,
    AxumPath(project): AxumPath<String>,
    body: Result<Json<PushRequest>, JsonRejection>,
) -> Result<Json<PushResponse>, ApiError> {
    let Json(body) = body.map_err(|_| {
        invalid_git_request(
            "git_invalid_request",
            "请求格式无效，请检查远程仓库、分支和确认状态。",
        )
    })?;
    if !body.confirm {
        return Err(invalid_git_request(
            "git_confirmation_required",
            "请确认后再推送到远程仓库。",
        ));
    }
    let expected_head = validate_oid(body.expected_head)?;
    let requested_remote = body.remote.map(validate_remote).transpose()?;
    let requested_branch = body.branch.map(validate_branch).transpose()?;
    let (state, workspace) = opened_workspace(&manager, &project).await?;
    state
        .prepare_evidence(move || {
            let workspace = canonical_workspace_root(&workspace)?;
            with_workspace_lock(&workspace, || {
                require_workspace_repository(&workspace)?;
                push_head(
                    &workspace,
                    &expected_head,
                    requested_remote.as_deref(),
                    requested_branch.as_deref(),
                )
            })
            .map(Json)
        })
        .await
}

async fn opened_workspace(
    manager: &Projects,
    project: &str,
) -> Result<(AppState, PathBuf), ApiError> {
    let state = manager.any_opened_context(project)?;
    let workspace = state
        .inspect(|owner| Ok(owner.registration.workspace.clone()))
        .await?;
    Ok((state, workspace))
}

fn with_workspace_lock<T>(
    workspace: &Path,
    operation: impl FnOnce() -> Result<T, ApiError>,
) -> Result<T, ApiError> {
    let locks = WORKSPACE_LOCKS.get_or_init(|| Mutex::new(BTreeMap::new()));
    let lock = {
        let mut locks = locks.lock().map_err(|_| ApiError::storage())?;
        locks.retain(|_, lock| lock.strong_count() > 0);
        if let Some(lock) = locks.get(workspace).and_then(Weak::upgrade) {
            lock
        } else {
            let lock = Arc::new(Mutex::new(()));
            locks.insert(workspace.to_owned(), Arc::downgrade(&lock));
            lock
        }
    };
    let _guard = lock.lock().map_err(|_| ApiError::storage())?;
    operation()
}

fn stage_paths(workspace: &Path, body: StageRequest) -> Result<StageResponse, ApiError> {
    if body.paths.is_empty() || body.paths.len() > MAX_STAGE_PATHS {
        return Err(invalid_git_request(
            "git_invalid_paths",
            "请选择 1 到 256 个工作区文件。",
        ));
    }
    let mut paths = Vec::with_capacity(body.paths.len());
    let mut seen = BTreeSet::new();
    for path in body.paths {
        let path = validate_stage_path(&path)?;
        validate_workspace_target(workspace, &path)?;
        if !seen.insert(path.clone()) {
            return Err(invalid_git_request(
                "git_duplicate_path",
                "所选路径有重复项，请刷新后重试。",
            ));
        }
        paths.push(path);
    }

    match body.action {
        StageAction::Stage => {
            let mut args = vec![OsString::from("add"), OsString::from("--")];
            args.extend(paths.iter().map(|path| OsString::from(path.as_str())));
            require_git_success(workspace, &args, GIT_QUERY_TIMEOUT)
                .map_err(|failure| git_operation_error(failure, GitOperation::Stage))?;
        }
        StageAction::Unstage => {
            let head = git_output_str(
                workspace,
                &["rev-parse", "--verify", "HEAD"],
                GIT_QUERY_TIMEOUT,
            )
            .map_err(|failure| git_operation_error(failure, GitOperation::Stage))?;
            let has_head = match head.code {
                Some(0) => true,
                _ => {
                    let symbolic_head = git_output_str(
                        workspace,
                        &["symbolic-ref", "--quiet", "HEAD"],
                        GIT_QUERY_TIMEOUT,
                    )
                    .map_err(|failure| git_operation_error(failure, GitOperation::Stage))?;
                    if symbolic_head.code != Some(0) {
                        return Err(git_operation_error(GitFailure::Failed, GitOperation::Stage));
                    }
                    false
                }
            };
            let mut args = if has_head {
                vec![
                    OsString::from("reset"),
                    OsString::from("HEAD"),
                    OsString::from("--"),
                ]
            } else {
                vec![
                    OsString::from("rm"),
                    OsString::from("--cached"),
                    OsString::from("--"),
                ]
            };
            args.extend(paths.iter().map(|path| OsString::from(path.as_str())));
            require_git_success(workspace, &args, GIT_QUERY_TIMEOUT)
                .map_err(|failure| git_operation_error(failure, GitOperation::Stage))?;
        }
    }
    Ok(StageResponse {
        action: body.action,
        paths,
    })
}

fn validate_stage_path(path: &str) -> Result<String, ApiError> {
    if path.is_empty() || path.len() > MAX_STAGE_PATH_BYTES || path.contains('\0') {
        return Err(protected_path_error());
    }
    let normalized = path.replace('\\', "/");
    if normalized.starts_with('/')
        || normalized.starts_with('~')
        || normalized.starts_with('-')
        || normalized.contains(':')
        || normalized.chars().any(char::is_control)
        || normalized
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        || normalized
            .split('/')
            .any(|component| component.eq_ignore_ascii_case(".git"))
        || is_protected_git_path(&normalized)
    {
        return Err(protected_path_error());
    }
    Ok(normalized)
}

fn is_protected_git_path(path: &str) -> bool {
    let safe_env_template = is_safe_env_template(path);
    if safe_env_template {
        let parent = path
            .rsplit_once('/')
            .map(|(parent, _)| parent)
            .unwrap_or("");
        if !parent.is_empty() && prismlab_collaboration::workspace_path_protected(parent) {
            return true;
        }
    } else if prismlab_collaboration::workspace_path_protected(path) {
        return true;
    }

    path.split('/').any(|component| {
        let name = component.to_ascii_lowercase();
        if is_safe_env_template_component(&name) {
            return false;
        }
        name == ".env"
            || name == ".envrc"
            || name.ends_with(".env")
            || name.starts_with(".env.")
            || name.ends_with(".pem")
            || name.ends_with(".key")
            || name.ends_with(".p12")
            || name.ends_with(".pfx")
            || name.starts_with("id_rsa")
            || name.starts_with("id_ecdsa")
            || name.starts_with("id_dsa")
            || name.starts_with("id_ed25519")
            || name == ".npmrc"
            || name == ".netrc"
            || name == ".git-credentials"
            || name == "credentials.json"
            || name == ".credentials.json"
            || name.starts_with("secrets.")
    })
}

fn is_safe_env_template(path: &str) -> bool {
    path.rsplit_once('/')
        .map(|(_, leaf)| is_safe_env_template_component(&leaf.to_ascii_lowercase()))
        .unwrap_or_else(|| is_safe_env_template_component(&path.to_ascii_lowercase()))
}

fn is_safe_env_template_component(name: &str) -> bool {
    matches!(name, ".env.example" | ".env.sample" | ".env.template")
}

fn validate_workspace_target(workspace: &Path, relative: &str) -> Result<(), ApiError> {
    let parts = relative.split('/').collect::<Vec<_>>();
    let mut current = workspace.to_owned();
    for (index, part) in parts.iter().enumerate() {
        current.push(part);
        match fs::symlink_metadata(&current) {
            Ok(metadata) if linked(&metadata) => return Err(protected_path_error()),
            Ok(metadata) if index + 1 < parts.len() => {
                if !metadata.is_dir() {
                    return Err(protected_path_error());
                }
            }
            Ok(metadata) if metadata.is_dir() => {
                return Err(invalid_git_request(
                    "git_directory_path",
                    "请选择具体文件，不能暂存整个目录。",
                ));
            }
            Ok(metadata) if metadata.is_file() => {
                if has_multiple_links(&current, &metadata)? {
                    return Err(protected_path_error());
                }
            }
            Ok(_) => return Err(protected_path_error()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(_) => return Err(ApiError::storage()),
        }
    }
    Ok(())
}

fn has_multiple_links(path: &Path, metadata: &fs::Metadata) -> Result<bool, ApiError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let _ = path;
        Ok(metadata.nlink() > 1)
    }
    #[cfg(windows)]
    {
        let _ = metadata;
        let file = fs::File::open(path).map_err(|_| ApiError::storage())?;
        let information = winapi_util::file::information(&file).map_err(|_| ApiError::storage())?;
        Ok(information.number_of_links() > 1)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, metadata);
        Ok(false)
    }
}

fn commit_staged(
    workspace: &Path,
    message: &str,
    expected_head: Option<&str>,
) -> Result<CommitResponse, ApiError> {
    ensure_no_git_conflict(workspace)?;
    if current_head(workspace)?.as_deref() != expected_head {
        return Err(git_conflict(
            "git_head_changed",
            "当前提交已变化，请刷新 Git 状态后重新确认。",
        ));
    }

    let initial_paths = staged_paths(workspace)?;
    if initial_paths.is_empty() {
        return Err(git_conflict("nothing_staged", "暂存区没有可提交的更改。"));
    }
    validate_staged_paths(workspace, &initial_paths)?;

    // Preserve the repository's pre-commit hook behavior before freezing the index.
    require_git_success(
        workspace,
        &[
            OsString::from("hook"),
            OsString::from("run"),
            OsString::from("--ignore-missing"),
            OsString::from("pre-commit"),
        ],
        GIT_COMMIT_TIMEOUT,
    )
    .map_err(|failure| git_operation_error(failure, GitOperation::Commit))?;
    ensure_no_git_conflict(workspace)?;
    if current_head(workspace)?.as_deref() != expected_head {
        return Err(git_conflict(
            "git_head_changed",
            "当前提交已变化，请刷新 Git 状态后重新确认。",
        ));
    }

    let validated_paths = staged_paths(workspace)?;
    if validated_paths.is_empty() {
        return Err(git_conflict("nothing_staged", "暂存区没有可提交的更改。"));
    }
    validate_staged_paths(workspace, &validated_paths)?;
    let tree = write_index_tree(workspace)?;

    // Verify the immutable tree and index agree after validation. A later index
    // edit cannot change the tree passed to commit-tree.
    let final_paths = staged_paths(workspace)?;
    if final_paths != validated_paths || write_index_tree(workspace)? != tree {
        return Err(git_conflict(
            "git_index_changed",
            "暂存区在提交核对期间发生变化，请刷新后重试。",
        ));
    }
    validate_staged_paths(workspace, &final_paths)?;

    let target_ref = head_target_ref(workspace)?;
    let new_head = create_commit_object(workspace, &tree, expected_head, message)?;
    update_head_ref(workspace, &target_ref, &new_head, expected_head)?;

    let summary = git_output_str(
        workspace,
        &[
            "show",
            "-s",
            "--format=%s",
            "--no-show-signature",
            &new_head,
        ],
        GIT_QUERY_TIMEOUT,
    )
    .map_err(|failure| git_operation_error(failure, GitOperation::Commit))?;
    if summary.code != Some(0) {
        return Err(git_operation_error(
            GitFailure::Failed,
            GitOperation::Commit,
        ));
    }
    let summary = output_text(&summary.stdout)?
        .trim_end_matches(['\r', '\n'])
        .to_owned();
    let branch = target_ref.strip_prefix("refs/heads/").map(str::to_owned);
    Ok(CommitResponse {
        head: new_head,
        summary,
        branch,
    })
}

fn validate_staged_paths(workspace: &Path, paths: &[String]) -> Result<(), ApiError> {
    for path in paths {
        if validate_stage_path(path).is_err() || validate_workspace_target(workspace, path).is_err()
        {
            return Err(git_conflict(
                "git_protected_staged_path",
                "暂存区包含受保护或不安全的路径，请先取消暂存后再提交。",
            ));
        }
    }
    Ok(())
}

fn write_index_tree(workspace: &Path) -> Result<String, ApiError> {
    let output = git_output_str(workspace, &["write-tree"], GIT_COMMIT_TIMEOUT)
        .map_err(|failure| git_operation_error(failure, GitOperation::Commit))?;
    if output.code != Some(0) {
        return Err(git_operation_error(
            GitFailure::Failed,
            GitOperation::Commit,
        ));
    }
    validate_output_oid(&output.stdout)
}

fn head_target_ref(workspace: &Path) -> Result<String, ApiError> {
    let output = git_output_str(
        workspace,
        &["symbolic-ref", "--quiet", "HEAD"],
        GIT_QUERY_TIMEOUT,
    )
    .map_err(|failure| git_operation_error(failure, GitOperation::Commit))?;
    match output.code {
        Some(0) => {
            let target = output_text(&output.stdout)?.trim();
            if !target.starts_with("refs/heads/") || target.len() <= "refs/heads/".len() {
                return Err(git_operation_error(
                    GitFailure::InvalidOutput,
                    GitOperation::Commit,
                ));
            }
            let checked =
                git_output_str(workspace, &["check-ref-format", target], GIT_QUERY_TIMEOUT)
                    .map_err(|failure| git_operation_error(failure, GitOperation::Commit))?;
            if checked.code != Some(0) {
                return Err(git_operation_error(
                    GitFailure::InvalidOutput,
                    GitOperation::Commit,
                ));
            }
            Ok(target.to_owned())
        }
        Some(1) if current_head(workspace)?.is_some() => Ok("HEAD".to_owned()),
        _ => Err(git_operation_error(
            GitFailure::InvalidOutput,
            GitOperation::Commit,
        )),
    }
}

fn create_commit_object(
    workspace: &Path,
    tree: &str,
    parent: Option<&str>,
    message: &str,
) -> Result<String, ApiError> {
    let mut args = vec![OsString::from("commit-tree"), OsString::from(tree)];
    if let Some(parent) = parent {
        args.push(OsString::from("-p"));
        args.push(OsString::from(parent));
    }
    args.push(OsString::from("-F"));
    args.push(OsString::from("-"));
    let output = run_git_with_input(workspace, &args, message.as_bytes(), GIT_COMMIT_TIMEOUT)
        .map_err(|failure| git_operation_error(failure, GitOperation::Commit))?;
    validate_output_oid(&output)
}

fn update_head_ref(
    workspace: &Path,
    target_ref: &str,
    new_head: &str,
    old_head: Option<&str>,
) -> Result<(), ApiError> {
    let expected_old = match old_head {
        Some(oid) => oid.to_owned(),
        None => zero_oid(workspace)?,
    };
    let args = [
        OsString::from("update-ref"),
        OsString::from(target_ref),
        OsString::from(new_head),
        OsString::from(expected_old),
    ];
    if let Err(failure) = require_git_success(workspace, &args, GIT_COMMIT_TIMEOUT) {
        let current_target_ref = head_target_ref(workspace)?;
        let current_tip = current_head(workspace)?;
        let target_tip = ref_value(workspace, target_ref)?;
        if current_target_ref != target_ref
            || current_tip.as_deref() != old_head
            || target_tip != old_head.map(str::to_owned)
        {
            return Err(git_conflict(
                "git_head_changed",
                "HEAD 或当前分支已在提交前发生变化，请刷新 Git 状态后重新确认。",
            ));
        }
        return Err(git_operation_error(failure, GitOperation::Commit));
    }
    Ok(())
}

fn zero_oid(workspace: &Path) -> Result<String, ApiError> {
    let output = git_output_str(
        workspace,
        &["rev-parse", "--show-object-format"],
        GIT_QUERY_TIMEOUT,
    )
    .map_err(|failure| git_operation_error(failure, GitOperation::Commit))?;
    if output.code != Some(0) {
        return Err(git_operation_error(
            GitFailure::Failed,
            GitOperation::Commit,
        ));
    }
    let zero_count = match output_text(&output.stdout)?.trim() {
        "sha1" => 40,
        "sha256" => 64,
        _ => {
            return Err(git_operation_error(
                GitFailure::InvalidOutput,
                GitOperation::Commit,
            ));
        }
    };
    Ok("0".repeat(zero_count))
}

fn ref_value(workspace: &Path, target_ref: &str) -> Result<Option<String>, ApiError> {
    if target_ref == "HEAD" {
        return current_head(workspace);
    }
    let output = git_output_str(
        workspace,
        &["show-ref", "--verify", "--hash", target_ref],
        GIT_QUERY_TIMEOUT,
    )
    .map_err(|failure| git_operation_error(failure, GitOperation::Commit))?;
    match output.code {
        Some(0) => validate_output_oid(&output.stdout).map(Some),
        Some(1) => Ok(None),
        _ => Err(git_operation_error(
            GitFailure::Failed,
            GitOperation::Commit,
        )),
    }
}

fn ensure_no_git_conflict(workspace: &Path) -> Result<(), ApiError> {
    for marker in [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "REBASE_HEAD",
        "rebase-merge",
        "rebase-apply",
        "sequencer",
    ] {
        let marker_path = git_output_str(
            workspace,
            &["rev-parse", "--git-path", marker],
            GIT_QUERY_TIMEOUT,
        )
        .map_err(|failure| git_operation_error(failure, GitOperation::Commit))?;
        if marker_path.code != Some(0) {
            return Err(git_operation_error(
                GitFailure::Failed,
                GitOperation::Commit,
            ));
        }
        let marker_path = PathBuf::from(output_text(&marker_path.stdout)?.trim());
        let marker_path = if marker_path.is_absolute() {
            marker_path
        } else {
            workspace.join(marker_path)
        };
        match fs::symlink_metadata(marker_path) {
            Ok(_) => {
                return Err(git_conflict(
                    "git_conflict",
                    "仓库正在合并、变基或拣选提交，请先完成冲突处理。",
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(ApiError::storage()),
        }
    }
    let unmerged = git_output_str(workspace, &["ls-files", "-u", "-z"], GIT_QUERY_TIMEOUT)
        .map_err(|failure| git_operation_error(failure, GitOperation::Commit))?;
    if unmerged.code != Some(0) {
        return Err(git_operation_error(
            GitFailure::Failed,
            GitOperation::Commit,
        ));
    }
    if !unmerged.stdout.is_empty() {
        return Err(git_conflict(
            "git_conflict",
            "暂存区仍有未解决的合并冲突，请先完成冲突处理。",
        ));
    }
    Ok(())
}

fn staged_paths(workspace: &Path) -> Result<Vec<String>, ApiError> {
    let output = git_output_str(
        workspace,
        &["diff", "--cached", "--name-only", "--no-renames", "-z"],
        GIT_QUERY_TIMEOUT,
    )
    .map_err(|failure| git_operation_error(failure, GitOperation::Commit))?;
    if output.code != Some(0) {
        return Err(git_operation_error(
            GitFailure::Failed,
            GitOperation::Commit,
        ));
    }
    if output.stdout.is_empty() {
        return Ok(Vec::new());
    }
    let mut paths = Vec::new();
    for raw in output.stdout.split(|byte| *byte == 0) {
        if raw.is_empty() {
            continue;
        }
        let path = String::from_utf8(raw.to_vec())
            .map_err(|_| git_operation_error(GitFailure::InvalidOutput, GitOperation::Commit))?;
        paths.push(path);
    }
    Ok(paths)
}

fn run_git_with_input(
    workspace: &Path,
    args: &[OsString],
    input_bytes: &[u8],
    timeout: Duration,
) -> Result<Vec<u8>, GitFailure> {
    let mut command = git_command(workspace)?;
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = command.spawn().map_err(|_| GitFailure::Unavailable)?;
    let Some(mut input) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(GitFailure::Failed);
    };
    if input.write_all(input_bytes).is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return Err(GitFailure::Failed);
    }
    drop(input);

    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let output = child
                    .wait_with_output()
                    .map_err(|_| GitFailure::Unavailable)?;
                if !status.success() || !output.status.success() {
                    return Err(GitFailure::Failed);
                }
                if output.stdout.len() > MAX_GIT_OUTPUT_BYTES {
                    return Err(GitFailure::OutputLimit);
                }
                return Ok(output.stdout);
            }
            Ok(None) if start.elapsed() < timeout => {
                thread::sleep(Duration::from_millis(10));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(GitFailure::TimedOut);
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(GitFailure::Failed);
            }
        }
    }
}

fn push_head(
    workspace: &Path,
    expected_head: &str,
    requested_remote: Option<&str>,
    requested_branch: Option<&str>,
) -> Result<PushResponse, ApiError> {
    let current = current_head(workspace)?;
    if current.as_deref() != Some(expected_head) {
        return Err(git_conflict(
            "git_head_changed",
            "当前提交已变化，请刷新 Git 状态后重新确认推送。",
        ));
    }
    let current_branch = current_branch(workspace)?.ok_or_else(|| {
        git_conflict(
            "git_detached_head",
            "当前处于游离提交状态，请先切换到分支再推送。",
        )
    })?;
    let branch = requested_branch.unwrap_or(&current_branch).to_owned();
    let remotes = list_remotes(workspace)?;
    let remote = match requested_remote {
        Some(remote) if remotes.iter().any(|known| known == remote) => remote.to_owned(),
        Some(_) => {
            return Err(invalid_git_request(
                "git_remote_not_found",
                "所选远程仓库不存在，请刷新远程仓库列表。",
            ));
        }
        None if remotes.iter().any(|known| known == "origin") => "origin".to_owned(),
        None if remotes.len() == 1 => remotes[0].clone(),
        None if remotes.is_empty() => {
            return Err(git_conflict(
                "git_remote_unavailable",
                "仓库尚未配置远程地址。",
            ));
        }
        None => {
            return Err(invalid_git_request(
                "git_remote_required",
                "仓库配置了多个远程地址，请明确选择一个。",
            ));
        }
    };

    let refspec = format!("{expected_head}:refs/heads/{branch}");
    let args = [
        OsString::from("-c"),
        OsString::from("push.followTags=false"),
        OsString::from("push"),
        OsString::from("--porcelain"),
        OsString::from("--"),
        OsString::from(remote.as_str()),
        OsString::from(refspec),
    ];
    require_git_success(workspace, &args, GIT_PUSH_TIMEOUT)
        .map_err(|failure| git_operation_error(failure, GitOperation::Push))?;
    Ok(PushResponse {
        head: expected_head.to_owned(),
        remote,
        branch,
    })
}

fn list_remotes(workspace: &Path) -> Result<Vec<String>, ApiError> {
    let output = git_output_str(workspace, &["remote"], GIT_QUERY_TIMEOUT)
        .map_err(|failure| git_operation_error(failure, GitOperation::Push))?;
    if output.code != Some(0) {
        return Err(git_operation_error(GitFailure::Failed, GitOperation::Push));
    }
    output_text(&output.stdout).map(|text| {
        text.lines()
            .map(str::to_owned)
            .filter(|line| !line.is_empty())
            .collect()
    })
}

fn current_branch(workspace: &Path) -> Result<Option<String>, ApiError> {
    let output = git_output_str(
        workspace,
        &["symbolic-ref", "--quiet", "--short", "HEAD"],
        GIT_QUERY_TIMEOUT,
    )
    .map_err(|failure| git_operation_error(failure, GitOperation::Commit))?;
    if output.code == Some(1) {
        return Ok(None);
    }
    if output.code != Some(0) {
        return Err(git_operation_error(
            GitFailure::Failed,
            GitOperation::Commit,
        ));
    }
    let branch = output_text(&output.stdout)?.trim().to_owned();
    if branch.is_empty() {
        return Err(git_operation_error(
            GitFailure::InvalidOutput,
            GitOperation::Commit,
        ));
    }
    Ok(Some(branch))
}

fn current_head(workspace: &Path) -> Result<Option<String>, ApiError> {
    let output = git_output_str(
        workspace,
        &["rev-parse", "--verify", "HEAD"],
        GIT_QUERY_TIMEOUT,
    )
    .map_err(|failure| git_operation_error(failure, GitOperation::Commit))?;
    if output.code == Some(0) {
        return Ok(Some(validate_output_oid(&output.stdout)?));
    }
    let symbolic_head = git_output_str(
        workspace,
        &["symbolic-ref", "--quiet", "HEAD"],
        GIT_QUERY_TIMEOUT,
    )
    .map_err(|failure| git_operation_error(failure, GitOperation::Commit))?;
    if symbolic_head.code == Some(0) {
        Ok(None)
    } else {
        Err(git_operation_error(
            GitFailure::Failed,
            GitOperation::Commit,
        ))
    }
}

fn validate_output_oid(bytes: &[u8]) -> Result<String, ApiError> {
    let oid = output_text(bytes)?.trim();
    validate_oid(oid)
}

fn validate_oid(oid: impl AsRef<str>) -> Result<String, ApiError> {
    let oid = oid.as_ref();
    if !matches!(oid.len(), 40 | 64) || !oid.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(invalid_git_request(
            "git_invalid_head",
            "提交标识格式无效，请刷新 Git 状态后重试。",
        ));
    }
    Ok(oid.to_ascii_lowercase())
}

fn validate_remote(remote: String) -> Result<String, ApiError> {
    let valid = !remote.is_empty()
        && remote.len() <= 128
        && !remote.starts_with('-')
        && remote != "."
        && remote != ".."
        && !remote.contains("..")
        && remote
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.'));
    if !valid {
        return Err(invalid_git_request(
            "git_invalid_remote",
            "远程仓库名称包含不支持的字符。",
        ));
    }
    Ok(remote)
}

fn validate_branch(branch: String) -> Result<String, ApiError> {
    let valid = !branch.is_empty()
        && branch.len() <= 255
        && !branch.starts_with('-')
        && !branch.starts_with('/')
        && !branch.ends_with('/')
        && !branch.ends_with('.')
        && !branch.contains("..")
        && !branch.contains("@{")
        && branch != "@"
        && branch.split('/').all(|component| {
            !component.is_empty()
                && !component.starts_with('.')
                && !component.to_ascii_lowercase().ends_with(".lock")
        })
        && branch
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'/'));
    if !valid {
        return Err(invalid_git_request(
            "git_invalid_branch",
            "分支名称包含不支持的字符。",
        ));
    }
    Ok(branch)
}

fn require_workspace_repository(workspace: &Path) -> Result<(), ApiError> {
    let top = git_output_str(
        workspace,
        &["rev-parse", "--show-toplevel"],
        GIT_QUERY_TIMEOUT,
    )
    .map_err(|failure| git_operation_error(failure, GitOperation::Stage))?;
    if top.code != Some(0) {
        return Err(git_conflict(
            "git_repository_required",
            "此工作区没有可写入的 Git 仓库。",
        ));
    }
    let top = output_text(&top.stdout)?.trim().to_owned();
    let top = fs::canonicalize(top).map_err(|_| {
        git_conflict(
            "git_repository_required",
            "无法确认 Git 仓库根目录，请检查工作区状态。",
        )
    })?;
    if top != workspace {
        return Err(git_conflict(
            "git_repository_root_mismatch",
            "Git 仓库根目录与当前工作区不一致。",
        ));
    }
    Ok(())
}

fn require_git_success(
    workspace: &Path,
    args: &[OsString],
    timeout: Duration,
) -> Result<(), GitFailure> {
    let output = git_output(workspace, args, timeout)?;
    if output.code == Some(0) {
        Ok(())
    } else {
        Err(GitFailure::Failed)
    }
}

fn git_output_str(
    workspace: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<GitOutput, GitFailure> {
    let args = args
        .iter()
        .map(|arg| OsString::from(arg))
        .collect::<Vec<_>>();
    git_output(workspace, &args, timeout)
}

fn git_output(
    workspace: &Path,
    args: &[OsString],
    timeout: Duration,
) -> Result<GitOutput, GitFailure> {
    let mut spec = git_spec(workspace)?;
    for arg in args {
        spec = spec.arg(arg.clone());
    }
    let output =
        capture_output(spec, timeout, MAX_GIT_OUTPUT_BYTES).map_err(|error| match error {
            CaptureError::TimedOut => GitFailure::TimedOut,
            CaptureError::OutputLimit => GitFailure::OutputLimit,
            CaptureError::InvalidLimit | CaptureError::Read(_) | CaptureError::Transport(_) => {
                GitFailure::Unavailable
            }
        })?;
    Ok(GitOutput {
        code: output.exit.code,
        stdout: output.stdout,
    })
}

fn git_spec(workspace: &Path) -> Result<ProcessSpec, GitFailure> {
    let git = find_git_executable().ok_or(GitFailure::Unavailable)?;
    let cwd = native_process_path(workspace);
    let mut spec = ProcessSpec::new(git, cwd.clone())
        .arg("-C")
        .arg(cwd.as_os_str().to_os_string())
        .arg("--no-pager")
        .arg("-c")
        .arg("core.quotepath=false");
    for (key, _) in env::vars_os() {
        if is_git_environment_override(&key) {
            spec = spec.env_remove(key);
        }
    }
    spec = spec
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat");
    Ok(spec)
}

fn git_command(workspace: &Path) -> Result<Command, GitFailure> {
    let git = find_git_executable().ok_or(GitFailure::Unavailable)?;
    let cwd = native_process_path(workspace);
    let mut command = Command::new(git);
    command
        .arg("-C")
        .arg(&cwd)
        .arg("--no-pager")
        .arg("-c")
        .arg("core.quotepath=false")
        .current_dir(&cwd);
    for (key, _) in env::vars_os() {
        if is_git_environment_override(&key) {
            command.env_remove(key);
        }
    }
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat");
    Ok(command)
}

fn is_git_environment_override(name: &OsString) -> bool {
    let name = name.to_string_lossy().to_ascii_uppercase();
    name.starts_with("GIT_CONFIG")
        || matches!(
            name.as_str(),
            "GIT_DIR"
                | "GIT_WORK_TREE"
                | "GIT_COMMON_DIR"
                | "GIT_INDEX_FILE"
                | "GIT_OBJECT_DIRECTORY"
                | "GIT_ALTERNATE_OBJECT_DIRECTORIES"
                | "GIT_CEILING_DIRECTORIES"
                | "GIT_PREFIX"
                | "GIT_NAMESPACE"
                | "GIT_OPTIONAL_LOCKS"
                | "GIT_TERMINAL_PROMPT"
                | "GIT_PAGER"
                | "GIT_ASKPASS"
                | "GIT_TRACE"
                | "GIT_TRACE_SETUP"
                | "GIT_TRACE_PACKET"
                | "GIT_TRACE_CURL"
                | "GIT_TRACE_PERFORMANCE"
                | "GIT_TRACE_PACK_ACCESS"
                | "GIT_TRACE_SHALLOW"
                | "GIT_TRACE2"
                | "GIT_TRACE2_EVENT"
                | "GIT_TRACE2_PERF"
        )
        || name.starts_with("GIT_OBJECT_DIRECTORY_")
        || name.starts_with("GIT_TRACE")
}

fn canonical_workspace_root(workspace: &Path) -> Result<PathBuf, ApiError> {
    let metadata = fs::symlink_metadata(workspace).map_err(|_| ApiError::storage())?;
    if linked(&metadata) || !metadata.is_dir() {
        return Err(ApiError::forbidden());
    }
    fs::canonicalize(workspace).map_err(|_| ApiError::storage())
}

fn linked(metadata: &fs::Metadata) -> bool {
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

fn native_process_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        PathBuf::from(path_text(path).replace('/', "\\"))
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

fn find_git_executable() -> Option<PathBuf> {
    let binary = if cfg!(windows) { "git.exe" } else { "git" };
    if let Some(found) = env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .map(|root| root.join(binary))
        .find(|candidate| candidate.is_absolute() && candidate.is_file())
    {
        return Some(found);
    }
    #[cfg(windows)]
    {
        for variable in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(root) = env::var_os(variable) {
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

fn output_text(bytes: &[u8]) -> Result<&str, ApiError> {
    std::str::from_utf8(bytes)
        .map_err(|_| git_operation_error(GitFailure::InvalidOutput, GitOperation::Stage))
}

fn invalid_git_request(code: &'static str, message: &'static str) -> ApiError {
    ApiError {
        status: StatusCode::BAD_REQUEST,
        code,
        message,
    }
}

fn git_conflict(code: &'static str, message: &'static str) -> ApiError {
    ApiError {
        status: StatusCode::CONFLICT,
        code,
        message,
    }
}

fn protected_path_error() -> ApiError {
    ApiError {
        status: StatusCode::FORBIDDEN,
        code: "git_protected_path",
        message: "所选路径超出工作区范围，或属于凭据、Git 元数据及其他受保护内容。",
    }
}

fn git_operation_error(failure: GitFailure, operation: GitOperation) -> ApiError {
    match failure {
        GitFailure::Unavailable => ApiError {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code: "git_unavailable",
            message: "无法启动本机 Git，请检查安装后重试。",
        },
        GitFailure::TimedOut => ApiError {
            status: StatusCode::GATEWAY_TIMEOUT,
            code: "git_operation_timeout",
            message: "Git 操作超时，请先刷新状态并核对结果后再重试。",
        },
        GitFailure::OutputLimit => ApiError {
            status: StatusCode::BAD_GATEWAY,
            code: "git_output_limit",
            message: "Git 操作输出超出限制，未能确认操作结果。",
        },
        GitFailure::InvalidOutput => ApiError {
            status: StatusCode::BAD_GATEWAY,
            code: "git_invalid_output",
            message: "Git 返回了无法识别的结果，请刷新状态后重试。",
        },
        GitFailure::Failed => match operation {
            GitOperation::Stage => ApiError {
                status: StatusCode::BAD_GATEWAY,
                code: "git_stage_failed",
                message: "Git 未能完成暂存操作，请刷新文件状态后重试。",
            },
            GitOperation::Commit => ApiError {
                status: StatusCode::BAD_GATEWAY,
                code: "git_commit_failed",
                message: "Git 未能完成提交，请核对暂存区和仓库状态。",
            },
            GitOperation::Push => ApiError {
                status: StatusCode::BAD_GATEWAY,
                code: "git_push_failed",
                message: "Git 未能完成推送，请核对远程连接和仓库状态。",
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::{BodyExt, Full};
    use hyper::{Request, body::Bytes, client::conn::http1};
    use hyper_util::rt::TokioIo;
    use prismlab_domain::ProjectId;
    use serde_json::{Value, json};
    use std::{
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };
    use tokio::{net::TcpStream, sync::oneshot, task::JoinHandle};

    use crate::{Config, server::LocalServer};

    static NEXT_TEST: AtomicU64 = AtomicU64::new(1);

    struct HttpFixture {
        root: PathBuf,
        address: std::net::SocketAddr,
        token: String,
        shutdown: Option<oneshot::Sender<()>>,
        task: Option<JoinHandle<Result<(), crate::StartupError>>>,
    }

    impl HttpFixture {
        async fn new() -> Self {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock is available")
                .as_nanos();
            let root = env::temp_dir().join(format!(
                "prismlab-git-write-{}-{now}-{}",
                std::process::id(),
                NEXT_TEST.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&root).expect("create fixture root");
            for dir in ["workspace", "private", "web"] {
                fs::create_dir(root.join(dir)).expect("create fixture directory");
            }
            fs::write(root.join("web/index.html"), "<!doctype html><html></html>")
                .expect("write fixture web entry");
            let config = Config {
                workspace: root.join("workspace"),
                private_state: root.join("private"),
                project: ProjectId::new("git-write-project").expect("project id"),
                web_dir: root.join("web"),
                port: 0,
                ready_file: None,
                parent_stdin: false,
                agent_config_root: None,
            };
            let server = LocalServer::bind(config).await.expect("start test server");
            let address = server.address();
            let token = server
                .launch_url()
                .split_once("#token=")
                .expect("launch URL contains token fragment")
                .1
                .to_owned();
            let (shutdown, stopped) = oneshot::channel();
            let task = tokio::spawn(async move {
                server
                    .run_until(async move {
                        let _ = stopped.await;
                    })
                    .await
            });
            Self {
                root,
                address,
                token,
                shutdown: Some(shutdown),
                task: Some(task),
            }
        }

        fn workspace(&self) -> PathBuf {
            self.root.join("workspace")
        }

        async fn request(&self, path: &str, body: Value) -> (StatusCode, Value) {
            let stream = TcpStream::connect(self.address)
                .await
                .expect("connect to test server");
            let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
                .await
                .expect("HTTP handshake");
            tokio::spawn(async move {
                let _ = connection.await;
            });
            let response = sender
                .send_request(
                    Request::builder()
                        .method("POST")
                        .uri(format!("http://{}{path}", self.address))
                        .header("host", self.address.to_string())
                        .header("authorization", format!("Bearer {}", self.token))
                        .header("content-type", "application/json")
                        .body(Full::new(Bytes::from(body.to_string())))
                        .expect("build HTTP request"),
                )
                .await
                .expect("HTTP response");
            let status = response.status();
            let body = response
                .into_body()
                .collect()
                .await
                .expect("read HTTP response body")
                .to_bytes();
            let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
            (status, body)
        }

        async fn close(mut self) {
            if let Some(shutdown) = self.shutdown.take() {
                let _ = shutdown.send(());
            }
            if let Some(task) = self.task.take() {
                task.await.expect("server task").expect("server shutdown");
            }
            fs::remove_dir_all(&self.root).expect("remove closed test fixture");
        }
    }

    impl Drop for HttpFixture {
        fn drop(&mut self) {
            if let Some(shutdown) = self.shutdown.take() {
                let _ = shutdown.send(());
            }
        }
    }

    fn run_git(cwd: &Path, args: &[&str]) -> Vec<u8> {
        let git = find_git_executable().expect("Git is installed for Git integration tests");
        let output = Command::new(git)
            .arg("-C")
            .arg(cwd)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .expect("run test Git command");
        assert!(output.status.success(), "Git command failed: {:?}", args);
        output.stdout
    }

    fn init_repository(path: &Path) {
        fs::create_dir_all(path).expect("create repository");
        run_git(path, &["init"]);
        run_git(path, &["checkout", "-b", "main"]);
        run_git(path, &["config", "user.name", "PrismLab Test"]);
        run_git(
            path,
            &["config", "user.email", "prismlab-test@example.invalid"],
        );
        fs::write(
            path.join(".git/info/exclude"),
            ".prismlab-owner.json\n.prismlab-owner.lock\n",
        )
        .expect("exclude Lab workspace ownership metadata in test repository");
    }

    fn head(path: &Path) -> String {
        String::from_utf8(run_git(path, &["rev-parse", "--verify", "HEAD"]))
            .expect("UTF-8 Git object ID")
            .trim()
            .to_owned()
    }

    #[cfg(any(unix, windows))]
    fn verify_hard_link_is_rejected() {
        let root = env::temp_dir().join(format!(
            "prismlab-git-hardlink-{}-{}",
            std::process::id(),
            NEXT_TEST.fetch_add(1, Ordering::Relaxed)
        ));
        let workspace = root.join("workspace");
        fs::create_dir_all(&workspace).expect("create hard-link fixture");
        let secret = workspace.join(".env");
        let alias = workspace.join("notes.txt");
        fs::write(&secret, "secret value\n").expect("write secret fixture");
        fs::hard_link(&secret, &alias).expect("create hard link");

        let error = validate_workspace_target(&workspace, "notes.txt")
            .expect_err("hard-linked file must not be staged");
        assert_eq!(error.code, "git_protected_path");
        fs::remove_dir_all(root).expect("remove hard-link fixture");
    }

    #[cfg(unix)]
    #[test]
    fn hard_linked_staging_paths_are_rejected_on_unix() {
        verify_hard_link_is_rejected();
    }

    #[cfg(windows)]
    #[test]
    fn hard_linked_staging_paths_are_rejected_on_windows() {
        verify_hard_link_is_rejected();
    }

    #[test]
    fn paths_and_refs_reject_traversal_flags_and_credentials() {
        for path in [
            "../outside.txt",
            "-x",
            "/absolute.txt",
            ".git/config",
            "nested/.ENV.local",
            "private.pem",
            "id_ed25519",
        ] {
            assert!(validate_stage_path(path).is_err(), "{path}");
        }
        for branch in [
            "-upload",
            "../main",
            "main..other",
            "main.lock",
            "feature//x",
        ] {
            assert!(validate_branch(branch.to_owned()).is_err(), "{branch}");
        }
        for remote in ["-origin", "..", "name with spaces"] {
            assert!(validate_remote(remote.to_owned()).is_err(), "{remote}");
        }
        assert_eq!(
            validate_branch("feature/c4-1".to_owned()).unwrap(),
            "feature/c4-1"
        );
    }

    #[tokio::test]
    async fn authenticated_routes_stage_commit_and_push_only_confirmed_head() {
        let fixture = HttpFixture::new().await;
        let workspace = fixture.workspace();
        init_repository(&workspace);
        fs::write(workspace.join("README.md"), "base\n").expect("write baseline");
        run_git(&workspace, &["add", "--", "README.md"]);
        run_git(&workspace, &["commit", "-m", "baseline"]);
        let initial_head = head(&workspace);
        fs::write(workspace.join("note.md"), "explicitly selected\n")
            .expect("write selected change");
        fs::write(workspace.join("other.md"), "not selected\n").expect("write unselected change");

        let (status, staged) = fixture
            .request(
                "/api/v1/projects/git-write-project/git/stage",
                json!({"action":"stage","paths":["note.md"]}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{staged}");
        assert_eq!(staged["action"], "stage");
        assert_eq!(staged["paths"], json!(["note.md"]));

        let (status, stale_commit) = fixture
            .request(
                "/api/v1/projects/git-write-project/git/commit",
                json!({
                    "message":"stale attempt",
                    "expected_head":"0000000000000000000000000000000000000000",
                    "confirm":true
                }),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{stale_commit}");
        assert_eq!(stale_commit["error"]["code"], "git_head_changed");

        let (status, committed) = fixture
            .request(
                "/api/v1/projects/git-write-project/git/commit",
                json!({
                    "message":"Add selected note",
                    "expected_head":initial_head,
                    "confirm":true
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{committed}");
        assert_eq!(committed["summary"], "Add selected note");
        assert_eq!(committed["branch"], "main");
        let committed_head = committed["head"].as_str().expect("commit head").to_owned();
        assert_ne!(committed_head, initial_head);
        assert_eq!(head(&workspace), committed_head);
        let committed_tree = String::from_utf8(run_git(&workspace, &["rev-parse", "HEAD^{tree}"]))
            .expect("committed tree OID")
            .trim()
            .to_owned();
        let index_tree = String::from_utf8(run_git(&workspace, &["write-tree"]))
            .expect("index tree OID")
            .trim()
            .to_owned();
        assert_eq!(committed_tree, index_tree);
        assert_eq!(
            String::from_utf8(run_git(&workspace, &["show", "HEAD:note.md"]))
                .expect("committed file contents"),
            "explicitly selected\n"
        );
        let log = String::from_utf8(run_git(&workspace, &["log", "-1", "--format=%H%n%s"]))
            .expect("latest commit facts");
        assert_eq!(log, format!("{committed_head}\nAdd selected note\n"));
        assert_eq!(
            String::from_utf8(run_git(&workspace, &["status", "--porcelain=v1"]))
                .expect("workspace status"),
            "?? other.md\n"
        );

        let bare = fixture.root.join("origin.git");
        fs::create_dir_all(&bare).expect("create bare remote path");
        run_git(&bare, &["init", "--bare"]);
        run_git(
            &workspace,
            &[
                "remote",
                "add",
                "origin",
                bare.to_str().expect("remote path"),
            ],
        );
        let (status, stale_push) = fixture
            .request(
                "/api/v1/projects/git-write-project/git/push",
                json!({
                    "expected_head":initial_head,
                    "confirm":true,
                    "remote":"origin",
                    "branch":"main"
                }),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{stale_push}");
        assert_eq!(stale_push["error"]["code"], "git_head_changed");

        let (status, pushed) = fixture
            .request(
                "/api/v1/projects/git-write-project/git/push",
                json!({
                    "expected_head":committed_head,
                    "confirm":true,
                    "remote":"origin",
                    "branch":"main"
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{pushed}");
        assert_eq!(pushed["remote"], "origin");
        assert_eq!(pushed["branch"], "main");
        assert_eq!(
            String::from_utf8(run_git(&bare, &["rev-parse", "refs/heads/main"]))
                .expect("remote head")
                .trim(),
            committed_head
        );
        fixture.close().await;
    }

    #[tokio::test]
    async fn unborn_head_is_explicit_and_head_creation_uses_the_reviewed_tree() {
        let fixture = HttpFixture::new().await;
        let workspace = fixture.workspace();
        init_repository(&workspace);
        fs::write(workspace.join("first.txt"), "first staged content\n")
            .expect("write initial staged file");
        run_git(&workspace, &["add", "--", "first.txt"]);

        let (status, created) = fixture
            .request(
                "/api/v1/projects/git-write-project/git/commit",
                json!({
                    "message":"Initial reviewed commit",
                    "expected_head":null,
                    "confirm":true
                }),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{created}");
        let committed_head = created["head"].as_str().expect("commit head");
        assert_eq!(head(&workspace), committed_head);
        let committed_tree = String::from_utf8(run_git(&workspace, &["rev-parse", "HEAD^{tree}"]))
            .expect("committed tree OID")
            .trim()
            .to_owned();
        let index_tree = String::from_utf8(run_git(&workspace, &["write-tree"]))
            .expect("index tree OID")
            .trim()
            .to_owned();
        assert_eq!(committed_tree, index_tree);
        assert_eq!(
            String::from_utf8(run_git(&workspace, &["show", "HEAD:first.txt"]))
                .expect("committed file contents"),
            "first staged content\n"
        );
        let log = String::from_utf8(run_git(&workspace, &["log", "-1", "--format=%H%n%s"]))
            .expect("latest commit facts");
        assert_eq!(log, format!("{committed_head}\nInitial reviewed commit\n"));

        fs::write(workspace.join("second.txt"), "second staged content\n")
            .expect("write second staged file");
        run_git(&workspace, &["add", "--", "second.txt"]);
        let (status, stale_unborn) = fixture
            .request(
                "/api/v1/projects/git-write-project/git/commit",
                json!({
                    "message":"Must not omit current parent",
                    "expected_head":null,
                    "confirm":true
                }),
            )
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{stale_unborn}");
        assert_eq!(stale_unborn["error"]["code"], "git_head_changed");
        fixture.close().await;
    }

    #[test]
    fn ref_compare_and_swap_rejects_a_concurrent_head_move() {
        let root = env::temp_dir().join(format!(
            "prismlab-git-ref-cas-{}-{}",
            std::process::id(),
            NEXT_TEST.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&root).expect("create CAS fixture");
        init_repository(&root);
        fs::write(root.join("base.txt"), "base\n").expect("write baseline");
        run_git(&root, &["add", "--", "base.txt"]);
        run_git(&root, &["commit", "-m", "baseline"]);
        let expected_head = head(&root);

        fs::write(root.join("candidate.txt"), "candidate\n").expect("write candidate");
        run_git(&root, &["add", "--", "candidate.txt"]);
        let tree = write_index_tree(&root).expect("freeze candidate index tree");
        let new_head = create_commit_object(&root, &tree, Some(&expected_head), "CAS candidate")
            .expect("create candidate commit object");

        run_git(&root, &["commit", "--allow-empty", "-m", "concurrent move"]);
        let concurrent_head = head(&root);
        assert_ne!(concurrent_head, expected_head);

        let error = update_head_ref(&root, "refs/heads/main", &new_head, Some(&expected_head))
            .expect_err("ref CAS must reject the moved branch");
        assert_eq!(error.status, StatusCode::CONFLICT);
        assert_eq!(error.code, "git_head_changed");
        assert_eq!(head(&root), concurrent_head);
        fs::remove_dir_all(root).expect("remove CAS fixture");
    }

    #[tokio::test]
    async fn unstage_works_without_an_initial_commit_and_protected_paths_are_refused() {
        let fixture = HttpFixture::new().await;
        let workspace = fixture.workspace();
        init_repository(&workspace);
        fs::write(workspace.join("draft.md"), "draft\n").expect("write draft");
        run_git(&workspace, &["add", "--", "draft.md"]);

        let (status, unstage) = fixture
            .request(
                "/api/v1/projects/git-write-project/git/stage",
                json!({"action":"unstage","paths":["draft.md"]}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{unstage}");
        assert_eq!(unstage["action"], "unstage");
        let staged = run_git(&workspace, &["diff", "--cached", "--name-only"]);
        assert!(staged.is_empty());

        fs::write(workspace.join(".env"), "secret\n").expect("write protected file");
        let (status, error) = fixture
            .request(
                "/api/v1/projects/git-write-project/git/stage",
                json!({"action":"stage","paths":[".env"]}),
            )
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{error}");
        assert_eq!(error["error"]["code"], "git_protected_path");

        let (status, unknown_field) = fixture
            .request(
                "/api/v1/projects/git-write-project/git/stage",
                json!({"action":"stage","paths":["draft.md"],"recursive":true}),
            )
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{unknown_field}");
        fixture.close().await;
    }
}
