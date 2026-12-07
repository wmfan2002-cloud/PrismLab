//! Closed-Project catalog relocation. Filesystem publication and its catalog
//! commit are independent durable steps; native session records stay in place.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs, io,
    path::{Path, PathBuf},
};

use prismlab_domain::{ProjectId, TaskStatus};
use prismlab_host::{WorkspaceError, WorkspaceRebindGuard, WorkspaceRebindPlan};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    Approval, CollaborationError as E, DEFAULT_CONVERSATION, ProjectRegistration, ProjectRegistry,
    approval_requires_user,
    engine::app_error,
    fresh_id, read_private_database,
    store::{decode, encode},
    valid_id,
};

pub(crate) const REGISTRY_V4: &str = "
CREATE TABLE project_relocation_previews(token TEXT PRIMARY KEY,project TEXT NOT NULL REFERENCES project_catalog(id),record TEXT NOT NULL);
CREATE TABLE project_relocations(command TEXT PRIMARY KEY,project TEXT NOT NULL REFERENCES project_catalog(id),token TEXT NOT NULL UNIQUE REFERENCES project_relocation_previews(token),destination TEXT NOT NULL,phase TEXT NOT NULL CHECK(phase IN ('prepared','rolling_back','completed','rolled_back')),record TEXT NOT NULL);
CREATE UNIQUE INDEX pending_project_relocation ON project_relocations(project) WHERE phase IN ('prepared','rolling_back');
CREATE UNIQUE INDEX pending_relocation_destination ON project_relocations(destination) WHERE phase IN ('prepared','rolling_back');
PRAGMA user_version=4;";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectRelocationStatus {
    Prepared,
    RollingBack,
    Completed,
    RolledBack,
}
impl ProjectRelocationStatus {
    fn name(self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::RollingBack => "rolling_back",
            Self::Completed => "completed",
            Self::RolledBack => "rolled_back",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRelocationPreview {
    pub token: String,
    pub project_id: String,
    pub old_workspace: PathBuf,
    pub new_workspace: PathBuf,
    pub private_state: PathBuf,
    pub backup_directory: PathBuf,
    pub conversation_count: usize,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectRelocationView {
    pub command_id: String,
    pub status: ProjectRelocationStatus,
    pub preview: ProjectRelocationPreview,
    pub project: ProjectRegistration,
}
impl fmt::Debug for ProjectRelocationView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProjectRelocationView")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// Take this metadata under the registry mutex, then do preview I/O outside it.
#[derive(Clone)]
pub struct ProjectRelocationCandidate {
    before: ProjectRegistration,
    conversations: Vec<String>,
}
impl fmt::Debug for ProjectRelocationCandidate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProjectRelocationCandidate")
            .finish_non_exhaustive()
    }
}

/// Opaque read-only preview input; the client receives only its display view.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectRelocationDraft {
    preview: ProjectRelocationPreview,
    before: ProjectRegistration,
    conversations: Vec<String>,
    plan: WorkspaceRebindPlan,
}
impl fmt::Debug for ProjectRelocationDraft {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProjectRelocationDraft")
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectRelocationOperation {
    command: String,
    status: ProjectRelocationStatus,
    draft: ProjectRelocationDraft,
    after: ProjectRegistration,
}
impl fmt::Debug for ProjectRelocationOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProjectRelocationOperation")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// Keep this owner alive through finalize/cancel. Direction is bound to the
/// original operation so an undo guard cannot finalize an applied catalog.
pub struct ProjectRelocationGuard {
    guard: WorkspaceRebindGuard,
    undo: Option<bool>,
    published: bool,
}
impl fmt::Debug for ProjectRelocationGuard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProjectRelocationGuard")
            .finish_non_exhaustive()
    }
}

impl ProjectRelocationCandidate {
    /// Read-only eligibility before selecting a destination. A missing old
    /// directory and the original private bindings must both be observable.
    pub fn check_eligible(&self) -> Result<(), E> {
        let project = ProjectId::new(&self.before.project_id).map_err(|_| E::CorruptStore)?;
        WorkspaceRebindPlan::check_eligible(
            &project,
            &self.before.workspace,
            &self.before.private_state,
            &self.conversations,
        )
        .map_err(rebind_error)?;
        ensure_inactive(&self.before, &self.conversations)
    }

    pub fn preview(&self, new_workspace: &Path) -> Result<ProjectRelocationDraft, E> {
        let project = ProjectId::new(&self.before.project_id).map_err(|_| E::CorruptStore)?;
        let plan = WorkspaceRebindPlan::preview(
            project,
            &self.before.workspace,
            new_workspace,
            &self.before.private_state,
            &self.conversations,
        )
        .map_err(rebind_error)?;
        ensure_inactive(&self.before, &self.conversations)?;
        Ok(ProjectRelocationDraft {
            preview: ProjectRelocationPreview {
                token: fresh_id("relocation-")?,
                project_id: self.before.project_id.clone(),
                old_workspace: self.before.workspace.clone(),
                new_workspace: plan.new_workspace().into(),
                private_state: self.before.private_state.clone(),
                backup_directory: plan.backup_directory().into(),
                conversation_count: self.conversations.len() + 1,
            },
            before: self.before.clone(),
            conversations: self.conversations.clone(),
            plan,
        })
    }
}
impl ProjectRelocationDraft {
    pub fn view(&self) -> &ProjectRelocationPreview {
        &self.preview
    }
    fn validate(&self) -> Result<(), E> {
        valid_id(&self.preview.token).map_err(|_| E::CorruptStore)?;
        valid_id(&self.before.project_id).map_err(|_| E::CorruptStore)?;
        let ids = conversation_set(&self.conversations)?;
        if ids.len() != self.conversations.len()
            || self.preview.project_id != self.before.project_id
            || self.plan.project().as_str() != self.before.project_id
            || self.preview.old_workspace != self.before.workspace
            || self.plan.old_workspace() != self.before.workspace
            || self.preview.private_state != self.before.private_state
            || self.plan.private_directory() != self.before.private_state
            || self.plan.new_workspace() != self.preview.new_workspace
            || self.plan.backup_directory() != self.preview.backup_directory
            || self.preview.conversation_count != self.conversations.len() + 1
            || self.plan.conversation_count() != self.conversations.len()
        {
            return Err(E::CorruptStore);
        }
        Ok(())
    }
}
impl ProjectRelocationOperation {
    pub fn view(&self) -> ProjectRelocationView {
        ProjectRelocationView {
            command_id: self.command.clone(),
            status: self.status,
            preview: self.draft.preview.clone(),
            project: if self.status == ProjectRelocationStatus::Completed {
                self.after.clone()
            } else {
                self.draft.before.clone()
            },
        }
    }
    pub fn status(&self) -> ProjectRelocationStatus {
        self.status
    }
    /// Lock only. The registry rereads the durable command/direction while this
    /// owner is held before permitting either publication or undo.
    pub fn lock_bindings(&self) -> Result<ProjectRelocationGuard, E> {
        let guard = self.draft.plan.lock(&self.command).map_err(rebind_error)?;
        Ok(ProjectRelocationGuard {
            guard,
            undo: None,
            published: false,
        })
    }
    fn validate(&self) -> Result<(), E> {
        valid_id(&self.command).map_err(|_| E::CorruptStore)?;
        self.draft.validate()?;
        let mut expected = self.draft.before.clone();
        expected.workspace = self.draft.preview.new_workspace.clone();
        if self.after != expected {
            return Err(E::CorruptStore);
        }
        Ok(())
    }
}

impl ProjectRelocationGuard {
    /// Use outside the catalog mutex after authorize_relocation_publication.
    pub fn commit_bindings(&mut self) -> Result<(), E> {
        if self.undo != Some(false) {
            return Err(E::InvalidTransition);
        }
        if !self.published {
            self.guard.commit().map_err(rebind_error)?;
            self.published = true;
        }
        Ok(())
    }
    /// Use after begin_relocation_undo authorized direction under this owner.
    pub fn undo_bindings(&mut self) -> Result<(), E> {
        if self.undo != Some(true) {
            return Err(E::InvalidTransition);
        }
        if !self.published {
            self.guard.undo().map_err(rebind_error)?;
            self.published = true;
        }
        Ok(())
    }
}

impl ProjectRegistry {
    pub fn ensure_project_openable(&self, project: &str) -> Result<(), E> {
        self.project(project)?;
        reject_pending_project(&self.connection, project)
    }
    pub fn relocation_candidate(&self, project: &str) -> Result<ProjectRelocationCandidate, E> {
        self.ensure_project_openable(project)?;
        Ok(ProjectRelocationCandidate {
            before: self.project(project)?,
            conversations: conversation_ids(&self.connection, project)?,
        })
    }
    pub fn save_relocation_preview(
        &mut self,
        draft: ProjectRelocationDraft,
    ) -> Result<ProjectRelocationPreview, E> {
        draft.validate()?;
        let private_root = self.private_root().to_owned();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        validate_catalog(&tx, &draft.before, &draft.conversations)?;
        reject_pending_project(&tx, &draft.before.project_id)?;
        reject_destination(
            &tx,
            &draft.preview.new_workspace,
            &draft.before.project_id,
            &private_root,
        )?;
        tx.execute(
            "INSERT INTO project_relocation_previews(token,project,record) VALUES(?1,?2,?3)",
            params![
                draft.preview.token,
                draft.before.project_id,
                encode(&draft)?
            ],
        )?;
        tx.commit()?;
        Ok(draft.preview)
    }
    /// Persist confirmation before any host binding changes. Retrying the same
    /// command/token returns its original intent/result, not another operation.
    pub fn prepare_relocation(
        &mut self,
        project: &str,
        command: &str,
        token: &str,
    ) -> Result<ProjectRelocationOperation, E> {
        valid_id(project)?;
        valid_id(command)?;
        valid_id(token)?;
        let private_root = self.private_root().to_owned();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(saved) = load_operation(&tx, command)? {
            if saved.draft.before.project_id != project || saved.draft.preview.token != token {
                return Err(E::IdempotencyConflict);
            }
            return Ok(saved);
        }
        reject_other_command(&tx, command)?;
        let (registered, text): (String, String) = tx
            .query_row(
                "SELECT project,record FROM project_relocation_previews WHERE token=?1",
                [token],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(E::NotFound)?;
        let draft: ProjectRelocationDraft = decode(&text)?;
        draft.validate()?;
        if registered != project || draft.before.project_id != project {
            return Err(E::Forbidden);
        }
        validate_catalog(&tx, &draft.before, &draft.conversations)?;
        reject_pending_project(&tx, project)?;
        reject_destination(&tx, &draft.preview.new_workspace, project, &private_root)?;
        let mut after = draft.before.clone();
        after.workspace = draft.preview.new_workspace.clone();
        let operation = ProjectRelocationOperation {
            command: command.into(),
            status: ProjectRelocationStatus::Prepared,
            draft,
            after,
        };
        tx.execute("INSERT INTO project_relocations(command,project,token,destination,phase,record) VALUES(?1,?2,?3,?4,?5,?6)",
            params![command, project, token, operation.after.workspace.to_str().ok_or(E::InvalidInput)?, operation.status.name(), encode(&operation)?])?;
        tx.commit()?;
        Ok(operation)
    }
    pub fn pending_relocation(&self, project: &str) -> Result<Option<ProjectRelocationView>, E> {
        self.project(project)?;
        let command: Option<String> = self.connection.query_row(
            "SELECT command FROM project_relocations WHERE project=?1 AND phase IN ('prepared','rolling_back')", [project], |row| row.get(0),
        ).optional()?;
        command
            .map(|command| {
                load_operation(&self.connection, &command)?
                    .ok_or(E::CorruptStore)
                    .map(|operation| operation.view())
            })
            .transpose()
    }
    pub fn relocation(&self, project: &str, command: &str) -> Result<ProjectRelocationView, E> {
        self.relocation_operation(project, command)
            .map(|operation| operation.view())
    }
    /// Read the original opaque operation for an explicit retry or undo. This
    /// neither changes its direction nor permits binding publication.
    pub fn relocation_operation(
        &self,
        project: &str,
        command: &str,
    ) -> Result<ProjectRelocationOperation, E> {
        valid_id(project)?;
        valid_id(command)?;
        let operation = load_operation(&self.connection, command)?.ok_or(E::NotFound)?;
        if operation.draft.before.project_id != project {
            return Err(E::Forbidden);
        }
        Ok(operation)
    }
    pub fn authorize_relocation_publication(
        &mut self,
        operation: &ProjectRelocationOperation,
        guard: &mut ProjectRelocationGuard,
    ) -> Result<(), E> {
        verify_owner(operation, guard)?;
        ensure_inactive(&operation.draft.before, &operation.draft.conversations)?;
        let private_root = self.private_root().to_owned();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let saved = load_operation(&tx, &operation.command)?.ok_or(E::NotFound)?;
        same_operation(operation, &saved)?;
        if saved.status != ProjectRelocationStatus::Prepared {
            return Err(E::InvalidTransition);
        }
        validate_catalog(&tx, &saved.draft.before, &saved.draft.conversations)?;
        reject_destination(
            &tx,
            &saved.after.workspace,
            &saved.after.project_id,
            &private_root,
        )?;
        tx.commit()?;
        // Every direction-changing API requires this persistent host owner;
        // the decision remains current after releasing the catalog mutex.
        guard.undo = Some(false);
        guard.published = false;
        Ok(())
    }

    pub fn finalize_relocation(
        &mut self,
        operation: &ProjectRelocationOperation,
        guard: &ProjectRelocationGuard,
    ) -> Result<ProjectRelocationView, E> {
        verify_guard(operation, guard, false)?;
        ensure_inactive(&operation.draft.before, &operation.draft.conversations)?;
        let private_root = self.private_root().to_owned();
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut saved = load_operation(&tx, &operation.command)?.ok_or(E::NotFound)?;
        same_operation(operation, &saved)?;
        if saved.status == ProjectRelocationStatus::Completed {
            return Ok(saved.view());
        }
        if saved.status != ProjectRelocationStatus::Prepared {
            return Err(E::InvalidTransition);
        }
        validate_catalog(&tx, &saved.draft.before, &saved.draft.conversations)?;
        reject_destination(
            &tx,
            &saved.after.workspace,
            &saved.after.project_id,
            &private_root,
        )?;
        tx.execute(
            "UPDATE project_catalog SET workspace=?1,record=?2 WHERE id=?3",
            params![
                saved.after.workspace.to_str().ok_or(E::InvalidInput)?,
                encode(&saved.after)?,
                saved.after.project_id
            ],
        )?;
        saved.status = ProjectRelocationStatus::Completed;
        save_operation(&tx, &saved)?;
        // An error from COMMIT can follow a durable commit. Read the original
        // operation before deciding what is still pending; never undo blindly.
        if let Err(error) = tx.commit() {
            if let Some(recorded) = load_operation(&self.connection, &saved.command)?
                && recorded.status == ProjectRelocationStatus::Completed
            {
                same_operation(&saved, &recorded)?;
                return Ok(recorded.view());
            }
            return Err(error.into());
        }
        Ok(saved.view())
    }
    /// An explicit rollback first changes the durable direction. A stale
    /// confirmed retry can no longer finalize while bindings are being undone.
    pub fn begin_relocation_undo(
        &mut self,
        project: &str,
        command: &str,
        guard: &mut ProjectRelocationGuard,
    ) -> Result<ProjectRelocationOperation, E> {
        valid_id(project)?;
        valid_id(command)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut saved = load_operation(&tx, command)?.ok_or(E::NotFound)?;
        verify_owner(&saved, guard)?;
        if saved.draft.before.project_id != project {
            return Err(E::Forbidden);
        }
        if saved.status == ProjectRelocationStatus::Completed {
            return Err(E::InvalidTransition);
        }
        if saved.status == ProjectRelocationStatus::Prepared {
            validate_catalog(&tx, &saved.draft.before, &saved.draft.conversations)?;
            saved.status = ProjectRelocationStatus::RollingBack;
            save_operation(&tx, &saved)?;
        }
        tx.commit()?;
        if saved.status == ProjectRelocationStatus::RollingBack {
            guard.undo = Some(true);
            guard.published = false;
        }
        Ok(saved)
    }
    pub fn cancel_relocation(
        &mut self,
        operation: &ProjectRelocationOperation,
        guard: &ProjectRelocationGuard,
    ) -> Result<ProjectRelocationView, E> {
        verify_guard(operation, guard, true)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut saved = load_operation(&tx, &operation.command)?.ok_or(E::NotFound)?;
        same_operation(operation, &saved)?;
        if saved.status == ProjectRelocationStatus::RolledBack {
            return Ok(saved.view());
        }
        if saved.status != ProjectRelocationStatus::RollingBack {
            return Err(E::InvalidTransition);
        }
        validate_catalog(&tx, &saved.draft.before, &saved.draft.conversations)?;
        saved.status = ProjectRelocationStatus::RolledBack;
        save_operation(&tx, &saved)?;
        tx.commit()?;
        Ok(saved.view())
    }
}

fn same_operation(
    left: &ProjectRelocationOperation,
    right: &ProjectRelocationOperation,
) -> Result<(), E> {
    if left.command != right.command
        || left.draft.preview != right.draft.preview
        || left.draft.before != right.draft.before
        || left.draft.conversations != right.draft.conversations
        || left.draft.plan != right.draft.plan
        || left.after != right.after
    {
        Err(E::IdempotencyConflict)
    } else {
        Ok(())
    }
}
fn verify_guard(
    operation: &ProjectRelocationOperation,
    guard: &ProjectRelocationGuard,
    undo: bool,
) -> Result<(), E> {
    verify_owner(operation, guard)?;
    if guard.undo != Some(undo) || !guard.published {
        return Err(E::InvalidTransition);
    }
    Ok(())
}
fn verify_owner(
    operation: &ProjectRelocationOperation,
    guard: &ProjectRelocationGuard,
) -> Result<(), E> {
    operation.validate()?;
    if guard.guard.plan() != &operation.draft.plan
        || guard.guard.operation_id() != operation.command
    {
        return Err(E::IdempotencyConflict);
    }
    Ok(())
}
fn validate_catalog(
    connection: &Connection,
    before: &ProjectRegistration,
    conversations: &[String],
) -> Result<(), E> {
    let (workspace, record): (String, String) = connection
        .query_row(
            "SELECT workspace,record FROM project_catalog WHERE id=?1",
            [&before.project_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or(E::NotFound)?;
    let stored: ProjectRegistration = decode(&record)?;
    if stored.workspace != Path::new(&workspace) || stored.project_id != before.project_id {
        return Err(E::CorruptStore);
    }
    if &stored != before || conversation_ids(connection, &before.project_id)? != conversations {
        return Err(E::ProjectRelocationPreviewChanged);
    }
    Ok(())
}
fn conversation_ids(connection: &Connection, project: &str) -> Result<Vec<String>, E> {
    let mut query = connection
        .prepare("SELECT id FROM project_conversations WHERE project=?1 AND id<>?2 ORDER BY id")?;
    let ids = query
        .query_map(params![project, DEFAULT_CONVERSATION], |row| {
            row.get::<_, String>(0)
        })?
        .collect::<Result<Vec<_>, _>>()?;
    conversation_set(&ids)?;
    Ok(ids)
}
fn conversation_set(ids: &[String]) -> Result<BTreeSet<&str>, E> {
    let mut set = BTreeSet::new();
    for id in ids {
        if id == DEFAULT_CONVERSATION
            || id.is_empty()
            || id.len() > 128
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            || !set.insert(id.as_str())
        {
            return Err(E::CorruptStore);
        }
    }
    Ok(set)
}
pub(crate) fn reject_pending_project(connection: &Connection, project: &str) -> Result<(), E> {
    let pending: bool = connection.query_row("SELECT EXISTS(SELECT 1 FROM project_relocations WHERE project=?1 AND phase IN ('prepared','rolling_back'))", [project], |row| row.get(0))?;
    if pending {
        Err(E::ProjectRelocationPending)
    } else {
        Ok(())
    }
}
pub(crate) fn reserved_destination(connection: &Connection, workspace: &Path) -> Result<bool, E> {
    let mut query = connection.prepare(
        "SELECT destination FROM project_relocations WHERE phase IN ('prepared','rolling_back')",
    )?;
    for row in query.query_map([], |row| row.get::<_, String>(0))? {
        if same_path(Path::new(&row?), workspace) {
            return Ok(true);
        }
    }
    Ok(false)
}
fn reject_destination(
    connection: &Connection,
    workspace: &Path,
    project: &str,
    private_root: &Path,
) -> Result<(), E> {
    if overlaps_private(workspace, private_root)? {
        return Err(E::MaterialPathForbidden);
    }
    let mut private_query = connection.prepare("SELECT record FROM project_catalog")?;
    for row in private_query.query_map([], |row| row.get::<_, String>(0))? {
        let registered: ProjectRegistration = decode(&row?)?;
        if overlaps_private(workspace, &registered.private_state)? {
            return Err(E::MaterialPathForbidden);
        }
    }
    let mut query = connection.prepare("SELECT id,workspace FROM project_catalog UNION ALL SELECT project,destination FROM project_relocations WHERE phase IN ('prepared','rolling_back')")?;
    for row in query.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })? {
        let (id, path) = row?;
        if id != project && same_path(Path::new(&path), workspace) {
            return Err(E::ProjectWorkspaceConflict);
        }
    }
    let mut query = connection.prepare("SELECT workspace,record FROM registry_intents")?;
    for row in query.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })? {
        let (path, record) = row?;
        if same_path(Path::new(&path), workspace) {
            let value: Value = decode(&record)?;
            if value["project"]["project_id"] != project {
                return Err(E::ProjectWorkspaceConflict);
            }
        }
    }
    Ok(())
}
fn same_path(left: &Path, right: &Path) -> bool {
    comparison_path(left) == comparison_path(right)
}
fn comparison_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let upper = path.as_os_str().to_string_lossy().to_uppercase();
        // Canonical paths use verbatim prefixes. Compare the corresponding
        // drive/UNC spelling too, including absent registered private leaves.
        if let Some(rest) = upper.strip_prefix("\\\\?\\UNC\\") {
            PathBuf::from(format!("\\\\{rest}"))
        } else if let Some(rest) = upper.strip_prefix("\\\\?\\")
            && rest.as_bytes().get(1) == Some(&b':')
        {
            PathBuf::from(rest)
        } else {
            PathBuf::from(upper)
        }
    }
    #[cfg(not(windows))]
    {
        path.into()
    }
}
fn overlaps_private(workspace: &Path, private: &Path) -> Result<bool, E> {
    fn overlap(left: &Path, right: &Path) -> bool {
        let (left, right) = (comparison_path(left), comparison_path(right));
        left.starts_with(&right) || right.starts_with(&left)
    }
    if overlap(workspace, private) {
        return Ok(true);
    }
    match fs::canonicalize(private) {
        Ok(private) => Ok(overlap(workspace, &private)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(E::Storage),
    }
}
pub(crate) fn reject_relocation_command(connection: &Connection, command: &str) -> Result<(), E> {
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM project_relocations WHERE command=?1)",
        [command],
        |row| row.get(0),
    )?;
    if exists {
        Err(E::IdempotencyConflict)
    } else {
        Ok(())
    }
}
fn reject_other_command(connection: &Connection, command: &str) -> Result<(), E> {
    let exists: bool = connection.query_row("SELECT EXISTS(SELECT 1 FROM registry_commands WHERE id=?1) OR EXISTS(SELECT 1 FROM registry_operations WHERE id=?1)", [command], |row| row.get(0))?;
    if exists {
        Err(E::IdempotencyConflict)
    } else {
        Ok(())
    }
}
fn load_operation(
    connection: &Connection,
    command: &str,
) -> Result<Option<ProjectRelocationOperation>, E> {
    let row: Option<(String, String, String, String, String)> = connection.query_row(
        "SELECT project,token,destination,phase,record FROM project_relocations WHERE command=?1", [command],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
    ).optional()?;
    row.map(|(project, token, destination, phase, record)| {
        let operation: ProjectRelocationOperation = decode(&record)?;
        operation.validate()?;
        if operation.command != command
            || operation.draft.before.project_id != project
            || operation.draft.preview.token != token
            || operation.after.workspace != Path::new(&destination)
            || operation.status.name() != phase
        {
            return Err(E::CorruptStore);
        }
        Ok(operation)
    })
    .transpose()
}
fn save_operation(
    connection: &Connection,
    operation: &ProjectRelocationOperation,
) -> Result<(), E> {
    connection.execute(
        "UPDATE project_relocations SET phase=?1,record=?2 WHERE command=?3",
        params![
            operation.status.name(),
            encode(operation)?,
            operation.command
        ],
    )?;
    Ok(())
}

fn ensure_inactive(registration: &ProjectRegistration, conversations: &[String]) -> Result<(), E> {
    conversation_set(conversations)?;
    let project = ProjectId::new(&registration.project_id).map_err(|_| E::CorruptStore)?;
    for id in std::iter::once(DEFAULT_CONVERSATION).chain(conversations.iter().map(String::as_str))
    {
        let directory = if id == DEFAULT_CONVERSATION {
            registration.private_state.clone()
        } else {
            registration.private_state.join("conversations").join(id)
        };
        let conversation = read_private_database(&directory, "collaboration.sqlite")?;
        let conversation_tx = conversation
            .as_ref()
            .map(|db| db.unchecked_transaction())
            .transpose()?;
        let sources = conversation_tx
            .as_ref()
            .map(|tx| check_conversation_inactive(tx, &registration.project_id))
            .transpose()?
            .unwrap_or_default();
        if let Some(db) = read_private_database(&directory, "lab.sqlite")? {
            let tx = db.unchecked_transaction()?;
            let activity =
                prismlab_application::read_project_activity(&tx, &project).map_err(app_error)?;
            if !activity.unresolved_sessions.is_empty()
                || activity.pending_inputs
                || activity.tasks.iter().any(|view| {
                    let task = &view.task;
                    task.runs().iter().any(|run| run.is_live())
                        || !matches!(task.status(), TaskStatus::Completed | TaskStatus::Cancelled)
                            && (!task.submissions().is_empty()
                                || !task.reviews().is_empty()
                                || task.runs().iter().any(|run| {
                                    run.started
                                        || run.delivered
                                        || run.exit.is_some()
                                        || !run.adopted_revisions.is_empty()
                                }))
                })
            {
                return Err(E::ProjectNotInactive);
            }
            let tasks = activity
                .tasks
                .iter()
                .map(|view| (view.task.id().as_str(), &view.task))
                .collect::<BTreeMap<_, _>>();
            let mut queued = activity
                .queued_messages
                .into_iter()
                .map(|record| (record.id, record))
                .collect::<BTreeMap<_, _>>();
            for source in &sources {
                if !queued.contains_key(source) {
                    queued.insert(
                        *source,
                        prismlab_application::read_project_outbound(&tx, &project, *source)
                            .map_err(app_error)?,
                    );
                }
            }
            for record in queued.values() {
                let task = tasks
                    .get(record.message.task.as_str())
                    .ok_or(E::CorruptStore)?;
                if !task
                    .runs()
                    .iter()
                    .any(|run| run.id.as_str() == record.message.run)
                {
                    return Err(E::CorruptStore);
                }
                let submitted = task.submissions().iter().any(|submission| {
                    submission.run_id.as_str() == record.message.run
                        && submission.revision == task.current_revision().number
                });
                let failed = matches!(&record.message.command,
                    prismlab_application::Command::RecordFact(fact) if matches!(&fact.kind, prismlab_application::FactKind::Exited(prismlab_application::Exit::Failed)))
                    && conversation_tx
                        .as_ref()
                        .map(|connection| {
                            crate::turn_errors::failure_reported(
                                connection,
                                &record.message.task,
                                &record.message.run,
                            )
                        })
                        .transpose()?
                        .unwrap_or(false);
                if crate::wake::progress_feedback(&record.message, submitted, failed).is_none() {
                    return Err(E::ProjectNotInactive);
                }
            }
            tx.commit()?;
            db.verify_paths()?;
        } else if !sources.is_empty() {
            return Err(E::CorruptStore);
        }
        if let Some(tx) = conversation_tx {
            tx.commit()?;
        }
        if let Some(db) = conversation.as_ref() {
            db.verify_paths()?;
        }
    }
    Ok(())
}

/// Project/activity projections only; profiles, credentials and native
/// session bodies are not decoded to decide whether a folder can be rebound.
fn check_conversation_inactive(connection: &Connection, project: &str) -> Result<Vec<u64>, E> {
    let version: u32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if !(1..=15).contains(&version) {
        return Err(E::CorruptStore);
    }
    let (stored, state_project): (String, String) = connection
        .query_row(
            "SELECT project,json_extract(state,'$.project_id') FROM lab_state WHERE singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| E::CorruptStore)?;
    if stored != project || state_project != project {
        return Err(E::Forbidden);
    }
    // Required collections fail closed when malformed; optional collections
    // missing in an older record preserve their original empty meaning.
    for (field, required, kind) in [
        ("questions", true, "object"),
        ("approvals", true, "object"),
        ("summary_reports", false, "object"),
        ("worker_resumes", false, "object"),
        ("session_resume_retries", false, "object"),
        ("executor_retries", false, "object"),
        ("restarts", false, "object"),
        ("input_redeliveries", false, "array"),
    ] {
        let actual: Option<String> = connection.query_row(
            "SELECT json_type(state,?1) FROM lab_state WHERE singleton=1",
            [format!("$.{field}")],
            |row| row.get(0),
        )?;
        if required && actual.is_none() || actual.as_deref().is_some_and(|actual| actual != kind) {
            return Err(E::CorruptStore);
        }
    }
    let pending: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM turns WHERE active=1)
          OR EXISTS(SELECT 1 FROM messages m WHERE recipient IS NOT NULL AND
            (delivery IN ('writing','accepted','reconcile') OR delivery='queued' AND NOT
              (json_extract(m.record,'$.author')='lab' AND json_extract(m.record,'$.kind')='status'
                AND (json_extract(m.record,'$.source_outbox') IS NOT NULL OR instr(m.id,?1)=1))))
          OR EXISTS(SELECT 1 FROM lab_commands c LEFT JOIN messages m ON m.id=c.id WHERE json_extract(c.request,'$[1][0]') IN ('send','answer') AND m.id IS NULL)
          OR EXISTS(SELECT 1 FROM lab_state s WHERE s.singleton=1 AND json_type(s.state,'$.pending_handoff') NOT IN ('null'))
          OR EXISTS(SELECT 1 FROM lab_state s,json_each(s.state,'$.questions') q WHERE s.singleton=1 AND json_extract(q.value,'$.answer') IS NULL AND json_extract(q.value,'$.closed_reason') IS NULL)
          OR EXISTS(SELECT 1 FROM lab_state s,json_each(s.state,'$.summary_reports') r WHERE s.singleton=1 AND json_extract(r.value,'$.status') IN ('pending','awaiting_result'))
          OR EXISTS(SELECT 1 FROM lab_state s,json_each(s.state,'$.worker_resumes') r WHERE s.singleton=1)
          OR EXISTS(SELECT 1 FROM lab_state s,json_each(s.state,'$.session_resume_retries') r WHERE s.singleton=1)
          OR EXISTS(SELECT 1 FROM lab_state s,json_each(s.state,'$.executor_retries') r WHERE s.singleton=1)
          OR EXISTS(SELECT 1 FROM lab_state s,json_each(s.state,'$.input_redeliveries') r WHERE s.singleton=1)
          OR EXISTS(SELECT 1 FROM lab_state s,json_each(s.state,'$.restarts') r WHERE s.singleton=1 AND json_extract(r.value,'$.state') IN ('scheduled','restarting','reconciliation_required'))",
        [crate::turn_errors::RETRY_WAIT_PREFIX], |row| row.get(0),
    )?;
    if pending {
        return Err(E::ProjectNotInactive);
    }
    let mut query = connection.prepare(
        "SELECT json_object('id',a.key,'task_id',json_extract(a.value,'$.task_id'),
           'instance_id',json_extract(a.value,'$.instance_id'),'kind',json_extract(a.value,'$.kind'),'summary','',
           'decision',json_extract(a.value,'$.decision'),
           'payload',json_object('automatic',json_extract(a.value,'$.payload.automatic'),
             'fine_auto_pending',json_extract(a.value,'$.payload.fine_auto_pending'),
             'response_delivery',json_extract(a.value,'$.payload.response_delivery'),
             'resolved',json_extract(a.value,'$.payload.resolved'),'invalidated',json_extract(a.value,'$.payload.invalidated')))
         FROM lab_state s,json_each(s.state,'$.approvals') a WHERE s.singleton=1"
    )?;
    for row in query.query_map([], |row| row.get::<_, String>(0))? {
        // JSON's true/false flags projected by SQLite are 1/0, restore the
        // original boolean meaning before the shared pending predicate.
        let mut value: Value = decode(&row?)?;
        for key in ["automatic", "fine_auto_pending", "resolved", "invalidated"] {
            if let Some(number) = value["payload"][key].as_u64() {
                value["payload"][key] = Value::Bool(number == 1);
            }
        }
        if let Some(number) = value["decision"].as_u64() {
            value["decision"] = Value::Bool(number == 1);
        }
        let approval: Approval = serde_json::from_value(value).map_err(|_| E::CorruptStore)?;
        if approval_requires_user(&approval) {
            return Err(E::ProjectNotInactive);
        }
    }
    let mut query = connection.prepare("SELECT json_extract(record,'$.source_outbox') FROM messages WHERE recipient IS NOT NULL AND delivery='queued' AND json_extract(record,'$.source_outbox') IS NOT NULL")?;
    Ok(query
        .query_map([], |row| row.get::<_, u64>(0))?
        .collect::<Result<Vec<_>, _>>()?)
}

pub(crate) fn rebind_error(error: WorkspaceError) -> E {
    match error {
        WorkspaceError::AlreadyOwned => E::AlreadyOwned,
        WorkspaceError::OriginalWorkspaceExists => E::ProjectOriginalWorkspaceExists,
        WorkspaceError::RebindPreviewChanged => E::ProjectRelocationPreviewChanged,
        WorkspaceError::RebindOperationConflict => E::IdempotencyConflict,
        WorkspaceError::RebindBackupIncomplete => E::ProjectRelocationBackupIncomplete,
        WorkspaceError::BindingMismatch | WorkspaceError::DirectoryRoleConflict => {
            E::ProjectWorkspaceConflict
        }
        WorkspaceError::Io(io::ErrorKind::PermissionDenied) => E::WorkspaceUnreadable,
        WorkspaceError::Io(_) => E::Storage,
        WorkspaceError::LinkedMetadata => E::MaterialPathForbidden,
        WorkspaceError::InvalidBinding | WorkspaceError::UnsupportedBinding => E::CorruptStore,
        _ => E::InvalidInput,
    }
}
