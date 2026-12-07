//! Versioned Project knowledge and immutable material references.
//! Content capture is a trusted host operation; this layer owns identity,
//! concurrency, provenance and the inputs frozen with each domain Run.
use std::collections::BTreeSet;

use prismlab_domain::{Task, TaskId, TaskStatus};
use serde::{Deserialize, Serialize};

use crate::{Application, ApplicationError as E, ContentDigest, Policy, Principal, Role};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialRef {
    pub material_id: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialOrigin {
    pub task_id: String,
    pub run_id: Option<String>,
    pub revision: u32,
}

/// Provenance of an explicitly imported, immutable publication. `origin`
/// names the source team's Task/Run, never a Task in the receiving database.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedMaterialSource {
    pub publication_id: String,
    pub project_id: String,
    pub conversation_id: String,
    pub conversation_name: String,
    pub material_id: String,
    pub version: String,
    pub origin: Option<MaterialOrigin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterialAuthor {
    pub role: String,
    pub instance_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MaterialSource {
    Markdown { text: String },
    WorkspaceFile { path: String },
    ExternalLink { url: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialDraft {
    pub title: String,
    pub category: String,
    pub tags: Vec<String>,
    pub content: MaterialSource,
    pub change_note: String,
    pub origin: Option<MaterialOrigin>,
    #[serde(default)]
    pub inputs: Vec<MaterialRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterialContentView {
    pub media_type: String,
    pub byte_length: String,
    pub file_name: Option<String>,
    pub source_path: Option<String>,
    pub external_url: Option<String>,
    pub preview: String,
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterialView {
    pub material_id: String,
    pub version: String,
    pub latest_version: String,
    pub title: String,
    pub category: String,
    pub tags: Vec<String>,
    pub kind: String,
    pub change_note: String,
    pub author: MaterialAuthor,
    pub origin: Option<MaterialOrigin>,
    pub inputs: Vec<MaterialRef>,
    pub created_at_ms: String,
    pub content: MaterialContentView,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_source: Option<SharedMaterialSource>,
}

/// A completed host capture. `snapshot_file` is one opaque basename under the
/// Project's private material directory, never a caller-controlled read path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedMaterialContent {
    pub view: MaterialContentView,
    pub snapshot_file: Option<String>,
    /// Set by trusted capture only; legacy file imports retain `None`.
    pub captured_digest: Option<ContentDigest>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct StoredMaterial {
    pub view: MaterialView,
    pub snapshot_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_digest: Option<ContentDigest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterialInput {
    pub material_id: String,
    pub version: String,
    pub title: String,
    pub kind: String,
    pub delivered_turn_id: Option<String>,
    pub adopted_turn_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaterialInputGroup {
    pub revision: u32,
    pub selection_version: Option<String>,
    pub inputs: Vec<MaterialInput>,
    pub delivered_turn_id: Option<String>,
    /// A read projection of the Run's observed requirement adoption.
    #[serde(default)]
    pub revision_adopted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialSelectionExpectation {
    pub revision: u32,
    pub version: String,
    pub inputs: Vec<MaterialRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunMaterials {
    pub run_id: String,
    pub revision: u32,
    pub inputs: Vec<MaterialInput>,
    pub outputs: Vec<MaterialView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskMaterials {
    pub task_id: String,
    pub task_version: String,
    pub revision: u32,
    pub version: String,
    pub inputs: Vec<MaterialView>,
    pub editable: bool,
    pub edit_blocker: Option<String>,
    pub runs: Vec<RunMaterials>,
}

pub(crate) fn material_version(value: &str) -> Result<u64, E> {
    let version = crate::customization_version(value)?;
    if value != version.to_string() {
        Err(E::InvalidInput)
    } else {
        Ok(version)
    }
}

/// Input selections start at zero before the first explicit choice.
pub fn material_selection_version(value: &str) -> Result<u64, E> {
    if value == "0" {
        Ok(0)
    } else {
        material_version(value)
    }
}

fn short(value: &str, max: usize, empty: bool) -> Result<(), E> {
    if (!empty && value.trim().is_empty()) || value.len() > max || value.contains('\0') {
        Err(E::InvalidInput)
    } else {
        Ok(())
    }
}

pub fn validate_material_refs(values: &[MaterialRef]) -> Result<(), E> {
    if values.len() > 100 {
        return Err(E::InvalidInput);
    }
    let mut unique = BTreeSet::new();
    for value in values {
        crate::customization::identifier(&value.material_id).map_err(|_| E::InvalidInput)?;
        material_version(&value.version)?;
        if !unique.insert(value) {
            return Err(E::InvalidInput);
        }
    }
    Ok(())
}

impl MaterialDraft {
    pub fn validate(&self) -> Result<(), E> {
        short(&self.title, 800, false)?;
        if self.title.chars().count() > 200 {
            return Err(E::InvalidInput);
        }
        short(&self.category, 320, false)?;
        if self.category.chars().count() > 80 || self.tags.len() > 32 {
            return Err(E::InvalidInput);
        }
        let mut tags = BTreeSet::new();
        for tag in &self.tags {
            short(tag, 160, false)?;
            if !tags.insert(tag) {
                return Err(E::InvalidInput);
            }
        }
        short(&self.change_note, 4096, true)?;
        match &self.content {
            MaterialSource::Markdown { text } => short(text, 64 * 1024, true)?,
            MaterialSource::WorkspaceFile { path } => short(path, 4096, false)?,
            MaterialSource::ExternalLink { url } => {
                short(url, 8192, false)?;
                if !(url.starts_with("https://") || url.starts_with("http://"))
                    || url.chars().any(char::is_whitespace)
                    || url.contains('@')
                {
                    return Err(E::InvalidInput);
                }
            }
        }
        validate_material_refs(&self.inputs)
    }
}

fn author(actor: &Principal) -> Result<MaterialAuthor, E> {
    match &actor.role {
        Role::User => Ok(MaterialAuthor {
            role: "user".into(),
            instance_id: None,
        }),
        Role::Coordinator { instance } => Ok(MaterialAuthor {
            role: "coordinator".into(),
            instance_id: Some(instance.clone()),
        }),
        Role::Instance { instance } => Ok(MaterialAuthor {
            role: "executor".into(),
            instance_id: Some(instance.clone()),
        }),
        _ => Err(E::Forbidden),
    }
}

pub(crate) fn material_inputs_editable(task: &Task) -> bool {
    task.runs().iter().filter(|run| run.is_live()).all(|run| {
        !run.review_closed && run.revision_for_progress() < task.current_revision().number
    }) && matches!(
        task.status(),
        TaskStatus::AwaitingAuthorization | TaskStatus::NeedsAttention
    )
}

impl<P: Policy> Application<P> {
    pub fn materials(&self) -> Result<Vec<MaterialView>, E> {
        self.database.materials()
    }
    pub fn material(&self, id: &str, version: Option<&str>) -> Result<MaterialView, E> {
        Ok(self.database.material(id, version)?.view)
    }
    pub fn material_versions(&self, id: &str) -> Result<Vec<MaterialView>, E> {
        self.database.material_versions(id)
    }
    pub fn material_snapshot_file(&self, id: &str, version: &str) -> Result<Option<String>, E> {
        Ok(self.database.material(id, Some(version))?.snapshot_file)
    }

    /// The capture-time file digest, if one was recorded for this exact version.
    /// `None` is a legacy absence, not permission to hash current bytes as history.
    pub fn material_captured_digest(
        &self,
        id: &str,
        version: &str,
    ) -> Result<Option<ContentDigest>, E> {
        Ok(self.database.material(id, Some(version))?.captured_digest)
    }

    pub fn material_replay(
        &self,
        credential: &str,
        command: &str,
        id: &str,
        expected: Option<u64>,
        draft: &MaterialDraft,
    ) -> Result<Option<MaterialView>, E> {
        let actor = self.authenticate(credential)?;
        author(&actor)?;
        self.database.material_replay(
            command,
            &crate::sqlite::encode(&(id, expected, draft, actor))?,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn write_material(
        &mut self,
        credential: &str,
        command: &str,
        id: &str,
        expected: Option<u64>,
        draft: MaterialDraft,
        prepared: PreparedMaterialContent,
        now_ms: u64,
    ) -> Result<MaterialView, E> {
        self.write_material_inner(
            credential, command, id, expected, draft, prepared, now_ms, None,
        )
    }

    /// Only the trusted publication boundary may supply cross-team provenance.
    /// Ordinary writes cannot claim that a file was explicitly imported.
    #[allow(clippy::too_many_arguments)]
    pub fn import_shared_material(
        &mut self,
        credential: &str,
        command: &str,
        id: &str,
        draft: MaterialDraft,
        prepared: PreparedMaterialContent,
        source: SharedMaterialSource,
        now_ms: u64,
    ) -> Result<MaterialView, E> {
        let actor = self.authenticate(credential)?;
        if !matches!(actor.role, Role::User | Role::Coordinator { .. })
            || actor.project != source.project_id
            || draft.origin.is_some()
            || !draft.inputs.is_empty()
        {
            return Err(E::Forbidden);
        }
        for identifier in [
            &source.publication_id,
            &source.conversation_id,
            &source.material_id,
        ] {
            crate::customization::identifier(identifier).map_err(|_| E::InvalidInput)?;
        }
        material_version(&source.version)?;
        self.write_material_inner(
            credential,
            command,
            id,
            None,
            draft,
            prepared,
            now_ms,
            Some(source),
        )
    }

    pub fn shared_material_replay(
        &self,
        credential: &str,
        command: &str,
        id: &str,
        draft: &MaterialDraft,
        source: &SharedMaterialSource,
    ) -> Result<Option<MaterialView>, E> {
        let actor = self.authenticate(credential)?;
        if !matches!(actor.role, Role::User | Role::Coordinator { .. })
            || actor.project != source.project_id
        {
            return Err(E::Forbidden);
        }
        self.database.material_replay(
            command,
            &crate::sqlite::encode(&(id, Option::<u64>::None, draft, actor, source))?,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn write_material_inner(
        &mut self,
        credential: &str,
        command: &str,
        id: &str,
        expected: Option<u64>,
        draft: MaterialDraft,
        prepared: PreparedMaterialContent,
        now_ms: u64,
        shared_source: Option<SharedMaterialSource>,
    ) -> Result<MaterialView, E> {
        crate::customization::identifier(command).map_err(|_| E::InvalidInput)?;
        crate::customization::identifier(id).map_err(|_| E::InvalidInput)?;
        draft.validate()?;
        let actor = self.authenticate(credential)?;
        let by = author(&actor)?;
        let canonical = match &shared_source {
            Some(source) => crate::sqlite::encode(&(id, expected, &draft, &actor, source))?,
            None => crate::sqlite::encode(&(id, expected, &draft, &actor))?,
        };
        let tx = self.database.write()?;
        if let Some(saved) = tx.material_replay(command, &canonical)? {
            return Ok(saved);
        }
        let current = tx.material_optional(id)?;
        let current_version = current
            .as_ref()
            .map(|v| material_version(&v.view.version))
            .transpose()?
            .unwrap_or(0);
        if expected.unwrap_or(0) != current_version {
            return Err(E::VersionConflict);
        }
        if let Some(origin) = &draft.origin {
            let task = tx.task(&origin.task_id)?.task;
            if !task
                .revisions()
                .iter()
                .any(|r| r.number.get() == origin.revision)
            {
                return Err(E::InvalidInput);
            }
            if let Some(run_id) = &origin.run_id {
                let run = task
                    .runs()
                    .iter()
                    .find(|r| r.id.as_str() == run_id)
                    .ok_or(E::NotFound)?;
                if let Role::Instance { instance } = &actor.role
                    && (run.instance_id.as_str() != instance
                        || !run.is_live()
                        || run.revision_for_progress().get() != origin.revision)
                {
                    return Err(E::Forbidden);
                }
            } else if matches!(actor.role, Role::Instance { .. }) {
                return Err(E::Forbidden);
            }
            if let Role::Coordinator { instance } = &actor.role
                && task.coordinator().is_none_or(|c| c.as_str() != instance)
            {
                return Err(E::Forbidden);
            }
        } else if matches!(actor.role, Role::Instance { .. }) {
            return Err(E::Forbidden);
        }
        if matches!(actor.role, Role::Instance { .. }) && current.is_some() {
            // Task ownership belongs to the original artifact, not the latest
            // version's author or provenance. A coordinator edit may have no Run.
            let original = tx.material(id, Some("1"))?;
            let next = draft.origin.as_ref().ok_or(E::Forbidden)?;
            if original
                .view
                .origin
                .as_ref()
                .is_none_or(|origin| origin.run_id.is_none() || origin.task_id != next.task_id)
            {
                return Err(E::Forbidden);
            }
        }
        for input in &draft.inputs {
            tx.material(&input.material_id, Some(&input.version))?;
        }
        if matches!(actor.role, Role::Instance { .. }) {
            let origin = draft.origin.as_ref().ok_or(E::Forbidden)?;
            let assigned = tx.material_input_group(
                &origin.task_id,
                origin.run_id.as_deref().ok_or(E::Forbidden)?,
                origin.revision,
            )?;
            if draft.inputs.iter().any(|r| {
                !assigned.as_ref().is_some_and(|assigned| {
                    assigned.inputs.iter().any(|a| {
                        a.material_id == r.material_id
                            && a.version == r.version
                            && a.adopted_turn_id.is_some()
                    })
                })
            }) {
                return Err(E::Forbidden);
            }
        }
        if prepared.captured_digest.is_some()
            && !matches!(&draft.content, MaterialSource::WorkspaceFile { .. })
        {
            return Err(E::InvalidInput);
        }
        let kind = match &draft.content {
            MaterialSource::Markdown { text } => {
                if prepared.snapshot_file.is_some() || prepared.view.text.as_deref() != Some(text) {
                    return Err(E::InvalidInput);
                }
                "markdown"
            }
            MaterialSource::WorkspaceFile { .. } => {
                let file = prepared.snapshot_file.as_deref().ok_or(E::InvalidInput)?;
                if !file.starts_with("content-")
                    || !file.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    return Err(E::InvalidInput);
                }
                "workspace_file"
            }
            MaterialSource::ExternalLink { url } => {
                if prepared.snapshot_file.is_some()
                    || prepared.view.external_url.as_deref() != Some(url)
                {
                    return Err(E::InvalidInput);
                }
                "external_link"
            }
        };
        let version = current_version
            .checked_add(1)
            .filter(|v| *v <= i64::MAX as u64)
            .ok_or(E::InvalidInput)?
            .to_string();
        let view = MaterialView {
            material_id: id.into(),
            version: version.clone(),
            latest_version: version,
            title: draft.title,
            category: draft.category,
            tags: draft.tags,
            kind: kind.into(),
            change_note: draft.change_note,
            author: by,
            origin: draft.origin,
            inputs: draft.inputs,
            created_at_ms: now_ms.to_string(),
            content: prepared.view,
            shared_source,
        };
        tx.save_material(&StoredMaterial {
            view: view.clone(),
            snapshot_file: prepared.snapshot_file,
            captured_digest: prepared.captured_digest,
        })?;
        tx.material_finish(command, &canonical, &view)?;
        tx.commit()?;
        Ok(view)
    }

    pub fn task_materials(&self, task: &TaskId) -> Result<TaskMaterials, E> {
        self.database.task_materials(task.as_str())
    }
    pub fn material_input_group(
        &self,
        task: &TaskId,
        run: &str,
        revision: u32,
    ) -> Result<Option<MaterialInputGroup>, E> {
        self.database
            .material_input_group(task.as_str(), run, revision)
    }
    pub fn material_input_selection(
        &self,
        task: &TaskId,
        revision: u32,
    ) -> Result<MaterialSelectionExpectation, E> {
        self.database
            .material_input_selection(task.as_str(), revision)
    }
    pub fn frozen_material_inputs(
        &self,
        task: &TaskId,
        run: &str,
    ) -> Result<Vec<MaterialInput>, E> {
        self.database.frozen_material_inputs(task.as_str(), run)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set_task_material_inputs(
        &mut self,
        credential: &str,
        command: &str,
        task: &TaskId,
        task_version: u64,
        expected: u64,
        inputs: Vec<MaterialRef>,
    ) -> Result<TaskMaterials, E> {
        validate_material_refs(&inputs)?;
        let actor = self.authenticate(credential)?;
        let canonical =
            crate::sqlite::encode(&(task.as_str(), task_version, expected, &inputs, &actor))?;
        let tx = self.database.write()?;
        if let Some(saved) = tx.material_replay(command, &canonical)? {
            return Ok(saved);
        }
        let current = tx.task(task.as_str())?;
        match &actor.role {
            Role::User => {}
            Role::Coordinator { instance }
                if current
                    .task
                    .coordinator()
                    .is_some_and(|c| c.as_str() == instance) => {}
            _ => return Err(E::Forbidden),
        }
        if current.version != task_version {
            return Err(E::VersionConflict);
        }
        if !material_inputs_editable(&current.task) {
            return Err(E::InvalidTransition);
        }
        let revision = current.task.current_revision().number.get();
        let (version, _) = tx.task_material_inputs(task.as_str(), revision)?;
        if version != expected {
            return Err(E::VersionConflict);
        }
        for input in &inputs {
            tx.material(&input.material_id, Some(&input.version))?;
        }
        tx.save_task_material_inputs(task.as_str(), revision, version + 1, &inputs)?;
        let result = tx.task_materials(task.as_str())?;
        tx.material_finish(command, &canonical, &result)?;
        tx.commit()?;
        Ok(result)
    }

    /// The host calls this only after native input acceptance, never on a send attempt.
    pub fn material_inputs_delivered(
        &mut self,
        task: &str,
        run: &str,
        turn: &str,
    ) -> Result<(), E> {
        let tx = self.database.write()?;
        tx.mark_material_inputs(task, run, turn, None)?;
        tx.commit()
    }

    /// The immutable Turn revision identifies which input manifest was actually accepted.
    pub fn revision_material_inputs_delivered(
        &mut self,
        task: &str,
        run: &str,
        revision: u32,
        turn: &str,
    ) -> Result<(), E> {
        let tx = self.database.write()?;
        tx.mark_revision_material_inputs(task, run, revision, turn, None)?;
        tx.commit()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn adopt_revision_material_inputs(
        &mut self,
        credential: &str,
        task: &str,
        run: &str,
        revision: u32,
        turn: &str,
        refs: &[MaterialRef],
    ) -> Result<MaterialInputGroup, E> {
        validate_material_refs(refs)?;
        let actor = self.authenticate(credential)?;
        let Role::Instance { instance } = &actor.role else {
            return Err(E::Forbidden);
        };
        let tx = self.database.write()?;
        let view = tx.task(task)?;
        let record = view
            .task
            .runs()
            .iter()
            .find(|record| record.id.as_str() == run)
            .ok_or(E::NotFound)?;
        if record.instance_id.as_str() != instance
            || !record.is_live()
            || record.revision_for_progress().get() != revision
        {
            return Err(E::Forbidden);
        }
        tx.mark_revision_material_inputs(task, run, revision, turn, Some(refs))?;
        let mut group = tx
            .material_input_group(task, run, revision)?
            .ok_or(E::NotFound)?;
        group.revision_adopted = record
            .adopted_revisions
            .iter()
            .any(|value| value.get() == revision);
        tx.commit()?;
        Ok(group)
    }

    pub fn adopt_material_inputs(
        &mut self,
        credential: &str,
        task: &str,
        run: &str,
        turn: &str,
        refs: &[MaterialRef],
    ) -> Result<RunMaterials, E> {
        validate_material_refs(refs)?;
        let actor = self.authenticate(credential)?;
        let Role::Instance { instance } = &actor.role else {
            return Err(E::Forbidden);
        };
        let tx = self.database.write()?;
        let view = tx.task(task)?;
        let record = view
            .task
            .runs()
            .iter()
            .find(|r| r.id.as_str() == run)
            .ok_or(E::NotFound)?;
        if record.instance_id.as_str() != instance || !record.is_live() {
            return Err(E::Forbidden);
        }
        tx.mark_material_inputs(task, run, turn, Some(refs))?;
        let result = tx.run_materials(task, run)?;
        tx.commit()?;
        Ok(result)
    }
}
