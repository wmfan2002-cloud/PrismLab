//! Project-wide recall for the person using the workbench. Closed and archived
//! conversations are read through existing SQLite stores, without opening an
//! owner, restoring a native session, or mixing their execution authority.

use std::{path::Path as FsPath, sync::Arc, time::Duration};

use axum::{
    Json, Router,
    extract::{Path, Query, State},
};
use prismlab_collaboration::{
    ConversationRegistration, DEFAULT_CONVERSATION, read_private_database, read_private_snapshot,
};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    error::ApiError,
    projects::Projects,
    workspace_index::{SearchBudget, WorkspaceContext, excerpt, project_scope, validate_query},
};

const MAX_RESULTS: usize = 80;
const MAX_CONVERSATIONS: usize = 256;
const MAX_TEXT_BYTES: usize = 32 * 1024 * 1024;
const SEARCH_TIME: Duration = Duration::from_secs(5);

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new().route(
        "/api/v1/projects/{project}/search",
        axum::routing::get(search),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchQuery {
    query: String,
    limit: Option<usize>,
}

async fn search(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Query(query): Query<SearchQuery>,
) -> Result<Json<Value>, ApiError> {
    validate_query(&query.query)?;
    if query.query.trim().is_empty() {
        return Ok(Json(
            json!({"items":[],"truncated":false,"unavailable_conversations":[]}),
        ));
    }
    let limit = query.limit.unwrap_or(MAX_RESULTS);
    if !(1..=MAX_RESULTS).contains(&limit) {
        return Err(ApiError::invalid());
    }
    let controller = manager.any_opened_context(&project)?;
    let context = controller
        .inspect(|owner| WorkspaceContext::capture(owner))
        .await?;
    let (registration, identities) = project_scope(&manager, &project)?;
    controller.prepare_evidence(move || {
        let context = context.protect_project(&registration, &identities)?;
        let mut search = Search::new(query.query, limit);
        for identity in identities.into_iter().take(MAX_CONVERSATIONS + 1) {
            if search.stopped() { break }
            if search.conversations >= MAX_CONVERSATIONS { search.truncated = true; break }
            search.conversations += 1;
            if search.matches(&identity.name) {
                search.push(json!({"kind":"conversation","id":identity.conversation_id,"title":identity.name,"conversation_id":identity.conversation_id}));
            }
            if search.overflowed { break }
            crate::dto::identity(&identity.conversation_id)?;
            let private = if identity.conversation_id == DEFAULT_CONVERSATION { registration.private_state.clone() }
                else { registration.private_state.join("conversations").join(&identity.conversation_id) };
            let prior_items = search.items.len();
            if let Err(error) = search.read_conversation(&private, &identity, &registration.project_id) {
                search.items.truncate(prior_items);
                search.overflowed = false;
                if error.status == axum::http::StatusCode::FORBIDDEN { return Err(error) }
                search.unavailable(&identity.conversation_id);
            }
        }
        if !search.overflowed {
            let files = context.scan_with_budget(&search.query, search.limit - search.items.len(), &mut search.budget)?;
            search.truncated |= files.truncated;
            for file in files.items {
                search.push(json!({"kind":"file","id":file.path,"title":file.path,"path":file.path,"line":file.line,"snippet":file.preview}));
            }
        }
        Ok(Json(json!({"items":search.items,"truncated":search.truncated,"unavailable_conversations":search.unavailable})))
    }).await
}

struct Search {
    query: String,
    needle: String,
    limit: usize,
    items: Vec<Value>,
    budget: SearchBudget,
    conversations: usize,
    truncated: bool,
    overflowed: bool,
    unavailable: Vec<String>,
}

impl Search {
    fn new(query: String, limit: usize) -> Self {
        Self {
            needle: query.to_lowercase(),
            query,
            limit,
            items: Vec::new(),
            budget: SearchBudget::new(SEARCH_TIME, MAX_TEXT_BYTES),
            conversations: 0,
            truncated: false,
            overflowed: false,
            unavailable: Vec::new(),
        }
    }
    fn matches(&self, text: &str) -> bool {
        text.to_lowercase().contains(&self.needle)
    }
    fn stopped(&mut self) -> bool {
        if self.overflowed {
            return true;
        }
        if self.budget.expired() {
            self.truncated = true;
            return true;
        }
        false
    }
    fn push(&mut self, item: Value) {
        if self.items.len() < self.limit {
            self.items.push(item)
        } else {
            self.truncated = true;
            self.overflowed = true;
        }
    }
    fn record(&mut self, text: &str) -> Result<Option<Value>, ApiError> {
        if !self.budget.consume(text.len()) {
            self.truncated = true;
            return Ok(None);
        }
        serde_json::from_str(text)
            .map(Some)
            .map_err(|_| ApiError::storage())
    }
    fn unavailable(&mut self, conversation: &str) {
        self.truncated = true;
        if !self.unavailable.iter().any(|id| id == conversation) {
            self.unavailable.push(conversation.to_owned());
        }
    }

    fn read_conversation(
        &mut self,
        private: &FsPath,
        identity: &ConversationRegistration,
        project: &str,
    ) -> Result<(), ApiError> {
        match read_private_database(private, "collaboration.sqlite") {
            Ok(Some(connection)) => {
                let stored: String = connection
                    .query_row(
                        "SELECT project FROM lab_state WHERE singleton=1",
                        [],
                        |row| row.get(0),
                    )
                    .map_err(|_| ApiError::storage())?;
                if stored != project {
                    return Err(ApiError::forbidden());
                }
                // SQLite's lower() folds only ASCII. Apply the same
                // Unicode matching as files and material text, inside
                // the shared byte/time bounds and newest-first order.
                let mut statement = connection
                    .prepare("SELECT record FROM messages ORDER BY seq DESC")
                    .map_err(|_| ApiError::storage())?;
                let mut rows = statement.query([]).map_err(|_| ApiError::storage())?;
                while let Some(row) = rows.next().map_err(|_| ApiError::storage())? {
                    if self.stopped() {
                        break;
                    }
                    let record: String = row.get(0).map_err(|_| ApiError::storage())?;
                    let Some(message) = self.record(&record)? else {
                        break;
                    };
                    let text = message["text"].as_str().unwrap_or_default();
                    if self.matches(text) {
                        self.push(json!({"kind":"message","id":message["id"],"title":identity.name,"conversation_id":identity.conversation_id,"task_id":message["task_id"],"run_id":message["run_id"],"snippet":excerpt(text,&self.query,280)}));
                    }
                }
                connection.verify_paths()?;
            }
            Ok(None) => {}
            Err(error) => {
                let error: ApiError = error.into();
                if error.status == axum::http::StatusCode::FORBIDDEN {
                    return Err(error);
                }
                self.unavailable(&identity.conversation_id);
            }
        }
        if self.overflowed {
            return Ok(());
        }
        let connection = match read_private_database(private, "lab.sqlite") {
            Ok(Some(connection)) => connection,
            Ok(None) => return Ok(()),
            Err(error) => {
                let error: ApiError = error.into();
                if error.status == axum::http::StatusCode::FORBIDDEN {
                    return Err(error);
                }
                self.unavailable(&identity.conversation_id);
                return Ok(());
            }
        };
        let stored: String = connection
            .query_row("SELECT id FROM project WHERE singleton=1", [], |row| {
                row.get(0)
            })
            .map_err(|_| ApiError::storage())?;
        if stored != project {
            return Err(ApiError::forbidden());
        }
        // The task projection contains status/counts, not its text. Requirements
        // and submissions live in the immutable command journal (format 1).
        let mut statement = connection.prepare("SELECT s.task_id,s.format,s.operation FROM task_steps s JOIN tasks t ON t.id=s.task_id ORDER BY s.task_id,s.seq DESC").map_err(|_| ApiError::storage())?;
        let mut rows = statement.query([]).map_err(|_| ApiError::storage())?;
        let mut task = TaskRecall::default();
        while let Some(row) = rows.next().map_err(|_| ApiError::storage())? {
            if self.stopped() {
                break;
            }
            let id: String = row.get(0).map_err(|_| ApiError::storage())?;
            if task.id.as_deref().is_some_and(|current| current != id) {
                self.finish_task(&mut task, identity);
                if self.overflowed {
                    break;
                }
            }
            task.id = Some(id);
            let format: i64 = row.get(1).map_err(|_| ApiError::storage())?;
            if format != 1 {
                self.truncated = true;
                continue;
            }
            let record: String = row.get(2).map_err(|_| ApiError::storage())?;
            let Some(operation) = self.record(&record)? else {
                break;
            };
            let (text, title) = task_step_text(&operation);
            // Newest-first: a revision supplies the current title even when
            // the keyword matched a prior requirement or submitted result.
            if task.title.is_none() {
                task.title = title.map(str::to_owned);
            }
            if task.snippet.is_none() && self.matches(&text) {
                task.snippet = Some(excerpt(&text, &self.query, 280));
            }
        }
        self.finish_task(&mut task, identity);
        if self.overflowed {
            connection.verify_paths()?;
            return Ok(());
        }
        let has_materials: bool = connection.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='material_versions')", [], |row| row.get(0)).map_err(|_| ApiError::storage())?;
        if !has_materials {
            connection.verify_paths()?;
            return Ok(());
        }
        let mut statement = connection.prepare("SELECT material_id,version,record FROM material_versions ORDER BY version DESC,material_id").map_err(|_| ApiError::storage())?;
        let mut rows = statement.query([]).map_err(|_| ApiError::storage())?;
        while let Some(row) = rows.next().map_err(|_| ApiError::storage())? {
            if self.stopped() {
                break;
            }
            let id: String = row.get(0).map_err(|_| ApiError::storage())?;
            let version: u64 = row.get(1).map_err(|_| ApiError::storage())?;
            let record: String = row.get(2).map_err(|_| ApiError::storage())?;
            let Some(material) = self.record(&record)? else {
                break;
            };
            let mut text = document_text(&material["view"]);
            let textual = material["view"]["content"]["media_type"]
                .as_str()
                .is_some_and(|mime| {
                    mime.starts_with("text/")
                        || mime == "application/json"
                        || mime.ends_with("+json")
                });
            if textual && let Some(snapshot) = material["snapshot_file"].as_str() {
                match read_private_snapshot(private, snapshot, self.budget.remaining_bytes()) {
                    Ok(bytes) if self.budget.consume(bytes.len()) => {
                        match String::from_utf8(bytes) {
                            Ok(snapshot) if !snapshot.contains('\0') => {
                                text.push('\n');
                                text.push_str(&snapshot);
                            }
                            _ => self.truncated = true,
                        }
                    }
                    Err(error) => {
                        let error: ApiError = error.into();
                        if error.status == axum::http::StatusCode::FORBIDDEN {
                            return Err(error);
                        }
                        self.truncated = true;
                    }
                    _ => self.truncated = true,
                }
            }
            if self.matches(&text) {
                self.push(json!({"kind":"material","id":format!("{id}@{version}"),"title":material["view"]["title"],"conversation_id":identity.conversation_id,"material":{"material_id":id,"version":version.to_string()},"snippet":excerpt(&text,&self.query,280)}));
            }
        }
        connection.verify_paths()?;
        Ok(())
    }

    fn finish_task(&mut self, task: &mut TaskRecall, identity: &ConversationRegistration) {
        let task = std::mem::take(task);
        if let (Some(id), Some(snippet)) = (task.id, task.snippet) {
            let title = task.title.unwrap_or_else(|| id.clone());
            self.push(json!({"kind":"task","id":id,"task_id":id,"conversation_id":identity.conversation_id,"title":title,"snippet":snippet}));
        }
    }
}

#[derive(Default)]
struct TaskRecall {
    id: Option<String>,
    title: Option<String>,
    snippet: Option<String>,
}

fn task_step_text(operation: &Value) -> (String, Option<&str>) {
    let requirements = operation
        .get("Revise")
        .or_else(|| operation.get("Create"))
        .and_then(|command| command.get("requirements"));
    let mut text = requirements.map(document_text).unwrap_or_default();
    if let Some(reason) = operation["Revise"]["reason"].as_str() {
        text.push_str(reason);
        text.push('\n');
    }
    if let Some(submission) = operation["RecordFact"]["kind"].get("Submitted") {
        text.push_str(&document_text(submission));
    }
    if let Some(review) = operation.get("Review") {
        text.push_str(&document_text(review));
    }
    if let Some(observation) = operation["RecordFact"]["kind"].get("Observation") {
        text.push_str(&document_text(observation));
    }
    (
        text,
        requirements.and_then(|requirements| requirements["goal"].as_str()),
    )
}

fn document_text(value: &Value) -> String {
    fn gather(value: &Value, key: &str, output: &mut String) {
        match value {
            Value::Object(values) => {
                for (key, value) in values {
                    if !matches!(
                        key.as_str(),
                        "profile"
                            | "configuration"
                            | "environment"
                            | "secret"
                            | "api_key"
                            | "token"
                            | "source_path"
                            | "snapshot_file"
                    ) {
                        gather(value, key, output);
                    }
                }
            }
            Value::Array(values) => {
                for value in values {
                    gather(value, key, output);
                }
            }
            Value::String(text)
                if matches!(
                    key,
                    "text"
                        | "body"
                        | "content"
                        | "goal"
                        | "work_scope"
                        | "acceptance_criteria"
                        | "label"
                        | "name"
                        | "title"
                        | "description"
                        | "summary"
                        | "artifacts"
                        | "remaining_work"
                        | "checks"
                        | "criteria"
                        | "deliverables"
                        | "question"
                        | "change_note"
                        | "tags"
                        | "rationale"
                        | "evidence"
                        | "detail"
                ) =>
            {
                output.push_str(text);
                output.push('\n');
            }
            _ => {}
        }
    }
    let mut output = String::new();
    gather(value, "", &mut output);
    output
}
