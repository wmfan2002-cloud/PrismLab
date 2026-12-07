use std::{
    error::Error,
    fmt,
    path::{Path, PathBuf},
    time::Duration,
};

use prismlab_domain::{IdentityError, ProjectId, Task, TaskError, TaskId};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    AttemptRecord, AuditRecord, Command, CommandRequest, CommandResult, DeliveryClaim,
    DeliveryState, Fact, FactDisposition, InboxRecord, OutboundMessage, OutboxRecord, Principal,
    WriteReceipt, records,
};

const APPLICATION_ID: i64 = 0x50524c42;
const SCHEMA_VERSION: i64 = 12;

mod customization;
mod execution_policy;
mod feedback;
mod fine_rules;
mod handoff;
mod material_pages;
mod materials;
mod migration;
mod pages;
pub(crate) mod read_only;
mod sessions;

/// Stable categories: SQL, paths, credentials and user text are never included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplicationError {
    InvalidInput,
    Forbidden,
    PolicyDenied,
    ProjectMismatch,
    BindingMismatch,
    NotFound,
    VersionConflict,
    IdempotencyConflict,
    UnsupportedSchema,
    CorruptStore,
    Storage,
    Busy,
    Domain(TaskError),
    DeliveryBlocked,
    StaleClaim,
    InvalidTransition,
    BackupExists,
    BackupFailed,
    SessionNotConfirmed,
    SessionNeedsReconciliation,
    RunAlreadyBound,
    InvalidPlan,
    DependencyUnsatisfied,
    HumanReviewRequired,
    ConfigurationConfirmationRequired,
    BudgetExhausted,
    ExecutionPolicyRequired,
    RetryLimitExhausted,
    SideEffectCheckRequired,
}

impl fmt::Display for ApplicationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidInput => "invalid application input",
            Self::Forbidden => "caller is not authorized for this operation",
            Self::PolicyDenied => "required policy did not approve this operation",
            Self::ProjectMismatch => "database or caller belongs to another project",
            Self::BindingMismatch => "event binding does not match its recorded run",
            Self::NotFound => "application record does not exist",
            Self::VersionConflict => "record persistence version has changed",
            Self::IdempotencyConflict => "command identity was already used for different content",
            Self::UnsupportedSchema => "database schema or record format is not supported",
            Self::CorruptStore => "stored records could not be validated",
            Self::Storage => "database operation failed",
            Self::Busy => "database is busy; check persisted state before retrying",
            Self::Domain(_) => "operation violates task domain rules",
            Self::DeliveryBlocked => "current task state prevents this delivery",
            Self::StaleClaim => "delivery claim is no longer current",
            Self::InvalidTransition => "record state does not permit this transition",
            Self::BackupExists => "migration backup target already exists and was not overwritten",
            Self::BackupFailed => {
                "migration backup could not be completed; original database was not upgraded"
            }
            Self::SessionNotConfirmed => {
                "native session identity has not been confirmed for this Lab session"
            }
            Self::SessionNeedsReconciliation => {
                "the previous session attempt must be closed or reconciled before starting another"
            }
            Self::RunAlreadyBound => "this task run already has a recorded native startup attempt",
            Self::InvalidPlan => "plan definition or role bindings are invalid",
            Self::DependencyUnsatisfied => "upstream current revision requires acceptance",
            Self::HumanReviewRequired => "this task requires a user review decision",
            Self::ConfigurationConfirmationRequired => {
                "configured execution requires a confirmed snapshot"
            }
            Self::BudgetExhausted => "this run has exhausted its authorized input turns",
            Self::ExecutionPolicyRequired => "this task requires a frozen governed dispatch selection",
            Self::RetryLimitExhausted => "this task has exhausted its authorized automatic retries",
            Self::SideEffectCheckRequired => "the preceding run requires a current side-effect check and closed execution boundaries",
        })
    }
}

impl Error for ApplicationError {}
impl From<TaskError> for ApplicationError {
    fn from(error: TaskError) -> Self {
        Self::Domain(error)
    }
}
impl From<IdentityError> for ApplicationError {
    fn from(_: IdentityError) -> Self {
        Self::InvalidInput
    }
}
impl From<rusqlite::Error> for ApplicationError {
    fn from(error: rusqlite::Error) -> Self {
        match error.sqlite_error_code() {
            Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked) => {
                Self::Busy
            }
            _ => Self::Storage,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct TaskView {
    pub task: Task,
    /// Optimistic concurrency version, independent of the business revision.
    pub version: u64,
}

impl fmt::Debug for TaskView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskView")
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

/// A file-backed, single-Project store. The host places it in its private data
/// directory, not the Agent-writable workspace. Opening never launches a runtime.
pub struct Database {
    connection: Connection,
    pub(crate) project: ProjectId,
    migration_backup: Option<PathBuf>,
}

impl fmt::Debug for Database {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Database").finish_non_exhaustive()
    }
}

impl Database {
    pub(crate) fn local_write_count(&self) -> u64 {
        self.connection.total_changes()
    }

    pub(crate) fn read_generation(&self) -> Result<(u64, u64), ApplicationError> {
        let external = self
            .connection
            .pragma_query_value(None, "data_version", |row| row.get::<_, u64>(0))?;
        Ok((self.connection.total_changes(), external))
    }
}

const SCHEMA: &str = "
CREATE TABLE project (singleton INTEGER PRIMARY KEY CHECK(singleton=1), id TEXT NOT NULL);
CREATE TABLE tasks (
    id TEXT PRIMARY KEY, version INTEGER NOT NULL CHECK(version>0),
    steps INTEGER NOT NULL CHECK(steps>0), projection TEXT NOT NULL
);
CREATE TABLE task_steps (
    task_id TEXT NOT NULL REFERENCES tasks(id), seq INTEGER NOT NULL CHECK(seq>0),
    format INTEGER NOT NULL, operation TEXT NOT NULL, principal TEXT NOT NULL,
    PRIMARY KEY(task_id, seq)
);
CREATE TABLE commands (
    id TEXT PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id),
    request TEXT NOT NULL, result TEXT NOT NULL
);
CREATE TABLE audit (
    seq INTEGER PRIMARY KEY AUTOINCREMENT, command_id TEXT NOT NULL UNIQUE REFERENCES commands(id),
    task_id TEXT NOT NULL REFERENCES tasks(id), operation TEXT NOT NULL,
    subject TEXT NOT NULL, version INTEGER NOT NULL
);
CREATE TABLE inbox (
    id TEXT PRIMARY KEY REFERENCES commands(id), task_id TEXT NOT NULL REFERENCES tasks(id),
    fact TEXT NOT NULL, principal TEXT NOT NULL, state TEXT NOT NULL CHECK(state IN ('pending','applied')),
    problem TEXT
);
CREATE TABLE outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT, command_id TEXT NOT NULL REFERENCES commands(id),
    task_id TEXT NOT NULL REFERENCES tasks(id), message TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('queued','claimed','writing','written','confirmed','reconcile')),
    attempt INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE delivery_attempts (
    message_id INTEGER NOT NULL REFERENCES outbox(id), number INTEGER NOT NULL CHECK(number>0),
    token TEXT NOT NULL UNIQUE, lease_until INTEGER NOT NULL, state TEXT NOT NULL,
    receipt TEXT, PRIMARY KEY(message_id,number)
);
CREATE INDEX outbox_state ON outbox(state,id);
CREATE INDEX inbox_state ON inbox(state,task_id);
";

impl Database {
    pub fn open(path: &Path, project: ProjectId) -> Result<Self, ApplicationError> {
        Self::open_with_options(path, project, None)
    }

    /// Uses the explicit unused backup path only when a known schema migration is
    /// needed. Existing backup files are never overwritten. Normal v2 opens create
    /// no backup, and `open` remains compatible with supported v1 databases.
    pub fn open_with_backup(
        path: &Path,
        project: ProjectId,
        backup_path: &Path,
    ) -> Result<Self, ApplicationError> {
        if !backup_path.is_absolute() || backup_path.file_name().is_none() {
            return Err(ApplicationError::InvalidInput);
        }
        Self::open_with_options(path, project, Some(backup_path))
    }

    fn open_with_options(
        path: &Path,
        project: ProjectId,
        backup_path: Option<&Path>,
    ) -> Result<Self, ApplicationError> {
        if !path.is_absolute() || path.file_name().is_none() {
            return Err(ApplicationError::InvalidInput);
        }
        let mut connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        connection.busy_timeout(Duration::from_millis(5000))?;
        connection.pragma_update(None, "foreign_keys", true)?;
        migration::migrate(&mut connection, &project, Some(path), backup_path)?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        let migration_backup = connection
            .query_row(
                "SELECT backup_path FROM schema_migrations ORDER BY version DESC LIMIT 1",
                [],
                |r| r.get::<_, Option<String>>(0),
            )
            .map_err(|_| ApplicationError::CorruptStore)?
            .map(PathBuf::from);
        Ok(Self {
            connection,
            project,
            migration_backup,
        })
    }

    pub fn project(&self) -> &ProjectId {
        &self.project
    }

    pub fn migration_backup_path(&self) -> Option<&Path> {
        self.migration_backup.as_deref()
    }

    /// Replaces the file-backed SQLite connection with an inert in-memory
    /// handle so Windows callers can delete the database files even if another
    /// `Arc<Mutex<_>>` clone of the evicted owner still exists.
    pub fn detach_storage(&mut self) -> Result<(), ApplicationError> {
        self.connection = Connection::open_in_memory()?;
        Ok(())
    }

    pub fn load_task(&self, id: &TaskId) -> Result<TaskView, ApplicationError> {
        // A read transaction gives the projection and operation stream one snapshot.
        let transaction = self.connection.unchecked_transaction()?;
        let view = load(&transaction, &self.project, id.as_str())?;
        transaction.commit()?;
        Ok(view)
    }

    pub(crate) fn write(&mut self) -> Result<StoreTransaction<'_>, ApplicationError> {
        Ok(StoreTransaction {
            inner: self
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?,
            project: &self.project,
        })
    }

    pub(crate) fn inbox(&self, id: &str) -> Result<InboxRecord, ApplicationError> {
        load_inbox(&self.connection, id)
    }
    pub(crate) fn outbox(&self, id: u64) -> Result<OutboxRecord, ApplicationError> {
        load_message(&self.connection, id)
    }

    pub(crate) fn audit(&self, task_id: &TaskId) -> Result<Vec<AuditRecord>, ApplicationError> {
        let mut statement = self.connection.prepare(
            "SELECT seq,command_id,operation,version FROM audit WHERE task_id=?1 ORDER BY seq",
        )?;
        let rows = statement.query_map([task_id.as_str()], |row| {
            Ok(AuditRecord {
                sequence: row.get(0)?,
                command_id: row.get(1)?,
                operation: row.get(2)?,
                version: row.get(3)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub(crate) fn attempts(&self, message_id: u64) -> Result<Vec<AttemptRecord>, ApplicationError> {
        let mut statement = self.connection.prepare("SELECT number,state,receipt FROM delivery_attempts WHERE message_id=?1 ORDER BY number")?;
        let rows = statement.query_map([message_id], |row| {
            Ok((
                row.get::<_, u64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?;
        rows.map(|row| {
            let (number, state, receipt) = row?;
            Ok(AttemptRecord {
                number,
                state,
                receipt: receipt.map(|s| decode(&s)).transpose()?,
            })
        })
        .collect()
    }
}

/// Typed, short transaction operations used by the application. SQL, JSON row
/// encoding and rollback ownership stay inside this adapter, not in use cases.
pub(crate) struct StoreTransaction<'a> {
    inner: rusqlite::Transaction<'a>,
    project: &'a ProjectId,
}

impl StoreTransaction<'_> {
    pub(crate) fn commit(self) -> Result<(), ApplicationError> {
        self.inner.commit().map_err(Into::into)
    }
    pub(crate) fn task(&self, id: &str) -> Result<TaskView, ApplicationError> {
        load(&self.inner, self.project, id)
    }
    pub(crate) fn inbox(&self, id: &str) -> Result<InboxRecord, ApplicationError> {
        load_inbox(&self.inner, id)
    }
    pub(crate) fn outbox(&self, id: u64) -> Result<OutboxRecord, ApplicationError> {
        load_message(&self.inner, id)
    }

    pub(crate) fn existing_command(
        &self,
        request: &CommandRequest,
        actor: &Principal,
    ) -> Result<Option<CommandResult>, ApplicationError> {
        if let Some((previous, result)) = self
            .inner
            .query_row(
                "SELECT request,result FROM commands WHERE id=?1",
                [&request.id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?
        {
            if previous != canonical(request, actor)? {
                return Err(ApplicationError::IdempotencyConflict);
            }
            return decode(&result).map(Some);
        }
        Ok(None)
    }

    pub(crate) fn contains_task(&self, id: &TaskId) -> Result<bool, ApplicationError> {
        Ok(self.inner.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1)",
            [id.as_str()],
            |r| r.get(0),
        )?)
    }

    pub(crate) fn save_task(
        &self,
        task: &Task,
        expected_version: u64,
        step: Option<(&Command, &Principal)>,
    ) -> Result<u64, ApplicationError> {
        let previous_runs = if expected_version == 0 {
            vec![]
        } else {
            self.task(task.id().as_str())?
                .task
                .runs()
                .iter()
                .map(|r| r.id.as_str().to_owned())
                .collect()
        };
        let version = expected_version
            .checked_add(1)
            .filter(|v| *v <= i64::MAX as u64)
            .ok_or(ApplicationError::InvalidInput)?;
        if expected_version == 0 {
            self.inner.execute(
                "INSERT INTO tasks(id,version,steps,projection) VALUES(?1,1,1,?2)",
                params![task.id().as_str(), projection(task)?],
            )?;
        } else {
            let changed=self.inner.execute("UPDATE tasks SET version=?1,steps=steps+?2,projection=?3 WHERE id=?4 AND version=?5",
                params![version,u8::from(step.is_some()),projection(task)?,task.id().as_str(),expected_version])?;
            if changed != 1 {
                return Err(ApplicationError::VersionConflict);
            }
        }
        if let Some((command, actor)) = step {
            append_step(&self.inner, task, command, actor)?;
            self.save_task_fine_rules(task, command)?;
        }
        self.freeze_material_inputs(task, &previous_runs)?;
        if let Some((
            Command::Authorize {
                revision,
                target: crate::Target::ExistingRun(run),
                ..
            },
            _,
        )) = step
        {
            self.freeze_material_revision_inputs(task, run, *revision)?;
        }
        Ok(version)
    }

    pub(crate) fn reserve_command(
        &self,
        request: &CommandRequest,
        actor: &Principal,
    ) -> Result<(), ApplicationError> {
        self.inner.execute(
            "INSERT INTO commands(id,task_id,request,result) VALUES(?1,?2,?3,'')",
            params![
                request.id,
                request.task_id.as_str(),
                canonical(request, actor)?
            ],
        )?;
        Ok(())
    }

    pub(crate) fn finish_command(
        &self,
        request: &CommandRequest,
        actor: &Principal,
        result: &CommandResult,
    ) -> Result<(), ApplicationError> {
        self.inner.execute("INSERT INTO audit(command_id,task_id,operation,subject,version) VALUES(?1,?2,?3,?4,?5)",
            params![request.id,request.task_id.as_str(),request.command.name(),actor.subject,result.version])?;
        self.inner.execute(
            "UPDATE commands SET result=?1 WHERE id=?2",
            params![encode(result)?, request.id],
        )?;
        Ok(())
    }

    pub(crate) fn save_inbox(
        &self,
        record: &InboxRecord,
        updating: bool,
    ) -> Result<(), ApplicationError> {
        let state = if record.disposition == FactDisposition::Applied {
            "applied"
        } else {
            "pending"
        };
        if updating {
            self.inner.execute(
                "UPDATE inbox SET state=?1,problem=?2 WHERE id=?3",
                params![state, record.problem, record.id],
            )?;
        } else {
            self.inner.execute("INSERT INTO inbox(id,task_id,fact,principal,state,problem) VALUES(?1,?2,?3,?4,?5,?6)",
                params![record.id,record.task_id.as_str(),encode(&record.fact)?,encode(&record.principal)?,state,record.problem])?;
        }
        Ok(())
    }

    pub(crate) fn enqueue(
        &self,
        command_id: &str,
        message: &OutboundMessage,
    ) -> Result<u64, ApplicationError> {
        self.inner.execute(
            "INSERT INTO outbox(command_id,task_id,message,state) VALUES(?1,?2,?3,'queued')",
            params![command_id, message.task, encode(message)?],
        )?;
        Ok(self.inner.last_insert_rowid() as u64)
    }

    pub(crate) fn claim(
        &self,
        record: &OutboxRecord,
        token: String,
        lease_until: u64,
    ) -> Result<DeliveryClaim, ApplicationError> {
        let reused: bool = self.inner.query_row(
            "SELECT EXISTS(SELECT 1 FROM delivery_attempts WHERE token=?1)",
            [&token],
            |r| r.get(0),
        )?;
        if reused {
            return Err(ApplicationError::StaleClaim);
        }
        let attempt = record
            .attempt
            .checked_add(1)
            .filter(|v| *v <= i64::MAX as u64)
            .ok_or(ApplicationError::InvalidInput)?;
        self.inner.execute("INSERT INTO delivery_attempts(message_id,number,token,lease_until,state) VALUES(?1,?2,?3,?4,'claimed')",
            params![record.id,attempt,token,lease_until])?;
        let changed=self.inner.execute("UPDATE outbox SET state='claimed',attempt=?1 WHERE id=?2 AND state='queued' AND retired IS NULL AND attempt=?3",
            params![attempt,record.id,record.attempt])?;
        if changed != 1 {
            return Err(ApplicationError::StaleClaim);
        }
        Ok(DeliveryClaim {
            message_id: record.id,
            attempt,
            token,
            lease_until,
        })
    }

    pub(crate) fn check_claim(
        &self,
        claim: &DeliveryClaim,
    ) -> Result<OutboxRecord, ApplicationError> {
        let record = self.outbox(claim.message_id)?;
        let binding: Option<(String, u64)> = self
            .inner
            .query_row(
                "SELECT token,lease_until FROM delivery_attempts WHERE message_id=?1 AND number=?2",
                params![claim.message_id, claim.attempt],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if record.attempt != claim.attempt
            || binding.as_ref() != Some(&(claim.token.clone(), claim.lease_until))
        {
            return Err(ApplicationError::StaleClaim);
        }
        Ok(record)
    }

    pub(crate) fn write_receipt(
        &self,
        claim: &DeliveryClaim,
    ) -> Result<Option<WriteReceipt>, ApplicationError> {
        let saved: Option<String> = self.inner.query_row(
            "SELECT receipt FROM delivery_attempts WHERE message_id=?1 AND number=?2 AND token=?3",
            params![claim.message_id, claim.attempt, claim.token],
            |r| r.get(0),
        )?;
        saved.map(|text| decode(&text)).transpose()
    }

    pub(crate) fn transition(
        &self,
        claim: &DeliveryClaim,
        state: &str,
        attempt_state: &str,
        receipt: Option<&WriteReceipt>,
    ) -> Result<(), ApplicationError> {
        let changed = self.inner.execute(
            "UPDATE outbox SET state=?1 WHERE id=?2 AND attempt=?3",
            params![state, claim.message_id, claim.attempt],
        )?;
        let attempt_changed=self.inner.execute("UPDATE delivery_attempts SET state=?1,receipt=COALESCE(?2,receipt) WHERE message_id=?3 AND number=?4 AND token=?5",
            params![attempt_state,receipt.map(encode).transpose()?,claim.message_id,claim.attempt,claim.token])?;
        if changed != 1 || attempt_changed != 1 {
            return Err(ApplicationError::StaleClaim);
        }
        Ok(())
    }

    pub(crate) fn expired_claims(
        &self,
        now: u64,
    ) -> Result<Vec<(DeliveryClaim, DeliveryState)>, ApplicationError> {
        let mut statement=self.inner.prepare("SELECT o.id,o.attempt,a.token,a.lease_until,o.state FROM outbox o JOIN delivery_attempts a ON a.message_id=o.id AND a.number=o.attempt WHERE a.lease_until<=?1 AND o.state IN ('claimed','writing','written')")?;
        let rows = statement.query_map([now], |r| {
            Ok((
                DeliveryClaim {
                    message_id: r.get(0)?,
                    attempt: r.get(1)?,
                    token: r.get(2)?,
                    lease_until: r.get(3)?,
                },
                r.get::<_, String>(4)?,
            ))
        })?;
        rows.map(|row| {
            let (claim, state) = row?;
            Ok((claim, DeliveryState::parse(&state)?))
        })
        .collect()
    }
}

fn canonical(request: &CommandRequest, actor: &Principal) -> Result<String, ApplicationError> {
    encode(&(
        request.task_id.as_str(),
        request.expected_version,
        &request.command,
        actor,
    ))
}

fn load_inbox(connection: &Connection, id: &str) -> Result<InboxRecord, ApplicationError> {
    let row = connection
        .query_row(
            "SELECT task_id,fact,principal,state,problem FROM inbox WHERE id=?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, Option<String>>(4)?,
                ))
            },
        )
        .optional()?
        .ok_or(ApplicationError::NotFound)?;
    Ok(InboxRecord {
        id: id.into(),
        task_id: TaskId::new(row.0).map_err(|_| ApplicationError::CorruptStore)?,
        fact: decode::<Fact>(&row.1)?,
        principal: decode(&row.2)?,
        disposition: match row.3.as_str() {
            "applied" => FactDisposition::Applied,
            "pending" => FactDisposition::Pending,
            _ => return Err(ApplicationError::CorruptStore),
        },
        problem: row.4,
    })
}

fn load_message(connection: &Connection, id: u64) -> Result<OutboxRecord, ApplicationError> {
    let row = connection
        .query_row(
            "SELECT message,state,attempt FROM outbox WHERE id=?1",
            [id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, u64>(2)?,
                ))
            },
        )
        .optional()?
        .ok_or(ApplicationError::NotFound)?;
    Ok(OutboxRecord {
        id,
        message: decode(&row.0)?,
        state: DeliveryState::parse(&row.1)?,
        attempt: row.2,
    })
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Projection {
    revision: u32,
    status: String,
    authorizations: usize,
    runs: usize,
    submissions: usize,
    reviews: usize,
    reopenings: usize,
    controls: usize,
    review_candidate: Option<String>,
    acceptance: Option<String>,
}

pub(crate) fn projection(task: &Task) -> Result<String, ApplicationError> {
    encode(&Projection {
        revision: task.current_revision().number.get(),
        status: format!("{:?}", task.status()),
        authorizations: task.authorizations().len(),
        runs: task.runs().len(),
        submissions: task.submissions().len(),
        reviews: task.reviews().len(),
        reopenings: task.reopenings().len(),
        controls: task.control_history().len(),
        review_candidate: task
            .current_review_candidate()
            .map(|s| s.id.as_str().into()),
        acceptance: task.current_acceptance().map(|r| r.id.as_str().into()),
    })
}

pub(crate) fn encode<T: Serialize>(value: &T) -> Result<String, ApplicationError> {
    serde_json::to_string(value).map_err(|_| ApplicationError::InvalidInput)
}

pub(crate) fn decode<T: DeserializeOwned>(value: &str) -> Result<T, ApplicationError> {
    serde_json::from_str(value).map_err(|_| ApplicationError::CorruptStore)
}

pub(crate) fn load(
    connection: &Connection,
    project: &ProjectId,
    id: &str,
) -> Result<TaskView, ApplicationError> {
    let (version, count, expected): (u64, u64, String) = connection
        .query_row(
            "SELECT version,steps,projection FROM tasks WHERE id=?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?
        .ok_or(ApplicationError::NotFound)?;
    let mut query = connection.prepare(
        "SELECT seq,format,operation,principal FROM task_steps WHERE task_id=?1 ORDER BY seq",
    )?;
    let mut rows = query.query([id])?;
    let mut task: Option<Task> = None;
    let mut seen = 0;
    while let Some(row) = rows.next()? {
        let seq: u64 = row.get(0)?;
        let format: i64 = row.get(1)?;
        if format != 1 {
            return Err(ApplicationError::UnsupportedSchema);
        }
        if seq != seen + 1 {
            return Err(ApplicationError::CorruptStore);
        }
        let command: Command = decode(&row.get::<_, String>(2)?)?;
        let principal: Principal = decode(&row.get::<_, String>(3)?)?;
        if principal.project != project.as_str() {
            return Err(ApplicationError::CorruptStore);
        }
        if let Some(current) = &mut task {
            crate::application::validate_role(&principal, current, &command)
                .map_err(|_| ApplicationError::CorruptStore)?;
            records::apply(current, &command, &principal)
                .map_err(|_| ApplicationError::CorruptStore)?;
        } else if let Command::Create {
            coordinator,
            requirements,
        } = &command
        {
            let created = Task::new(
                project.clone(),
                TaskId::new(id).map_err(|_| ApplicationError::CorruptStore)?,
                coordinator
                    .clone()
                    .map(prismlab_domain::InstanceId::new)
                    .transpose()
                    .map_err(|_| ApplicationError::CorruptStore)?,
                requirements
                    .domain()
                    .map_err(|_| ApplicationError::CorruptStore)?,
            );
            crate::application::validate_role(&principal, &created, &command)
                .map_err(|_| ApplicationError::CorruptStore)?;
            task = Some(created);
        } else {
            return Err(ApplicationError::CorruptStore);
        }
        seen += 1;
    }
    let task = task.ok_or(ApplicationError::CorruptStore)?;
    if seen != count || projection(&task)? != expected || version < count {
        return Err(ApplicationError::CorruptStore);
    }
    Ok(TaskView { task, version })
}

pub(crate) fn append_step(
    connection: &Connection,
    task: &Task,
    command: &Command,
    actor: &Principal,
) -> Result<(), ApplicationError> {
    let seq: u64 = connection.query_row(
        "SELECT steps FROM tasks WHERE id=?1",
        [task.id().as_str()],
        |r| r.get(0),
    )?;
    connection.execute(
        "INSERT INTO task_steps(task_id,seq,format,operation,principal) VALUES(?1,?2,1,?3,?4)",
        params![task.id().as_str(), seq, encode(command)?, encode(actor)?],
    )?;
    Ok(())
}

#[cfg(test)]
#[path = "tests/sqlite.rs"]
mod tests;
