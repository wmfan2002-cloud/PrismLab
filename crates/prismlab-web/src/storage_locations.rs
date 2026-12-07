//! Fixed Lab storage locations for the user's settings view. Opening a known
//! folder does not inspect its contents or relocate any state.

use std::{
    fs,
    path::{Path as FsPath, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
};

use axum::{
    Json, Router,
    extract::State,
    http::StatusCode,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{error::ApiError, projects::Projects};

const MAX_PROJECTS: usize = 256;

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route("/api/v1/storage", get(list))
        .route("/api/v1/storage/open", post(open))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Catalog,
    AgentConfig,
    Workspace,
    ProjectState,
}

#[derive(Serialize)]
struct Location {
    kind: Kind,
    path: PathBuf,
    project_id: Option<String>,
    project_name: Option<String>,
    status: &'static str,
}

fn locations(manager: &Projects) -> Result<(Vec<Location>, bool), ApiError> {
    let (catalog, projects) = {
        let registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
        (registry.private_root().to_owned(), registry.list()?)
    };
    let mut locations = Vec::new();
    locations.push(location(Kind::Catalog, catalog, None, None));
    if let Some(configuration) = manager.agents.resources() {
        locations.push(location(
            Kind::AgentConfig,
            configuration.private_root().to_owned(),
            None,
            None,
        ));
    }
    let truncated = projects.len() > MAX_PROJECTS;
    for project in projects.into_iter().take(MAX_PROJECTS) {
        locations.push(location(
            Kind::Workspace,
            project.workspace,
            Some(project.project_id.clone()),
            Some(project.name.clone()),
        ));
        locations.push(location(
            Kind::ProjectState,
            project.private_state,
            Some(project.project_id),
            Some(project.name),
        ));
    }
    Ok((locations, truncated))
}

fn location(
    kind: Kind,
    path: PathBuf,
    project_id: Option<String>,
    project_name: Option<String>,
) -> Location {
    let status = match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_dir() => "available",
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => "missing",
        _ => "unreadable",
    };
    Location {
        kind,
        path,
        project_id,
        project_name,
        status,
    }
}

async fn list(State(manager): State<Arc<Projects>>) -> Result<Json<Value>, ApiError> {
    tokio::task::spawn_blocking(move || {
        let (items, truncated) = locations(&manager)?;
        Ok(Json(json!({"items":items,"truncated":truncated})))
    })
    .await
    .map_err(|_| ApiError::storage())?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    kind: Kind,
    project_id: Option<String>,
}

async fn open(
    State(manager): State<Arc<Projects>>,
    Json(request): Json<Open>,
) -> Result<Json<Value>, ApiError> {
    if let Some(project) = &request.project_id {
        crate::dto::identity(project)?;
    }
    if matches!(request.kind, Kind::Workspace | Kind::ProjectState) != request.project_id.is_some()
    {
        return Err(ApiError::invalid());
    }
    tokio::task::spawn_blocking(move || {
        let path = match request.kind {
            Kind::Catalog => manager
                .registry
                .lock()
                .map_err(|_| ApiError::storage())?
                .private_root()
                .to_owned(),
            Kind::AgentConfig => manager
                .agents
                .resources()
                .ok_or_else(ApiError::not_found)?
                .private_root()
                .to_owned(),
            Kind::Workspace | Kind::ProjectState => {
                let registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
                let project = registry.project(
                    request
                        .project_id
                        .as_deref()
                        .ok_or_else(ApiError::invalid)?,
                )?;
                if request.kind == Kind::Workspace {
                    project.workspace
                } else {
                    project.private_state
                }
            }
        };
        let location = location(request.kind, path, request.project_id, None);
        if location.status != "available" {
            return Err(ApiError {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                code: "storage_location_unavailable",
                message: "数据目录当前不可用。请检查路径和本机权限后重试。",
            });
        }
        launch_folder(&location.path)?;
        Ok(Json(
            json!({"opened":true,"message":"已在本机文件管理器中打开目录。"}),
        ))
    })
    .await
    .map_err(|_| ApiError::storage())?
}

fn launch_folder(path: &FsPath) -> Result<(), ApiError> {
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let windows = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
        let mut command = Command::new(windows.join("explorer.exe"));
        command
            .arg(crate::workspace_index::path_text(path).replace('/', "\\"))
            .creation_flags(0x0800_0000);
        command
    };
    #[cfg(not(windows))]
    let mut command = {
        let mut command = Command::new(if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        });
        command.arg(path);
        command
    };
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| ApiError {
            status: StatusCode::BAD_GATEWAY,
            code: "storage_folder_open_failed",
            message: "目录打开请求没有送出，请检查本机文件管理器后重试。",
        })?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
