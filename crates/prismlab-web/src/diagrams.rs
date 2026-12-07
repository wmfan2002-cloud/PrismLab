//! Authenticated local HTTP endpoints for PrismLab's built-in Draw.io
//! (`.drawio` / `mxGraphModel` XML) Diagram Studio.
//!
//! File reads, atomic writes, and directory walks execute off the conversation
//! actor under `prepare_evidence`, reusing the exact same `WorkspaceContext`
//! and `workspace_file_read_path` boundary checks as `workspace_files.rs`.

use std::sync::Arc;

use axum::{
    Json, Router,
    body::Bytes,
    extract::{
        DefaultBodyLimit, Path, Query, State,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use prismlab_collaboration::{
    DiagramWriteRequest, apply_workspace_diagram_ops, delete_workspace_diagram,
    list_workspace_diagrams, parse_diagram_model, read_workspace_diagram, rename_workspace_diagram,
    validate_diagram_relative_path, write_workspace_diagram_xml_checked,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    error::ApiError,
    projects::Projects,
    workspace_files::read_error,
    workspace_index::{WorkspaceContext, project_scope},
};

/// Maximum body size accepted by diagram write endpoints (4 MiB).
pub(crate) const MAX_DIAGRAM_BYTES: usize = 4 * 1024 * 1024;
const DEFAULT_LIST_LIMIT: usize = 100;
const MAX_LIST_LIMIT: usize = 200;

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route("/api/v1/projects/{project}/diagrams", get(list))
        .route(
            "/api/v1/projects/{project}/diagrams/content",
            get(read_content).put(put_content).delete(delete_content),
        )
        .route("/api/v1/projects/{project}/diagrams/ops", post(apply_ops))
        .route(
            "/api/v1/projects/{project}/diagrams/rename",
            post(rename_content),
        )
        .layer(DefaultBodyLimit::max(MAX_DIAGRAM_BYTES))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListQuery {
    #[serde(default)]
    prefix: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContentQuery {
    path: String,
    #[serde(default)]
    page: Option<String>,
    #[serde(default)]
    if_none_match: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PutContentBody {
    path: String,
    #[serde(alias = "raw_xml")]
    xml: String,
    #[serde(default)]
    page: Option<String>,
    #[serde(default)]
    expected_etag: Option<String>,
    #[serde(default = "default_true")]
    create_if_missing: bool,
    #[serde(default)]
    must_not_exist: bool,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct DeleteContentInput {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    expected_etag: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RenameContentBody {
    path: String,
    new_path: String,
    #[serde(default)]
    expected_etag: Option<String>,
}

fn default_true() -> bool {
    true
}

async fn list(
    State(manager): State<Arc<Projects>>,
    project: Result<Path<String>, PathRejection>,
    query: Result<Query<ListQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let project = project.map_err(|_| ApiError::invalid())?.0;
    let query = query.map_err(|_| ApiError::invalid())?.0;
    let limit = query.limit.unwrap_or(DEFAULT_LIST_LIMIT);
    if !(1..=MAX_LIST_LIMIT).contains(&limit) {
        return Err(ApiError::invalid());
    }
    let controller = manager.any_opened_context(&project)?;
    let context = controller
        .inspect(|owner| WorkspaceContext::capture(owner))
        .await?;
    let (registration, identities) = project_scope(&manager, &project)?;
    let value = controller
        .prepare_evidence(move || {
            let context = context.protect_project(&registration, &identities)?;
            let mut listed = list_workspace_diagrams(
                &context.workspace,
                &context.private_state,
                query.prefix.as_deref(),
                limit,
            )?;
            if let Some(items) = listed.get_mut("items").and_then(Value::as_array_mut) {
                items.retain(|entry| {
                    entry
                        .get("path")
                        .and_then(Value::as_str)
                        .is_some_and(|p| context.check_file(p).is_ok())
                });
                let total = items.len();
                listed["total"] = json!(total);
            }
            Ok(listed)
        })
        .await?;
    Ok(Json(value))
}

async fn read_content(
    State(manager): State<Arc<Projects>>,
    project: Result<Path<String>, PathRejection>,
    query: Result<Query<ContentQuery>, QueryRejection>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let project = project.map_err(|_| ApiError::invalid())?.0;
    let query = query.map_err(|_| ApiError::invalid())?.0;
    let relative = validate_diagram_relative_path(&query.path)?;
    let if_none_match = query.if_none_match.or_else(|| {
        headers
            .get(header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    });

    let controller = manager.any_opened_context(&project)?;
    let (context, path) = controller
        .inspect(move |owner| {
            Ok((
                WorkspaceContext::capture(owner)?,
                owner
                    .workspace_file_read_path(&relative)
                    .map_err(read_error)?,
            ))
        })
        .await?;
    let (registration, identities) = project_scope(&manager, &project)?;
    let output = controller
        .prepare_evidence(move || {
            let context = context.protect_project(&registration, &identities)?;
            context.check_file(&path)?;
            Ok(read_workspace_diagram(
                &context.workspace,
                &context.private_state,
                &path,
                query.page.as_deref(),
                true,
            )?)
        })
        .await?;

    if if_none_match
        .as_deref()
        .is_some_and(|tag| etag_list_matches(&output.etag, tag))
    {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        attach_diagram_headers(&mut response, &output.etag)?;
        return Ok(response);
    }

    let mut response = Json(json!({
        "path": output.path,
        "etag": output.etag,
        "modified_ms": output.modified_ms,
        "byte_length": output.byte_length,
        "xml": output.xml.unwrap_or_default(),
        "model": output.model,
    }))
    .into_response();
    attach_diagram_headers(&mut response, &output.etag)?;
    Ok(response)
}

async fn put_content(
    State(manager): State<Arc<Projects>>,
    project: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Result<Json<PutContentBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    let project = project.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    if body.xml.len() > MAX_DIAGRAM_BYTES {
        return Err(ApiError::invalid());
    }
    let relative = validate_diagram_relative_path(&body.path)?;
    let expected_etag = body.expected_etag.or_else(|| {
        headers
            .get(header::IF_MATCH)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    });
    let must_not_exist = body.must_not_exist || header_if_none_match_star(&headers);

    let controller = manager.any_opened_context(&project)?;
    let (context, path) = controller
        .inspect(move |owner| {
            Ok((
                WorkspaceContext::capture(owner)?,
                owner
                    .workspace_file_read_path(&relative)
                    .map_err(read_error)?,
            ))
        })
        .await?;
    let (registration, identities) = project_scope(&manager, &project)?;
    let output = controller
        .prepare_evidence(move || {
            let context = context.protect_project(&registration, &identities)?;
            context.check_file(&path)?;
            let mut written = write_workspace_diagram_xml_checked(
                &context.workspace,
                &context.private_state,
                &path,
                &body.xml,
                expected_etag.as_deref(),
                body.create_if_missing,
                must_not_exist,
            )?;
            if body.page.is_some() {
                written.model = parse_diagram_model(&written.xml, body.page.as_deref())?;
            }
            Ok(written)
        })
        .await?;

    notify_project_diagram_change(&manager, &project, &controller).await?;

    let mut response = Json(json!({
        "path": output.path,
        "etag": output.etag,
        "modified_ms": output.modified_ms,
        "byte_length": output.byte_length,
        "created": output.created,
        "model": output.model,
    }))
    .into_response();
    attach_diagram_headers(&mut response, &output.etag)?;
    Ok(response)
}

async fn apply_ops(
    State(manager): State<Arc<Projects>>,
    project: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Result<Json<DiagramWriteRequest>, JsonRejection>,
) -> Result<Response, ApiError> {
    let project = project.map_err(|_| ApiError::invalid())?.0;
    let mut request = body.map_err(|_| ApiError::invalid())?.0;
    if request
        .raw_xml
        .as_ref()
        .is_some_and(|xml| xml.len() > MAX_DIAGRAM_BYTES)
    {
        return Err(ApiError::invalid());
    }
    if request.expected_etag.is_none() {
        request.expected_etag = headers
            .get(header::IF_MATCH)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
    }
    if header_if_none_match_star(&headers) {
        request.must_not_exist = true;
    }
    let relative = validate_diagram_relative_path(&request.path)?;

    let controller = manager.any_opened_context(&project)?;
    let (context, path) = controller
        .inspect(move |owner| {
            Ok((
                WorkspaceContext::capture(owner)?,
                owner
                    .workspace_file_read_path(&relative)
                    .map_err(read_error)?,
            ))
        })
        .await?;
    let (registration, identities) = project_scope(&manager, &project)?;
    request.path = path.clone();
    let output = controller
        .prepare_evidence(move || {
            let context = context.protect_project(&registration, &identities)?;
            context.check_file(&path)?;
            Ok(apply_workspace_diagram_ops(
                &context.workspace,
                &context.private_state,
                request,
            )?)
        })
        .await?;

    notify_project_diagram_change(&manager, &project, &controller).await?;

    let mut response = Json(json!({
        "path": output.path,
        "etag": output.etag,
        "modified_ms": output.modified_ms,
        "byte_length": output.byte_length,
        "created": output.created,
        "xml": output.xml,
        "model": output.model,
    }))
    .into_response();
    attach_diagram_headers(&mut response, &output.etag)?;
    Ok(response)
}

async fn delete_content(
    State(manager): State<Arc<Projects>>,
    project: Result<Path<String>, PathRejection>,
    query: Result<Query<DeleteContentInput>, QueryRejection>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Json<Value>, ApiError> {
    let project = project.map_err(|_| ApiError::invalid())?.0;
    let query = query.map_err(|_| ApiError::invalid())?.0;
    let json_body: DeleteContentInput = if body.is_empty() {
        DeleteContentInput::default()
    } else {
        serde_json::from_slice(&body).map_err(|_| ApiError::invalid())?
    };
    let raw_path = query
        .path
        .or(json_body.path)
        .ok_or_else(ApiError::invalid)?;
    let relative = validate_diagram_relative_path(&raw_path)?;
    let expected_etag = query.expected_etag.or(json_body.expected_etag).or_else(|| {
        headers
            .get(header::IF_MATCH)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    });

    let controller = manager.any_opened_context(&project)?;
    let (context, path) = controller
        .inspect(move |owner| {
            Ok((
                WorkspaceContext::capture(owner)?,
                owner
                    .workspace_file_read_path(&relative)
                    .map_err(read_error)?,
            ))
        })
        .await?;
    let (registration, identities) = project_scope(&manager, &project)?;
    let deleted_path = controller
        .prepare_evidence(move || {
            let context = context.protect_project(&registration, &identities)?;
            context.check_file(&path)?;
            Ok(delete_workspace_diagram(
                &context.workspace,
                &context.private_state,
                &path,
                expected_etag.as_deref(),
            )?)
        })
        .await?;

    notify_project_diagram_change(&manager, &project, &controller).await?;

    Ok(Json(json!({
        "deleted": true,
        "path": deleted_path,
    })))
}

async fn rename_content(
    State(manager): State<Arc<Projects>>,
    project: Result<Path<String>, PathRejection>,
    headers: HeaderMap,
    body: Result<Json<RenameContentBody>, JsonRejection>,
) -> Result<Response, ApiError> {
    let project = project.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    let old_relative = validate_diagram_relative_path(&body.path)?;
    let new_relative = validate_diagram_relative_path(&body.new_path)?;
    let expected_etag = body.expected_etag.or_else(|| {
        headers
            .get(header::IF_MATCH)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    });

    let controller = manager.any_opened_context(&project)?;
    let (context, old_path, new_path) = controller
        .inspect(move |owner| {
            Ok((
                WorkspaceContext::capture(owner)?,
                owner
                    .workspace_file_read_path(&old_relative)
                    .map_err(read_error)?,
                owner
                    .workspace_file_read_path(&new_relative)
                    .map_err(read_error)?,
            ))
        })
        .await?;
    let (registration, identities) = project_scope(&manager, &project)?;
    let output = controller
        .prepare_evidence(move || {
            let context = context.protect_project(&registration, &identities)?;
            context.check_file(&old_path)?;
            context.check_file(&new_path)?;
            Ok(rename_workspace_diagram(
                &context.workspace,
                &context.private_state,
                &old_path,
                &new_path,
                expected_etag.as_deref(),
            )?)
        })
        .await?;

    notify_project_diagram_change(&manager, &project, &controller).await?;

    let mut response = Json(json!({
        "old_path": output.old_path,
        "path": output.path,
        "new_path": output.path,
        "etag": output.etag,
        "modified_ms": output.modified_ms,
        "byte_length": output.byte_length,
    }))
    .into_response();
    attach_diagram_headers(&mut response, &output.etag)?;
    Ok(response)
}

async fn notify_project_diagram_change(
    manager: &Projects,
    project_id: &str,
    primary: &crate::server::AppState,
) -> Result<(), ApiError> {
    let (rev, conversation) = primary
        .inspect(|owner| {
            Ok((
                owner.conversation.bump_feed_rev()?,
                owner.conversation_registration.conversation_id.clone(),
            ))
        })
        .await?;
    let _ = primary.push.publish(rev);
    manager.agents.events().publish(
        "feed",
        format!("{project_id}/{conversation}"),
        json!({"project_id":project_id,"conversation_id":conversation,"rev":rev.to_string()}),
    );
    manager.scheduler_wake.notify();
    if let Ok(contexts) = manager.project_contexts(project_id) {
        for ctx in contexts {
            if Arc::ptr_eq(&ctx.owned, &primary.owned) {
                continue;
            }
            if let Ok((sibling_rev, conversation)) = ctx
                .inspect(|owner| {
                    Ok((
                        owner.conversation.bump_feed_rev()?,
                        owner.conversation_registration.conversation_id.clone(),
                    ))
                })
                .await
            {
                let _ = ctx.push.publish(sibling_rev);
                manager.agents.events().publish("feed", format!("{project_id}/{conversation}"),
                    json!({"project_id":project_id,"conversation_id":conversation,"rev":sibling_rev.to_string()}));
            }
        }
    }
    Ok(())
}

fn attach_diagram_headers(response: &mut Response, etag: &str) -> Result<(), ApiError> {
    let headers = response.headers_mut();
    headers.insert(
        header::ETAG,
        HeaderValue::from_str(&format!("\"{etag}\"")).map_err(|_| ApiError::storage())?,
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(())
}

fn header_if_none_match_star(headers: &HeaderMap) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|raw| raw.split(',').any(|part| part.trim() == "*"))
}

fn etag_list_matches(actual: &str, header_value: &str) -> bool {
    for raw in header_value.split(',') {
        let candidate = raw.trim();
        if candidate == "*" {
            return true;
        }
        let candidate = candidate.strip_prefix("W/").unwrap_or(candidate);
        let candidate = candidate
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(candidate);
        if actual.eq_ignore_ascii_case(candidate) {
            return true;
        }
    }
    false
}
