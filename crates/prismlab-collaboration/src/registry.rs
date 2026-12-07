use crate::{
    CollaborationError as E, ProjectRegistration, fresh_id,
    store::{decode, encode},
    valid_id, valid_text,
};
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
    backup::{Backup, StepResult},
    params,
};
use serde::{Deserialize, Serialize};
use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectCreationStatus {
    Registered,
    NeedsConfirmation,
}

/// Registration is separate from opening the Project or authorizing any work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectCreation {
    pub command_id: String,
    pub workspace: PathBuf,
    pub status: ProjectCreationStatus,
    pub project: Option<ProjectRegistration>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CreationPhase {
    DirectoryAttempt,
    DirectoryReady,
    Registered,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistrationIntent {
    project: ProjectRegistration,
    creation_command: Option<String>,
    phase: CreationPhase,
}

impl RegistrationIntent {
    fn creation(&self) -> Result<ProjectCreation, E> {
        let registered = self.phase == CreationPhase::Registered;
        Ok(ProjectCreation {
            command_id: self.creation_command.clone().ok_or(E::CorruptStore)?,
            workspace: self.project.workspace.clone(),
            status: if registered {
                ProjectCreationStatus::Registered
            } else {
                ProjectCreationStatus::NeedsConfirmation
            },
            project: registered.then(|| self.project.clone()),
        })
    }
}

/// Global directory catalog only. Opening/scheduling is owned by each Project
/// controller; selecting a catalog record never shuts another controller down.
pub struct ProjectRegistry {
    pub(crate) connection: Connection,
    private_root: PathBuf,
}
impl fmt::Debug for ProjectRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProjectRegistry").finish_non_exhaustive()
    }
}

impl ProjectRegistry {
    pub fn private_root(&self) -> &Path {
        &self.private_root
    }

    /// Diagnoses a failed workspace binding using only an already-existing
    /// catalog. This never creates, migrates or rebinds project state.
    pub fn check_existing_workspace(
        private_root: &Path,
        id: &str,
        workspace: &Path,
    ) -> Result<(), E> {
        valid_id(id)?;
        if !private_root.is_absolute() || !workspace.is_absolute() {
            return Err(E::InvalidInput);
        }
        let path = private_root.join("projects.sqlite");
        match fs::symlink_metadata(&path) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err(E::Storage),
        }
        crate::files::check_database(&path)?;
        let connection = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        connection.busy_timeout(Duration::from_millis(200))?;
        let version: u32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        let identity: u32 =
            connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
        if !(1..=4).contains(&version) || identity != 1347572807 {
            return Err(E::CorruptStore);
        }
        if version >= 4 {
            crate::relocation::reject_pending_project(&connection, id)?;
        }
        let stored = connection
            .query_row(
                "SELECT workspace,record FROM project_catalog WHERE id=?1",
                [id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        if let Some((catalog_path, record)) = stored {
            let record: ProjectRegistration = decode(&record)?;
            if record.project_id != id || record.workspace != Path::new(&catalog_path) {
                return Err(E::CorruptStore);
            }
            let target = fs::canonicalize(workspace).map_err(|_| E::InvalidInput)?;
            if record.workspace != target {
                return Err(E::ProjectWorkspaceConflict);
            }
        }
        Ok(())
    }

    pub fn open(private_root: &Path) -> Result<Self, E> {
        if !private_root.is_absolute() || !private_root.is_dir() {
            return Err(E::InvalidInput);
        }
        let private_root = fs::canonicalize(private_root).map_err(|_| E::Storage)?;
        let path = private_root.join("projects.sqlite");
        crate::files::check_database(&path)?;
        let mut connection = Connection::open(&path)?;
        connection.busy_timeout(Duration::from_millis(200))?;
        connection.pragma_update(None, "foreign_keys", true)?;
        connection.pragma_update(None, "synchronous", "FULL")?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: u32 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        let identity: u32 =
            transaction.pragma_query_value(None, "application_id", |row| row.get(0))?;
        let mut backup_version = None;
        if version == 0 {
            let tables: u64 = transaction.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'", [], |row| row.get(0))?;
            if identity != 0 {
                return Err(E::CorruptStore);
            }
            if tables == 0 {
                transaction.execute_batch("CREATE TABLE project_catalog(id TEXT PRIMARY KEY,workspace TEXT NOT NULL UNIQUE,record TEXT NOT NULL); CREATE TABLE registry_commands(id TEXT PRIMARY KEY,request TEXT NOT NULL,project TEXT NOT NULL REFERENCES project_catalog(id));")?;
            } else {
                let expected: u64=transaction.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('project_catalog','registry_commands')", [], |row|row.get(0))?;
                if tables != 2 || expected != 2 {
                    return Err(E::CorruptStore);
                }
                // Upgrade the initial local candidate catalog only after checking
                // its exact required columns and command references.
                transaction.prepare("SELECT id,workspace,record FROM project_catalog")?;
                let missing:u64=transaction.query_row("SELECT count(*) FROM registry_commands c LEFT JOIN project_catalog p ON p.id=c.project WHERE p.id IS NULL",[],|row|row.get(0))?;
                if missing != 0 {
                    return Err(E::CorruptStore);
                }
                backup_version = Some(0);
            }
        } else if !(1..=4).contains(&version) || identity != 1347572807 {
            return Err(E::CorruptStore);
        } else if version < 4 {
            backup_version = Some(version);
        }
        // Validate both required table shapes before any normal write.
        transaction.prepare("SELECT id,workspace,record FROM project_catalog LIMIT 0")?;
        transaction.prepare("SELECT id,request,project FROM registry_commands LIMIT 0")?;
        if let Some(version) = backup_version {
            // Keep the write reservation while a separate read-only connection
            // copies the committed snapshot, including WAL data, before any DDL.
            backup_registry(&path, version)?;
        }
        if version < 2 {
            // The new journal owns filesystem intent before mkdir, rather than
            // pretending a filesystem operation rolls back with a DB transaction.
            transaction.execute_batch(
                "CREATE TABLE registry_intents(workspace TEXT PRIMARY KEY,record TEXT NOT NULL);
                 CREATE TABLE registry_operations(id TEXT PRIMARY KEY,kind TEXT NOT NULL CHECK(kind IN ('register','create','reconcile')),request TEXT NOT NULL,workspace TEXT NOT NULL REFERENCES registry_intents(workspace));
                 PRAGMA user_version=2; PRAGMA application_id=1347572807;",
            )?;
        }
        transaction.prepare("SELECT workspace,record FROM registry_intents LIMIT 0")?;
        transaction.prepare("SELECT id,kind,request,workspace FROM registry_operations LIMIT 0")?;
        if version < 3 {
            transaction.execute_batch(crate::conversations::REGISTRY_V3)?;
        }
        transaction.prepare("SELECT project,id,name FROM project_conversations LIMIT 0")?;
        transaction
            .prepare("SELECT project,id,request,conversation FROM conversation_commands LIMIT 0")?;
        transaction.prepare("SELECT project,id,source_conversation,material,version,record,snapshot FROM published_materials LIMIT 0")?;
        transaction
            .prepare("SELECT project,id,request,publication FROM publication_commands LIMIT 0")?;
        if version < 4 {
            transaction.execute_batch(crate::relocation::REGISTRY_V4)?;
        }
        transaction
            .prepare("SELECT token,project,record FROM project_relocation_previews LIMIT 0")?;
        transaction.prepare("SELECT command,project,token,destination,phase,record FROM project_relocations LIMIT 0")?;
        transaction.commit()?;
        Ok(Self {
            connection,
            private_root,
        })
    }
    pub fn list(&self) -> Result<Vec<ProjectRegistration>, E> {
        let mut query = self
            .connection
            .prepare("SELECT record FROM project_catalog ORDER BY id")?;
        query
            .query_map([], |row| row.get::<_, String>(0))?
            .map(|row| decode(&row?))
            .collect()
    }
    pub fn project(&self, id: &str) -> Result<ProjectRegistration, E> {
        decode(
            &self
                .connection
                .query_row(
                    "SELECT record FROM project_catalog WHERE id=?1",
                    [id],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
                .ok_or(E::NotFound)?,
        )
    }
    /// Registers the already-open legacy default without changing its private DB
    /// location or assigning it another Project identity.
    pub fn register_existing(&mut self, project: &ProjectRegistration) -> Result<(), E> {
        valid_id(&project.project_id)?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        crate::relocation::reject_pending_project(&transaction, &project.project_id)?;
        if crate::relocation::reserved_destination(&transaction, &project.workspace)? {
            return Err(E::ProjectRelocationPending);
        }
        let existing: Option<String> = transaction
            .query_row(
                "SELECT record FROM project_catalog WHERE id=?1",
                [&project.project_id],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(existing) = existing {
            let existing: ProjectRegistration = decode(&existing)?;
            return if existing.workspace != project.workspace {
                Err(E::ProjectWorkspaceConflict)
            } else if existing.private_state == project.private_state {
                Ok(())
            } else {
                Err(E::IdempotencyConflict)
            };
        }
        transaction.execute(
            "INSERT INTO project_catalog(id,workspace,record) VALUES(?1,?2,?3)",
            params![
                project.project_id,
                project.workspace.to_str().ok_or(E::InvalidInput)?,
                encode(project)?
            ],
        )?;
        transaction.commit()?;
        Ok(())
    }
    pub fn register(
        &mut self,
        id: &str,
        workspace: &Path,
        name: &str,
    ) -> Result<ProjectRegistration, E> {
        valid_id(id)?;
        valid_text(name)?;
        if !workspace.is_absolute() {
            return Err(E::InvalidInput);
        }
        let workspace = fs::canonicalize(workspace).map_err(|_| E::InvalidInput)?;
        if !workspace.is_dir() || overlaps(&workspace, &self.private_root) {
            return Err(E::InvalidInput);
        }
        // A moved/copied known marker must not reserve an unrelated empty
        // Project before the user chooses the original Project's relocation.
        if let Some(binding) = prismlab_host::WorkspaceLease::read_workspace_binding(&workspace)
            .map_err(crate::relocation::rebind_error)?
        {
            let existing = self.project(binding.project().as_str()).map_err(|error| {
                if error == E::NotFound {
                    E::ProjectWorkspaceConflict
                } else {
                    error
                }
            })?;
            if existing.workspace != workspace
                || existing.private_state != binding.private_directory()
                || binding.workspace() != workspace
            {
                return Err(E::ProjectWorkspaceConflict);
            }
        }
        let request = encode(&(workspace.clone(), name))?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        crate::relocation::reject_relocation_command(&transaction, id)?;
        if crate::relocation::reserved_destination(&transaction, &workspace)? {
            return Err(E::ProjectRelocationPending);
        }
        if let Some((old, project)) = transaction
            .query_row(
                "SELECT request,project FROM registry_commands WHERE id=?1",
                [id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
        {
            if old != request {
                return Err(E::IdempotencyConflict);
            }
            let record: String = transaction.query_row(
                "SELECT record FROM project_catalog WHERE id=?1",
                [project],
                |row| row.get(0),
            )?;
            let project: ProjectRegistration = decode(&record)?;
            if project.workspace != workspace {
                return Err(E::ProjectWorkspaceConflict);
            }
            return Ok(project);
        }
        if operation(&transaction, id, "register", &request)?.is_none() {
            if let Some(project) = catalog_workspace(&transaction, &workspace)? {
                transaction.execute(
                    "INSERT INTO registry_commands(id,request,project) VALUES(?1,?2,?3)",
                    params![id, request, project.project_id],
                )?;
                transaction.commit()?;
                return Ok(project);
            }
            if let Some(intent) = load_intent(&transaction, &workspace, &self.private_root)? {
                if intent.phase == CreationPhase::Registered {
                    let stored: String = transaction.query_row(
                        "SELECT record FROM project_catalog WHERE id=?1",
                        [&intent.project.project_id],
                        |row| row.get(0),
                    )?;
                    if decode::<ProjectRegistration>(&stored)?.workspace != workspace {
                        return Err(E::ProjectWorkspaceConflict);
                    }
                }
                // A pending creation requires its own explicit reconciliation,
                // not an accidental fallback from the existing-directory entry.
                if intent.creation_command.is_some() {
                    return Err(E::InvalidTransition);
                }
            } else {
                let intent = RegistrationIntent {
                    project: new_registration(&workspace, name, &self.private_root)?,
                    creation_command: None,
                    phase: CreationPhase::DirectoryReady,
                };
                save_intent(&transaction, &intent)?;
            }
            save_operation(&transaction, id, "register", &request, &workspace)?;
        }
        transaction.commit()?;
        Ok(self.finish_registration(&workspace)?.project)
    }

    /// Creates exactly one new leaf directory. An existing directory is only
    /// adopted after a separate, explicit reconciliation of a saved intent.
    pub fn create(
        &mut self,
        command: &str,
        parent: &Path,
        directory_name: &str,
        name: &str,
    ) -> Result<ProjectCreation, E> {
        valid_id(command)?;
        valid_text(name)?;
        validate_directory_name(directory_name)?;
        let parent = creation_parent(parent)?;
        let workspace = parent.join(directory_name);
        if overlaps(&workspace, &self.private_root) {
            return Err(E::InvalidInput);
        }
        let request = encode(&(parent, directory_name, name))?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        reject_legacy_command(&transaction, command)?;
        if operation(&transaction, command, "create", &request)?.is_none() {
            if target_exists(&workspace)? {
                return Err(E::WorkspaceTargetExists);
            }
            if catalog_workspace(&transaction, &workspace)?.is_some()
                || reserved_target(&transaction, &workspace)?
            {
                return Err(E::InvalidTransition);
            }
            let intent = RegistrationIntent {
                project: new_registration(&workspace, name, &self.private_root)?,
                creation_command: Some(command.into()),
                phase: CreationPhase::DirectoryAttempt,
            };
            save_intent(&transaction, &intent)?;
            save_operation(&transaction, command, "create", &request, &workspace)?;
        }
        transaction.commit()?;
        self.continue_creation(&workspace)
    }

    /// Confirms the exact saved target after an unconfirmed mkdir. The original
    /// creation command and Project identity remain unchanged across retries.
    pub fn reconcile_creation(
        &mut self,
        original_command: &str,
        command: &str,
        expected_workspace: &Path,
        confirm_existing: bool,
    ) -> Result<ProjectCreation, E> {
        valid_id(original_command)?;
        valid_id(command)?;
        if !expected_workspace.is_absolute() {
            return Err(E::InvalidInput);
        }
        let request = encode(&(original_command, expected_workspace, confirm_existing))?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        reject_legacy_command(&transaction, command)?;
        let replay = operation(&transaction, command, "reconcile", &request)?;
        let workspace: String = transaction
            .query_row(
                "SELECT workspace FROM registry_operations WHERE id=?1 AND kind='create'",
                [original_command],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(E::NotFound)?;
        let workspace = PathBuf::from(workspace);
        let mut intent =
            load_intent(&transaction, &workspace, &self.private_root)?.ok_or(E::CorruptStore)?;
        if intent.creation_command.as_deref() != Some(original_command) {
            return Err(E::CorruptStore);
        }
        if replay.is_none() {
            if !confirm_existing {
                return Err(E::InvalidInput);
            }
            // Compare the caller's visible target with the reserved target, not
            // with whichever path a linked leaf might currently lead to.
            let expected = creation_parent(expected_workspace.parent().ok_or(E::InvalidInput)?)?
                .join(expected_workspace.file_name().ok_or(E::InvalidInput)?);
            if expected != workspace {
                return Err(E::InvalidTransition);
            }
            if intent.phase != CreationPhase::Registered {
                check_ready_directory(&workspace)?;
                intent.phase = CreationPhase::DirectoryReady;
                save_intent(&transaction, &intent)?;
            }
            save_operation(&transaction, command, "reconcile", &request, &workspace)?;
        } else if replay.as_deref() != workspace.to_str() {
            return Err(E::CorruptStore);
        }
        transaction.commit()?;
        self.finish_registration(&workspace)?.creation()
    }

    fn continue_creation(&mut self, workspace: &Path) -> Result<ProjectCreation, E> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut intent =
            load_intent(&transaction, workspace, &self.private_root)?.ok_or(E::CorruptStore)?;
        if intent.phase == CreationPhase::DirectoryAttempt {
            // If mkdir succeeded but its outcome was not committed, a directory
            // (even an empty one) is not evidence that this request created it.
            if target_exists(workspace)? {
                return intent.creation();
            }
            match fs::create_dir(workspace) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                    return intent.creation();
                }
                Err(error) => return Err(creation_io(error)),
            }
            intent.phase = CreationPhase::DirectoryReady;
            save_intent(&transaction, &intent)?;
        }
        transaction.commit()?;
        self.finish_registration(workspace)?.creation()
    }

    fn finish_registration(&mut self, workspace: &Path) -> Result<RegistrationIntent, E> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut intent =
            load_intent(&transaction, workspace, &self.private_root)?.ok_or(E::CorruptStore)?;
        if intent.phase == CreationPhase::Registered {
            let stored: String = transaction.query_row(
                "SELECT record FROM project_catalog WHERE id=?1",
                [&intent.project.project_id],
                |row| row.get(0),
            )?;
            if decode::<ProjectRegistration>(&stored)?.workspace != workspace {
                return Err(E::ProjectWorkspaceConflict);
            }
            return Ok(intent);
        }
        if intent.phase != CreationPhase::DirectoryReady {
            return Err(E::InvalidTransition);
        }
        check_ready_directory(workspace)?;
        // The identity was durably reserved before this mkdir. A failed catalog
        // write can therefore reuse the same private directory after restart.
        match fs::create_dir(&intent.project.private_state) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return Err(E::Storage),
        }
        check_ready_directory(&intent.project.private_state)?;
        if let Some(existing) = catalog_workspace(&transaction, workspace)? {
            if existing != intent.project {
                return Err(E::InvalidTransition);
            }
        } else {
            transaction.execute(
                "INSERT INTO project_catalog(id,workspace,record) VALUES(?1,?2,?3)",
                params![
                    intent.project.project_id,
                    workspace.to_str().ok_or(E::InvalidInput)?,
                    encode(&intent.project)?,
                ],
            )?;
        }
        intent.phase = CreationPhase::Registered;
        save_intent(&transaction, &intent)?;
        transaction.commit()?;
        Ok(intent)
    }
}

fn backup_registry(source: &Path, version: u32) -> Result<(), E> {
    for index in 1..=10_000_u32 {
        let mut name = source.file_name().ok_or(E::InvalidInput)?.to_os_string();
        name.push(format!(".schema-v{version}-backup-{index}.sqlite"));
        let path = source.with_file_name(name);
        let reservation = match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(E::Storage),
        };
        let result = (|| {
            let source = Connection::open_with_flags(source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            source.busy_timeout(Duration::from_millis(200))?;
            let mut destination =
                Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            {
                let backup = Backup::new(&source, &mut destination)?;
                loop {
                    match backup.step(128)? {
                        StepResult::Done => break,
                        StepResult::More => {}
                        _ => return Err(E::Storage),
                    }
                }
            }
            destination.pragma_update(None, "journal_mode", "DELETE")?;
            drop(destination);
            reservation.sync_all().map_err(|_| E::Storage)
        })();
        if result.is_err() {
            drop(reservation);
            // Only the unique file reserved by this call; never an existing backup.
            let _ = fs::remove_file(path);
        }
        return result;
    }
    Err(E::Storage)
}

fn overlaps(workspace: &Path, private_root: &Path) -> bool {
    workspace.starts_with(private_root) || private_root.starts_with(workspace)
}

fn creation_parent(parent: &Path) -> Result<PathBuf, E> {
    if !parent.is_absolute() {
        return Err(E::InvalidInput);
    }
    let (parent, metadata) = fs::canonicalize(parent)
        .and_then(|parent| fs::metadata(&parent).map(|metadata| (parent, metadata)))
        .map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => E::WorkspaceParentNotFound,
            io::ErrorKind::NotADirectory => E::WorkspaceParentNotDirectory,
            io::ErrorKind::PermissionDenied => E::WorkspaceUnreadable,
            _ => E::Storage,
        })?;
    if !metadata.is_dir() {
        return Err(E::WorkspaceParentNotDirectory);
    }
    Ok(parent)
}

fn validate_directory_name(name: &str) -> Result<(), E> {
    let base = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_uppercase();
    let reserved = matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        base.strip_prefix(prefix).is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    });
    if name.trim().is_empty()
        || name.encode_utf16().count() > 255
        || name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|ch| ch.is_control() || "<>:\"/\\|?*".contains(ch))
        || reserved
    {
        return Err(E::WorkspaceNameInvalid);
    }
    Ok(())
}

fn creation_io(error: io::Error) -> E {
    match error.kind() {
        io::ErrorKind::NotFound => E::WorkspaceParentNotFound,
        io::ErrorKind::NotADirectory => E::WorkspaceParentNotDirectory,
        io::ErrorKind::PermissionDenied => E::WorkspaceNotWritable,
        _ => E::Storage,
    }
}

fn target_exists(workspace: &Path) -> Result<bool, E> {
    match fs::symlink_metadata(workspace) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            Err(E::WorkspaceUnreadable)
        }
        Err(error) => Err(creation_io(error)),
    }
}

fn check_ready_directory(path: &Path) -> Result<(), E> {
    let metadata = fs::symlink_metadata(path).map_err(|_| E::InvalidTransition)?;
    #[cfg(windows)]
    let linked = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x0000_0400 != 0
    };
    #[cfg(not(windows))]
    let linked = metadata.file_type().is_symlink();
    if !metadata.is_dir() || linked || fs::canonicalize(path).map_err(|_| E::Storage)? != path {
        return Err(E::InvalidTransition);
    }
    Ok(())
}

fn new_registration(
    workspace: &Path,
    name: &str,
    private_root: &Path,
) -> Result<ProjectRegistration, E> {
    let project_id = fresh_id("project-")?;
    Ok(ProjectRegistration {
        private_state: private_root.join(&project_id),
        project_id,
        name: name.into(),
        workspace: workspace.into(),
    })
}

fn catalog_workspace(
    connection: &Connection,
    workspace: &Path,
) -> Result<Option<ProjectRegistration>, E> {
    connection
        .query_row(
            "SELECT record FROM project_catalog WHERE workspace=?1",
            [workspace.to_str().ok_or(E::InvalidInput)?],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .map(|value| decode(&value))
        .transpose()
}

fn load_intent(
    connection: &Connection,
    workspace: &Path,
    root: &Path,
) -> Result<Option<RegistrationIntent>, E> {
    let stored: Option<String> = connection
        .query_row(
            "SELECT record FROM registry_intents WHERE workspace=?1",
            [workspace.to_str().ok_or(E::InvalidInput)?],
            |row| row.get(0),
        )
        .optional()?;
    let Some(stored) = stored else {
        return Ok(None);
    };
    let intent: RegistrationIntent = decode(&stored)?;
    if intent.project.workspace != workspace
        || intent.project.private_state != root.join(&intent.project.project_id)
        || intent.project.private_state.parent() != Some(root)
        || overlaps(workspace, root)
    {
        return Err(E::CorruptStore);
    }
    Ok(Some(intent))
}

fn reserved_target(connection: &Connection, workspace: &Path) -> Result<bool, E> {
    if crate::relocation::reserved_destination(connection, workspace)? {
        return Ok(true);
    }
    let workspace = workspace.to_str().ok_or(E::InvalidInput)?;
    // The parent was canonicalized, but a not-yet-created Windows leaf has no
    // canonical spelling. Do not reserve a second identity for case aliases.
    #[cfg(windows)]
    {
        let key = workspace.to_uppercase();
        let mut query = connection.prepare("SELECT workspace FROM registry_intents")?;
        for existing in query.query_map([], |row| row.get::<_, String>(0))? {
            if existing?.to_uppercase() == key {
                return Ok(true);
            }
        }
        Ok(false)
    }
    #[cfg(not(windows))]
    {
        Ok(connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM registry_intents WHERE workspace=?1)",
            [workspace],
            |row| row.get(0),
        )?)
    }
}

fn save_intent(transaction: &Transaction<'_>, intent: &RegistrationIntent) -> Result<(), E> {
    transaction.execute(
        "INSERT INTO registry_intents(workspace,record) VALUES(?1,?2) ON CONFLICT(workspace) DO UPDATE SET record=excluded.record",
        params![intent.project.workspace.to_str().ok_or(E::InvalidInput)?, encode(intent)?],
    )?;
    Ok(())
}

fn reject_legacy_command(connection: &Connection, id: &str) -> Result<(), E> {
    crate::relocation::reject_relocation_command(connection, id)?;
    let exists: bool = connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM registry_commands WHERE id=?1)",
        [id],
        |row| row.get(0),
    )?;
    if exists {
        Err(E::IdempotencyConflict)
    } else {
        Ok(())
    }
}

fn operation(
    connection: &Connection,
    id: &str,
    kind: &str,
    request: &str,
) -> Result<Option<String>, E> {
    crate::relocation::reject_relocation_command(connection, id)?;
    let old: Option<(String, String, String)> = connection
        .query_row(
            "SELECT kind,request,workspace FROM registry_operations WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    match old {
        Some((old_kind, old_request, workspace)) if old_kind == kind && old_request == request => {
            Ok(Some(workspace))
        }
        Some(_) => Err(E::IdempotencyConflict),
        None => Ok(None),
    }
}

fn save_operation(
    transaction: &Transaction<'_>,
    id: &str,
    kind: &str,
    request: &str,
    workspace: &Path,
) -> Result<(), E> {
    transaction.execute(
        "INSERT INTO registry_operations(id,kind,request,workspace) VALUES(?1,?2,?3,?4)",
        params![
            id,
            kind,
            request,
            workspace.to_str().ok_or(E::InvalidInput)?
        ],
    )?;
    Ok(())
}
