//! Rebind only Lab-owned workspace metadata under one owner. The catalog
//! persists authorization/intent and keeps this guard through its own commit.

use std::{
    collections::BTreeSet,
    fmt,
    fs::{self, TryLockError},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
};

use prismlab_domain::ProjectId;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{
    Binding, CONVERSATION_BINDING, ConversationBinding, MAX_BINDING_BYTES, OWNER_BINDING,
    OWNER_FILE, OwnerLock, PRIVATE_BINDING, WORKSPACE_OWNER_BINDING, WORKSPACE_OWNER_FILE,
    WorkspaceError as E, canonical_directory, check_app_database, check_file,
    ensure_workspace_lock_dir, linked, lock_owner, open_existing, options, owned_directory,
    parse_binding, remove_safe_legacy_file, try_lock_existing_owner, validate_conversation_id,
    workspace_lock_dir,
};

const MANIFEST_FILE: &str = "manifest.json";

/// A read-only preview of the exact original Lab metadata. Persist it with
/// the catalog intent before commit; a random preview ID locates its backups.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceRebindPlan {
    format: u32,
    #[serde(
        serialize_with = "serialize_project",
        deserialize_with = "deserialize_project"
    )]
    project: ProjectId,
    old_workspace: PathBuf,
    new_workspace: PathBuf,
    private_directory: PathBuf,
    rebind_id: String,
    backup_directory: PathBuf,
    workspace_binding: Vec<u8>,
    private_binding: Vec<u8>,
    conversations: Vec<ConversationSnapshot>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConversationSnapshot {
    id: String,
    directory_present: bool,
    binding: Option<Vec<u8>>,
}

impl fmt::Debug for WorkspaceRebindPlan {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WorkspaceRebindPlan")
            .field("conversation_count", &self.conversations.len())
            .finish_non_exhaustive()
    }
}

/// Retains the workspace, Project-private and existing conversation owner
/// locks through the caller's catalog commit or rollback. It is not clonable.
pub struct WorkspaceRebindGuard {
    _owners: Vec<OwnerLock>,
    legacy_workspace_lock: Option<OwnerLock>,
    plan: WorkspaceRebindPlan,
    operation_id: String,
}

impl fmt::Debug for WorkspaceRebindGuard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("WorkspaceRebindGuard")
            .finish_non_exhaustive()
    }
}

struct WorkspaceBindingEdit {
    old_bucket_path: PathBuf,
    new_bucket_path: PathBuf,
    legacy_path: PathBuf,
    same_bucket: bool,
    backup_name: String,
    before: Vec<u8>,
    after: Vec<u8>,
}

struct BindingEdit {
    path: PathBuf,
    backup_name: String,
    before: Vec<u8>,
    after: Vec<u8>,
}

#[derive(Serialize)]
struct Manifest<'a> {
    format: u32,
    operation_id: &'a str,
    plan: &'a WorkspaceRebindPlan,
}

impl WorkspaceRebindPlan {
    /// Checks the original Project's closed, moved-folder prerequisites before
    /// the user chooses a new target. Only existing private metadata is opened.
    pub fn check_eligible(
        project: &ProjectId,
        old_workspace: &Path,
        private_directory: &Path,
        conversations: &[String],
    ) -> Result<(), E> {
        missing_original(old_workspace)?;
        let private_directory = direct_directory(private_directory)?;
        check_overlap(old_workspace, &private_directory)?;
        let mut owners = Vec::new();
        let old_bucket = workspace_lock_dir(old_workspace)?;
        preview_owner_file(&old_bucket.join(WORKSPACE_OWNER_FILE), &mut owners)?;
        private_snapshot(
            project,
            old_workspace,
            &private_directory,
            conversations,
            &mut owners,
        )?;
        missing_original(old_workspace)
    }

    /// The registry supplies every registered non-default conversation,
    /// including archived ones. Preview opens existing locks only; it creates
    /// neither directories nor owner files and cannot authorize publication.
    pub fn preview(
        project: ProjectId,
        old_workspace: &Path,
        new_workspace: &Path,
        private_directory: &Path,
        conversations: &[String],
    ) -> Result<Self, E> {
        missing_original(old_workspace)?;
        let new_workspace = direct_directory(new_workspace)?;
        let private_directory = direct_directory(private_directory)?;
        check_overlap(old_workspace, &private_directory)?;
        check_overlap(&new_workspace, &private_directory)?;
        check_project_roles(&new_workspace, &private_directory)?;

        let old_bucket = workspace_lock_dir(old_workspace)?;
        let new_bucket = workspace_lock_dir(&new_workspace)?;
        let mut owners = Vec::new();
        preview_owner_file(&old_bucket.join(WORKSPACE_OWNER_FILE), &mut owners)?;
        if new_bucket != old_bucket {
            preview_owner_file(&new_bucket.join(WORKSPACE_OWNER_FILE), &mut owners)?;
        }
        preview_owner_file(&new_workspace.join(OWNER_FILE), &mut owners)?;

        let expected = Binding {
            format: 1,
            project: project.as_str().into(),
            workspace: old_workspace.into(),
            private_directory: private_directory.clone(),
        };
        if new_bucket != old_bucket
            && let Some(existing_new) = read_binding(&new_bucket.join(WORKSPACE_OWNER_BINDING))?
        {
            validate_project_binding(&existing_new, &expected)?;
            return Err(E::BindingMismatch);
        }
        let old_bucket_binding = read_binding(&old_bucket.join(WORKSPACE_OWNER_BINDING))?;
        let legacy_binding = read_binding(&new_workspace.join(OWNER_BINDING))?;
        if let Some(bytes) = &old_bucket_binding {
            validate_project_binding(bytes, &expected)?;
        }
        if let Some(bytes) = &legacy_binding {
            validate_project_binding(bytes, &expected)?;
        }
        let workspace_binding = old_bucket_binding
            .or(legacy_binding)
            .ok_or(E::RebindPreviewChanged)?;
        let (private_binding, snapshots) = private_snapshot(
            &project,
            old_workspace,
            &private_directory,
            conversations,
            &mut owners,
        )?;
        // Recheck the moved-folder precondition after acquiring every existing
        // owner. Preview never holds a live Lab workspace through an alias.
        missing_original(old_workspace)?;
        let rebind_id = random_id()?;
        let backup_directory = private_directory
            .join("relocations")
            .join(format!("rebind-{rebind_id}"));
        let plan = Self {
            format: 1,
            project,
            old_workspace: old_workspace.into(),
            new_workspace,
            private_directory,
            rebind_id,
            backup_directory,
            workspace_binding,
            private_binding,
            conversations: snapshots,
        };
        plan.edits()?;
        Ok(plan)
    }

    pub fn project(&self) -> &ProjectId {
        &self.project
    }
    pub fn old_workspace(&self) -> &Path {
        &self.old_workspace
    }
    pub fn new_workspace(&self) -> &Path {
        &self.new_workspace
    }
    pub fn private_directory(&self) -> &Path {
        &self.private_directory
    }
    pub fn backup_directory(&self) -> &Path {
        &self.backup_directory
    }
    pub fn conversation_count(&self) -> usize {
        self.conversations.len()
    }

    /// Hold every Project owner without publishing bindings. The catalog must
    /// reread its current command and direction under this guard before calling
    /// `commit` or `undo`, and retain the same guard through its final write.
    pub fn lock(&self, operation_id: &str) -> Result<WorkspaceRebindGuard, E> {
        self.acquire(operation_id)
    }

    /// Convenience entry point for callers whose publication authorization
    /// already covers the lock interval. Catalog consumers with independently
    /// changing intents use `lock`, revalidate their intent, then `guard.commit`.
    /// Existing before/after mixtures from this same operation can continue;
    /// any third byte content is left for reconciliation.
    pub fn commit(&self, operation_id: &str) -> Result<WorkspaceRebindGuard, E> {
        let mut guard = self.lock(operation_id)?;
        guard.commit()?;
        Ok(guard)
    }

    /// Recovery rollback for an interrupted publication. This restores only
    /// this plan's Lab bindings and retains the same locks for catalog undo.
    pub fn undo(&self, operation_id: &str) -> Result<WorkspaceRebindGuard, E> {
        let mut guard = self.lock(operation_id)?;
        guard.undo()?;
        Ok(guard)
    }

    fn acquire(&self, operation_id: &str) -> Result<WorkspaceRebindGuard, E> {
        valid_operation(operation_id)?;
        self.edits()?;
        missing_original(&self.old_workspace)?;
        if direct_directory(&self.new_workspace)? != self.new_workspace
            || direct_directory(&self.private_directory)? != self.private_directory
        {
            return Err(E::RebindPreviewChanged);
        }
        check_overlap(&self.old_workspace, &self.private_directory)?;
        check_overlap(&self.new_workspace, &self.private_directory)?;
        check_project_roles(&self.new_workspace, &self.private_directory)?;
        check_app_database(&self.private_directory)?;
        let new_bucket = ensure_workspace_lock_dir(&self.new_workspace)?;
        let old_bucket = ensure_workspace_lock_dir(&self.old_workspace)?;
        let mut owners = vec![lock_owner(&new_bucket.join(WORKSPACE_OWNER_FILE))?];
        if old_bucket != new_bucket {
            owners.push(lock_owner(&old_bucket.join(WORKSPACE_OWNER_FILE))?);
        }
        let legacy_workspace_lock = try_lock_existing_owner(&self.new_workspace.join(OWNER_FILE))?;
        let private_as_ws = workspace_lock_dir(&self.private_directory)?;
        if let Some(file) = try_lock_existing_owner(&private_as_ws.join(WORKSPACE_OWNER_FILE))? {
            owners.push(file);
        }
        owners.push(lock_owner(&self.private_directory.join(OWNER_FILE))?);
        let conversation_root = self.private_directory.join("conversations");
        existing_directory(&conversation_root, &self.private_directory)?;
        for snapshot in &self.conversations {
            let directory = conversation_root.join(&snapshot.id);
            if existing_directory(&directory, &conversation_root)? != snapshot.directory_present {
                return Err(E::RebindPreviewChanged);
            }
            if snapshot.directory_present {
                check_conversation_role(&directory)?;
                check_app_database(&directory)?;
                let conv_as_ws = workspace_lock_dir(&directory)?;
                if let Some(file) = try_lock_existing_owner(&conv_as_ws.join(WORKSPACE_OWNER_FILE))?
                {
                    owners.push(file);
                }
                owners.push(lock_owner(&directory.join(OWNER_FILE))?);
                if snapshot.binding.is_none()
                    && read_binding(&directory.join(CONVERSATION_BINDING))?.is_some()
                {
                    return Err(E::RebindPreviewChanged);
                }
            }
        }
        missing_original(&self.old_workspace)?;
        Ok(WorkspaceRebindGuard {
            _owners: owners,
            legacy_workspace_lock,
            plan: self.clone(),
            operation_id: operation_id.into(),
        })
    }

    fn edits(&self) -> Result<(WorkspaceBindingEdit, Vec<BindingEdit>), E> {
        if self.format != 1 {
            return Err(E::UnsupportedBinding);
        }
        if !self.old_workspace.is_absolute()
            || !self.new_workspace.is_absolute()
            || !self.private_directory.is_absolute()
            || self.old_workspace == self.new_workspace
            || self.rebind_id.len() != 32
            || !self
                .rebind_id
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
            || self.backup_directory
                != self
                    .private_directory
                    .join("relocations")
                    .join(format!("rebind-{}", self.rebind_id))
        {
            return Err(E::InvalidBinding);
        }
        check_overlap(&self.new_workspace, &self.private_directory)?;
        let expected = Binding {
            format: 1,
            project: self.project.as_str().into(),
            workspace: self.old_workspace.clone(),
            private_directory: self.private_directory.clone(),
        };
        let mut after = validate_project_binding(&self.workspace_binding, &expected)?;
        after.workspace = self.new_workspace.clone();
        let mut private_after = validate_project_binding(&self.private_binding, &expected)?;
        private_after.workspace = self.new_workspace.clone();
        let old_bucket = workspace_lock_dir(&self.old_workspace)?;
        let new_bucket = workspace_lock_dir(&self.new_workspace)?;
        let workspace_edit = WorkspaceBindingEdit {
            old_bucket_path: old_bucket.join(WORKSPACE_OWNER_BINDING),
            new_bucket_path: new_bucket.join(WORKSPACE_OWNER_BINDING),
            legacy_path: self.new_workspace.join(OWNER_BINDING),
            same_bucket: old_bucket == new_bucket,
            backup_name: "workspace-owner.json".into(),
            before: self.workspace_binding.clone(),
            after: encoded_binding(&after)?,
        };
        let mut edits = vec![BindingEdit {
            path: self.private_directory.join(PRIVATE_BINDING),
            backup_name: "project-private.json".into(),
            before: self.private_binding.clone(),
            after: encoded_binding(&private_after)?,
        }];
        let mut ids = BTreeSet::new();
        for snapshot in &self.conversations {
            validate_conversation_id(&snapshot.id)?;
            if !ids.insert(&snapshot.id)
                || (!snapshot.directory_present && snapshot.binding.is_some())
            {
                return Err(E::InvalidBinding);
            }
            if let Some(before) = &snapshot.binding {
                let directory = self
                    .private_directory
                    .join("conversations")
                    .join(&snapshot.id);
                let mut after = validate_conversation_binding(
                    before,
                    &self.project,
                    &snapshot.id,
                    &self.old_workspace,
                    &directory,
                )?;
                after.workspace = self.new_workspace.clone();
                edits.push(BindingEdit {
                    path: directory.join(CONVERSATION_BINDING),
                    backup_name: format!("conversation-{}.json", snapshot.id),
                    before: before.clone(),
                    after: encoded_binding(&after)?,
                });
            }
        }
        Ok((workspace_edit, edits))
    }
}

impl WorkspaceRebindGuard {
    pub fn plan(&self) -> &WorkspaceRebindPlan {
        &self.plan
    }
    pub fn operation_id(&self) -> &str {
        &self.operation_id
    }
    pub fn project(&self) -> &ProjectId {
        self.plan.project()
    }
    pub fn old_workspace(&self) -> &Path {
        self.plan.old_workspace()
    }
    pub fn new_workspace(&self) -> &Path {
        self.plan.new_workspace()
    }
    pub fn private_directory(&self) -> &Path {
        self.plan.private_directory()
    }
    pub fn backup_directory(&self) -> &Path {
        self.plan.backup_directory()
    }

    /// Publish under these same owners after the caller has revalidated its
    /// durable forward intent. Retain the guard through the catalog commit.
    pub fn commit(&mut self) -> Result<(), E> {
        self.publish(false)
    }

    /// Keep the guard alive while restoring the catalog's original workspace.
    pub fn undo(&mut self) -> Result<(), E> {
        self.publish(true)
    }

    fn publish(&mut self, undo: bool) -> Result<(), E> {
        let (workspace_edit, edits) = self.plan.edits()?;
        let mut has_after = inspect_workspace_edit(&workspace_edit)?;
        for edit in &edits {
            let current = required_binding(&edit.path)?;
            if current != edit.before && current != edit.after {
                return Err(E::RebindPreviewChanged);
            }
            has_after |= current == edit.after;
        }
        if undo && !has_after {
            // A confirmed intent may have stopped before any backup or write.
            // Its bindings are already original; do not create recovery data.
            self.check_optional_backups(&workspace_edit, &edits)?;
            return Ok(());
        }
        self.backups(&workspace_edit, &edits, has_after)?;
        missing_original(&self.plan.old_workspace)?;
        if undo {
            restore_workspace_before(&workspace_edit)?;
        } else {
            publish_workspace_after(&workspace_edit)?;
        }
        for edit in &edits {
            let (expected, desired) = if undo {
                (&edit.after, &edit.before)
            } else {
                (&edit.before, &edit.after)
            };
            let current = required_binding(&edit.path)?;
            if &current == desired {
                continue;
            }
            if &current != expected {
                return Err(E::RebindPreviewChanged);
            }
            replace_bytes(&edit.path, desired, Some(expected))?;
        }
        if undo {
            cleanup_workspace_after_for_undo(&workspace_edit)?;
        } else {
            cleanup_workspace_before_for_commit(&workspace_edit)?;
            if let Some(legacy_lock) = self.legacy_workspace_lock.take() {
                drop(legacy_lock);
                remove_safe_legacy_file(&self.plan.new_workspace.join(OWNER_FILE))?;
            }
        }
        missing_original(&self.plan.old_workspace)?;
        verify_workspace_edit(&workspace_edit, undo)?;
        for edit in &edits {
            let desired = if undo { &edit.before } else { &edit.after };
            if required_binding(&edit.path)? != *desired {
                return Err(E::RebindPreviewChanged);
            }
        }
        Ok(())
    }

    fn check_optional_backups(
        &self,
        workspace_edit: &WorkspaceBindingEdit,
        edits: &[BindingEdit],
    ) -> Result<(), E> {
        let root = self.plan.private_directory.join("relocations");
        if existing_directory(&root, &self.plan.private_directory)?
            && existing_directory(&self.plan.backup_directory, &root)?
        {
            let manifest = serde_json::to_vec(&Manifest {
                format: 1,
                operation_id: &self.operation_id,
                plan: &self.plan,
            })
            .map_err(|_| E::InvalidBinding)?;
            if let Some(existing) = read_bytes(
                &self.plan.backup_directory.join(MANIFEST_FILE),
                manifest.len() as u64,
            )? {
                if existing != manifest {
                    return Err(E::RebindOperationConflict);
                }
                self.backups(workspace_edit, edits, true)?;
            }
        }
        Ok(())
    }

    fn backups(
        &self,
        workspace_edit: &WorkspaceBindingEdit,
        edits: &[BindingEdit],
        existing_required: bool,
    ) -> Result<(), E> {
        let root = self.plan.private_directory.join("relocations");
        let name = format!("rebind-{}", self.plan.rebind_id);
        if existing_required {
            if !existing_directory(&root, &self.plan.private_directory)?
                || !existing_directory(&self.plan.backup_directory, &root)?
            {
                return Err(E::RebindBackupIncomplete);
            }
        } else {
            let root = owned_directory(&self.plan.private_directory, "relocations")?;
            owned_directory(&root, &name)?;
        }
        let manifest = serde_json::to_vec(&Manifest {
            format: 1,
            operation_id: &self.operation_id,
            plan: &self.plan,
        })
        .map_err(|_| E::InvalidBinding)?;
        let manifest_path = self.plan.backup_directory.join(MANIFEST_FILE);
        match read_bytes(&manifest_path, manifest.len() as u64)? {
            Some(existing) if existing != manifest => return Err(E::RebindOperationConflict),
            None if existing_required => return Err(E::RebindBackupIncomplete),
            _ => {}
        }
        let originals = std::iter::once((
            workspace_edit.backup_name.as_str(),
            workspace_edit.before.as_slice(),
        ))
        .chain(
            edits
                .iter()
                .map(|edit| (edit.backup_name.as_str(), edit.before.as_slice())),
        );
        for (backup_name, before) in originals {
            let path = self.plan.backup_directory.join(backup_name);
            match read_binding(&path)? {
                Some(existing) if existing.as_slice() != before => {
                    return Err(E::RebindBackupIncomplete);
                }
                None if existing_required => return Err(E::RebindBackupIncomplete),
                None => replace_bytes(&path, before, None)?,
                _ => {}
            }
        }
        // The manifest becomes visible only after all byte-for-byte originals
        // are synced. No binding can publish before this complete receipt.
        if read_bytes(&manifest_path, manifest.len() as u64)?.is_none() {
            replace_bytes(&manifest_path, &manifest, None)?;
        }
        Ok(())
    }
}

fn serialize_project<S: Serializer>(project: &ProjectId, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(project.as_str())
}

fn deserialize_project<'de, D: Deserializer<'de>>(deserializer: D) -> Result<ProjectId, D::Error> {
    let value = String::deserialize(deserializer)?;
    ProjectId::new(value).map_err(serde::de::Error::custom)
}

fn missing_original(path: &Path) -> Result<(), E> {
    if !path.is_absolute() {
        return Err(E::AbsoluteDirectoryRequired);
    }
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(E::OriginalWorkspaceExists),
        Err(error) => Err(error.into()),
    }
}

fn direct_directory(path: &Path) -> Result<PathBuf, E> {
    if !path.is_absolute() {
        return Err(E::AbsoluteDirectoryRequired);
    }
    if path
        .components()
        .any(|part| matches!(part, Component::CurDir | Component::ParentDir))
    {
        return Err(E::LinkedMetadata);
    }
    for ancestor in path.ancestors().filter(|path| path.is_absolute()) {
        let metadata = fs::symlink_metadata(ancestor)?;
        if linked(&metadata) {
            return Err(E::LinkedMetadata);
        }
        if !metadata.is_dir() {
            return Err(E::NotDirectory);
        }
    }
    canonical_directory(path)
}

fn existing_directory(path: &Path, parent: &Path) -> Result<bool, E> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    if linked(&metadata) {
        return Err(E::LinkedMetadata);
    }
    if !metadata.is_dir() {
        return Err(E::NotDirectory);
    }
    if fs::canonicalize(path)?.parent() != Some(parent) {
        return Err(E::LinkedMetadata);
    }
    Ok(true)
}

fn check_overlap(workspace: &Path, private: &Path) -> Result<(), E> {
    if private.starts_with(workspace) || workspace.starts_with(private) {
        Err(E::PrivateDirectoryOverlapsWorkspace)
    } else {
        Ok(())
    }
}

fn absent_role(path: &Path) -> Result<(), E> {
    match fs::symlink_metadata(path) {
        Ok(_) => Err(E::DirectoryRoleConflict),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn check_project_roles(workspace: &Path, private: &Path) -> Result<(), E> {
    let private_as_ws = workspace_lock_dir(private)?;
    for path in [
        workspace.join(PRIVATE_BINDING),
        workspace.join(CONVERSATION_BINDING),
        private.join(OWNER_BINDING),
        private.join(CONVERSATION_BINDING),
        private_as_ws.join(WORKSPACE_OWNER_BINDING),
    ] {
        absent_role(&path)?;
    }
    Ok(())
}

fn check_conversation_role(directory: &Path) -> Result<(), E> {
    let conv_as_ws = workspace_lock_dir(directory)?;
    for path in [
        directory.join(OWNER_BINDING),
        directory.join(PRIVATE_BINDING),
        conv_as_ws.join(WORKSPACE_OWNER_BINDING),
    ] {
        absent_role(&path)?;
    }
    Ok(())
}

fn private_snapshot(
    project: &ProjectId,
    old_workspace: &Path,
    private_directory: &Path,
    conversations: &[String],
    owners: &mut Vec<OwnerLock>,
) -> Result<(Vec<u8>, Vec<ConversationSnapshot>), E> {
    let private_as_ws = workspace_lock_dir(private_directory)?;
    for path in [
        private_directory.join(OWNER_BINDING),
        private_directory.join(CONVERSATION_BINDING),
        private_as_ws.join(WORKSPACE_OWNER_BINDING),
    ] {
        absent_role(&path)?;
    }
    check_app_database(private_directory)?;
    preview_owner_file(&private_as_ws.join(WORKSPACE_OWNER_FILE), owners)?;
    preview_owner(private_directory, owners)?;
    let private_binding = required_binding(&private_directory.join(PRIVATE_BINDING))?;
    let expected = Binding {
        format: 1,
        project: project.as_str().into(),
        workspace: old_workspace.into(),
        private_directory: private_directory.into(),
    };
    validate_project_binding(&private_binding, &expected)?;

    let mut ids = BTreeSet::new();
    for id in conversations {
        validate_conversation_id(id)?;
        if !ids.insert(id.clone()) {
            return Err(E::InvalidBinding);
        }
    }
    let conversation_root = private_directory.join("conversations");
    existing_directory(&conversation_root, private_directory)?;
    let mut snapshots = Vec::with_capacity(ids.len());
    for id in ids {
        let directory = conversation_root.join(&id);
        let directory_present = existing_directory(&directory, &conversation_root)?;
        let binding = if directory_present {
            check_conversation_role(&directory)?;
            check_app_database(&directory)?;
            let conv_as_ws = workspace_lock_dir(&directory)?;
            preview_owner_file(&conv_as_ws.join(WORKSPACE_OWNER_FILE), owners)?;
            preview_owner(&directory, owners)?;
            let bytes = read_binding(&directory.join(CONVERSATION_BINDING))?;
            if let Some(bytes) = &bytes {
                validate_conversation_binding(bytes, project, &id, old_workspace, &directory)?;
            }
            bytes
        } else {
            None
        };
        snapshots.push(ConversationSnapshot {
            id,
            directory_present,
            binding,
        });
    }
    Ok((private_binding, snapshots))
}

fn preview_owner(directory: &Path, owners: &mut Vec<OwnerLock>) -> Result<(), E> {
    preview_owner_file(&directory.join(OWNER_FILE), owners)
}

fn preview_owner_file(path: &Path, owners: &mut Vec<OwnerLock>) -> Result<(), E> {
    if let Some(file) = open_existing(path)? {
        if file.metadata()?.len() != 0 {
            return Err(E::InvalidBinding);
        }
        match file.try_lock() {
            Ok(()) => owners.push(OwnerLock(file)),
            Err(TryLockError::WouldBlock) => return Err(E::AlreadyOwned),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    Ok(())
}

fn inspect_workspace_edit(edit: &WorkspaceBindingEdit) -> Result<bool, E> {
    let cur_legacy = read_binding(&edit.legacy_path)?;
    if let Some(bytes) = &cur_legacy
        && bytes != &edit.before
    {
        return Err(E::RebindPreviewChanged);
    }
    if edit.same_bucket {
        let cur = read_binding(&edit.new_bucket_path)?;
        return match cur.as_deref() {
            Some(bytes) if bytes == edit.after.as_slice() => Ok(true),
            Some(bytes) if bytes == edit.before.as_slice() => Ok(false),
            None if cur_legacy.is_some() => Ok(false),
            _ => Err(E::RebindPreviewChanged),
        };
    }
    let cur_new = read_binding(&edit.new_bucket_path)?;
    if let Some(bytes) = &cur_new
        && bytes != &edit.after
    {
        return Err(E::RebindPreviewChanged);
    }
    let cur_old = read_binding(&edit.old_bucket_path)?;
    if let Some(bytes) = &cur_old
        && bytes != &edit.before
    {
        return Err(E::RebindPreviewChanged);
    }
    if cur_new.is_none() && cur_old.is_none() && cur_legacy.is_none() {
        return Err(E::RebindPreviewChanged);
    }
    Ok(cur_new.is_some())
}

fn publish_workspace_after(edit: &WorkspaceBindingEdit) -> Result<(), E> {
    let current = read_binding(&edit.new_bucket_path)?;
    if current.as_deref() == Some(edit.after.as_slice()) {
        return Ok(());
    }
    if edit.same_bucket {
        if current.is_some() && current.as_deref() != Some(edit.before.as_slice()) {
            return Err(E::RebindPreviewChanged);
        }
    } else if current.is_some() {
        return Err(E::RebindPreviewChanged);
    }
    replace_bytes(&edit.new_bucket_path, &edit.after, current.as_deref())
}

fn cleanup_workspace_before_for_commit(edit: &WorkspaceBindingEdit) -> Result<(), E> {
    if !edit.same_bucket {
        match read_binding(&edit.old_bucket_path)? {
            Some(bytes) if bytes == edit.before => {
                remove_safe_legacy_file(&edit.old_bucket_path)?;
            }
            Some(_) => return Err(E::RebindPreviewChanged),
            None => {}
        }
    }
    match read_binding(&edit.legacy_path)? {
        Some(bytes) if bytes == edit.before => {
            remove_safe_legacy_file(&edit.legacy_path)?;
        }
        Some(_) => return Err(E::RebindPreviewChanged),
        None => {}
    }
    Ok(())
}

fn restore_workspace_before(edit: &WorkspaceBindingEdit) -> Result<(), E> {
    if edit.same_bucket {
        let current = read_binding(&edit.new_bucket_path)?;
        if current.as_deref() == Some(edit.before.as_slice()) {
            return Ok(());
        }
        if current.as_deref() != Some(edit.after.as_slice()) {
            return Err(E::RebindPreviewChanged);
        }
        return replace_bytes(&edit.new_bucket_path, &edit.before, Some(&edit.after));
    }
    let cur_old = read_binding(&edit.old_bucket_path)?;
    if cur_old.as_deref() == Some(edit.before.as_slice()) {
        return Ok(());
    }
    if cur_old.is_some() {
        return Err(E::RebindPreviewChanged);
    }
    let cur_legacy = read_binding(&edit.legacy_path)?;
    if cur_legacy.as_deref() == Some(edit.before.as_slice()) {
        return Ok(());
    }
    if cur_legacy.is_some() {
        return Err(E::RebindPreviewChanged);
    }
    replace_bytes(&edit.old_bucket_path, &edit.before, None)
}

fn cleanup_workspace_after_for_undo(edit: &WorkspaceBindingEdit) -> Result<(), E> {
    if edit.same_bucket {
        return Ok(());
    }
    match read_binding(&edit.new_bucket_path)? {
        Some(bytes) if bytes == edit.after => {
            remove_safe_legacy_file(&edit.new_bucket_path)?;
        }
        Some(_) => return Err(E::RebindPreviewChanged),
        None => {}
    }
    Ok(())
}

fn verify_workspace_edit(edit: &WorkspaceBindingEdit, undo: bool) -> Result<(), E> {
    if undo {
        let has_legacy =
            read_binding(&edit.legacy_path)?.as_deref() == Some(edit.before.as_slice());
        if edit.same_bucket {
            let has_bucket =
                read_binding(&edit.new_bucket_path)?.as_deref() == Some(edit.before.as_slice());
            if !has_bucket && !has_legacy {
                return Err(E::RebindPreviewChanged);
            }
        } else {
            if read_binding(&edit.new_bucket_path)?.is_some() {
                return Err(E::RebindPreviewChanged);
            }
            let has_old =
                read_binding(&edit.old_bucket_path)?.as_deref() == Some(edit.before.as_slice());
            if !has_old && !has_legacy {
                return Err(E::RebindPreviewChanged);
            }
        }
    } else {
        if read_binding(&edit.new_bucket_path)?.as_deref() != Some(edit.after.as_slice()) {
            return Err(E::RebindPreviewChanged);
        }
        if !edit.same_bucket && read_binding(&edit.old_bucket_path)?.is_some() {
            return Err(E::RebindPreviewChanged);
        }
        if read_binding(&edit.legacy_path)?.is_some() {
            return Err(E::RebindPreviewChanged);
        }
    }
    Ok(())
}

fn read_bytes(path: &Path, maximum: u64) -> Result<Option<Vec<u8>>, E> {
    let Some(file) = open_existing(path)? else {
        return Ok(None);
    };
    if file.metadata()?.len() > maximum {
        return Err(E::RebindPreviewChanged);
    }
    let mut bytes = Vec::new();
    file.take(maximum.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > maximum {
        return Err(E::RebindPreviewChanged);
    }
    Ok(Some(bytes))
}

fn read_binding(path: &Path) -> Result<Option<Vec<u8>>, E> {
    read_bytes(path, MAX_BINDING_BYTES)
}

fn required_binding(path: &Path) -> Result<Vec<u8>, E> {
    read_binding(path)?.ok_or(E::RebindPreviewChanged)
}

fn validate_project_binding(bytes: &[u8], expected: &Binding) -> Result<Binding, E> {
    let binding = parse_binding(bytes)?;
    if &binding != expected {
        return Err(E::BindingMismatch);
    }
    Ok(binding)
}

fn validate_conversation_binding(
    bytes: &[u8],
    project: &ProjectId,
    id: &str,
    workspace: &Path,
    private: &Path,
) -> Result<ConversationBinding, E> {
    if bytes.len() as u64 > MAX_BINDING_BYTES {
        return Err(E::InvalidBinding);
    }
    let binding: ConversationBinding =
        serde_json::from_slice(bytes).map_err(|_| E::InvalidBinding)?;
    if binding.format != 1 {
        return Err(E::UnsupportedBinding);
    }
    if binding.project != project.as_str()
        || binding.conversation != id
        || binding.workspace != workspace
        || binding.private_directory != private
    {
        return Err(E::BindingMismatch);
    }
    Ok(binding)
}

fn encoded_binding(binding: &impl Serialize) -> Result<Vec<u8>, E> {
    let bytes = serde_json::to_vec(binding).map_err(|_| E::InvalidBinding)?;
    if bytes.len() as u64 > MAX_BINDING_BYTES {
        return Err(E::InvalidBinding);
    }
    Ok(bytes)
}

fn valid_operation(id: &str) -> Result<(), E> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(E::InvalidBinding);
    }
    Ok(())
}

fn random_id() -> Result<String, E> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| E::Io(io::ErrorKind::Other))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Prepare/sync a same-directory temporary, compare the owned target again,
/// then publish it. The only cleanup target is this call's reserved temporary.
fn replace_bytes(path: &Path, bytes: &[u8], expected: Option<&[u8]>) -> Result<(), E> {
    let parent = path.parent().ok_or(E::InvalidBinding)?;
    let temporary = parent.join(format!("rebind-{}.tmp", random_id()?));
    let mut file = options().write(true).create_new(true).open(&temporary)?;
    let prepared = (|| {
        check_file(&file)?;
        if let Some(existing) = open_existing(path)? {
            fs::set_permissions(&temporary, existing.metadata()?.permissions())?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);
    let result = prepared.and_then(|()| {
        check_file(&options().open(&temporary)?)?;
        if read_bytes(
            path,
            bytes.len().max(expected.map_or(0, |value| value.len())) as u64,
        )?
        .as_deref()
            != expected
        {
            return Err(E::RebindPreviewChanged);
        }
        fs::rename(&temporary, path)?;
        Ok(())
    });
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}
