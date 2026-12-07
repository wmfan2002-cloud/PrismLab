use crate::{dto, error::ApiError, projects::Projects, server::AppState};
use axum::{
    Json, Router,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, PathRejection, QueryRejection},
    },
    routing::{get, post},
};
use prismlab_application::{PlanCommand, PlanDefinition, TemplateRef};
use prismlab_collaboration::TemplateCommand;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

pub(crate) fn catalog_routes() -> Router<Arc<Projects>> {
    Router::new()
        .route("/api/v1/templates", get(templates).post(create_template))
        .route(
            "/api/v1/templates/{template}",
            get(template).put(update_template),
        )
        .route("/api/v1/templates/{template}/copy", post(copy_template))
        .route(
            "/api/v1/projects/{project}/plans",
            get(plans).post(create_plan),
        )
        .route(
            "/api/v1/projects/{project}/plans/{plan}",
            get(plan).put(update_plan),
        )
        .route(
            "/api/v1/projects/{project}/plans/{plan}/materialize",
            post(materialize),
        )
}

async fn templates(State(manager): State<Arc<Projects>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(
        json!({"items":manager.templates.lock().map_err(|_|ApiError::storage())?.list()?}),
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VersionQuery {
    version: Option<String>,
}
async fn template(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<VersionQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let id = path.map_err(|_| ApiError::invalid())?.0;
    let query = query.map_err(|_| ApiError::invalid())?.0;
    Ok(Json(json!(
        manager
            .templates
            .lock()
            .map_err(|_| ApiError::storage())?
            .get(&id, query.version.as_deref())?
    )))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateTemplate {
    command_id: String,
    template_id: String,
    definition: PlanDefinition,
    copied_from: Option<TemplateRef>,
}
async fn create_template(
    State(manager): State<Arc<Projects>>,
    body: Result<Json<CreateTemplate>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let body = body.map_err(|_| ApiError::invalid())?.0;
    Ok(Json(json!(
        manager
            .templates
            .lock()
            .map_err(|_| ApiError::storage())?
            .execute(
                &body.command_id,
                TemplateCommand::Create {
                    template_id: body.template_id,
                    definition: body.definition,
                    copied_from: body.copied_from
                }
            )?
    )))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdateTemplate {
    command_id: String,
    expected_version: String,
    definition: PlanDefinition,
}
async fn update_template(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<String>, PathRejection>,
    body: Result<Json<UpdateTemplate>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let id = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    Ok(Json(json!(
        manager
            .templates
            .lock()
            .map_err(|_| ApiError::storage())?
            .execute(
                &body.command_id,
                TemplateCommand::Update {
                    template_id: id,
                    expected_version: body.expected_version,
                    definition: body.definition
                }
            )?
    )))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CopyTemplate {
    command_id: String,
    expected_version: String,
    new_template_id: String,
    name: String,
}
async fn copy_template(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<String>, PathRejection>,
    body: Result<Json<CopyTemplate>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let id = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    Ok(Json(json!(
        manager
            .templates
            .lock()
            .map_err(|_| ApiError::storage())?
            .execute(
                &body.command_id,
                TemplateCommand::Copy {
                    template_id: id,
                    expected_version: body.expected_version,
                    new_template_id: body.new_template_id,
                    name: body.name
                }
            )?
    )))
}
async fn plans(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let project = path.map_err(|_| ApiError::invalid())?.0;
    manager
        .project(&project)?
        .inspect(|owner| Ok(Json(json!({"items":owner.application.plans()?}))))
        .await
}
async fn plan(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<(String, String)>, PathRejection>,
) -> Result<Json<Value>, ApiError> {
    let (project, id) = path.map_err(|_| ApiError::invalid())?.0;
    manager
        .project(&project)?
        .inspect(move |owner| Ok(Json(json!(owner.application.plan(&id)?))))
        .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreatePlan {
    command_id: String,
    plan_id: String,
    template_ref: Option<TemplateRef>,
    definition: PlanDefinition,
    role_bindings: BTreeMap<String, String>,
}
async fn create_plan(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<String>, PathRejection>,
    body: Result<Json<CreatePlan>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let project = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    if let Some(reference) = &body.template_ref {
        manager
            .templates
            .lock()
            .map_err(|_| ApiError::storage())?
            .get(&reference.template_id, Some(&reference.version))?;
    }
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(json!(owner.change_plan(
                &body.command_id,
                &body.plan_id,
                0,
                PlanCommand::Create {
                    template_ref: body.template_ref,
                    definition: body.definition,
                    role_bindings: body.role_bindings
                }
            )?)))
        })
        .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UpdatePlan {
    command_id: String,
    expected_version: String,
    definition: PlanDefinition,
    role_bindings: BTreeMap<String, String>,
}
async fn update_plan(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<(String, String)>, PathRejection>,
    body: Result<Json<UpdatePlan>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (project, id) = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    let expected = dto::decimal(&body.expected_version)?;
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(json!(owner.change_plan(
                &body.command_id,
                &id,
                expected,
                PlanCommand::Update {
                    definition: body.definition,
                    role_bindings: body.role_bindings
                }
            )?)))
        })
        .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Materialize {
    command_id: String,
    expected_version: String,
    #[serde(default)]
    rule_refs: BTreeMap<String, prismlab_application::DispatchRuleRef>,
    #[serde(default)]
    rule_exception: bool,
}
async fn materialize(
    State(manager): State<Arc<Projects>>,
    path: Result<Path<(String, String)>, PathRejection>,
    body: Result<Json<Materialize>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let (project, id) = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    let expected = dto::decimal(&body.expected_version)?;
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(json!(owner.materialize_plan_with_rules(
                &body.command_id,
                &id,
                expected,
                body.rule_refs,
                body.rule_exception
            )?)))
        })
        .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PreviewQuery {
    instance_id: String,
    revision: u32,
}
pub(crate) async fn execution_preview(
    State(state): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    query: Result<Query<PreviewQuery>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let task = path.map_err(|_| ApiError::invalid())?.0;
    let query = query.map_err(|_| ApiError::invalid())?.0;
    state
        .inspect(move |owner| {
            Ok(Json(json!(owner.execution_preview(
                &task,
                &query.instance_id,
                query.revision
            )?)))
        })
        .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BudgetInput {
    command_id: String,
    expected_version: String,
    expected_limit: u32,
    new_limit: u32,
    reason: String,
}
pub(crate) async fn grant_budget(
    State(state): State<AppState>,
    path: Result<Path<(String, String)>, PathRejection>,
    body: Result<Json<BudgetInput>, JsonRejection>,
) -> Result<Json<dto::CommandResponse>, ApiError> {
    let (task, run) = path.map_err(|_| ApiError::invalid())?.0;
    let body = body.map_err(|_| ApiError::invalid())?.0;
    let task = dto::identity(&task)?;
    let expected = dto::decimal(&body.expected_version)?;
    state
        .inspect(move |owner| {
            let result = owner.grant_task_run_budget(
                &body.command_id,
                &task,
                &run,
                expected,
                body.expected_limit,
                body.new_limit,
                &body.reason,
            )?;
            Ok(Json(dto::CommandResponse {
                command_id: body.command_id,
                committed_version: result.to_string(),
                task: dto::task_detail(owner, &task)?,
            }))
        })
        .await
}
