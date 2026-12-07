//! Only explicitly published material versions cross a team boundary.
use std::{
    fs::{File, OpenOptions},
    io::Write,
};

use prismlab_application::{
    ContentDigest, MaterialDraft, MaterialSource, MaterialView, PreparedMaterialContent,
    SharedMaterialSource,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{
    CollaborationError as E, MaterialBytes, ProjectController, ProjectRegistry, app_error,
    fresh_id,
    materials::{material_directory, now_ms},
    store::{decode, encode},
    valid_id,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishedMaterial {
    pub publication_id: String,
    pub project_id: String,
    pub source_conversation_id: String,
    pub source_conversation_name: String,
    pub published_at_ms: String,
    pub material: MaterialView,
}

/// This private envelope preserves the old public publication JSON. Legacy
/// records decode with no capture proof; copying them does not create proof.
#[derive(Serialize, Deserialize)]
struct StoredPublication {
    #[serde(flatten)]
    view: PublishedMaterial,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    captured_digest: Option<ContentDigest>,
}

fn decode_publication(record: &str) -> Result<StoredPublication, E> {
    let stored: StoredPublication = decode(record)?;
    if stored.captured_digest.is_some() && stored.view.material.kind != "workspace_file" {
        return Err(E::CorruptStore);
    }
    Ok(stored)
}

impl ProjectRegistry {
    pub fn published_materials(&self, project: &str) -> Result<Vec<PublishedMaterial>, E> {
        self.project(project)?;
        let mut query = self
            .connection
            .prepare("SELECT record FROM published_materials WHERE project=?1 ORDER BY id")?;
        query
            .query_map([project], |row| row.get::<_, String>(0))?
            .map(|row| decode_publication(&row?).map(|stored| stored.view))
            .collect()
    }

    pub fn published_material(
        &self,
        project: &str,
        publication: &str,
    ) -> Result<PublishedMaterial, E> {
        Ok(self.stored_publication(project, publication)?.view)
    }

    fn stored_publication(&self, project: &str, publication: &str) -> Result<StoredPublication, E> {
        let value: String = self
            .connection
            .query_row(
                "SELECT record FROM published_materials WHERE project=?1 AND id=?2",
                params![project, publication],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(E::NotFound)?;
        let saved = decode_publication(&value)?;
        if saved.view.project_id != project || saved.view.publication_id != publication {
            return Err(E::CorruptStore);
        }
        Ok(saved)
    }

    pub fn publish_material(
        &mut self,
        command: &str,
        owner: &ProjectController,
        material: &str,
        version: &str,
    ) -> Result<PublishedMaterial, E> {
        valid_id(command)?;
        let project = &owner.registration.project_id;
        let registration = self.project(project)?;
        if registration.workspace != owner.registration.workspace
            || registration.private_state != owner.registration.private_state
        {
            return Err(E::Forbidden);
        }
        let source = &owner.conversation_registration;
        self.conversation(project, &source.conversation_id)?;
        let command_key = encode(&(&source.conversation_id, command))?;
        let canonical = encode(&(&source.conversation_id, material, version))?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let replay: Option<(String, String)> = tx
            .query_row(
                "SELECT request,publication FROM publication_commands WHERE project=?1 AND id=?2",
                params![project, command_key],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((request, id)) = replay {
            if request != canonical {
                return Err(E::IdempotencyConflict);
            }
            return Ok(decode_publication(&tx.query_row(
                "SELECT record FROM published_materials WHERE project=?1 AND id=?2",
                params![project, id],
                |row| row.get::<_, String>(0),
            )?)?
            .view);
        }
        let existing: Option<String> = tx.query_row("SELECT record FROM published_materials WHERE project=?1 AND source_conversation=?2 AND material=?3 AND version=?4", params![project, source.conversation_id, material, version], |row| row.get(0)).optional()?;
        let stored = if let Some(existing) = existing {
            decode_publication(&existing)?
        } else {
            let mut view = owner.material(material, Some(version))?;
            if crate::project_knowledge::is_project_convention(&view.category)
                && !owner.convention_is_adopted(material, version)?
            {
                return Err(E::AuthorizationRequired);
            }
            view.latest_version = view.version.clone();
            let (snapshot, captured_digest) = if view.kind == "workspace_file" {
                let mut bytes = owner.material_content(material, version)?;
                let mut input = bytes.file.take().ok_or(E::CorruptStore)?;
                let directory =
                    material_directory(&registration.private_state, "published-material-content")?;
                let name = fresh_id("content-")?;
                let mut output = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(directory.join(&name))
                    .map_err(|_| E::Storage)?;
                let (length, actual) = crate::material_integrity::copy(&mut input, &mut output)
                    .map_err(|_| E::MaterialContentUnavailable)?;
                crate::material_integrity::verify(bytes.expected_digest.as_ref(), &actual)?;
                if length.to_string() != view.content.byte_length {
                    return Err(E::MaterialContentUnavailable);
                }
                output
                    .flush()
                    .and_then(|()| output.sync_all())
                    .map_err(|_| E::Storage)?;
                // A new copy of unverified legacy bytes is not a historical capture.
                (Some(name), bytes.expected_digest)
            } else {
                (None, None)
            };
            let publication = PublishedMaterial {
                publication_id: fresh_id("publication-")?,
                project_id: project.clone(),
                source_conversation_id: source.conversation_id.clone(),
                source_conversation_name: source.name.clone(),
                published_at_ms: now_ms()?.to_string(),
                material: view,
            };
            let stored = StoredPublication {
                view: publication,
                captured_digest,
            };
            tx.execute("INSERT INTO published_materials(project,id,source_conversation,material,version,record,snapshot) VALUES(?1,?2,?3,?4,?5,?6,?7)", params![project, stored.view.publication_id, source.conversation_id, material, version, encode(&stored)?, snapshot])?;
            stored
        };
        tx.execute(
            "INSERT INTO publication_commands(project,id,request,publication) VALUES(?1,?2,?3,?4)",
            params![project, command_key, canonical, stored.view.publication_id],
        )?;
        tx.commit()?;
        Ok(stored.view)
    }

    pub fn published_material_content(
        &self,
        project: &str,
        publication: &str,
    ) -> Result<MaterialBytes, E> {
        let stored = self.stored_publication(project, publication)?;
        let view = stored.view.material;
        match view.kind.as_str() {
            "markdown" => {
                let text = view
                    .content
                    .text
                    .as_ref()
                    .ok_or(E::CorruptStore)?
                    .as_bytes()
                    .to_vec();
                Ok(MaterialBytes {
                    expected_digest: Some(crate::material_integrity::digest(&text)),
                    view,
                    file: None,
                    text: Some(text),
                })
            }
            "workspace_file" => {
                let name: String = self.connection.query_row(
                    "SELECT snapshot FROM published_materials WHERE project=?1 AND id=?2",
                    params![project, publication],
                    |row| row.get(0),
                )?;
                if !name.starts_with("content-")
                    || !name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                {
                    return Err(E::CorruptStore);
                }
                let directory = material_directory(
                    &self.project(project)?.private_state,
                    "published-material-content",
                )?;
                let path = directory.join(name);
                crate::files::check_database(&path)?;
                let file = File::open(path).map_err(|_| E::MaterialContentUnavailable)?;
                if file.metadata().map_err(|_| E::Storage)?.len().to_string()
                    != view.content.byte_length
                {
                    return Err(E::MaterialContentUnavailable);
                }
                Ok(MaterialBytes {
                    expected_digest: stored.captured_digest,
                    view,
                    file: Some(file),
                    text: None,
                })
            }
            "external_link" => Err(E::MaterialContentUnavailable),
            _ => Err(E::CorruptStore),
        }
    }
}

impl ProjectController {
    pub fn import_registered_material(
        &mut self,
        command: &str,
        id: &str,
        publication: &str,
    ) -> Result<MaterialView, E> {
        let credential = self.task_action_credential(None)?;
        self.import_registered_material_as(&credential, command, id, publication)
    }

    pub(crate) fn import_registered_material_as(
        &mut self,
        credential: &str,
        command: &str,
        id: &str,
        publication: &str,
    ) -> Result<MaterialView, E> {
        let catalog = self.shared_catalog.clone().ok_or(E::Unsupported)?;
        let project = self.registration.project_id.clone();
        let publication = catalog
            .lock()
            .map_err(|_| E::Storage)?
            .published_material(&project, publication)?;
        let source = publication.publication_id.clone();
        self.import_published_material_with(credential, command, id, publication, move || {
            catalog
                .lock()
                .map_err(|_| E::Storage)?
                .published_material_content(&project, &source)
                .map(Some)
        })
    }

    pub fn import_published_material(
        &mut self,
        command: &str,
        id: &str,
        publication: PublishedMaterial,
        content: Option<MaterialBytes>,
    ) -> Result<MaterialView, E> {
        let credential = self.task_action_credential(None)?;
        self.import_published_material_as(&credential, command, id, publication, content)
    }

    pub(crate) fn import_published_material_as(
        &mut self,
        credential: &str,
        command: &str,
        id: &str,
        publication: PublishedMaterial,
        content: Option<MaterialBytes>,
    ) -> Result<MaterialView, E> {
        self.import_published_material_with(credential, command, id, publication, || Ok(content))
    }

    fn import_published_material_with(
        &mut self,
        credential: &str,
        command: &str,
        id: &str,
        publication: PublishedMaterial,
        read_content: impl FnOnce() -> Result<Option<MaterialBytes>, E>,
    ) -> Result<MaterialView, E> {
        self.ensure_handoff_idle()?;
        if publication.project_id != self.registration.project_id {
            return Err(E::Forbidden);
        }
        let view = &publication.material;
        let source = SharedMaterialSource {
            publication_id: publication.publication_id.clone(),
            project_id: publication.project_id,
            conversation_id: publication.source_conversation_id,
            conversation_name: publication.source_conversation_name,
            material_id: view.material_id.clone(),
            version: view.version.clone(),
            origin: view.origin.clone(),
        };
        let draft = MaterialDraft {
            title: view.title.clone(),
            category: view.category.clone(),
            tags: view.tags.clone(),
            content: match view.kind.as_str() {
                "markdown" => MaterialSource::Markdown {
                    text: view.content.text.clone().ok_or(E::CorruptStore)?,
                },
                "workspace_file" => MaterialSource::WorkspaceFile {
                    path: view.content.source_path.clone().ok_or(E::CorruptStore)?,
                },
                "external_link" => MaterialSource::ExternalLink {
                    url: view.content.external_url.clone().ok_or(E::CorruptStore)?,
                },
                _ => return Err(E::CorruptStore),
            },
            change_note: format!(
                "导入「{}」发布的 {} v{}",
                source.conversation_name, view.title, view.version
            ),
            origin: None,
            inputs: Vec::new(),
        };
        if let Some(saved) = self
            .application
            .shared_material_replay(credential, command, id, &draft, &source)
            .map_err(app_error)?
        {
            return Ok(saved);
        }
        let (snapshot_file, captured_digest) = if view.kind == "workspace_file" {
            let mut bytes = read_content()?.ok_or(E::MaterialContentUnavailable)?;
            if bytes.view != *view {
                return Err(E::CorruptStore);
            }
            let mut input = bytes.file.take().ok_or(E::MaterialContentUnavailable)?;
            let name = fresh_id("content-")?;
            let directory = material_directory(self.private_state(), "material-content")?;
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(directory.join(&name))
                .map_err(|_| E::Storage)?;
            let (length, actual) = crate::material_integrity::copy(&mut input, &mut output)
                .map_err(|_| E::MaterialContentUnavailable)?;
            crate::material_integrity::verify(bytes.expected_digest.as_ref(), &actual)?;
            if length.to_string() != view.content.byte_length {
                return Err(E::MaterialContentUnavailable);
            }
            output
                .flush()
                .and_then(|()| output.sync_all())
                .map_err(|_| E::Storage)?;
            (Some(name), bytes.expected_digest)
        } else {
            (None, None)
        };
        let prepared = PreparedMaterialContent {
            view: view.content.clone(),
            snapshot_file,
            captured_digest,
        };
        self.application
            .import_shared_material(credential, command, id, draft, prepared, source, now_ms()?)
            .map_err(app_error)
    }
}
