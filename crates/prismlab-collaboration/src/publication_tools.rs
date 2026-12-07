//! Coordinator-only, explicit fixed-version Project handoff operations.
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{CollaborationError as E, MessageAuthor, ProjectController};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    after: Option<String>,
    limit: Option<usize>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Publish {
    material_id: String,
    version: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    publication_id: String,
    material_id: String,
}

impl ProjectController {
    pub(crate) fn publication_tool(
        &mut self,
        id: &str,
        name: &str,
        args: Value,
        role: MessageAuthor,
        instance: &str,
    ) -> Result<Value, E> {
        if role != MessageAuthor::Coordinator {
            return Err(E::Forbidden);
        }
        let catalog = self.shared_catalog.clone().ok_or(E::Unsupported)?;
        match name {
            "lab_project_materials" => {
                let query: List = serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
                let limit = query.limit.unwrap_or(50);
                if !(1..=100).contains(&limit) {
                    return Err(E::InvalidInput);
                }
                let all = catalog
                    .lock()
                    .map_err(|_| E::Storage)?
                    .published_materials(&self.registration.project_id)?;
                let mut selected = all.into_iter().filter(|publication| {
                    query
                        .after
                        .as_ref()
                        .is_none_or(|after| &publication.publication_id > after)
                });
                let items = selected
                    .by_ref()
                    .take(limit)
                    .map(|mut publication| {
                        publication.material.content.text = None;
                        publication
                    })
                    .collect::<Vec<_>>();
                let next_after = selected
                    .next()
                    .and_then(|_| items.last().map(|item| item.publication_id.clone()));
                Ok(json!({"items":items,"next_after":next_after}))
            }
            "lab_publish_material" => {
                let input: Publish = serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
                let published = catalog.lock().map_err(|_| E::Storage)?.publish_material(
                    id,
                    self,
                    &input.material_id,
                    &input.version,
                )?;
                Ok(json!(published))
            }
            "lab_import_material" => {
                let input: Import = serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
                let credential = self.task_action_credential(Some(instance))?;
                Ok(json!(self.import_registered_material_as(
                    &credential,
                    id,
                    &input.material_id,
                    &input.publication_id
                )?))
            }
            _ => Err(E::NotFound),
        }
    }
}

pub(crate) fn publication_tool_descriptions(role: MessageAuthor) -> Vec<Value> {
    if role != MessageAuthor::Coordinator {
        return vec![];
    }
    vec![
        json!({"name":"lab_project_materials","description":"List only explicitly published fixed material versions in this Project. Other teams' private chat, tasks, approvals and drafts remain unavailable. Import a selected publication explicitly to obtain content through lab_material_read; importing does not change task inputs or authorize execution.","inputSchema":{"type":"object","properties":{"after":{"type":"string"},"limit":{"type":"integer","minimum":1,"maximum":100}},"additionalProperties":false}}),
        json!({"name":"lab_publish_material","description":"Explicitly publish one saved material version from this conversation to the Project handoff catalog. Publishes immutable saved bytes, not the current workspace file; later edits do not update this publication. Never publish private conversation or credential content as a handoff.","inputSchema":{"type":"object","properties":{"material_id":{"type":"string"},"version":{"type":"string"}},"required":["material_id","version"],"additionalProperties":false}}),
        json!({"name":"lab_import_material","description":"Explicitly import one published Project material version as a new local material ID. The original conversation/task/run provenance remains separate from this conversation; use lab_material_read, then explicitly select the imported local version for a task if needed. Does not start or authorize work.","inputSchema":{"type":"object","properties":{"publication_id":{"type":"string"},"material_id":{"type":"string"}},"required":["publication_id","material_id"],"additionalProperties":false}}),
    ]
}
