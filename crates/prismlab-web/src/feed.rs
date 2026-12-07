//! Read-only agent console feed: messages, native turns and structured tool
//! activities changed after a project revision, or a window of recent turns.
//! Every string was redacted before storage; these DTOs only reshape stored
//! records and never reveal or re-derive a hidden value.

use axum::{
    Json, Router,
    extract::{Path, Query, State, rejection::QueryRejection},
    http::StatusCode,
    routing::get,
};
use prismlab_collaboration::{
    ActivityDetailKind, ActivityKind, ActivityRecord, CollaborationError, ConversationStore,
    FeedCursor, FeedMessage, FeedPage, FeedQuery, FeedRun, FeedScope, FeedTurn, MessageAuthor,
    MessageKind, TurnError, TurnUsage,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

use crate::{error::ApiError, projects::Projects, server::AppState};

const DEFAULT_LIMIT: u16 = 200;
const MAX_LIMIT: u16 = 500;
/// Latest visible output carried by a summary; the rest is in the detail.
const PREVIEW_BYTES: usize = 8 * 1024;

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new()
        .route("/api/v1/projects/{project}/feed", get(feed))
        .route(
            "/api/v1/projects/{project}/activities/{activity}",
            get(activity),
        )
        .route(
            "/api/v1/projects/{project}/activities/{activity}/details/{detail}",
            get(detail),
        )
}

const fn invalid_input() -> ApiError {
    ApiError {
        status: StatusCode::BAD_REQUEST,
        code: "invalid_request",
        message: "请求参数组合或格式不符合要求。",
    }
}

fn read_error(error: CollaborationError) -> ApiError {
    match error {
        CollaborationError::InvalidInput => invalid_input(),
        error => error.into(),
    }
}

/// A feed (and its push stream) exists only for a Project this service has open.
pub(crate) fn opened(manager: &Projects, project: &str) -> Result<AppState, ApiError> {
    manager.project(project).map_err(|error| {
        if error.status == StatusCode::CONFLICT {
            ApiError::not_found()
        } else {
            error
        }
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FeedParams {
    scope: Option<String>,
    task: Option<String>,
    run: Option<String>,
    since: Option<String>,
    before: Option<String>,
    limit: Option<String>,
}

fn counter(value: Option<&str>) -> Result<Option<u64>, ApiError> {
    value
        .map(|value| crate::dto::decimal(value).map_err(|_| invalid_input()))
        .transpose()
}

impl FeedParams {
    fn query(self) -> Result<FeedQuery, ApiError> {
        let scope = match (self.scope.as_deref(), self.task, self.run) {
            (None | Some("main"), None, None) => FeedScope::Main,
            (Some("run"), Some(task_id), Some(run_id)) => {
                for id in [&task_id, &run_id] {
                    crate::dto::identity(id).map_err(|_| invalid_input())?;
                }
                FeedScope::Run { task_id, run_id }
            }
            _ => return Err(invalid_input()),
        };
        let cursor = match (
            counter(self.since.as_deref())?,
            counter(self.before.as_deref())?,
        ) {
            (None, None) => FeedCursor::Latest,
            (Some(since), None) => FeedCursor::Since(since),
            (None, Some(before)) => FeedCursor::Before(before),
            (Some(_), Some(_)) => return Err(invalid_input()),
        };
        let limit = match counter(self.limit.as_deref())? {
            None => DEFAULT_LIMIT,
            Some(limit) => u16::try_from(limit)
                .ok()
                .filter(|limit| (1..=MAX_LIMIT).contains(limit))
                .ok_or_else(invalid_input)?,
        };
        Ok(FeedQuery {
            scope,
            cursor,
            limit,
        })
    }
}

async fn feed(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    params: Result<Query<FeedParams>, QueryRejection>,
) -> Result<Json<Value>, ApiError> {
    let Query(params) = params.map_err(|_| invalid_input())?;
    let query = params.query()?;
    opened(&manager, &project)?
        .inspect(move |owner| {
            let cache_key = format!(
                "web/feed/{:?}/{:?}/{}",
                query.scope, query.cursor, query.limit
            );
            if let Some(value) = owner.cached_read_projection(&cache_key)? {
                return Ok(Json(value));
            }
            let stamp = owner.read_projection_stamp()?;
            let page = owner.conversation.feed(&query).map_err(read_error)?;
            let messages = page
                .messages
                .iter()
                .map(|item| item.message.clone())
                .collect::<Vec<_>>();
            let deliveries = owner.message_delivery_views(&messages)?;
            let candidates = delivery_update_runs(&page);
            let mut updates = Vec::new();
            for batch in candidates.chunks(256) {
                updates.extend(owner.queued_message_delivery_updates(batch)?);
            }
            let value = page_value(
                page,
                query.cursor,
                &owner.conversation,
                &deliveries,
                updates,
            )
            .map_err(read_error)?;
            owner.cache_read_projection(cache_key, stamp, value.clone())?;
            Ok(Json(value))
        })
        .await
}

/// Terminal feedback may arrive on a later delta page than TurnEnded. Stored
/// Lab status routing adds a finite lookup candidate, not retirement evidence;
/// the owner still checks the exact target Run's persisted terminal facts.
fn delivery_update_runs(page: &FeedPage) -> Vec<FeedRun> {
    let mut runs = std::collections::BTreeMap::new();
    for run in &page.runs {
        runs.insert((run.run_id.clone(), run.instance_id.clone()), run.clone());
    }
    for item in &page.messages {
        let message = &item.message;
        if message.author != MessageAuthor::Lab || message.kind != MessageKind::Status {
            continue;
        }
        let (Some(task_id), Some(run_id), Some(instance_id)) =
            (&message.task_id, &message.run_id, &message.instance_id)
        else {
            continue;
        };
        runs.entry((run_id.clone(), instance_id.clone()))
            .or_insert_with(|| FeedRun {
                task_id: task_id.clone(),
                run_id: run_id.clone(),
                instance_id: instance_id.clone(),
                turn_state: None,
                latest_activity: None,
                active_since_ms: None,
                last_activity_at_ms: None,
            });
    }
    runs.into_values().collect()
}

async fn activity(
    State(manager): State<Arc<Projects>>,
    Path((project, id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    opened(&manager, &project)?
        .inspect(move |owner| {
            let record = owner.conversation.activity(&id).map_err(read_error)?;
            Ok(Json(activity_value(&record, true)))
        })
        .await
}

async fn detail(
    State(manager): State<Arc<Projects>>,
    Path((project, id, detail)): Path<(String, String, String)>,
) -> Result<Json<Value>, ApiError> {
    opened(&manager, &project)?
        .inspect(move |owner| {
            let body = owner
                .conversation
                .activity_detail(&id, &detail)
                .map_err(read_error)?;
            Ok(Json(json!({
                "id": body.id, "kind": body.kind, "file_path": body.file_path,
                "text": body.text, "truncated": body.truncated,
            })))
        })
        .await
}

fn page_value(
    page: FeedPage,
    cursor: FeedCursor,
    store: &ConversationStore,
    deliveries: &std::collections::BTreeMap<String, prismlab_collaboration::MessageDeliveryView>,
    updates: Vec<prismlab_collaboration::MessageDeliveryUpdate>,
) -> Result<Value, CollaborationError> {
    // Usage and failure reasons are stored separately from the native-turn
    // lifecycle. Read them under the same Project owner so the page and its
    // revision stay coherent.
    let turns = page
        .turns
        .into_iter()
        .map(|item| {
            let redeliverable = store.turn_redeliverable(&item.turn)?;
            let usage = store.turn_usage(&item.turn.id)?;
            let error = store.turn_error(&item.turn.id)?;
            let reground = store.context_reground_delivery(&item.turn.id)?;
            // The model this turn's process attempt reported at its native
            // handshake; a resumed session may keep a model other than the
            // native default. Attempts recorded before observations have none.
            let observation = store.attempt_observation(&item.turn.attempt_id)?;
            let model = observation
                .as_ref()
                .and_then(|value| value.observed_model.clone());
            let mut value = turn_value(item, usage, error, model);
            value["cost_reservation"] = json!(store.cost_reservation(value["id"].as_str().ok_or(CollaborationError::CorruptStore)?)?);
            value["redeliverable"] = json!(redeliverable);
            value["context_reground"] = json!(reground.map(|delivery| json!({"reason":delivery.reason,"state_version":delivery.state_version.to_string(),"delivered":delivery.delivered})));
            value["requested_effort"] = json!(
                observation
                    .as_ref()
                    .and_then(|value| value.launch.requested_effort.clone())
            );
            value["header_capture"] = json!(observation.as_ref().and_then(|value| value.header_capture.clone()));
            value["observed_effort"] = json!(observation.and_then(|value| value.observed_effort));
            Ok(value)
        })
        .collect::<Result<Vec<_>, CollaborationError>>()?;
    let mut value = json!({
        "rev": page.rev.to_string(),
        "more": page.more,
        "messages": page.messages.into_iter().map(|item|message_item(item,store,deliveries,page.rev)).collect::<Result<Vec<_>,_>>()?,
        "delivery_updates": updates.into_iter().map(|update| json!({
            "id": update.id, "target_run": update.target_run, "recipient": update.recipient,
            "effective_pending": update.delivery_view.effective_pending,
            "current_delivery": update.delivery_view.current_turn,
            "retirement": update.delivery_view.retirement, "delivery_view_rev": page.rev.to_string(),
        })).collect::<Vec<_>>(),
        "activities": page.activities.iter().map(|record| activity_value(record, false)).collect::<Vec<_>>(),
        "turns": turns,
        "runs": page.runs.into_iter().map(run_value).collect::<Vec<_>>(),
    });
    // Incremental pages carry no history cursor; windows always do.
    if !matches!(cursor, FeedCursor::Since(_)) {
        value["history_before"] = json!(page.history_before.map(|order| order.to_string()));
    }
    Ok(value)
}

fn message_item(
    item: FeedMessage,
    store: &ConversationStore,
    deliveries: &std::collections::BTreeMap<String, prismlab_collaboration::MessageDeliveryView>,
    revision: u64,
) -> Result<Value, CollaborationError> {
    let delivery = deliveries
        .get(&item.message.id)
        .ok_or(CollaborationError::CorruptStore)?;
    let mut value = crate::projects::message_value_with_references(store, item.message)?;
    crate::projects::message_delivery_value(&mut value, delivery, revision);
    value["rev"] = json!(item.rev.to_string());
    value["observed_at_ms"] = json!(item.observed_at_ms);
    Ok(value)
}

fn turn_value(
    item: FeedTurn,
    usage: Option<TurnUsage>,
    error: Option<TurnError>,
    observed_model: Option<String>,
) -> Value {
    let turn = item.turn;
    json!({
        "id": turn.id, "rev": item.rev.to_string(), "order": item.order.to_string(),
        "role": turn.role, "instance_id": turn.instance_id,
        // A Lab session id (never a native one): readings of an older
        // session are not shown for a newer one.
        "session_id": turn.session_id,
        "task_id": turn.task_id, "run_id": turn.run_id, "revision": turn.revision,
        "state": turn.state, "summary_only": turn.summary_only,
        "message_ids":turn.messages,"redelivered":turn.redelivered,
        "continuation_of": turn.continuation_of,
        "auto_continued_by": turn.auto_continued_by,
        "started_at_ms": item.started_at_ms, "ended_at_ms": item.ended_at_ms,
        "last_activity_at_ms": item.last_activity_at_ms,
        "usage": usage,
        // Already redacted and bounded before storage; no raw frame exists.
        "error": error,
        "observed_model": observed_model,
        // Native context-window reading: numbers only, display only.
        "context": turn.context,
    })
}

fn run_value(run: FeedRun) -> Value {
    json!({
        "task_id": run.task_id, "run_id": run.run_id, "instance_id": run.instance_id,
        "turn_state": run.turn_state,
        "latest_activity": run.latest_activity.as_ref().map(|record| activity_value(record, false)),
        "active_since_ms": run.active_since_ms,
        "last_activity_at_ms": run.last_activity_at_ms,
    })
}

/// A summary carries the latest output preview; the full form carries the
/// stored head/tail output and the lazily loadable detail references.
fn activity_value(record: &ActivityRecord, full: bool) -> Value {
    let mut value = json!({
        "id": record.id, "rev": record.rev.to_string(), "order": record.order.to_string(),
        "turn_id": record.turn_id, "instance_id": record.instance_id, "role": record.role,
        "task_id": record.task_id, "run_id": record.run_id, "revision": record.revision,
        "kind": record.kind, "tool_name": record.tool_name, "summary": record.summary,
        "status": record.status,
        "input": record.input.iter().map(|field| json!({
            "label": field.label, "value": field.value, "hidden": field.hidden,
        })).collect::<Vec<_>>(),
        "exit_code": record.exit_code, "cwd": record.cwd,
        "duration": record.duration().map(|(ms, source)| json!({"ms": ms, "source": source})),
        "started_at_ms": record.started_at_ms, "ended_at_ms": record.ended_at_ms,
        "files": record.files.iter().map(|file| json!({
            "path": file.path, "hidden": file.hidden, "change": file.change,
            "additions": file.additions, "deletions": file.deletions, "detail_id": file.detail_id,
        })).collect::<Vec<_>>(),
        "plan": record.plan.as_ref().map(|steps| steps.iter().map(|step| json!({
            "text": step.text, "status": step.status,
        })).collect::<Vec<_>>()),
        "approval_id": record.approval_id,
        "flags": {
            "private_file": record.flags.private_file,
            "unsupported_shape": record.flags.unsupported_shape,
            "hidden_fields": record.flags.hidden_fields,
        },
    });
    if let Some(parent) = &record.parent_activity_id {
        value["parent_activity_id"] = json!(parent);
    }
    // Held bytes of an unfinished line are never stored or shown.
    let output = record
        .output
        .as_ref()
        .filter(|output| output.total_bytes > 0);
    // An unverifiable long reasoning line is hidden before byte accounting.
    // Its saved detail still records that the length limit discarded content;
    // do not redefine the existing redacted-output byte counters to convey it.
    let reasoning_truncated = record.kind == ActivityKind::Reasoning
        && record
            .details
            .iter()
            .any(|detail| detail.kind == ActivityDetailKind::Reasoning && detail.truncated);
    if full {
        value["output"] = json!(output.map(|output| json!({
            "head": output.head, "tail": output.tail, "total_bytes": output.total_bytes,
            "omitted_bytes": output.omitted_bytes, "truncated": output.truncated() || reasoning_truncated,
        })));
        value["details"] = json!(
            record
                .details
                .iter()
                .map(|detail| json!({
                    "id": detail.id, "kind": detail.kind, "file_path": detail.file_path,
                    "bytes": detail.bytes, "truncated": detail.truncated,
                }))
                .collect::<Vec<_>>()
        );
    } else {
        value["output_preview"] = json!(output.map(|output| {
            let text = output.preview(PREVIEW_BYTES);
            let truncated = (text.len() as u64) < output.total_bytes || reasoning_truncated;
            json!({"text": text, "total_bytes": output.total_bytes, "truncated": truncated})
        }));
    }
    value
}
