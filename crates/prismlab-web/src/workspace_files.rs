use std::sync::Arc;

use axum::{
    Router,
    body::Body,
    extract::{
        Path, Query, State,
        rejection::{PathRejection, QueryRejection},
    },
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use prismlab_collaboration::{WorkspaceFileReadError, read_workspace_file};
use serde::Deserialize;

use crate::{
    error::ApiError,
    projects::Projects,
    workspace_index::{WorkspaceContext, project_scope},
};

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new().route("/api/v1/projects/{project}/workspace-file", get(read))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileQuery {
    path: String,
}

async fn read(
    State(manager): State<Arc<Projects>>,
    project: Result<Path<String>, PathRejection>,
    query: Result<Query<FileQuery>, QueryRejection>,
) -> Result<Response, ApiError> {
    let project = project.map_err(|_| ApiError::invalid())?.0;
    let query = query.map_err(|_| ApiError::invalid())?.0;
    let controller = manager.project(&project)?;
    let (context, path) = controller
        .inspect(move |owner| {
            Ok((
                WorkspaceContext::capture(owner)?,
                owner
                    .workspace_file_read_path(&query.path)
                    .map_err(read_error)?,
            ))
        })
        .await?;
    let (registration, identities) = project_scope(&manager, &project)?;
    let value = controller
        .prepare_evidence(move || {
            let context = context.protect_project(&registration, &identities)?;
            context.check_file(&path)?;
            read_workspace_file(&context.workspace, &context.private_state, &path)
                .map_err(read_error)
        })
        .await?;
    let length = value.bytes.len().to_string();
    let mut response = Body::from(value.bytes).into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&value.media_type).map_err(|_| ApiError::storage())?,
    );
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&length).map_err(|_| ApiError::storage())?,
    );
    let name =
        percent_encoding::utf8_percent_encode(&value.file_name, percent_encoding::NON_ALPHANUMERIC)
            .to_string();
    let path =
        percent_encoding::utf8_percent_encode(&value.path, percent_encoding::NON_ALPHANUMERIC)
            .to_string();
    headers.insert(
        "x-prismlab-file-path",
        HeaderValue::from_str(&path).map_err(|_| ApiError::storage())?,
    );
    headers.insert(
        "x-prismlab-file-name",
        HeaderValue::from_str(&name).map_err(|_| ApiError::storage())?,
    );
    headers.insert(
        "x-prismlab-read-at-ms",
        HeaderValue::from_str(&value.read_at_ms.to_string()).map_err(|_| ApiError::storage())?,
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!(
            "attachment; filename=\"workspace-file\"; filename*=UTF-8''{name}"
        ))
        .map_err(|_| ApiError::storage())?,
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(response)
}

pub(crate) fn read_error(error: WorkspaceFileReadError) -> ApiError {
    let (status, code, message) = match error {
        WorkspaceFileReadError::InvalidPath => (
            StatusCode::BAD_REQUEST,
            "workspace_file_path_invalid",
            "文件地址无法解析，请使用工作区内的相对路径或完整路径。",
        ),
        WorkspaceFileReadError::Forbidden => (
            StatusCode::FORBIDDEN,
            "workspace_file_forbidden",
            "此路径位于工作区外，或属于受保护的私有配置、凭据与链接，无法在聊天中读取。",
        ),
        WorkspaceFileReadError::NotFound => (
            StatusCode::NOT_FOUND,
            "workspace_file_not_found",
            "工作区中没有这个文件，文件可能已移动或删除。请核对路径后重试。",
        ),
        WorkspaceFileReadError::NotFile => (
            StatusCode::BAD_REQUEST,
            "workspace_file_not_regular",
            "这个地址不是可读取的普通文件，请选择具体文件。",
        ),
        WorkspaceFileReadError::Changed => (
            StatusCode::CONFLICT,
            "workspace_file_changed",
            "文件在读取期间发生变化，请等写入结束后重新读取。",
        ),
        WorkspaceFileReadError::Unreadable => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "workspace_file_unreadable",
            "暂时无法读取这个文件，请检查权限或等待占用结束后重试。",
        ),
        WorkspaceFileReadError::TooLarge => (
            StatusCode::PAYLOAD_TOO_LARGE,
            "workspace_file_too_large",
            "此文件超过聊天阅读的 16 MiB 上限，请在本机阅读器中打开。",
        ),
    };
    ApiError {
        status,
        code,
        message,
    }
}
