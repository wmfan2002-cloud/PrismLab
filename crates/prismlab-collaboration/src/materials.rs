//! Conversation material capture and native consumption. The application database
//! owns revisions; file snapshots live beside it, outside the shared workspace.
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use prismlab_application::{
    ContentDigest, MaterialContentView, MaterialDraft, MaterialOrigin, MaterialRef, MaterialSource,
    MaterialView, PreparedMaterialContent, Role, TaskMaterials,
};
use prismlab_domain::{TaskControl, TaskId};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{CollaborationError as E, *};

pub struct MaterialBytes {
    pub view: MaterialView,
    pub file: Option<File>,
    pub text: Option<Vec<u8>>,
    /// Expected bytes from capture, or derived from the authoritative inline
    /// record. A legacy file without capture evidence retains `None`.
    pub expected_digest: Option<ContentDigest>,
}

impl std::fmt::Debug for MaterialBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MaterialBytes")
            .field("kind", &self.view.kind)
            .finish_non_exhaustive()
    }
}

pub(crate) fn now_ms() -> Result<u64, E> {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| E::Storage)?
            .as_millis(),
    )
    .map_err(|_| E::Storage)
}

fn snapshot_directory(root: &Path) -> Result<PathBuf, E> {
    material_directory(root, "material-content")
}

pub(crate) fn material_directory(root: &Path, name: &str) -> Result<PathBuf, E> {
    let path = root.join(name);
    match fs::create_dir(&path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(E::Storage),
    }
    let metadata = fs::symlink_metadata(&path).map_err(|_| E::Storage)?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(E::MaterialPathForbidden);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(E::MaterialPathForbidden);
        }
    }
    Ok(path)
}

fn file_error(error: crate::material_files::MaterialFileError) -> E {
    use crate::material_files::MaterialFileError as F;
    match error {
        F::InvalidPath => E::InvalidInput,
        F::Forbidden => E::MaterialPathForbidden,
        F::NotFound => E::NotFound,
        F::NotFile => E::InvalidInput,
        F::Changed => E::MaterialSourceChanged,
        F::Unreadable => E::MaterialSourceUnreadable,
    }
}

fn preview(media: &str) -> &'static str {
    if media.starts_with("image/") {
        "image"
    } else if media == "application/pdf" {
        "pdf"
    } else if media.starts_with("text/") || media == "application/json" {
        "text"
    } else {
        "download"
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MaterialToolWrite {
    material_id: String,
    expected_version: Option<String>,
    title: String,
    category: String,
    tags: Vec<String>,
    content: MaterialSource,
    change_note: String,
    origin: Option<MaterialOrigin>,
    inputs: Vec<MaterialRef>,
}
impl MaterialToolWrite {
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
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MaterialToolTask {
    task_id: Option<String>,
    run_id: Option<String>,
    after: Option<String>,
    limit: Option<u16>,
    input_before: Option<u32>,
    input_limit: Option<u16>,
    outputs_after: Option<String>,
    outputs_limit: Option<u16>,
    inputs: Option<Vec<MaterialRef>>,
    expected_task_version: Option<String>,
    expected_version: Option<String>,
}

impl MaterialToolTask {
    fn validate(&self) -> Result<(), E> {
        if let Some(task) = &self.task_id {
            TaskId::new(task).map_err(|_| E::InvalidInput)?;
        }
        for run in [&self.run_id, &self.after].into_iter().flatten() {
            prismlab_domain::RunId::new(run).map_err(|_| E::InvalidInput)?;
        }
        if self.limit.is_some_and(|v| !(1..=100).contains(&v))
            || self.input_limit.is_some_and(|v| !(1..=20).contains(&v))
            || self.outputs_limit.is_some_and(|v| !(1..=100).contains(&v))
            || self.input_before == Some(0)
            || self
                .outputs_after
                .as_ref()
                .is_some_and(|v| v.is_empty() || v.len() > 8192)
        {
            return Err(E::InvalidInput);
        }
        if let Some(inputs) = &self.inputs {
            if self.run_id.is_some()
                || self.after.is_some()
                || self.limit.is_some()
                || self.input_before.is_some()
                || self.input_limit.is_some()
                || self.outputs_after.is_some()
                || self.outputs_limit.is_some()
            {
                return Err(E::InvalidInput);
            }
            prismlab_application::validate_material_refs(inputs).map_err(app_error)?;
            prismlab_application::customization_version(
                self.expected_task_version
                    .as_deref()
                    .ok_or(E::InvalidInput)?,
            )
            .map_err(app_error)?;
            prismlab_application::material_selection_version(
                self.expected_version.as_deref().ok_or(E::InvalidInput)?,
            )
            .map_err(app_error)?;
        } else if self.expected_task_version.is_some() || self.expected_version.is_some() {
            return Err(E::InvalidInput);
        }
        Ok(())
    }
}

pub(crate) fn material_permission_summary(kind: &str, payload: &Value) -> Option<String> {
    if let Some(summary) = crate::experiment_ledger::ledger_permission_summary(kind, payload) {
        return Some(summary);
    }
    if let Some(summary) = crate::project_knowledge::convention_permission_summary(kind, payload) {
        return Some(summary);
    }
    let label = match kind {
        "mcp__prismlab__lab_material_list" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Query {
                after: Option<String>,
                limit: Option<usize>,
            }
            let q: Query = serde_json::from_value(payload.clone()).ok()?;
            if q.limit.is_some_and(|n| !(1..=100).contains(&n)) {
                return None;
            }
            if let Some(after) = q.after {
                valid_id(&after).ok()?;
            }
            "列出项目资料"
        }
        "mcp__prismlab__lab_material_read" => {
            let r: MaterialRef = serde_json::from_value(payload.clone()).ok()?;
            prismlab_application::validate_material_refs(&[r]).ok()?;
            "读取指定资料版本"
        }
        "mcp__prismlab__lab_material_excerpt" => {
            let request: crate::MaterialExcerptCall =
                serde_json::from_value(payload.clone()).ok()?;
            request.validate().ok()?;
            "读取指定资料版本的原文行段"
        }
        "mcp__prismlab__lab_material_pdf_excerpt" => {
            let request: crate::MaterialPdfExcerptCall =
                serde_json::from_value(payload.clone()).ok()?;
            request.validate().ok()?;
            "读取指定资料版本的 PDF 页正文"
        }
        "mcp__prismlab__lab_material_write" => {
            let r: MaterialToolWrite = serde_json::from_value(payload.clone()).ok()?;
            valid_id(&r.material_id).ok()?;
            if let Some(v) = &r.expected_version {
                prismlab_application::customization_version(v).ok()?;
            }
            r.draft().validate().ok()?;
            "登记或修订项目资料（不修改任务要求）"
        }
        "mcp__prismlab__lab_task_materials" => {
            let r: MaterialToolTask = serde_json::from_value(payload.clone()).ok()?;
            r.validate().ok()?;
            "查看或选择任务输入资料"
        }
        "mcp__prismlab__lab_material_adopt" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Request {
                inputs: Vec<MaterialRef>,
            }
            let r: Request = serde_json::from_value(payload.clone()).ok()?;
            prismlab_application::validate_material_refs(&r.inputs).ok()?;
            "声明采用已分配资料"
        }
        _ => return None,
    };
    Some(format!(
        "{label}（{kind}）\n{}",
        serde_json::to_string_pretty(payload).ok()?
    ))
}

impl ProjectController {
    pub fn materials(&self) -> Result<Vec<MaterialView>, E> {
        self.application.materials().map_err(app_error)
    }
    pub fn material(&self, id: &str, version: Option<&str>) -> Result<MaterialView, E> {
        self.application.material(id, version).map_err(app_error)
    }
    pub fn material_versions(&self, id: &str) -> Result<Vec<MaterialView>, E> {
        self.application.material_versions(id).map_err(app_error)
    }

    pub fn write_project_material(
        &mut self,
        command: &str,
        id: &str,
        expected: Option<u64>,
        draft: MaterialDraft,
    ) -> Result<MaterialView, E> {
        let credential = self.task_action_credential(None)?;
        self.write_material_as(&credential, command, id, expected, draft)
    }

    fn write_material_as(
        &mut self,
        credential: &str,
        command: &str,
        id: &str,
        expected: Option<u64>,
        draft: MaterialDraft,
    ) -> Result<MaterialView, E> {
        self.ensure_handoff_idle()?;
        valid_id(command)?;
        valid_id(id)?;
        draft.validate().map_err(app_error)?;
        if let Some(saved) = self
            .application
            .material_replay(credential, command, id, expected, &draft)
            .map_err(app_error)?
        {
            return Ok(saved);
        }
        // Reject stale edits before doing a potentially large file copy.
        let current = match self.material(id, None) {
            Ok(v) => Some(v),
            Err(E::NotFound) => None,
            Err(e) => return Err(e),
        };
        crate::experiment_ledger::validate_ordinary_ledger_write(current.as_ref(), &draft)?;
        if current.as_ref().map(|v| v.version.as_str())
            != expected.map(|n| n.to_string()).as_deref()
        {
            return Err(E::VersionConflict);
        }
        let prepared = match &draft.content {
            MaterialSource::Markdown { text } => PreparedMaterialContent {
                view: MaterialContentView {
                    media_type: "text/markdown; charset=utf-8".into(),
                    byte_length: text.len().to_string(),
                    file_name: None,
                    source_path: None,
                    external_url: None,
                    preview: "text".into(),
                    text: Some(text.clone()),
                },
                snapshot_file: None,
                captured_digest: None,
            },
            MaterialSource::ExternalLink { url } => PreparedMaterialContent {
                view: MaterialContentView {
                    media_type: "text/uri-list".into(),
                    byte_length: "0".into(),
                    file_name: None,
                    source_path: None,
                    external_url: Some(url.clone()),
                    preview: "link".into(),
                    text: None,
                },
                snapshot_file: None,
                captured_digest: None,
            },
            MaterialSource::WorkspaceFile { path } => {
                self.check_material_configuration_path(path)?;
                let mut source = crate::material_files::open_workspace_material(
                    &self.registration.workspace,
                    self.private_state(),
                    path,
                )
                .map_err(file_error)?;
                let directory = snapshot_directory(self.private_state())?;
                let name = fresh_id("content-")?;
                let target = directory.join(&name);
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&target)
                    .map_err(|_| E::Storage)?;
                let (copied, captured_digest) =
                    crate::material_integrity::copy(&mut source.file, &mut file)
                        .map_err(|_| E::MaterialSourceUnreadable)?;
                source.verify_unchanged().map_err(file_error)?;
                if copied != source.byte_length {
                    return Err(E::MaterialSourceChanged);
                }
                file.flush()
                    .and_then(|()| file.sync_all())
                    .map_err(|_| E::Storage)?;
                let view = MaterialContentView {
                    preview: preview(&source.media_type).into(),
                    media_type: source.media_type,
                    byte_length: copied.to_string(),
                    file_name: Some(source.file_name),
                    source_path: Some(source.relative_path),
                    external_url: None,
                    text: None,
                };
                PreparedMaterialContent {
                    view,
                    snapshot_file: Some(name),
                    captured_digest: Some(captured_digest),
                }
            }
        };
        // A failed DB commit leaves at most an unreferenced private capture;
        // it never publishes a record referring to incomplete bytes.
        self.application
            .write_material(
                credential,
                command,
                id,
                expected,
                draft,
                prepared,
                now_ms()?,
            )
            .map_err(app_error)
    }

    pub(crate) fn check_material_configuration_path(&self, relative: &str) -> Result<(), E> {
        let roots = self.material_configuration_roots()?;
        let source = match self.registration.workspace.join(relative).canonicalize() {
            Ok(path) => path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(E::MaterialSourceUnreadable),
        };
        for root in roots {
            let root = match root.canonicalize() {
                Ok(root) => root,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err(E::MaterialSourceUnreadable),
            };
            if let Ok(relative) = source.strip_prefix(&root) {
                if relative
                    .components()
                    .next()
                    .is_some_and(|p| p.as_os_str() == "worktrees")
                {
                    continue;
                }
                return Err(E::MaterialPathForbidden);
            }
        }
        Ok(())
    }

    pub fn material_content(&self, id: &str, version: &str) -> Result<MaterialBytes, E> {
        self.material_bytes(id, version, true)
    }

    /// Freeze the record and open its captured file without hashing under the
    /// controller lock. Only the new evidence preparation path uses this.
    pub(crate) fn material_evidence_bytes(
        &self,
        id: &str,
        version: &str,
    ) -> Result<MaterialBytes, E> {
        self.material_bytes(id, version, false)
    }

    fn material_bytes(
        &self,
        id: &str,
        version: &str,
        hash_inline: bool,
    ) -> Result<MaterialBytes, E> {
        let view = self.material(id, Some(version))?;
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
                    expected_digest: hash_inline.then(|| crate::material_integrity::digest(&text)),
                    view,
                    file: None,
                    text: Some(text),
                })
            }
            "external_link" => Err(E::MaterialContentUnavailable),
            "workspace_file" => {
                let name = self
                    .application
                    .material_snapshot_file(id, version)
                    .map_err(app_error)?
                    .ok_or(E::CorruptStore)?;
                if !name.starts_with("content-")
                    || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    return Err(E::CorruptStore);
                }
                let path = snapshot_directory(self.private_state())?.join(name);
                crate::files::check_database(&path)?;
                let file = File::open(path).map_err(|_| E::MaterialContentUnavailable)?;
                if file.metadata().map_err(|_| E::Storage)?.len().to_string()
                    != view.content.byte_length
                {
                    return Err(E::MaterialContentUnavailable);
                }
                Ok(MaterialBytes {
                    expected_digest: self
                        .application
                        .material_captured_digest(id, version)
                        .map_err(app_error)?,
                    view,
                    file: Some(file),
                    text: None,
                })
            }
            _ => Err(E::CorruptStore),
        }
    }

    /// Native tools receive a disposable, read-only copy. They never receive
    /// the authority's file path, so in-place processing cannot rewrite history.
    fn material_read_copy(&self, id: &str, version: &str) -> Result<PathBuf, E> {
        let mut bytes = self.material_content(id, version)?;
        let directory = material_directory(self.private_state(), "material-read-copies")?;
        let extension = bytes
            .view
            .content
            .file_name
            .as_deref()
            .and_then(|name| Path::new(name).extension())
            .and_then(|ext| ext.to_str())
            .filter(|ext| ext.len() <= 16 && ext.bytes().all(|b| b.is_ascii_alphanumeric()));
        let mut name = fresh_id("read-")?;
        if let Some(extension) = extension {
            name.push('.');
            name.push_str(extension);
        }
        let path = directory.join(name);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|_| E::Storage)?;
        let source = bytes.file.as_mut().ok_or(E::MaterialContentUnavailable)?;
        std::io::copy(source, &mut file).map_err(|_| E::Storage)?;
        file.flush()
            .and_then(|()| file.sync_all())
            .map_err(|_| E::Storage)?;
        let mut permissions = file.metadata().map_err(|_| E::Storage)?.permissions();
        permissions.set_readonly(true);
        file.set_permissions(permissions).map_err(|_| E::Storage)?;
        Ok(path)
    }

    pub fn task_materials(&self, task: &str) -> Result<TaskMaterials, E> {
        self.application
            .task_materials(&TaskId::new(task).map_err(|_| E::InvalidInput)?)
            .map_err(app_error)
    }
    pub fn set_task_materials(
        &mut self,
        command: &str,
        task: &str,
        task_version: u64,
        expected: u64,
        inputs: Vec<MaterialRef>,
    ) -> Result<TaskMaterials, E> {
        let credential = self.task_action_credential(None)?;
        self.application
            .set_task_material_inputs(
                &credential,
                command,
                &TaskId::new(task).map_err(|_| E::InvalidInput)?,
                task_version,
                expected,
                inputs,
            )
            .map_err(app_error)
    }

    pub(crate) fn material_context(&self, turn: &ChatTurn) -> Result<String, E> {
        if turn.summary_only {
            return Ok(String::new());
        }
        let conventions = self.adopted_convention_context()?;
        let material_context = self.material_context_without_conventions(turn)?;
        Ok(format!("{conventions}{material_context}"))
    }

    fn material_context_without_conventions(&self, turn: &ChatTurn) -> Result<String, E> {
        if let (Some(task), Some(run)) = (&turn.task_id, &turn.run_id) {
            let Some(group) = self
                .application
                .material_input_group(
                    &TaskId::new(task).map_err(|_| E::CorruptStore)?,
                    run,
                    turn.revision.ok_or(E::CorruptStore)?,
                )
                .map_err(app_error)?
            else {
                return Ok(String::new());
            };
            let items=group.inputs.iter().map(|v|json!({"material_id":v.material_id,"version":v.version,"title":v.title,"kind":v.kind,"adopted":v.adopted_turn_id.is_some()})).collect::<Vec<_>>();
            Ok(format!(
                "\nFrozen input materials for requirement revision r{} of this Run:\n{}\nlab_material_read: exact content; snapshots are read-only. Adopt the revision, then lab_material_adopt the versions used; reading alone is not adoption. Input sets stay fixed per revision; link outputs to them.\n",
                group.revision,
                json!(items)
            ))
        } else if turn.role == MessageAuthor::Coordinator {
            let mut items = self.materials()?;
            if items.is_empty() {
                return Ok(String::new());
            }
            items.sort_by_key(|v| {
                (
                    !matches!(
                        v.category.as_str(),
                        "目标" | "计划" | "决定" | "goal" | "plan" | "decision"
                    ),
                    v.material_id.clone(),
                )
            });
            let total = items.len();
            let mut bytes = 0usize;
            let mut included = vec![];
            for item in items {
                let value = json!({"material_id":item.material_id,"version":item.version,"title":item.title,"category":item.category,"kind":item.kind});
                let size = value.to_string().len();
                if included.len() >= 40 || bytes + size > 16 * 1024 {
                    break;
                }
                bytes += size;
                included.push(value);
            }
            Ok(format!(
                "\nProject materials index for this conversation ({}/{}; page via lab_material_list):\n{}\nlab_material_read: read exact versions for task inputs. Save decisions/evidence as records, not requirements or permission. Other teams' private materials are excluded.\n",
                included.len(),
                total,
                json!(included)
            ))
        } else {
            Ok(String::new())
        }
    }

    pub(crate) fn delivered_material_context(&mut self, turn: &str) -> Result<(), E> {
        let turn = self.conversation.turn(turn)?;
        if let (Some(task), Some(run)) = (&turn.task_id, &turn.run_id) {
            self.application
                .revision_material_inputs_delivered(
                    task,
                    run,
                    turn.revision.ok_or(E::CorruptStore)?,
                    &turn.id,
                )
                .map_err(app_error)?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn material_tool(
        &mut self,
        id: &str,
        turn: &str,
        name: &str,
        args: Value,
        role: MessageAuthor,
        instance: &str,
        worker: Option<&WorkerAssignment>,
    ) -> Result<Value, E> {
        let state = self.state()?;
        if state.control != LabControl::Active {
            return Err(E::InvalidTransition);
        }
        if let Some(worker) = worker {
            let task = self
                .application
                .task(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?
                .task;
            if task.control() != TaskControl::Active {
                return Err(E::InvalidTransition);
            }
        }
        let credential = if role == MessageAuthor::Coordinator {
            self.task_action_credential(Some(instance))?
        } else {
            let credential = format!("material-executor-{instance}");
            self.add_principal(
                credential.clone(),
                Role::Instance {
                    instance: instance.into(),
                },
            )?;
            credential
        };
        match name {
            "lab_material_list" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Query {
                    after: Option<String>,
                    limit: Option<usize>,
                }
                let query: Query = serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
                let limit = query.limit.unwrap_or(50);
                if !(1..=100).contains(&limit) {
                    return Err(E::InvalidInput);
                }
                let all = self.materials()?;
                let total = all.len();
                let mut filtered = all
                    .into_iter()
                    .filter(|v| query.after.as_ref().is_none_or(|a| &v.material_id > a));
                let items=filtered.by_ref().take(limit).map(|v|json!({"material_id":v.material_id,"version":v.version,"title":v.title,"category":v.category,"kind":v.kind,"origin":v.origin})).collect::<Vec<_>>();
                let next_after = filtered.next().and_then(|_| {
                    items
                        .last()
                        .and_then(|v| v["material_id"].as_str())
                        .map(str::to_owned)
                });
                Ok(json!({"items":items,"total":total,"next_after":next_after}))
            }
            "lab_material_read" => {
                let reference: MaterialRef =
                    serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
                let view = self.material(&reference.material_id, Some(&reference.version))?;
                let path = if view.kind == "workspace_file" {
                    Some(self.material_read_copy(&reference.material_id, &reference.version)?)
                } else {
                    None
                };
                Ok(
                    json!({"material":view,"snapshot_path":path,"content_access":"read_copy","adopted":false}),
                )
            }
            "lab_material_write" => {
                let request: MaterialToolWrite =
                    serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
                let material_id = request.material_id.clone();
                let expected = request
                    .expected_version
                    .as_deref()
                    .map(prismlab_application::customization_version)
                    .transpose()
                    .map_err(app_error)?;
                let mut draft = request.draft();
                if let Some(worker) = worker {
                    let task = self
                        .application
                        .task(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
                        .map_err(app_error)?
                        .task;
                    let revision = task
                        .runs()
                        .iter()
                        .find(|r| r.id.as_str() == worker.run_id)
                        .ok_or(E::CorruptStore)?
                        .revision_for_progress()
                        .get();
                    let origin = MaterialOrigin {
                        task_id: worker.task_id.clone(),
                        run_id: Some(worker.run_id.clone()),
                        revision,
                    };
                    if draft.origin.as_ref().is_some_and(|o| o != &origin) {
                        return Err(E::Forbidden);
                    }
                    draft.origin = Some(origin);
                }
                Ok(json!(self.write_material_as(
                    &credential,
                    id,
                    &material_id,
                    expected,
                    draft
                )?))
            }
            "lab_task_materials" => {
                let request: MaterialToolTask =
                    serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
                request.validate()?;
                let task = request
                    .task_id
                    .as_deref()
                    .or_else(|| worker.map(|w| w.task_id.as_str()))
                    .ok_or(E::InvalidInput)?;
                if worker.is_some_and(|w| w.task_id != task) {
                    return Err(E::Forbidden);
                }
                let value = self
                    .application
                    .task(&TaskId::new(task).map_err(|_| E::InvalidInput)?)
                    .map_err(app_error)?;
                if role == MessageAuthor::Coordinator
                    && value
                        .task
                        .coordinator()
                        .is_none_or(|c| c.as_str() != instance)
                {
                    return Err(E::Forbidden);
                }
                if let Some(inputs) = request.inputs {
                    if role != MessageAuthor::Coordinator {
                        return Err(E::Forbidden);
                    }
                    let version = prismlab_application::customization_version(
                        request
                            .expected_task_version
                            .as_deref()
                            .ok_or(E::InvalidInput)?,
                    )
                    .map_err(app_error)?;
                    let expected = prismlab_application::material_selection_version(
                        request.expected_version.as_deref().ok_or(E::InvalidInput)?,
                    )
                    .map_err(app_error)?;
                    self.application
                        .set_task_material_inputs(
                            &credential,
                            id,
                            &TaskId::new(task).map_err(|_| E::InvalidInput)?,
                            version,
                            expected,
                            inputs,
                        )
                        .map_err(app_error)?;
                    Ok(json!(
                        self.application
                            .task_material_page(
                                &TaskId::new(task).map_err(|_| E::InvalidInput)?,
                                None,
                                20,
                            )
                            .map_err(app_error)?
                    ))
                } else {
                    let task = TaskId::new(task).map_err(|_| E::InvalidInput)?;
                    let run = request
                        .run_id
                        .as_deref()
                        .or_else(|| worker.map(|worker| worker.run_id.as_str()));
                    if let Some(run) = run {
                        if worker.is_some_and(|worker| worker.run_id != run) {
                            return Err(E::Forbidden);
                        }
                        if request.after.is_some() || request.limit.is_some() {
                            return Err(E::InvalidInput);
                        }
                        Ok(json!(
                            self.application
                                .run_material_page(
                                    &task,
                                    run,
                                    request.input_before,
                                    request.input_limit.unwrap_or(1),
                                    request.outputs_after.as_deref(),
                                    request.outputs_limit.unwrap_or(20),
                                )
                                .map_err(app_error)?
                        ))
                    } else {
                        if request.input_before.is_some()
                            || request.input_limit.is_some()
                            || request.outputs_after.is_some()
                            || request.outputs_limit.is_some()
                        {
                            return Err(E::InvalidInput);
                        }
                        Ok(json!(
                            self.application
                                .task_material_page(
                                    &task,
                                    request.after.as_deref(),
                                    request.limit.unwrap_or(20)
                                )
                                .map_err(app_error)?
                        ))
                    }
                }
            }
            "lab_material_adopt" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Request {
                    inputs: Vec<MaterialRef>,
                }
                let request: Request = serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
                let worker = worker.ok_or(E::Forbidden)?;
                Ok(json!(
                    self.application
                        .adopt_revision_material_inputs(
                            &credential,
                            &worker.task_id,
                            &worker.run_id,
                            worker.revision,
                            turn,
                            &request.inputs
                        )
                        .map_err(app_error)?
                ))
            }
            _ => Err(E::InvalidInput),
        }
    }
}

pub(crate) fn material_tool_descriptions(role: MessageAuthor) -> Vec<Value> {
    let string = json!({"type":"string"});
    let file_path = json!({"type":"string","description":"Existing file path relative to the Project workspace, for example results/metrics.csv or baseline/aggregate.py. Absolute paths, parent traversal and private runtime/configuration paths are rejected. Lab captures the actual bytes as an immutable version."});
    let reference = json!({"type":"object","properties":{"material_id":string,"version":string},"required":["material_id","version"],"additionalProperties":false});
    let refs = json!({"type":"array","items":reference,"maxItems":100});
    let schema = |name: &str, description: &str, properties: Value, required: Vec<&str>| json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}});
    let mut values = vec![
        schema(
            "lab_material_list",
            "List this conversation's private materials, with exact latest version references. Use after/limit to retrieve additional index pages. Explicitly published Project handoffs use the separate lab_project_materials catalog.",
            json!({"after":string,"limit":{"type":"integer","minimum":1,"maximum":100}}),
            vec![],
        ),
        schema(
            "lab_material_read",
            "Read exact material version. Markdown text is returned; files return an independent read-only consumption copy path. Reading does not declare adoption.",
            json!({"material_id":string,"version":string}),
            vec!["material_id", "version"],
        ),
        schema(
            "lab_material_excerpt",
            "Prepare a bounded exact UTF-8 source-line excerpt from one registered material version. Returns a content-bound reference and optional continuation cursor. result_prepared records preparation only, not delivery or adoption. Repeat the exact cursor and request to continue.",
            json!({"material_id":string,"version":string,"range":{"type":"object","properties":{"start_line":{"type":"integer","minimum":1},"end_line":{"type":["integer","null"],"minimum":1}},"required":["start_line"],"additionalProperties":false},"cursor":{"type":["object","null"]}}),
            vec!["material_id", "version", "range"],
        ),
        schema(
            "lab_material_pdf_excerpt",
            "Prepare bounded derived text from one exact physical PDF page of a registered material version. Returns source, parser and page-text identities with an optional same-page continuation cursor. result_prepared establishes preparation only, not delivery or adoption. No OCR is performed.",
            json!({"material_id":string,"version":string,"page":{"type":"integer","minimum":1},"cursor":{"type":["object","null"]}}),
            vec!["material_id", "version", "page"],
        ),
        schema(
            "lab_material_write",
            "Create or revise a persistent material in this conversation. Use expected_version for edits. Use category 项目约定 and Markdown text (at most 16 KiB) to propose a Project convention; the coordinator or user must explicitly adopt that saved version before it becomes an ongoing convention. To capture a file, content must be {kind: 'workspace_file', path: 'results/example.csv'} with a workspace-relative path, not an absolute path. Records do not change Task requirements or authorize work; executor origin is bound to its own Task/Run. Declared output inputs must already be explicitly adopted.",
            json!({"material_id":string,"expected_version":string,"title":string,"category":string,"tags":{"type":"array","items":string},"content":{"oneOf":[{"type":"object","properties":{"kind":{"const":"markdown"},"text":string},"required":["kind","text"],"additionalProperties":false},{"type":"object","properties":{"kind":{"const":"workspace_file"},"path":file_path},"required":["kind","path"],"additionalProperties":false},{"type":"object","properties":{"kind":{"const":"external_link"},"url":string},"required":["kind","url"],"additionalProperties":false}]},"change_note":string,"origin":{"anyOf":[{"type":"null"},{"type":"object","properties":{"task_id":string,"run_id":{"type":["string","null"]},"revision":{"type":"integer","minimum":1}},"required":["task_id","run_id","revision"],"additionalProperties":false}]},"inputs":refs}),
            vec![
                "material_id",
                "title",
                "category",
                "tags",
                "content",
                "change_note",
                "origin",
                "inputs",
            ],
        ),
        schema(
            "lab_task_materials",
            "Read bounded Task inputs/Run indexes, or pass run_id for one Run's independently paged input_groups and outputs. Executors default to their own Run. Continue each next cursor until null. Coordinator may set current requirement inputs before authorization using expected_task_version/expected_version, including a newer requirement on the same Run; already frozen input groups never change.",
            json!({"task_id":string,"run_id":string,"after":string,"limit":{"type":"integer","minimum":1,"maximum":100},"input_before":{"type":"integer","minimum":1},"input_limit":{"type":"integer","minimum":1,"maximum":20},"outputs_after":string,"outputs_limit":{"type":"integer","minimum":1,"maximum":100},"inputs":refs,"expected_task_version":string,"expected_version":string}),
            vec![],
        ),
    ];
    if role == MessageAuthor::Executor {
        values.push(schema("lab_material_adopt","Explicitly declare the frozen input versions actually adopted in this Run, after reading them. Unassigned or undelivered versions are rejected.",json!({"inputs":refs}),vec!["inputs"]));
    }
    values
}
