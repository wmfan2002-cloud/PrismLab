use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    cell::{Cell, RefCell},
    fmt,
    path::Path,
    sync::Arc,
    time::Duration,
};

use crate::{
    ChatMessage, ChatTurn, CollaborationError as E, LabState, MessageDelivery, MessagePage,
    TurnState,
    activity_store::{next_value, now_ms, role_name},
    valid_id,
};

/// Project-private conversation store, owned by the same actor as Application.
/// External effects are fenced by durable turns/tool journals, never a DB callback.
pub struct ConversationStore {
    pub(crate) connection: Connection,
    project: String,
    store_id: String,
    reopened: bool,
    lab_cache: RefCell<Option<StateCache>>,
    last_activity_at_ms: Cell<Option<u64>>,
    activity_write_count: Cell<u64>,
    activity_data_version: Cell<u64>,
}

struct StateCache {
    local_writes: u64,
    data_version: u64,
    state_generation: u64,
    state: Arc<LabState>,
}

const OBSERVATION_MAX_SQL: &str = "SELECT max(timestamp) FROM (
    SELECT max(observed_ms) AS timestamp FROM messages
    UNION ALL SELECT max(started_ms) FROM turns
    UNION ALL SELECT max(ended_ms) FROM turns
    UNION ALL SELECT max(CASE WHEN json_valid(record) THEN json_extract(record, '$.last_activity_at_ms') END) FROM turns
    UNION ALL SELECT max(CASE WHEN json_valid(record) THEN json_extract(record, '$.started_at_ms') END) FROM activities
    UNION ALL SELECT max(CASE WHEN json_valid(record) THEN json_extract(record, '$.ended_at_ms') END) FROM activities
)";

// These connection-local triggers observe extension-module writes too, without
// changing the durable schema. List reads use a single in-memory aggregate.
fn install_read_observations(connection: &Connection) -> Result<Option<u64>, E> {
    let last_activity: Option<u64> =
        connection.query_row(OBSERVATION_MAX_SQL, [], |row| row.get(0))?;
    connection.execute_batch("CREATE TEMP TABLE read_observations(state_generation INTEGER NOT NULL,last_activity INTEGER);
        INSERT INTO read_observations VALUES(0,NULL);
        CREATE TEMP TRIGGER observe_lab_state AFTER UPDATE ON main.lab_state BEGIN
            UPDATE read_observations SET state_generation=state_generation+1;
        END;")?;
    for (table, expression) in [
        ("messages", "coalesce(NEW.observed_ms,-1)"),
        (
            "turns",
            "max(coalesce(NEW.started_ms,-1),coalesce(NEW.ended_ms,-1),coalesce(CASE WHEN json_valid(NEW.record) THEN json_extract(NEW.record,'$.last_activity_at_ms') END,-1))",
        ),
        (
            "activities",
            "max(coalesce(CASE WHEN json_valid(NEW.record) THEN json_extract(NEW.record,'$.started_at_ms') END,-1),coalesce(CASE WHEN json_valid(NEW.record) THEN json_extract(NEW.record,'$.ended_at_ms') END,-1))",
        ),
    ] {
        for action in ["INSERT", "UPDATE"] {
            connection.execute_batch(&format!(
                "CREATE TEMP TRIGGER observe_{table}_{action} AFTER {action} ON main.{table} BEGIN
                    UPDATE read_observations SET last_activity=nullif(max(coalesce(last_activity,-1),{expression}),-1);
                END;"
            ))?;
        }
    }
    connection.execute(
        "UPDATE read_observations SET last_activity=?1",
        [last_activity],
    )?;
    Ok(last_activity)
}
impl fmt::Debug for ConversationStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConversationStore").finish_non_exhaustive()
    }
}

pub(crate) fn encode(value: &impl Serialize) -> Result<String, E> {
    serde_json::to_string(value).map_err(|_| E::InvalidInput)
}
pub(crate) fn decode<T: DeserializeOwned>(value: &str) -> Result<T, E> {
    serde_json::from_str(value).map_err(|_| E::CorruptStore)
}

impl ConversationStore {
    pub fn open(path: &Path, project: &str) -> Result<Self, E> {
        Self::open_inner(path, project, true)
    }

    /// Releases the file-backed SQLite handle after an evicted owner shuts down
    /// so Windows callers can delete the conversation database files cleanly.
    pub fn detach_storage(&mut self) -> Result<(), E> {
        self.lab_cache.borrow_mut().take();
        self.last_activity_at_ms.set(None);
        self.activity_write_count.set(0);
        self.activity_data_version.set(0);
        self.connection = Connection::open_in_memory().map_err(|_| E::Storage)?;
        Ok(())
    }

    /// Pending cross-store admissions must be reconciled against an existing
    /// owned store, never an empty replacement created after losing that store.
    pub(crate) fn open_existing(path: &Path, project: &str) -> Result<Self, E> {
        Self::open_inner(path, project, false)
    }

    fn open_inner(path: &Path, project: &str, create: bool) -> Result<Self, E> {
        valid_id(project)?;
        crate::files::check_database(path)?;
        let mut connection = if create {
            Connection::open(path)?
        } else {
            Connection::open_with_flags(
                path,
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?
        };
        connection.busy_timeout(Duration::from_millis(5000))?;
        connection.pragma_update(None, "foreign_keys", true)?;
        let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: u32 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version == 0 {
            if !create {
                return Err(E::CorruptStore);
            }
            let count:i64 = transaction.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",[],|row|row.get(0))?;
            if count != 0 {
                return Err(E::CorruptStore);
            }
            transaction.execute_batch("CREATE TABLE lab_state(singleton INTEGER PRIMARY KEY CHECK(singleton=1),project TEXT NOT NULL,state TEXT NOT NULL); CREATE TABLE lab_commands(id TEXT PRIMARY KEY,request TEXT NOT NULL); CREATE TABLE messages(seq INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT UNIQUE NOT NULL,task TEXT,recipient TEXT,delivery TEXT NOT NULL,record TEXT NOT NULL); CREATE INDEX message_task ON messages(task,seq); CREATE INDEX message_delivery ON messages(recipient,delivery,seq); CREATE TABLE turns(id TEXT PRIMARY KEY,session TEXT NOT NULL,active INTEGER NOT NULL,record TEXT NOT NULL); CREATE INDEX active_turns ON turns(session,active); CREATE TABLE tool_calls(id TEXT PRIMARY KEY,request TEXT NOT NULL,result TEXT); PRAGMA user_version=1;")?;
            transaction.execute(
                "INSERT INTO lab_state(singleton,project,state) VALUES(1,?1,?2)",
                params![project, encode(&LabState::new(project.into()))?],
            )?;
        } else if !(1..=15).contains(&version) {
            return Err(E::CorruptStore);
        }
        let (stored, state): (String, String) = transaction.query_row(
            "SELECT project,state FROM lab_state WHERE singleton=1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if stored != project || decode::<LabState>(&state)?.project_id != project {
            return Err(E::Forbidden);
        }
        for query in [
            "SELECT id,request FROM lab_commands LIMIT 0",
            "SELECT seq,id,task,recipient,delivery,record FROM messages LIMIT 0",
            "SELECT id,session,active,record FROM turns LIMIT 0",
            "SELECT id,request,result FROM tool_calls LIMIT 0",
        ] {
            transaction.prepare(query).map_err(|_| E::CorruptStore)?;
        }
        if version < 2 {
            let backup = if version == 1 {
                Some(backup_version(path, 1)?)
            } else {
                None
            };
            transaction.execute_batch("CREATE TABLE conversation_migrations(version INTEGER PRIMARY KEY,backup_path TEXT); PRAGMA user_version=2;")?;
            transaction.execute(
                "INSERT INTO conversation_migrations VALUES(2,?1)",
                [backup.as_ref().and_then(|p| p.to_str())],
            )?;
        }
        transaction.prepare("SELECT version,backup_path FROM conversation_migrations LIMIT 0")?;
        if version < 3 {
            // v3 readers understand durable summary decisions. Older readers
            // must refuse the database instead of dropping management receipts.
            let backup = if version == 2 {
                Some(backup_version(path, 2)?)
            } else {
                None
            };
            transaction.execute_batch("PRAGMA user_version=3;")?;
            transaction.execute(
                "INSERT INTO conversation_migrations VALUES(3,?1)",
                [backup.as_ref().and_then(|p| p.to_str())],
            )?;
        }
        if version < 4 {
            // v4 readers keep feed revisions, shared orders and structured
            // activities current. Older readers must refuse the database
            // instead of writing records that the feed would never return.
            let backup = if version == 3 {
                Some(backup_version(path, 3)?)
            } else {
                None
            };
            transaction.execute_batch(crate::activity_store::MIGRATE_V4)?;
            transaction.execute_batch("PRAGMA user_version=4;")?;
            transaction.execute(
                "INSERT INTO conversation_migrations VALUES(4,?1)",
                [backup.as_ref().and_then(|p| p.to_str())],
            )?;
        }
        for query in crate::activity_store::V4_COLUMNS {
            transaction.prepare(query).map_err(|_| E::CorruptStore)?;
        }
        if version < 5 {
            // v5 readers keep restart intents and their barriers. An older
            // reader would drop them when rewriting the state and could then
            // start a turn that a scheduled restart must precede.
            let backup = if version == 4 {
                Some(backup_version(path, 4)?)
            } else {
                None
            };
            transaction.execute_batch("PRAGMA user_version=5;")?;
            transaction.execute(
                "INSERT INTO conversation_migrations VALUES(5,?1)",
                [backup.as_ref().and_then(|p| p.to_str())],
            )?;
        }
        if version < 6 {
            // Usage is a display projection separate from the durable turn
            // and restart state. Old readers must not silently lose updates.
            let backup = if version == 5 {
                Some(backup_version(path, 5)?)
            } else {
                None
            };
            transaction.execute_batch(
                "CREATE TABLE turn_usage(turn TEXT PRIMARY KEY REFERENCES turns(id),record TEXT NOT NULL); ALTER TABLE activities ADD COLUMN approval_id TEXT; UPDATE activities SET approval_id=json_extract(record,'$.approval_id'); CREATE INDEX activity_approval ON activities(approval_id); PRAGMA user_version=6;",
            )?;
            transaction.execute(
                "INSERT INTO conversation_migrations VALUES(6,?1)",
                [backup.as_ref().and_then(|p| p.to_str())],
            )?;
        }
        transaction
            .prepare("SELECT turn,record FROM turn_usage LIMIT 0")
            .map_err(|_| E::CorruptStore)?;
        transaction
            .prepare("SELECT approval_id FROM activities INDEXED BY activity_approval LIMIT 0")
            .map_err(|_| E::CorruptStore)?;
        if version < 7 {
            // v7 keeps one channel/model observation per native attempt. An
            // older reader would ignore them and launch without recording,
            // leaving later attempts unexplained, so it must refuse instead.
            let backup = if version == 6 {
                Some(backup_version(path, 6)?)
            } else {
                None
            };
            transaction.execute_batch(crate::observation_store::MIGRATE_V7)?;
            transaction.execute_batch("PRAGMA user_version=7;")?;
            transaction.execute(
                "INSERT INTO conversation_migrations VALUES(7,?1)",
                [backup.as_ref().and_then(|p| p.to_str())],
            )?;
        }
        transaction
            .prepare(crate::observation_store::V7_COLUMNS)
            .map_err(|_| E::CorruptStore)?;
        if version < 8 {
            // v8 keeps why each native turn failed. An older reader would
            // show those turns without their reason, so it must refuse.
            let backup = if version == 7 {
                Some(backup_version(path, 7)?)
            } else {
                None
            };
            transaction.execute_batch(crate::turn_errors::MIGRATE_V8)?;
            transaction.execute_batch("PRAGMA user_version=8;")?;
            transaction.execute(
                "INSERT INTO conversation_migrations VALUES(8,?1)",
                [backup.as_ref().and_then(|p| p.to_str())],
            )?;
        }
        transaction
            .prepare(crate::turn_errors::V8_COLUMNS)
            .map_err(|_| E::CorruptStore)?;
        if version < 9 {
            // Admission guards and recognized metering fields are durable
            // policy. Old readers would silently drop them on a state write.
            let backup = if version == 8 {
                Some(backup_version(path, 8)?)
            } else {
                None
            };
            transaction.execute_batch("PRAGMA user_version=9;")?;
            transaction.execute(
                "INSERT INTO conversation_migrations VALUES(9,?1)",
                [backup.as_ref().and_then(|p| p.to_str())],
            )?;
        }
        if version < 10 {
            // Run admissions bind this persistent source identity. A new empty
            // store for the same Project is not evidence that an input was unsent.
            let backup = if version == 9 {
                Some(backup_version(path, 9)?)
            } else {
                None
            };
            transaction.execute_batch(
                "CREATE TABLE conversation_identity(singleton INTEGER PRIMARY KEY CHECK(singleton=1),id TEXT NOT NULL); PRAGMA user_version=10;",
            )?;
            transaction.execute(
                "INSERT INTO conversation_identity(singleton,id) VALUES(1,?1)",
                [crate::fresh_id("conversation-")?],
            )?;
            transaction.execute(
                "INSERT INTO conversation_migrations VALUES(10,?1)",
                [backup.as_ref().and_then(|p| p.to_str())],
            )?;
        }
        let store_id: String = transaction
            .query_row(
                "SELECT id FROM conversation_identity WHERE singleton=1",
                [],
                |row| row.get(0),
            )
            .map_err(|_| E::CorruptStore)?;
        valid_id(&store_id).map_err(|_| E::CorruptStore)?;
        if version < 11 {
            let backup = if version == 10 {
                Some(backup_version(path, 10)?)
            } else {
                None
            };
            transaction.execute_batch(crate::material_evidence_store::MIGRATE_V11)?;
            transaction.execute(
                "INSERT INTO conversation_migrations VALUES(11,?1)",
                [backup.as_ref().and_then(|p| p.to_str())],
            )?;
        }
        transaction
            .prepare(crate::material_evidence_store::V11_COLUMNS)
            .map_err(|_| E::CorruptStore)?;
        if version < 12 {
            let backup = if version == 11 {
                Some(backup_version(path, 11)?)
            } else {
                None
            };
            transaction.execute_batch(crate::message_references::MIGRATE_V12)?;
            transaction.execute(
                "INSERT INTO conversation_migrations VALUES(12,?1)",
                [backup.as_ref().and_then(|p| p.to_str())],
            )?;
        }
        transaction
            .prepare(crate::message_references::V12_COLUMNS)
            .map_err(|_| E::CorruptStore)?;
        if version < 13 {
            let backup = if version == 12 {
                Some(backup_version(path, 12)?)
            } else {
                None
            };
            transaction.execute_batch(crate::pricing::MIGRATE_V13)?;
            transaction.execute(
                "INSERT INTO conversation_migrations VALUES(13,?1)",
                [backup.as_ref().and_then(|path| path.to_str())],
            )?;
        }
        for query in crate::pricing::V13_COLUMNS {
            transaction.prepare(query).map_err(|_| E::CorruptStore)?;
        }
        if version < 14 {
            // v14 makes @ assignment a durable admission rule. Older writers
            // must refuse the store rather than dispatch around that rule.
            let backup = if version == 13 {
                Some(backup_version(path, 13)?)
            } else {
                None
            };
            transaction.execute_batch(crate::mention_dispatch::MIGRATE_V14)?;
            transaction.execute(
                "INSERT INTO conversation_migrations VALUES(14,?1)",
                [backup.as_ref().and_then(|path| path.to_str())],
            )?;
        }
        for query in crate::mention_dispatch::V14_COLUMNS {
            transaction.prepare(query).map_err(|_| E::CorruptStore)?;
        }
        if version < 15 {
            let backup = if version == 14 {
                Some(backup_version(path, 14)?)
            } else {
                None
            };
            transaction.execute_batch(crate::execution_control_store::MIGRATE_V15)?;
            transaction.execute(
                "INSERT INTO conversation_migrations VALUES(15,?1)",
                [backup.as_ref().and_then(|path| path.to_str())],
            )?;
        }
        for query in crate::execution_control_store::V15_COLUMNS {
            transaction.prepare(query).map_err(|_| E::CorruptStore)?;
        }
        transaction.commit()?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "synchronous", "NORMAL")?;
        let last_activity = install_read_observations(&connection)?.or_else(|| {
            std::fs::metadata(path)
                .ok()?
                .modified()
                .ok()?
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_millis()
                .try_into()
                .ok()
        });
        connection.execute(
            "UPDATE read_observations SET last_activity=?1",
            [last_activity],
        )?;
        let write_count = connection.total_changes();
        let activity_data_version =
            connection.pragma_query_value(None, "data_version", |row| row.get::<_, u64>(0))?;
        Ok(Self {
            connection,
            project: project.into(),
            store_id,
            reopened: version != 0,
            lab_cache: Default::default(),
            last_activity_at_ms: Cell::new(last_activity),
            activity_write_count: Cell::new(write_count),
            activity_data_version: Cell::new(activity_data_version),
        })
    }

    pub(crate) fn reopened(&self) -> bool {
        self.reopened
    }

    /// The persistent identity of this database, distinct from its Project ID.
    /// Cross-store recovery must match this before interpreting a missing turn.
    pub fn store_id(&self) -> &str {
        &self.store_id
    }

    /// Exit previews need counts and a user-input scope marker, not message text.
    pub fn exit_input_summary(&self) -> Result<(u64, u64), E> {
        Ok(self.connection.query_row(
            "SELECT count(CASE WHEN recipient IS NOT NULL AND delivery='queued' THEN 1 END),coalesce(max(CASE WHEN json_extract(record,'$.author')='user' THEN seq END),0) FROM messages",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?)
    }

    pub fn state(&self) -> Result<LabState, E> {
        Ok((*self.state_shared()?).clone())
    }

    /// One decoded state shared by all projections of this owner. The pragma
    /// observes commits made through other connections; local triggers avoid
    /// rereading the state JSON for unrelated message/activity writes.
    pub fn state_shared(&self) -> Result<Arc<LabState>, E> {
        let data_version = self
            .connection
            .pragma_query_value(None, "data_version", |row| row.get::<_, u64>(0))?;
        self.refresh_external_activity(data_version)?;
        let local_writes = self.local_write_count();
        {
            let cached = self.lab_cache.borrow();
            if let Some(cached) = cached.as_ref()
                && cached.local_writes == local_writes
                && cached.data_version == data_version
            {
                return Ok(cached.state.clone());
            }
        }
        let state_generation = self.connection.query_row(
            "SELECT state_generation FROM read_observations",
            [],
            |row| row.get::<_, u64>(0),
        )?;
        {
            let mut cached = self.lab_cache.borrow_mut();
            if let Some(cached) = cached.as_mut()
                && cached.state_generation == state_generation
                && cached.data_version == data_version
            {
                cached.local_writes = local_writes;
                return Ok(cached.state.clone());
            }
        }
        let text: String = self.connection.query_row(
            "SELECT state FROM lab_state WHERE singleton=1",
            [],
            |row| row.get(0),
        )?;
        let state: LabState = decode(&text)?;
        if state.project_id != self.project {
            return Err(E::CorruptStore);
        }
        let state = Arc::new(state);
        *self.lab_cache.borrow_mut() = Some(StateCache {
            local_writes: self.local_write_count(),
            data_version,
            state_generation,
            state: state.clone(),
        });
        Ok(state)
    }

    fn refresh_external_activity(&self, data_version: u64) -> Result<(), E> {
        if self.activity_data_version.get() == data_version {
            return Ok(());
        }
        let observed: Option<u64> = self
            .connection
            .query_row(OBSERVATION_MAX_SQL, [], |row| row.get(0))?;
        self.connection
            .execute("UPDATE read_observations SET last_activity=?1", [observed])?;
        self.last_activity_at_ms.set(observed);
        self.activity_write_count.set(self.local_write_count());
        self.activity_data_version.set(data_version);
        Ok(())
    }

    /// Unchanged reads are entirely in memory. After local writes, the TEMP
    /// aggregate is a single row; no database reopen or history scan is needed.
    pub fn last_activity_at_ms(&self) -> Result<Option<u64>, E> {
        let writes = self.local_write_count();
        if self.activity_write_count.get() != writes {
            let observed = self.connection.query_row(
                "SELECT last_activity FROM read_observations",
                [],
                |row| row.get(0),
            )?;
            self.last_activity_at_ms.set(observed);
            self.activity_write_count.set(writes);
        }
        Ok(self.last_activity_at_ms.get())
    }

    pub fn read_generation(&self) -> Result<(u64, u64), E> {
        let external = self
            .connection
            .pragma_query_value(None, "data_version", |row| row.get::<_, u64>(0))?;
        Ok((self.local_write_count(), external))
    }

    pub fn cached_state_version(&self) -> Option<u64> {
        self.lab_cache
            .borrow()
            .as_ref()
            .filter(|cached| cached.local_writes == self.local_write_count())
            .map(|cached| cached.state.version)
    }

    /// SQLite's connection-local counter is read from memory. It covers all
    /// writes in the store's extension modules, including feed-only writes.
    pub fn local_write_count(&self) -> u64 {
        self.connection.total_changes()
    }

    /// Called only when establishing an idle checkpoint, never on its fast
    /// path. A pending scheduled check keeps the ordinary 50 ms deadline path.
    pub(crate) fn has_scheduler_work(&self) -> Result<bool, E> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE active=1)
                OR EXISTS(SELECT 1 FROM messages WHERE recipient IS NOT NULL
                    AND delivery IN ('writing','accepted','reconcile'))
                OR EXISTS(SELECT 1 FROM execution_control_records
                    WHERE kind='scheduled_check' AND
                    json_extract(record,'$.view.state') NOT IN
                        ('turn_ended','delivery_failed','cancelled'))",
            [],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn decision_replay(
        &self,
        id: &str,
        expected: Option<u64>,
        request: &impl Serialize,
    ) -> Result<bool, E> {
        valid_id(id)?;
        let previous: Option<String> = self
            .connection
            .query_row(
                "SELECT request FROM lab_commands WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        match previous {
            None => Ok(false),
            Some(previous) if previous == encode(&(expected, request))? => Ok(true),
            Some(_) => Err(E::IdempotencyConflict),
        }
    }

    /// Idempotent user decision; `None` is reserved for trusted facts/scheduler
    /// updates. Matching replays do not run the mutation callback again.
    pub fn decide(
        &mut self,
        id: &str,
        expected: Option<u64>,
        request: &impl Serialize,
        apply: impl FnOnce(&mut LabState) -> Result<(), E>,
    ) -> Result<bool, E> {
        self.decide_inner(id, expected, request, false, apply)
    }

    /// Atomically records a state decision and, when the chat already contains
    /// user/coordinator text, its corresponding visible status marker.
    pub(crate) fn decide_with_visible_text_message(
        &mut self,
        id: &str,
        expected: Option<u64>,
        request: &impl Serialize,
        build_message: impl FnOnce(&LabState) -> Result<Option<ChatMessage>, E>,
        apply: impl FnOnce(&mut LabState) -> Result<(), E>,
    ) -> Result<bool, E> {
        self.decide_with_visible_text_message_cas(
            id,
            expected,
            expected,
            request,
            build_message,
            apply,
        )
    }

    /// Like `decide_with_visible_text_message`, but allows separating the
    /// internal CAS version from the caller's original `idempotency_expected`
    /// fingerprint when an earlier sub-step in the same command bumped
    /// `state.version`.
    pub(crate) fn decide_with_visible_text_message_cas(
        &mut self,
        id: &str,
        expected: Option<u64>,
        idempotency_expected: Option<u64>,
        request: &impl Serialize,
        build_message: impl FnOnce(&LabState) -> Result<Option<ChatMessage>, E>,
        apply: impl FnOnce(&mut LabState) -> Result<(), E>,
    ) -> Result<bool, E> {
        self.decide_inner_with_message(
            id,
            expected,
            idempotency_expected,
            request,
            false,
            |transaction, state| {
                let has_visible_text = transaction.query_row(
                    "SELECT EXISTS(SELECT 1 FROM messages WHERE json_extract(record,'$.author') IN ('user','coordinator') AND json_extract(record,'$.kind')='text')",
                    [],
                    |row| row.get::<_, bool>(0),
                )?;
                if has_visible_text {
                    build_message(state)
                } else {
                    Ok(None)
                }
            },
            apply,
        )
    }

    pub(crate) fn decide_handoff_recovery(
        &mut self,
        id: &str,
        expected: u64,
        request: &crate::SessionRecoveryRequest,
        apply: impl FnOnce(&mut LabState) -> Result<(), E>,
    ) -> Result<bool, E> {
        let state = self.state()?;
        if state.pending_handoff.is_some()
            && (request.action != crate::RecoveryAction::ConfirmEnded
                || state
                    .coordinator
                    .as_ref()
                    .and_then(|c| c.session_id.as_ref())
                    != Some(&request.session_id))
        {
            return Err(E::CoordinatorLocked);
        }
        self.decide_inner(id, Some(expected), request, true, apply)
    }

    fn decide_inner(
        &mut self,
        id: &str,
        expected: Option<u64>,
        request: &impl Serialize,
        allow_recovery: bool,
        apply: impl FnOnce(&mut LabState) -> Result<(), E>,
    ) -> Result<bool, E> {
        self.decide_inner_with_message(
            id,
            expected,
            expected,
            request,
            allow_recovery,
            |_, _| Ok(None),
            apply,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn decide_inner_with_message(
        &mut self,
        id: &str,
        expected: Option<u64>,
        idempotency_expected: Option<u64>,
        request: &impl Serialize,
        allow_recovery: bool,
        build_message: impl FnOnce(
            &rusqlite::Transaction<'_>,
            &LabState,
        ) -> Result<Option<ChatMessage>, E>,
        apply: impl FnOnce(&mut LabState) -> Result<(), E>,
    ) -> Result<bool, E> {
        valid_id(id)?;
        let request = encode(&(idempotency_expected, request))?;
        let data_version = self
            .connection
            .pragma_query_value(None, "data_version", |row| row.get::<_, u64>(0))?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(previous) = transaction
            .query_row(
                "SELECT request FROM lab_commands WHERE id=?1",
                [id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        {
            return if previous == request {
                Ok(true)
            } else {
                Err(E::IdempotencyConflict)
            };
        }
        let mut state: LabState = decode(&transaction.query_row(
            "SELECT state FROM lab_state WHERE singleton=1",
            [],
            |row| row.get::<_, String>(0),
        )?)?;
        if expected.is_some_and(|version| version != state.version) {
            return Err(E::VersionConflict);
        }
        if expected.is_some() && state.pending_handoff.is_some() && !allow_recovery {
            return Err(E::CoordinatorLocked);
        }
        let message = build_message(&transaction, &state)?;
        let previous_approvals = state.approvals.clone();
        apply(&mut state)?;
        state.version = state.version.checked_add(1).ok_or(E::CorruptStore)?;
        transaction.execute(
            "UPDATE lab_state SET state=?1 WHERE singleton=1",
            [encode(&state)?],
        )?;
        transaction.execute(
            "INSERT INTO lab_commands(id,request) VALUES(?1,?2)",
            params![id, request],
        )?;
        if let Some(mut message) = message {
            insert_message_in_transaction(&transaction, &mut message)?;
        }
        for (id, approval) in &state.approvals {
            if previous_approvals.get(id) != Some(approval) {
                crate::activity_store::sync_approval(&transaction, approval)?;
            }
        }
        transaction.commit()?;
        self.refresh_external_activity(data_version)?;
        let state_generation = self.connection.query_row(
            "SELECT state_generation FROM read_observations",
            [],
            |row| row.get(0),
        )?;
        *self.lab_cache.borrow_mut() = Some(StateCache {
            local_writes: self.local_write_count(),
            data_version,
            state_generation,
            state: Arc::new(state),
        });
        Ok(false)
    }

    pub fn append(&mut self, mut message: ChatMessage) -> Result<ChatMessage, E> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        insert_message_in_transaction(&transaction, &mut message)?;
        transaction.commit()?;
        Ok(message)
    }

    pub fn messages(
        &self,
        after: Option<u64>,
        task: Option<&str>,
        limit: u16,
    ) -> Result<MessagePage, E> {
        if !(1..=256).contains(&limit) || after.is_some_and(|v| v > i64::MAX as u64) {
            return Err(E::InvalidInput);
        }
        let mut query=self.connection.prepare("SELECT seq,record FROM messages WHERE seq>?1 AND (?2 IS NULL OR task=?2) ORDER BY seq LIMIT ?3")?;
        let rows = query.query_map(
            params![after.unwrap_or(0), task, u32::from(limit) + 1],
            |row| Ok((row.get::<_, u64>(0)?, row.get::<_, String>(1)?)),
        )?;
        let mut items = rows
            .map(|row| {
                let (seq, text) = row?;
                let mut record: ChatMessage = decode(&text)?;
                record.sequence = seq;
                Ok(record)
            })
            .collect::<Result<Vec<_>, E>>()?;
        let more = items.len() > usize::from(limit);
        items.truncate(usize::from(limit));
        Ok(MessagePage {
            next_after: if more {
                items.last().map(|message| message.sequence)
            } else {
                None
            },
            items,
        })
    }

    pub fn pending(&self, recipient: &str, limit: u16) -> Result<Vec<ChatMessage>, E> {
        if !(1..=256).contains(&limit) {
            return Err(E::InvalidInput);
        }
        let mut query=self.connection.prepare("SELECT seq,record FROM messages WHERE recipient=?1 AND delivery='queued' ORDER BY seq LIMIT ?2")?;
        let rows = query.query_map(params![recipient, limit], |row| {
            Ok((row.get::<_, u64>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (seq, text) = row?;
            let mut record: ChatMessage = decode(&text)?;
            record.sequence = seq;
            Ok(record)
        })
        .collect()
    }

    pub fn pending_for(
        &self,
        recipient: &str,
        run: Option<&str>,
        limit: u16,
    ) -> Result<Vec<ChatMessage>, E> {
        self.pending_for_after(recipient, run, None, limit)
    }

    /// Queue metadata for recovery projections; never decodes message content.
    pub(crate) fn has_pending_for(&self, recipient: &str, run: Option<&str>) -> Result<bool, E> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE recipient=?1 AND delivery='queued' AND json_extract(record,'$.target_run') IS ?2 AND seq>0)",
            params![recipient, run],
            |row| row.get(0),
        )?)
    }

    /// One bounded queue page, without claiming or changing delivery state.
    /// Schedulers can continue past inputs held by Task control.
    pub(crate) fn pending_for_after(
        &self,
        recipient: &str,
        run: Option<&str>,
        after: Option<u64>,
        limit: u16,
    ) -> Result<Vec<ChatMessage>, E> {
        if !(1..=256).contains(&limit) || after.is_some_and(|v| v > i64::MAX as u64) {
            return Err(E::InvalidInput);
        }
        let mut query = self.connection.prepare("SELECT seq,record FROM messages WHERE recipient=?1 AND delivery='queued' AND json_extract(record,'$.target_run') IS ?2 AND seq>?3 ORDER BY seq LIMIT ?4")?;
        query
            .query_map(params![recipient, run, after.unwrap_or(0), limit], |row| {
                Ok((row.get::<_, u64>(0)?, row.get::<_, String>(1)?))
            })?
            .map(|row| {
                let (seq, text) = row?;
                let mut record: ChatMessage = decode(&text)?;
                record.sequence = seq;
                Ok(record)
            })
            .collect()
    }

    /// Ordering key for an executor session's queued input: whether any of it
    /// was written by the user, and its oldest sequence. `None` when nothing
    /// is queued. Never decodes message content.
    pub(crate) fn queued_input_key(
        &self,
        recipient: &str,
        run: &str,
    ) -> Result<Option<(bool, u64)>, E> {
        let (oldest, user) = self.connection.query_row(
            "SELECT MIN(seq),MAX(json_extract(record,'$.author')='user' AND json_extract(record,'$.kind')='text') FROM messages WHERE recipient=?1 AND delivery='queued' AND json_extract(record,'$.target_run')=?2 AND seq>0",
            params![recipient, run],
            |row| Ok((row.get::<_, Option<u64>>(0)?, row.get::<_, Option<bool>>(1)?)),
        )?;
        Ok(oldest.map(|oldest| (user.unwrap_or(false), oldest)))
    }

    pub fn message(&self, id: &str) -> Result<ChatMessage, E> {
        let (seq, text) = self
            .connection
            .query_row("SELECT seq,record FROM messages WHERE id=?1", [id], |row| {
                Ok((row.get::<_, u64>(0)?, row.get::<_, String>(1)?))
            })
            .optional()?
            .ok_or(E::NotFound)?;
        let mut message: ChatMessage = decode(&text)?;
        message.sequence = seq;
        Ok(message)
    }

    /// Locate the original v1 answer command before QuestionAnswer audit
    /// entries were added. The oldest exact actor/text match is the winner.
    pub(crate) fn legacy_answer_command(
        &self,
        question: &str,
        text: &str,
        coordinator: Option<&str>,
    ) -> Result<Option<String>, E> {
        Ok(self.connection.query_row(
            "SELECT id FROM lab_commands WHERE json_extract(request,'$[1][0]')='answer' AND json_extract(request,'$[1][1]')=?1 AND json_extract(request,'$[1][2]')=?2 AND json_extract(request,'$[1][3]') IS ?3 ORDER BY rowid LIMIT 1",
            params![question, text, coordinator],
            |row| row.get(0),
        ).optional()?)
    }

    /// Direct user intent is selected independently of returned-material backlog.
    /// Copies attached to Tasks/Runs and outbox feedback never enter this lane.
    pub(crate) fn pending_direct(&self, recipient: &str) -> Result<Vec<ChatMessage>, E> {
        let mut query = self.connection.prepare("SELECT seq,record FROM messages WHERE recipient=?1 AND delivery='queued' AND json_extract(record,'$.target_run') IS NULL AND json_extract(record,'$.author')='user' AND json_extract(record,'$.kind')='text' AND json_extract(record,'$.task_id') IS NULL AND json_extract(record,'$.run_id') IS NULL AND json_extract(record,'$.source_outbox') IS NULL ORDER BY seq LIMIT 16")?;
        query
            .query_map([recipient], |row| {
                Ok((row.get::<_, u64>(0)?, row.get::<_, String>(1)?))
            })?
            .map(|row| {
                let (sequence, text) = row?;
                let mut message: ChatMessage = decode(&text)?;
                message.sequence = sequence;
                Ok(message)
            })
            .collect()
    }

    /// Native deltas and final snapshots update the same stable message row.
    /// No text is interpreted as an executable collaboration action.
    pub fn assistant_text(&mut self, mut message: ChatMessage, delta: bool) -> Result<(), E> {
        match self.message(&message.id) {
            Ok(previous) => {
                if previous.turn_id != message.turn_id || previous.author != message.author {
                    return Err(E::IdempotencyConflict);
                }
                if delta {
                    message.text = previous.text + &message.text;
                }
                if message.text.len() > 1024 * 1024 {
                    return Err(E::InvalidInput);
                }
                message.sequence = 0;
                let transaction = self
                    .connection
                    .transaction_with_behavior(TransactionBehavior::Immediate)?;
                let rev = next_value(&transaction, "rev")?;
                transaction.execute(
                    "UPDATE messages SET rev=?1,record=?2 WHERE id=?3",
                    params![rev, encode(&message)?, message.id],
                )?;
                transaction.commit()?;
                Ok(())
            }
            Err(E::NotFound) => self.append(message).map(|_| ()),
            Err(error) => Err(error),
        }
    }

    pub fn begin_turn(&mut self, turn: &ChatTurn) -> Result<(), E> {
        self.begin_turn_inner(turn, None, false, None)
    }

    #[cfg(test)]
    pub(crate) fn begin_admitted_turn(&mut self, turn: &ChatTurn) -> Result<(), E> {
        self.begin_turn_inner(turn, None, true, None)
    }

    #[cfg(test)]
    pub(crate) fn begin_summary_turn(
        &mut self,
        turn: &ChatTurn,
        report: crate::SummaryReport,
    ) -> Result<(), E> {
        self.begin_turn_inner(turn, Some(report), true, None)
    }

    pub(crate) fn begin_priced_admitted_turn(
        &mut self,
        turn: &ChatTurn,
        pricing: &crate::pricing::UsageAdmission,
    ) -> Result<(), E> {
        self.begin_turn_inner(turn, None, true, Some(pricing))
    }

    pub(crate) fn begin_priced_summary_turn(
        &mut self,
        turn: &ChatTurn,
        report: crate::SummaryReport,
        pricing: &crate::pricing::UsageAdmission,
    ) -> Result<(), E> {
        self.begin_turn_inner(turn, Some(report), true, Some(pricing))
    }

    fn begin_turn_inner(
        &mut self,
        turn: &ChatTurn,
        report: Option<crate::SummaryReport>,
        admission: bool,
        pricing: Option<&crate::pricing::UsageAdmission>,
    ) -> Result<(), E> {
        if turn.state != TurnState::Writing
            || turn.messages.is_empty() && turn.role != crate::MessageAuthor::SideQuestion
        {
            return Err(E::InvalidInput);
        }
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let active: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE session=?1 AND active=1)",
            [&turn.session_id],
            |row| row.get(0),
        )?;
        if active {
            return Err(E::InvalidTransition);
        }
        let mut lab: LabState = decode(&transaction.query_row(
            "SELECT state FROM lab_state WHERE singleton=1",
            [],
            |r| r.get::<_, String>(0),
        )?)?;
        if lab.pending_handoff.is_some() {
            return Err(E::CoordinatorLocked);
        }
        if report
            .as_ref()
            .is_some_and(|report| !turn.summary_only || report.turn_id != turn.id)
        {
            return Err(E::InvalidInput);
        }
        let mut changed = false;
        let mut reservation = None;
        if admission {
            // Same error as scheduling and channel starts use for a non-active Lab.
            if lab.control != crate::LabControl::Active {
                return Err(E::InvalidTransition);
            }
            if !lab.authorization.native_config || !lab.authorization.model_calls {
                return Err(E::AuthorizationRequired);
            }
            if lab.authorization.turns_exhausted() {
                return Err(E::BudgetExhausted);
            }
            let held = crate::pricing::admission_reservation(&transaction, &lab, turn, pricing)?;
            crate::budget::check_reservation(
                &transaction,
                &lab.authorization.reported_budget,
                lab.authorization.used_turns,
                held.amount_usd,
            )?;
            reservation = Some(held);
            lab.authorization.used_turns = lab.authorization.used_turns.saturating_add(1);
            crate::coordinator_retry::admit(&transaction, &mut lab, turn)?;
            crate::reground::admit(&mut lab, turn)?;
            changed = true;
        }
        if let Some(report) = report {
            lab.summary_reports.insert(turn.id.clone(), report);
        }
        if turn.role == crate::MessageAuthor::Coordinator {
            for context in &mut lab.handoffs {
                if context.status == crate::HandoffContextStatus::Pending
                    && context.turn_id.is_none()
                    && context.to_instance_id.as_deref() == Some(turn.instance_id.as_str())
                {
                    context.turn_id = Some(turn.id.clone());
                    changed = true;
                }
            }
        }
        if changed {
            lab.version = lab.version.checked_add(1).ok_or(E::CorruptStore)?;
            transaction.execute(
                "UPDATE lab_state SET state=?1 WHERE singleton=1",
                [encode(&lab)?],
            )?;
        }
        let order = next_value(&transaction, "order")?;
        let rev = next_value(&transaction, "rev")?;
        transaction.execute(
            "INSERT INTO turns(id,session,active,record,rev,ord,role,task,run) VALUES(?1,?2,1,?3,?4,?5,?6,?7,?8)",
            params![
                turn.id,
                turn.session_id,
                encode(turn)?,
                rev,
                order,
                role_name(turn.role),
                turn.task_id,
                turn.run_id
            ],
        )?;
        if let Some(reservation) = reservation {
            crate::pricing::insert_reservation(&transaction, &reservation)?;
        }
        for id in &turn.messages {
            let text: String = transaction
                .query_row("SELECT record FROM messages WHERE id=?1", [id], |row| {
                    row.get(0)
                })
                .optional()?
                .ok_or(E::NotFound)?;
            let mut message: ChatMessage = decode(&text)?;
            if message.delivery != MessageDelivery::Queued
                || message.recipient.as_deref() != Some(&turn.instance_id)
            {
                return Err(E::InvalidTransition);
            }
            message.delivery = MessageDelivery::Writing;
            message.turn_id = Some(turn.id.clone());
            let rev = next_value(&transaction, "rev")?;
            transaction.execute(
                "UPDATE messages SET delivery='writing',rev=?1,record=?2 WHERE id=?3",
                params![rev, encode(&message)?, id],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub fn turn(&self, id: &str) -> Result<ChatTurn, E> {
        decode(
            &self
                .connection
                .query_row("SELECT record FROM turns WHERE id=?1", [id], |row| {
                    row.get::<_, String>(0)
                })
                .optional()?
                .ok_or(E::NotFound)?,
        )
    }

    pub fn active_turns(&self) -> Result<Vec<ChatTurn>, E> {
        let mut query = self
            .connection
            .prepare("SELECT record FROM turns WHERE active=1 ORDER BY id")?;
        query
            .query_map([], |row| row.get::<_, String>(0))?
            .map(|row| decode(&row?))
            .collect()
    }

    pub fn update_turn(
        &mut self,
        id: &str,
        state: TurnState,
        native: Option<String>,
    ) -> Result<(), E> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut turn: ChatTurn = decode(
            &transaction
                .query_row("SELECT record FROM turns WHERE id=?1", [id], |row| {
                    row.get::<_, String>(0)
                })
                .optional()?
                .ok_or(E::NotFound)?,
        )?;
        let previous = turn.clone();
        let state = if matches!(
            turn.state,
            TurnState::Completed
                | TurnState::Interrupted
                | TurnState::Failed
                | TurnState::Abandoned
        ) {
            if matches!(
                state,
                TurnState::Completed
                    | TurnState::Interrupted
                    | TurnState::Failed
                    | TurnState::Abandoned
            ) && turn.state != state
            {
                return Err(E::InvalidTransition);
            }
            turn.state
        } else if turn.state == TurnState::Running && state == TurnState::Accepted {
            turn.state
        } else {
            state
        };
        turn.state = state;
        if let Some(native) = native {
            turn.native_turn_id = Some(native);
        }
        let active = !matches!(
            state,
            TurnState::Completed
                | TurnState::Interrupted
                | TurnState::Failed
                | TurnState::Abandoned
        );
        if turn != previous {
            // Lab clock of the first observed native start and final state.
            let now = now_ms();
            transaction.execute(
                "UPDATE turns SET active=?1,record=?2,rev=?3,started_ms=CASE WHEN ?4 THEN coalesce(started_ms,?6) ELSE started_ms END,ended_ms=CASE WHEN ?5 THEN coalesce(ended_ms,?6) ELSE ended_ms END WHERE id=?7",
                params![
                    active,
                    encode(&turn)?,
                    next_value(&transaction, "rev")?,
                    state == TurnState::Running,
                    !active,
                    now,
                    id
                ],
            )?;
        }
        if !active || state == TurnState::Reconcile {
            // Observation of this turn stopped; open items have no result.
            crate::activity_store::mark_unresolved(&transaction, id)?;
        }
        let delivery = match state {
            TurnState::Planned => MessageDelivery::Queued,
            TurnState::Writing => MessageDelivery::Writing,
            TurnState::Accepted | TurnState::Running => MessageDelivery::Accepted,
            TurnState::Completed => MessageDelivery::Processed,
            TurnState::Reconcile | TurnState::Abandoned => MessageDelivery::Reconcile,
            TurnState::Failed | TurnState::Interrupted => MessageDelivery::Failed,
        };
        crate::turn_errors::mark_auto_continuation(&transaction, &turn)?;
        for message_id in &turn.messages {
            let mut message: ChatMessage = decode(&transaction.query_row(
                "SELECT record FROM messages WHERE id=?1",
                [message_id],
                |row| row.get::<_, String>(0),
            )?)?;
            if message.turn_id.as_deref().is_some_and(|owner| owner != id)
                || message.turn_id.is_none() && message.delivery == MessageDelivery::Queued
            {
                continue;
            }
            // Delivery reports delivery facts only. Input the native already
            // confirmed stays delivered when its turn later fails or is
            // stopped: the turn's own state carries that outcome. Only input
            // never confirmed by the native ends as a failed delivery.
            let delivery = if delivery == MessageDelivery::Failed
                && matches!(
                    message.delivery,
                    MessageDelivery::Accepted | MessageDelivery::Processed
                ) {
                MessageDelivery::Processed
            } else {
                delivery
            };
            if message.delivery == delivery {
                continue;
            }
            message.delivery = delivery;
            transaction.execute(
                "UPDATE messages SET delivery=?1,rev=?2,record=?3 WHERE id=?4",
                params![
                    delivery_name(delivery),
                    next_value(&transaction, "rev")?,
                    encode(&message)?,
                    message_id
                ],
            )?;
        }
        {
            let mut lab: LabState = decode(&transaction.query_row(
                "SELECT state FROM lab_state WHERE singleton=1",
                [],
                |r| r.get::<_, String>(0),
            )?)?;
            let mut changed = false;
            changed |= crate::coordinator_retry::settle(&transaction, &mut lab, &turn)?;
            if matches!(
                state,
                TurnState::Accepted | TurnState::Running | TurnState::Completed
            ) {
                changed |= crate::reground::acknowledge(&mut lab, &turn);
                for context in &mut lab.handoffs {
                    if context.turn_id.as_deref() == Some(id)
                        && context.status != crate::HandoffContextStatus::Processed
                    {
                        let next = if state == TurnState::Completed {
                            crate::HandoffContextStatus::Processed
                        } else {
                            crate::HandoffContextStatus::Delivered
                        };
                        changed |= context.status != next;
                        context.status = next;
                    }
                }
            }
            if changed {
                lab.version = lab.version.checked_add(1).ok_or(E::CorruptStore)?;
                transaction.execute(
                    "UPDATE lab_state SET state=?1 WHERE singleton=1",
                    [encode(&lab)?],
                )?;
            }
        }
        if matches!(
            state,
            TurnState::Accepted | TurnState::Running | TurnState::Completed
        ) {
            crate::pricing::revive_received(&transaction, id)?;
        }
        if !active {
            crate::pricing::reconcile(&transaction)?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Commits a scoped structured call before task commands or other effects.
    /// Returns an existing completed response; unfinished calls resume idempotent
    /// application steps using the same call ID, never a new random dispatch.
    pub fn begin_tool(
        &mut self,
        id: &str,
        request: &impl Serialize,
    ) -> Result<Option<serde_json::Value>, E> {
        valid_id(id)?;
        let encoded = encode(request)?;
        if let Some((previous, result)) = self
            .connection
            .query_row(
                "SELECT request,result FROM tool_calls WHERE id=?1",
                [id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .optional()?
        {
            if previous != encoded {
                return Err(E::IdempotencyConflict);
            }
            return result.map(|text| decode(&text)).transpose();
        }
        self.connection.execute(
            "INSERT INTO tool_calls(id,request,result) VALUES(?1,?2,NULL)",
            params![id, encoded],
        )?;
        Ok(None)
    }

    pub(crate) fn tool_result(
        &self,
        id: &str,
        request: &impl Serialize,
    ) -> Result<Option<serde_json::Value>, E> {
        let row = self
            .connection
            .query_row(
                "SELECT request,result FROM tool_calls WHERE id=?1",
                [id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .optional()?;
        match row {
            None => Ok(None),
            Some((previous, result)) => {
                if previous != encode(request)? {
                    return Err(E::IdempotencyConflict);
                }
                result.map(|text| decode(&text)).transpose()
            }
        }
    }
    pub(crate) fn tool_request<T: DeserializeOwned>(&self, id: &str) -> Result<Option<T>, E> {
        self.connection
            .query_row("SELECT request FROM tool_calls WHERE id=?1", [id], |r| {
                r.get::<_, String>(0)
            })
            .optional()?
            .map(|text| decode(&text))
            .transpose()
    }

    /// The most recently begun turn of one executor Run, if any.
    pub fn latest_run_turn(&self, task: &str, run: &str) -> Result<Option<ChatTurn>, E> {
        self.connection
            .query_row(
                "SELECT record FROM turns WHERE task=?1 AND run=?2 ORDER BY ord DESC LIMIT 1",
                [task, run],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .map(|text| decode(&text))
            .transpose()
    }

    /// Recent persisted turns of one instance that reported a real context
    /// window size, newest first (bounded). Callers must check model/version
    /// compatibility and never borrow `used_tokens` across Runs.
    pub(crate) fn recent_instance_window_turns(
        &self,
        instance_id: &str,
        limit: usize,
    ) -> Result<Vec<ChatTurn>, E> {
        valid_id(instance_id)?;
        let mut query = self.connection.prepare(
            "SELECT record FROM turns \
             WHERE json_extract(record,'$.instance_id')=?1 \
             AND json_extract(record,'$.context.window_tokens') IS NOT NULL \
             ORDER BY ord DESC,rowid DESC LIMIT ?2",
        )?;
        query
            .query_map(params![instance_id, limit as i64], |row| {
                row.get::<_, String>(0)
            })?
            .map(|row| decode(&row?))
            .collect()
    }

    /// The latest confirmed handshake `observed_model` for one instance under
    /// the same explicit `requested_model` (`None` = native default).
    pub(crate) fn latest_instance_observed_model(
        &self,
        instance_id: &str,
        requested_model: Option<&str>,
    ) -> Result<Option<String>, E> {
        valid_id(instance_id)?;
        Ok(self
            .connection
            .query_row(
                "SELECT json_extract(record,'$.observed_model') FROM attempt_observations \
                 WHERE json_extract(record,'$.instance_id')=?1 \
                 AND json_extract(record,'$.confirmed')=1 \
                 AND json_extract(record,'$.observed_model') IS NOT NULL \
                 AND json_extract(record,'$.launch.requested_model') IS ?2 \
                 ORDER BY seq DESC LIMIT 1",
                params![instance_id, requested_model],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }

    /// Exact delivery column of one message by its unique ID, without reading
    /// or decoding the message body.
    pub(crate) fn message_delivery_by_id(&self, id: &str) -> Result<Option<String>, E> {
        valid_id(id)?;
        Ok(self
            .connection
            .query_row("SELECT delivery FROM messages WHERE id=?1", [id], |row| {
                row.get(0)
            })
            .optional()?)
    }

    /// Fallback lookup of a Run's resource-routing status message delivery
    /// state when `run_dispatch_input` is not present.
    pub(crate) fn run_resource_routing_delivery(
        &self,
        task: &str,
        run: &str,
    ) -> Result<Option<String>, E> {
        prismlab_domain::TaskId::new(task).map_err(|_| E::InvalidInput)?;
        prismlab_domain::RunId::new(run).map_err(|_| E::InvalidInput)?;
        Ok(self
            .connection
            .query_row(
                "SELECT delivery FROM messages \
                 WHERE task=?1 \
                 AND id LIKE '%-resources' \
                 AND json_extract(record,'$.run_id')=?2 \
                 AND json_extract(record,'$.target_run')=?2 \
                 AND json_extract(record,'$.author')='lab' \
                 AND json_extract(record,'$.kind')='status' \
                 ORDER BY seq DESC LIMIT 1",
                params![task, run],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Whether any input turn, finished or not, was ever begun on this session.
    pub(crate) fn session_has_turns(&self, session: &str) -> Result<bool, E> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE session=?1)",
            [session],
            |row| row.get(0),
        )?)
    }

    /// Inputs to `recipient` (not bound to a Run) whose delivery is not
    /// final, oldest first and bounded by [`OPEN_INPUT_SCAN`]. Processed input
    /// and a failed delivery whose turn ended are history, not pending work.
    pub(crate) fn open_inputs(&self, recipient: &str) -> Result<Vec<ChatMessage>, E> {
        let mut query = self.connection.prepare("SELECT seq,record FROM messages WHERE recipient=?1 AND delivery NOT IN ('processed','failed') AND json_extract(record,'$.target_run') IS NULL ORDER BY seq LIMIT ?2")?;
        query
            .query_map(params![recipient, OPEN_INPUT_SCAN as i64], |row| {
                Ok((row.get::<_, u64>(0)?, row.get::<_, String>(1)?))
            })?
            .map(|row| {
                let (sequence, text) = row?;
                let mut message: ChatMessage = decode(&text)?;
                message.sequence = sequence;
                Ok(message)
            })
            .collect()
    }
    pub(crate) fn unfinished_input_decisions(&self) -> Result<bool, E> {
        Ok(self.connection.query_row("SELECT EXISTS(SELECT 1 FROM lab_commands c LEFT JOIN messages m ON m.id=c.id WHERE json_extract(c.request,'$[1][0]') IN ('send','answer') AND m.id IS NULL)",[],|r|r.get(0))?)
    }

    pub fn finish_tool(&mut self, id: &str, result: &serde_json::Value) -> Result<(), E> {
        let encoded = encode(result)?;
        let previous = self
            .connection
            .query_row("SELECT result FROM tool_calls WHERE id=?1", [id], |row| {
                row.get::<_, Option<String>>(0)
            })
            .optional()?
            .ok_or(E::NotFound)?;
        if previous
            .as_ref()
            .is_some_and(|previous| previous != &encoded)
        {
            return Err(E::IdempotencyConflict);
        }
        self.connection.execute(
            "UPDATE tool_calls SET result=?1 WHERE id=?2",
            params![encoded, id],
        )?;
        Ok(())
    }

    pub(crate) fn message_exists(&self, id: &str) -> Result<bool, E> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE id=?1)",
            [id],
            |row| row.get(0),
        )?)
    }
}

fn insert_message_in_transaction(
    transaction: &rusqlite::Transaction<'_>,
    message: &mut ChatMessage,
) -> Result<(), E> {
    valid_id(&message.id)?;
    if message.text.len() > 1024 * 1024 {
        return Err(E::InvalidInput);
    }
    message.sequence = 0;
    if let Some(previous) = transaction
        .query_row(
            "SELECT seq,record FROM messages WHERE id=?1",
            [&message.id],
            |row| Ok((row.get::<_, u64>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?
    {
        let mut existing: ChatMessage = decode(&previous.1)?;
        let mut comparison = existing.clone();
        comparison.delivery = message.delivery;
        comparison.turn_id = message.turn_id.clone();
        if comparison != *message
            || !crate::message_references::read_references(transaction, &message.id)?
                .references
                .is_empty()
        {
            return Err(E::IdempotencyConflict);
        }
        existing.sequence = previous.0;
        *message = existing;
        return Ok(());
    }
    if message.delivery == MessageDelivery::Queued {
        let state: LabState = decode(&transaction.query_row(
            "SELECT state FROM lab_state WHERE singleton=1",
            [],
            |row| row.get::<_, String>(0),
        )?)?;
        if state.pending_handoff.is_some() {
            return Err(E::CoordinatorLocked);
        }
    }
    // The sequence is the shared first-observed order of the feed.
    let order = next_value(transaction, "order")?;
    let rev = next_value(transaction, "rev")?;
    transaction.execute(
        "INSERT INTO messages(seq,id,task,recipient,delivery,record,rev,observed_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
        params![
            order,
            message.id,
            message.task_id,
            message.recipient,
            delivery_name(message.delivery),
            encode(message)?,
            rev,
            now_ms()
        ],
    )?;
    message.sequence = order;
    Ok(())
}

/// Open inputs read for one decision; reaching the bound counts as pending.
pub(crate) const OPEN_INPUT_SCAN: usize = 512;

/// Keep an exact WAL-inclusive recovery image before its readable format
/// changes. The caller holds the source write reservation throughout.
fn backup_version(path: &Path, version: u32) -> Result<std::path::PathBuf, E> {
    struct CleanupGuard(Option<std::path::PathBuf>);
    impl Drop for CleanupGuard {
        fn drop(&mut self) {
            if let Some(partial) = self.0.take() {
                let _ = std::fs::remove_file(partial);
            }
        }
    }
    for index in 1..=10_000 {
        let name = path.file_name().ok_or(E::InvalidInput)?.to_string_lossy();
        let target = path.with_file_name(format!("{name}.schema-v{version}-backup-{index}.sqlite"));
        let reserved = match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(E::Storage),
        };
        // Declared before the SQLite handles so handles close before cleanup runs on error.
        let mut cleanup = CleanupGuard(Some(target.clone()));
        let copy_result = (|| -> Result<(), E> {
            let source =
                Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            let mut destination =
                Connection::open_with_flags(&target, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            {
                let backup = rusqlite::backup::Backup::new(&source, &mut destination)?;
                loop {
                    match backup.step(128)? {
                        rusqlite::backup::StepResult::Done => break,
                        rusqlite::backup::StepResult::More => {}
                        _ => return Err(E::Storage),
                    }
                }
            }
            destination.pragma_update(None, "journal_mode", "DELETE")?;
            drop(destination);
            reserved.sync_all().map_err(|_| E::Storage)?;
            Ok(())
        })();
        drop(reserved);
        copy_result?;
        cleanup.0 = None;
        return Ok(target);
    }
    Err(E::Storage)
}

pub(crate) fn delivery_name(value: MessageDelivery) -> &'static str {
    match value {
        MessageDelivery::Queued => "queued",
        MessageDelivery::Writing => "writing",
        MessageDelivery::Accepted => "accepted",
        MessageDelivery::Processed => "processed",
        MessageDelivery::Reconcile => "reconcile",
        MessageDelivery::Failed => "failed",
    }
}

#[cfg(test)]
#[path = "tests/pending_store.rs"]
mod pending_tests;

#[cfg(test)]
mod read_cache_tests {
    use super::*;

    #[test]
    fn shared_state_reuses_decoding_and_tracks_local_and_external_commits() {
        let root = std::env::temp_dir().join(crate::fresh_id("prismlab-state-cache-").unwrap());
        std::fs::create_dir(&root).unwrap();
        let path = root.join("collaboration.sqlite");
        let mut store = ConversationStore::open(&path, "project").unwrap();
        let first = store.state_shared().unwrap();
        assert!(Arc::ptr_eq(&first, &store.state_shared().unwrap()));
        store.bump_feed_rev().unwrap();
        assert!(Arc::ptr_eq(&first, &store.state_shared().unwrap()));
        store
            .decide("local", Some(0), &"local", |state| {
                state.control = crate::LabControl::Paused;
                Ok(())
            })
            .unwrap();
        let paused = store.state_shared().unwrap();
        assert_eq!(paused.control, crate::LabControl::Paused);
        assert!(!Arc::ptr_eq(&first, &paused));
        let mut external = ConversationStore::open(&path, "project").unwrap();
        external
            .decide("external", Some(paused.version), &"external", |state| {
                state.control = crate::LabControl::Active;
                Ok(())
            })
            .unwrap();
        let resumed = store.state_shared().unwrap();
        assert_eq!(resumed.control, crate::LabControl::Active);
        assert_eq!(resumed.version, paused.version + 1);
        assert!(Arc::ptr_eq(&resumed, &store.state_shared().unwrap()));
        let writes = store.local_write_count();
        for _ in 0..4 {
            assert!(Arc::ptr_eq(&resumed, &store.state_shared().unwrap()));
        }
        assert_eq!(
            store.local_write_count(),
            writes,
            "TEMP observation refresh must settle after one external change"
        );
        drop(external);
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn activity_clock_tracks_extension_writes_without_reopening_database() {
        let root = std::env::temp_dir().join(crate::fresh_id("prismlab-activity-cache-").unwrap());
        std::fs::create_dir(&root).unwrap();
        let mut store =
            ConversationStore::open(&root.join("collaboration.sqlite"), "project").unwrap();
        let before = store.last_activity_at_ms().unwrap().unwrap_or(0);
        store
            .append(ChatMessage {
                id: "message".into(),
                sequence: 0,
                author: crate::MessageAuthor::User,
                instance_id: None,
                task_id: None,
                run_id: None,
                kind: crate::MessageKind::Text,
                text: "hello".into(),
                delivery: MessageDelivery::Queued,
                turn_id: None,
                recipient: None,
                source_outbox: None,
                target_run: None,
            })
            .unwrap();
        let timestamp = before + 1000;
        store
            .connection
            .execute(
                "UPDATE messages SET observed_ms=?1 WHERE id='message'",
                [timestamp],
            )
            .unwrap();
        assert_eq!(store.last_activity_at_ms().unwrap(), Some(timestamp));
        let writes = store.local_write_count();
        assert_eq!(store.last_activity_at_ms().unwrap(), Some(timestamp));
        assert_eq!(store.local_write_count(), writes);
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn external_activity_is_preserved_when_a_decision_refreshes_state_first() {
        let root =
            std::env::temp_dir().join(crate::fresh_id("prismlab-external-activity-").unwrap());
        std::fs::create_dir(&root).unwrap();
        let path = root.join("collaboration.sqlite");
        let mut store = ConversationStore::open(&path, "project").unwrap();
        store.state_shared().unwrap();
        let timestamp = store.last_activity_at_ms().unwrap().unwrap_or(0) + 60_000;
        let mut external = ConversationStore::open(&path, "project").unwrap();
        external
            .append(ChatMessage {
                id: "external".into(),
                sequence: 0,
                author: crate::MessageAuthor::User,
                instance_id: None,
                task_id: None,
                run_id: None,
                kind: crate::MessageKind::Text,
                text: "external activity".into(),
                delivery: MessageDelivery::Queued,
                turn_id: None,
                recipient: None,
                source_outbox: None,
                target_run: None,
            })
            .unwrap();
        external
            .connection
            .execute(
                "UPDATE messages SET observed_ms=?1 WHERE id='external'",
                [timestamp],
            )
            .unwrap();
        store
            .decide("local-after-external", Some(0), &"decision", |state| {
                state.control = crate::LabControl::Paused;
                Ok(())
            })
            .unwrap();
        assert_eq!(store.last_activity_at_ms().unwrap(), Some(timestamp));
        assert_eq!(store.cached_state_version(), Some(1));
        store
            .connection
            .execute(
                "UPDATE lab_state SET state=json_set(state,'$.version',2)",
                [],
            )
            .unwrap();
        assert_eq!(store.cached_state_version(), None);
        assert_eq!(store.state_shared().unwrap().version, 2);
        drop(external);
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
}
