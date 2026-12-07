use std::sync::Arc;

use axum::{
    Json, Router,
    body::Body,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
    routing::get,
};
use prismlab_application::{MaterialDraft, MaterialRef, MaterialView, customization_version};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{error::ApiError, projects::Projects};

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route(
            "/api/v1/projects/{project}/materials",
            get(list).post(create),
        )
        .route(
            "/api/v1/projects/{project}/materials/{material}",
            get(detail).put(update),
        )
        .route(
            "/api/v1/projects/{project}/materials/{material}/versions",
            get(versions),
        )
        .route(
            "/api/v1/projects/{project}/materials/{material}/content",
            get(content),
        )
        .route(
            "/api/v1/projects/{project}/materials/{material}/excerpt",
            axum::routing::post(excerpt),
        )
        .route(
            "/api/v1/projects/{project}/materials/{material}/pdf-excerpt",
            axum::routing::post(pdf_excerpt),
        )
        .route(
            "/api/v1/projects/{project}/materials/evidence",
            get(evidence_history),
        )
        .route(
            "/api/v1/projects/{project}/materials/evidence/resolve",
            axum::routing::post(resolve_evidence),
        )
        .route(
            "/api/v1/projects/{project}/tasks/{task}/materials",
            get(task_materials).put(set_inputs),
        )
        .route(
            "/api/v1/projects/{project}/tasks/{task}/runs/{run}/materials",
            get(run_materials),
        )
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Page {
    after: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ResolveEvidence {
    reference: prismlab_application::MaterialEvidenceRef,
}

async fn resolve_evidence(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<ResolveEvidence>,
) -> Result<Json<Value>, ApiError> {
    let controller = manager.project(&project)?;
    let reference = body.reference;
    let plan = {
        let reference = reference.clone();
        controller
            .inspect(move |owner| {
                if reference.owner.project_id != owner.registration.project_id
                    || reference.owner.conversation_id
                        != owner.conversation_registration.conversation_id
                {
                    return Err(prismlab_collaboration::CollaborationError::Forbidden.into());
                }
                Ok(owner.material_evidence_plan(
                    &reference.material.material_id,
                    &reference.material.version,
                )?)
            })
            .await?
    };
    let identity = plan.identity();
    let text =
        crate::message_references::resolve_plan(&controller, plan, reference.clone()).await?;
    controller
        .inspect(move |owner| {
            owner.confirm_material_read(&identity)?;
            Ok(())
        })
        .await?;
    Ok(Json(json!({"reference":reference,"text":text})))
}
fn limit(page: &Page) -> Result<usize, ApiError> {
    let n = page.limit.unwrap_or(200);
    if !(1..=500).contains(&n) {
        Err(ApiError::invalid())
    } else {
        Ok(n)
    }
}

async fn list(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<Page>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let project = path.map_err(|_| ApiError::invalid())?.0;
    let query = query.map_err(|_| ApiError::invalid())?.0;
    let count = limit(&query)?;
    manager
        .project(&project)?
        .inspect(move |owner| {
            let all = owner.materials()?;
            let total = all.len();
            let mut rows = all
                .into_iter()
                .filter(|v| query.after.as_ref().is_none_or(|a| &v.material_id > a));
            let items = rows.by_ref().take(count).collect::<Vec<_>>();
            let next_after = rows
                .next()
                .and_then(|_| items.last().map(|v| v.material_id.clone()));
            Ok(Json(
                json!({"items":items,"total":total,"next_after":next_after}),
            ))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MaterialWrite {
    command_id: String,
    material_id: Option<String>,
    expected_version: Option<String>,
    title: String,
    category: String,
    tags: Vec<String>,
    content: prismlab_application::MaterialSource,
    change_note: String,
    origin: Option<prismlab_application::MaterialOrigin>,
    inputs: Vec<MaterialRef>,
}
impl MaterialWrite {
    fn draft(self) -> MaterialDraft {
        MaterialDraft {
            title: self.title,
            category: self.category,
            tags: self.tags,
            content: self.content,
            change_note: self.change_note,
            origin: self.origin,
            inputs: self.inputs,
        }
    }
}
async fn create(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<String>, PathRejection>,
    body: Result<Json<MaterialWrite>, JsonRejection>,
) -> Result<Json<MaterialView>, ApiError> {
    let project = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    if body.expected_version.is_some() {
        return Err(ApiError::invalid());
    }
    let command = body.command_id.clone();
    let id = body.material_id.clone().ok_or_else(ApiError::invalid)?;
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(owner.write_project_material(
                &command,
                &id,
                None,
                body.draft(),
            )?))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Version {
    version: Option<String>,
}
async fn detail(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<(String, String)>, PathRejection>,
    query: Result<Query<Version>, QueryRejection>,
) -> Result<Json<MaterialView>, ApiError> {
    let (project, material) = path.map_err(|_| ApiError::invalid())?.0;
    let query = query.map_err(|_| ApiError::invalid())?.0;
    manager
        .project(&project)?
        .inspect(move |owner| Ok(Json(owner.material(&material, query.version.as_deref())?)))
        .await
}

async fn update(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<(String, String)>, PathRejection>,
    body: Result<Json<MaterialWrite>, JsonRejection>,
) -> Result<Json<MaterialView>, ApiError> {
    let (project, material) = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    if body.material_id.is_some() {
        return Err(ApiError::invalid());
    }
    let expected = customization_version(
        body.expected_version
            .as_deref()
            .ok_or_else(ApiError::invalid)?,
    )?;
    let command = body.command_id.clone();
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(owner.write_project_material(
                &command,
                &material,
                Some(expected),
                body.draft(),
            )?))
        })
        .await
}

async fn versions(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<(String, String)>, PathRejection>,
    query: Result<Query<Page>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let (project, material) = path.map_err(|_| ApiError::invalid())?.0;
    let query = query.map_err(|_| ApiError::invalid())?.0;
    let count = limit(&query)?;
    let after = query
        .after
        .as_deref()
        .map(customization_version)
        .transpose()?;
    manager
        .project(&project)?
        .inspect(move |owner| {
            let all = owner.material_versions(&material)?;
            let total = all.len();
            let mut rows = all
                .into_iter()
                .filter(|v| after.is_none_or(|a| v.version.parse::<u64>().is_ok_and(|v| v < a)));
            let items = rows
                .by_ref()
                .take(count)
                .map(|mut v| {
                    v.content.text = None;
                    v
                })
                .collect::<Vec<_>>();
            let next_after = rows
                .next()
                .and_then(|_| items.last().map(|v| v.version.clone()));
            Ok(Json(
                json!({"items":items,"total":total,"next_after":next_after}),
            ))
        })
        .await
}

async fn content(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<(String, String)>, PathRejection>,
    query: Result<Query<Version>, QueryRejection>,
) -> Result<Response, ApiError> {
    let (project, material) = path.map_err(|_| ApiError::invalid())?.0;
    let query = query.map_err(|_| ApiError::invalid())?.0;
    let value = manager
        .project(&project)?
        .inspect(move |owner| {
            let version = match query.version {
                Some(v) => v,
                None => owner.material(&material, None)?.version,
            };
            Ok(owner.material_content(&material, &version)?)
        })
        .await?;
    content_response(value)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExcerptRead {
    version: String,
    range: prismlab_application::TextLineRange,
    #[serde(default)]
    cursor: Option<prismlab_application::TextExcerptCursor>,
}
async fn excerpt(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<(String, String)>, PathRejection>,
    body: Result<Json<ExcerptRead>, JsonRejection>,
) -> Result<Json<prismlab_application::TextExcerpt>, ApiError> {
    let (project, material) = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    let owner = manager.project(&project)?;
    let plan = owner
        .inspect(move |owner| Ok(owner.material_evidence_plan(&material, &body.version)?))
        .await?;
    let identity = plan.identity();
    let result = owner
        .prepare_evidence(move || {
            plan.prepare_text(prismlab_application::TextExcerptRequest {
                range: body.range,
                cursor: body.cursor,
            })
            .map_err(Into::into)
        })
        .await?;
    owner
        .inspect(move |owner| {
            owner.confirm_material_read(&identity)?;
            Ok(())
        })
        .await?;
    Ok(Json(result))
}
async fn evidence_history(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<prismlab_collaboration::MaterialEvidenceQuery>, QueryRejection>,
) -> Result<Json<prismlab_collaboration::MaterialEvidencePage>, ApiError> {
    let project = path.map_err(|_| ApiError::invalid())?.0;
    let query = query.map_err(|_| ApiError::invalid())?.0;
    manager
        .project(&project)?
        .inspect(move |owner| Ok(Json(owner.conversation.material_evidence(query)?)))
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PdfExcerptRead {
    version: String,
    page: u32,
    #[serde(default)]
    cursor: Option<prismlab_application::PdfExcerptCursor>,
}
async fn pdf_excerpt(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<(String, String)>, PathRejection>,
    body: Result<Json<PdfExcerptRead>, JsonRejection>,
) -> Result<Json<prismlab_application::PdfExcerpt>, ApiError> {
    let (project, material) = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    let controller = manager.project(&project)?;
    let plan = controller
        .inspect(move |owner| Ok(owner.material_evidence_plan(&material, &body.version)?))
        .await?;
    let identity = plan.identity();
    let (owner, bytes) = plan.into_parts();
    let excerpt = controller
        .pdf_helper()?
        .excerpt(
            owner,
            bytes,
            prismlab_application::PdfExcerptRequest {
                page: body.page,
                cursor: body.cursor,
            },
            crate::pdf_evidence::PdfCancellation::default(),
        )
        .await?;
    controller
        .inspect(move |owner| {
            owner.confirm_material_read(&identity)?;
            Ok(())
        })
        .await?;
    Ok(Json(excerpt))
}

pub(crate) fn content_response(
    value: prismlab_collaboration::MaterialBytes,
) -> Result<Response, ApiError> {
    let body = if let Some(file) = value.file {
        Body::from_stream(tokio_util::io::ReaderStream::new(
            tokio::fs::File::from_std(file),
        ))
    } else {
        Body::from(value.text.ok_or_else(ApiError::storage)?)
    };
    let mut response = body.into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&value.view.content.media_type).map_err(|_| ApiError::storage())?,
    );
    headers.insert(
        header::CONTENT_LENGTH,
        HeaderValue::from_str(&value.view.content.byte_length).map_err(|_| ApiError::storage())?,
    );
    let name = value
        .view
        .content
        .file_name
        .unwrap_or_else(|| format!("{}-v{}.md", value.view.material_id, value.view.version));
    let encoded = percent_encoding::utf8_percent_encode(&name, percent_encoding::NON_ALPHANUMERIC)
        .to_string();
    headers.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!(
            "attachment; filename=\"material\"; filename*=UTF-8''{encoded}"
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

async fn task_materials(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<(String, String)>, PathRejection>,
    query: Result<Query<TaskPageQuery>, QueryRejection>,
) -> Result<Json<prismlab_application::TaskMaterialPage>, ApiError> {
    let (project, task) = path.map_err(|_| ApiError::invalid())?.0;
    let query = query.map_err(|_| ApiError::invalid())?.0;
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(owner.application.task_material_page(
                &prismlab_domain::TaskId::new(task).map_err(|_| ApiError::invalid())?,
                query.after.as_deref(),
                query.limit.unwrap_or(20),
            )?))
        })
        .await
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct TaskPageQuery {
    after: Option<String>,
    limit: Option<u16>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RunPageQuery {
    input_before: Option<u32>,
    input_limit: Option<u16>,
    outputs_after: Option<String>,
    outputs_limit: Option<u16>,
}

async fn run_materials(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<(String, String, String)>, PathRejection>,
    query: Result<Query<RunPageQuery>, QueryRejection>,
) -> Result<Json<prismlab_application::RunMaterialPage>, ApiError> {
    let (project, task, run) = path.map_err(|_| ApiError::invalid())?.0;
    let query = query.map_err(|_| ApiError::invalid())?.0;
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(owner.application.run_material_page(
                &prismlab_domain::TaskId::new(task).map_err(|_| ApiError::invalid())?,
                &run,
                query.input_before,
                query.input_limit.unwrap_or(1),
                query.outputs_after.as_deref(),
                query.outputs_limit.unwrap_or(20),
            )?))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inputs {
    command_id: String,
    expected_task_version: String,
    expected_version: String,
    inputs: Vec<MaterialRef>,
}
async fn set_inputs(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<(String, String)>, PathRejection>,
    body: Result<Json<Inputs>, JsonRejection>,
) -> Result<Json<prismlab_application::TaskMaterialPage>, ApiError> {
    let (project, task) = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    let task_version = customization_version(&body.expected_task_version)?;
    let expected = prismlab_application::material_selection_version(&body.expected_version)?;
    manager
        .project(&project)?
        .inspect(move |owner| {
            owner.set_task_materials(
                &body.command_id,
                &task,
                task_version,
                expected,
                body.inputs,
            )?;
            Ok(Json(owner.application.task_material_page(
                &prismlab_domain::TaskId::new(task).map_err(|_| ApiError::invalid())?,
                None,
                20,
            )?))
        })
        .await
}
