//! Conversation-scoped proposals and explicit ledger decisions use the same
//! authenticated Projects owner as ordinary material writes.
use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{Path, Query, State},
    routing::{get, post},
};
use prismlab_application::{MaterialOrigin, MaterialRef};
use prismlab_collaboration::{
    ExperimentLedgerAccept, ExperimentLedgerCreate, ExperimentLedgerDecline,
    ExperimentLedgerPropose, ExperimentLedgerValues,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{error::ApiError, projects::Projects};

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route(
            "/api/v1/projects/{project}/experiment-ledgers",
            get(list).post(create),
        )
        .route(
            "/api/v1/projects/{project}/experiment-ledgers/{material}",
            get(read),
        )
        .route(
            "/api/v1/projects/{project}/experiment-ledger-proposals",
            post(propose),
        )
        .route(
            "/api/v1/projects/{project}/experiment-ledger-adoptions",
            post(accept),
        )
        .route(
            "/api/v1/projects/{project}/experiment-ledger-declines",
            post(decline),
        )
        .route(
            "/api/v1/projects/{project}/experiment-ledger-resume",
            post(resume),
        )
}

async fn list(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
) -> Result<Json<Value>, ApiError> {
    manager
        .project(&project)?
        .inspect(|owner| Ok(Json(json!(owner.experiment_ledgers()?))))
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Read {
    version: Option<String>,
    after: Option<String>,
    limit: Option<usize>,
}

async fn read(
    State(manager): State<Arc<Projects>>,
    Path((project, material)): Path<(String, String)>,
    Query(query): Query<Read>,
) -> Result<Json<Value>, ApiError> {
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(json!(owner.experiment_ledger_page(
                &material,
                query.version.as_deref(),
                query.after.as_deref(),
                query.limit.unwrap_or(20)
            )?)))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Create {
    command_id: String,
    material_id: String,
    title: String,
}

async fn create(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<Create>,
) -> Result<Json<Value>, ApiError> {
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(json!(owner.create_experiment_ledger(
                &body.command_id,
                ExperimentLedgerCreate {
                    material_id: body.material_id,
                    title: body.title
                }
            )?)))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Propose {
    command_id: String,
    material_id: String,
    base_version: String,
    entry_id: Option<String>,
    values: ExperimentLedgerValues,
    change_note: String,
    origin: Option<MaterialOrigin>,
    sources: Vec<MaterialRef>,
    revises_proposal_id: Option<String>,
}

async fn propose(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<Propose>,
) -> Result<Json<Value>, ApiError> {
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(json!(owner.propose_experiment_ledger(
                &body.command_id,
                ExperimentLedgerPropose {
                    material_id: body.material_id,
                    base_version: body.base_version,
                    entry_id: body.entry_id,
                    values: body.values,
                    change_note: body.change_note,
                    origin: body.origin,
                    sources: body.sources,
                    revises_proposal_id: body.revises_proposal_id,
                }
            )?)))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Accept {
    command_id: String,
    proposal_id: String,
    expected_version: String,
    change_note: String,
}

async fn accept(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<Accept>,
) -> Result<Json<Value>, ApiError> {
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(json!(owner.accept_experiment_ledger(
                &body.command_id,
                ExperimentLedgerAccept {
                    proposal_id: body.proposal_id,
                    expected_version: body.expected_version,
                    change_note: body.change_note
                }
            )?)))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Decline {
    command_id: String,
    proposal_id: String,
    change_note: String,
}

async fn decline(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<Decline>,
) -> Result<Json<Value>, ApiError> {
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(json!(owner.decline_experiment_ledger(
                &body.command_id,
                ExperimentLedgerDecline {
                    proposal_id: body.proposal_id,
                    change_note: body.change_note
                }
            )?)))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Resume {
    command_id: String,
}

async fn resume(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<Resume>,
) -> Result<Json<Value>, ApiError> {
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(json!(
                owner.resume_experiment_ledger(&body.command_id)?
            )))
        })
        .await
}
