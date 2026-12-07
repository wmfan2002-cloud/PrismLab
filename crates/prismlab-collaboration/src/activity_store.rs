//! Feed storage: structured activities, lazily loaded details and the shared
//! project counters. `rev` changes on every insert or in-place update of a
//! message, turn or activity; `order` is assigned once at first storage and
//! shared by message sequences, turns and activities.

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params, types::Value as Sql};
use std::collections::BTreeSet;

use crate::{
    ActivityDetailKind, ActivityDetailRef, ActivityDetailText, ActivityRecord, ActivityStatus,
    Approval, ChatMessage, CollaborationError as E, ConversationStore, FeedCursor, FeedMessage,
    FeedPage, FeedQuery, FeedRun, FeedScope, FeedTurn, LabState, MessageAuthor,
    handoff::HANDOFF_WITHDRAWAL_PREFIX,
    store::{decode, encode},
    valid_id,
};

pub(crate) const TURN_DETAIL_MAX: u64 = 1024 * 1024;
/// Bounded fields keep real records far below this; it guards the row size.
const RECORD_MAX: usize = 1024 * 1024;
const WINDOW_TURNS: usize = 20;
const MAX_RUNS: usize = 64;

/// v4: feed counters, message/turn revisions and the activity tables. The
/// caller owns the migration transaction and the pre-upgrade backup.
pub(crate) const MIGRATE_V4: &str = "\
ALTER TABLE messages ADD COLUMN rev INTEGER NOT NULL DEFAULT 0;\
ALTER TABLE messages ADD COLUMN observed_ms INTEGER;\
UPDATE messages SET rev=seq;\
CREATE INDEX message_rev ON messages(rev);\
ALTER TABLE turns ADD COLUMN rev INTEGER NOT NULL DEFAULT 0;\
ALTER TABLE turns ADD COLUMN ord INTEGER NOT NULL DEFAULT 0;\
ALTER TABLE turns ADD COLUMN role TEXT;\
ALTER TABLE turns ADD COLUMN task TEXT;\
ALTER TABLE turns ADD COLUMN run TEXT;\
ALTER TABLE turns ADD COLUMN started_ms INTEGER;\
ALTER TABLE turns ADD COLUMN ended_ms INTEGER;\
UPDATE turns SET role=json_extract(record,'$.role'),task=json_extract(record,'$.task_id'),run=json_extract(record,'$.run_id'),\
ord=coalesce((SELECT max(m.seq) FROM messages m,json_each(turns.record,'$.messages') j WHERE m.id=j.value),0),\
rev=(SELECT coalesce(max(seq),0) FROM messages)+rowid;\
CREATE INDEX turn_rev ON turns(rev);\
CREATE INDEX turn_order ON turns(ord);\
CREATE INDEX turn_run ON turns(task,run,ord);\
CREATE TABLE feed_counters(name TEXT PRIMARY KEY,value INTEGER NOT NULL);\
INSERT INTO feed_counters VALUES('rev',max(coalesce((SELECT max(rev) FROM messages),0),coalesce((SELECT max(rev) FROM turns),0)));\
INSERT INTO feed_counters VALUES('order',max(coalesce((SELECT seq FROM sqlite_sequence WHERE name='messages'),0),coalesce((SELECT max(seq) FROM messages),0),coalesce((SELECT max(ord) FROM turns),0)));\
CREATE TABLE activities(id TEXT PRIMARY KEY,rev INTEGER NOT NULL,ord INTEGER NOT NULL,turn TEXT NOT NULL,task TEXT,run TEXT,role TEXT NOT NULL,status TEXT NOT NULL,record TEXT NOT NULL);\
CREATE INDEX activity_rev ON activities(rev);\
CREATE INDEX activity_order ON activities(ord);\
CREATE INDEX activity_turn ON activities(turn,status);\
CREATE INDEX activity_run ON activities(task,run,ord);\
CREATE TABLE activity_details(activity TEXT NOT NULL REFERENCES activities(id),id TEXT NOT NULL,turn TEXT NOT NULL,kind TEXT NOT NULL,file_path TEXT,truncated INTEGER NOT NULL,bytes INTEGER NOT NULL,text TEXT NOT NULL,PRIMARY KEY(activity,id));\
CREATE INDEX detail_turn ON activity_details(turn);";

/// Schema probes for an already-v4 database.
pub(crate) const V4_COLUMNS: [&str; 5] = [
    "SELECT rev,observed_ms FROM messages LIMIT 0",
    "SELECT rev,ord,role,task,run,started_ms,ended_ms FROM turns LIMIT 0",
    "SELECT name,value FROM feed_counters LIMIT 0",
    "SELECT id,rev,ord,turn,task,run,role,status,record FROM activities LIMIT 0",
    "SELECT activity,id,turn,kind,file_path,truncated,bytes,text FROM activity_details LIMIT 0",
];

pub(crate) fn next_value(connection: &Connection, name: &str) -> Result<u64, E> {
    Ok(connection.query_row(
        "UPDATE feed_counters SET value=value+1 WHERE name=?1 RETURNING value",
        [name],
        |row| row.get(0),
    )?)
}

pub(crate) fn now_ms() -> Option<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok())
}

pub(crate) fn role_name(role: MessageAuthor) -> &'static str {
    match role {
        MessageAuthor::User => "user",
        MessageAuthor::Coordinator => "coordinator",
        MessageAuthor::Executor => "executor",
        MessageAuthor::Lab => "lab",
        MessageAuthor::SideQuestion => "side_question",
    }
}

/// A turn left the running states without a result for these items.
pub(crate) fn mark_unresolved(connection: &Connection, turn: &str) -> Result<(), E> {
    let rows = {
        let mut query = connection.prepare(
            "SELECT id,record FROM activities WHERE turn=?1 AND status IN ('pending','started','output_only','awaiting_approval') ORDER BY ord",
        )?;
        query
            .query_map([turn], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?
    };
    for (id, record) in rows {
        let mut record: ActivityRecord = decode(&record)?;
        let display_stream = matches!(
            record.kind,
            crate::ActivityKind::Reasoning | crate::ActivityKind::Plan
        );
        if display_stream {
            let mut entry = crate::activity::ActivityEntry::restore(record);
            entry.finish_stream(now_ms());
            let (updated, details) = entry.snapshot();
            record = updated;
            if let Some(details) = details {
                for detail in details {
                    connection.execute(
                        "UPDATE activity_details SET text=?1,bytes=?2,truncated=?3 WHERE activity=?4 AND id=?5",
                        params![detail.text, detail.text.len() as u64, detail.truncated, id, detail.id],
                    )?;
                }
            }
        } else {
            record.status = ActivityStatus::Unresolved;
        }
        record.rev = next_value(connection, "rev")?;
        connection.execute(
            "UPDATE activities SET rev=?1,status=?2,record=?3 WHERE id=?4",
            params![record.rev, record.status.name(), encode(&record)?, id],
        )?;
    }
    Ok(())
}

/// The underlying tool lifecycle resumes after a decision. Queuing a denial
/// is not proof that it reached the native runtime; only a written response
/// or native resolution can establish `declined`.
fn approval_status(record: &mut ActivityRecord, approval: &Approval, observing: bool) {
    if record.status.is_terminal() {
        return;
    }
    let resolved = approval.payload["resolved"] == true;
    if approval.decision == Some(false)
        && (approval.payload["response_delivery"] == "written" || resolved)
    {
        record.status = ActivityStatus::Declined;
        record.ended_at_ms = record.ended_at_ms.or_else(now_ms);
    } else if !observing
        || approval.payload["invalidated"] == true
        || record.status == ActivityStatus::Unresolved
    {
        record.status = ActivityStatus::Unresolved;
    } else if !resolved
        && (approval.decision.is_none() || approval.payload["response_delivery"] == "not_queued")
    {
        record.status = ActivityStatus::AwaitingApproval;
    } else {
        record.status = if record.started_at_ms.is_some() {
            ActivityStatus::Started
        } else if record.output.is_some() {
            ActivityStatus::OutputOnly
        } else {
            ActivityStatus::Pending
        };
    }
}

/// Approval facts update display rows in the same decision transaction.
/// This function does not mutate LabState or authorize any native action.
pub(crate) const APPROVAL_ACTIVITY_QUERY: &str = "SELECT a.record,t.active=1 AND json_extract(t.record,'$.state')!='reconcile' FROM activities a INDEXED BY activity_approval JOIN turns t ON a.turn=t.id WHERE a.approval_id=?1 AND a.status NOT IN ('completed','failed','declined') ORDER BY a.ord";

pub(crate) fn sync_approval(connection: &Connection, approval: &Approval) -> Result<(), E> {
    let rows = {
        let mut query = connection.prepare(APPROVAL_ACTIVITY_QUERY)?;
        query
            .query_map([&approval.id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
            })?
            .collect::<Result<Vec<_>, _>>()?
    };
    for (text, observing) in rows {
        let mut record: ActivityRecord = decode(&text)?;
        let previous = record.status;
        approval_status(&mut record, approval, observing);
        if record.status != previous {
            record.rev = next_value(connection, "rev")?;
            connection.execute(
                "UPDATE activities SET rev=?1,status=?2,record=?3 WHERE id=?4",
                params![
                    record.rev,
                    record.status.name(),
                    encode(&record)?,
                    record.id
                ],
            )?;
        }
    }
    Ok(())
}

fn bound(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// Scope predicates over each table. `?1`/`?2` are always bound to the Task
/// and Run (NULL for the main scope, whose predicates do not use them).
struct Filter {
    messages: &'static str,
    turns: &'static str,
    activities: &'static str,
    task: Sql,
    run: Sql,
}

fn filter(scope: &FeedScope) -> Filter {
    match scope {
        FeedScope::Main => Filter {
            // Native executor traces and ordinary Run-bound Lab status stay
            // in the Run view. Its exact resource-routing receipt also stays
            // in main, beside the task card. CASE guards the nested JSON read:
            // ordinary status text is not necessarily JSON.
            messages: "NOT (json_extract(record,'$.author')='executor' AND json_extract(record,'$.turn_id') IS NOT NULL AND recipient IS NULL AND json_extract(record,'$.kind') IN ('text','tool','status'))
                AND NOT (json_extract(record,'$.author')='lab' AND json_extract(record,'$.kind')='status' AND json_extract(record,'$.run_id') IS NOT NULL
                    AND NOT CASE WHEN json_valid(json_extract(record,'$.text')) THEN coalesce(
                        json_type(json_extract(record,'$.text'),'$')='object'
                        AND json_extract(json_extract(record,'$.text'),'$.kind')='resource_routing'
                        AND json_type(json_extract(record,'$.text'),'$.version') IN ('integer','real')
                        AND json_extract(json_extract(record,'$.text'),'$.version')=1
                        AND task IS NOT NULL AND length(task)>0
                        AND json_extract(record,'$.task_id')=task
                        AND json_type(json_extract(record,'$.text'),'$.task_id')='text'
                        AND json_extract(json_extract(record,'$.text'),'$.task_id')=task
                        AND json_type(record,'$.run_id')='text' AND length(json_extract(record,'$.run_id'))>0
                        AND json_extract(record,'$.target_run')=json_extract(record,'$.run_id')
                        AND json_type(json_extract(record,'$.text'),'$.run_id')='text'
                        AND json_extract(json_extract(record,'$.text'),'$.run_id')=json_extract(record,'$.run_id')
                        AND recipient IS NOT NULL AND length(recipient)>0
                        AND json_extract(record,'$.recipient')=recipient
                        AND json_type(json_extract(record,'$.text'),'$.instance_id')='text'
                        AND json_extract(json_extract(record,'$.text'),'$.instance_id')=recipient, 0)
                    ELSE 0 END)",
            turns: "role='coordinator'",
            activities: "role='coordinator'",
            task: Sql::Null,
            run: Sql::Null,
        },
        FeedScope::Run { task_id, run_id } => Filter {
            messages: "task=?1 AND (json_extract(record,'$.run_id') IS NULL OR json_extract(record,'$.run_id')=?2)",
            turns: "task=?1 AND run=?2",
            activities: "task=?1 AND run=?2",
            task: Sql::Text(task_id.clone()),
            run: Sql::Text(run_id.clone()),
        },
    }
}

enum Item {
    Message(FeedMessage),
    Turn(FeedTurn),
    Activity(Box<ActivityRecord>),
    RunSource {
        rev: u64,
        order: u64,
        task_id: String,
        run_id: String,
        instance_id: String,
    },
}

impl Item {
    fn rev(&self) -> u64 {
        match self {
            Self::Message(item) => item.rev,
            Self::Turn(item) => item.rev,
            Self::Activity(item) => item.rev,
            Self::RunSource { rev, .. } => *rev,
        }
    }
    fn order(&self) -> u64 {
        match self {
            Self::Message(item) => item.message.sequence,
            Self::Turn(item) => item.order,
            Self::Activity(item) => item.order,
            Self::RunSource { order, .. } => *order,
        }
    }
}

const MESSAGE_COLUMNS: &str = "seq,rev,observed_ms,record";
const TURN_COLUMNS: &str = "ord,rev,started_ms,ended_ms,record";
const ACTIVITY_COLUMNS: &str = "ord,rev,record";

fn message_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(u64, u64, Option<u64>, String)> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
}
fn message(row: (u64, u64, Option<u64>, String)) -> Result<FeedMessage, E> {
    let mut message: ChatMessage = decode(&row.3)?;
    message.sequence = row.0;
    Ok(FeedMessage {
        message,
        rev: row.1,
        observed_at_ms: row.2,
    })
}
type TurnRow = (u64, u64, Option<u64>, Option<u64>, String);
fn turn_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TurnRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
    ))
}
fn turn(row: TurnRow) -> Result<FeedTurn, E> {
    let turn: crate::ChatTurn = decode(&row.4)?;
    let last_activity_at_ms = turn.last_activity_at_ms.max(row.2);
    Ok(FeedTurn {
        turn,
        order: row.0,
        rev: row.1,
        started_at_ms: row.2,
        ended_at_ms: row.3,
        last_activity_at_ms,
    })
}
fn activity_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(u64, u64, String)> {
    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
}
fn activity(row: (u64, u64, String)) -> Result<ActivityRecord, E> {
    let mut record: ActivityRecord = decode(&row.2)?;
    record.order = row.0;
    record.rev = row.1;
    Ok(record)
}

impl ConversationStore {
    /// A display-only clock on the exact native turn. The buffer calls this
    /// after saving its content, once per turn per batch. It changes no
    /// execution, delivery, approval or Task state.
    pub(crate) fn observe_turn_activity(&mut self, id: &str, at: u64) -> Result<(), E> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut turn: crate::ChatTurn = decode(
            &transaction
                .query_row("SELECT record FROM turns WHERE id=?1", [id], |row| {
                    row.get::<_, String>(0)
                })
                .optional()?
                .ok_or(E::NotFound)?,
        )?;
        if turn
            .last_activity_at_ms
            .is_some_and(|previous| previous >= at)
        {
            return Ok(());
        }
        turn.last_activity_at_ms = Some(at);
        transaction.execute(
            "UPDATE turns SET record=?1,rev=?2 WHERE id=?3",
            params![encode(&turn)?, next_value(&transaction, "rev")?, id],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// The most recently begun turn of one Lab session, finished or not.
    pub(crate) fn latest_session_turn(&self, session: &str) -> Result<Option<String>, E> {
        Ok(self
            .connection
            .query_row(
                "SELECT id FROM turns WHERE session=?1 ORDER BY ord DESC,rowid DESC LIMIT 1",
                [session],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Whether the turn showed any tool activity beyond reading, searching,
    /// reasoning and planning: a command, file change, web, MCP, Lab or
    /// sub-agent call, or an unclassified tool. Display data, never a gate.
    pub(crate) fn turn_ran_tools(&self, turn: &str) -> Result<bool, E> {
        Ok(self.connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM activities WHERE turn=?1 AND json_extract(record,'$.kind') NOT IN ('read','search','reasoning','plan'))",
            [turn],
            |row| row.get(0),
        )?)
    }

    /// A display-only context reading on a turn of `session`. A late report
    /// may follow the turn's end, so the turn state is not checked; it
    /// changes no execution, delivery, approval, budget or Task state. An
    /// unchanged reading writes nothing.
    pub(crate) fn observe_turn_context(
        &mut self,
        id: &str,
        session: &str,
        reading: crate::ContextReading,
    ) -> Result<(), E> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(record) = transaction
            .query_row("SELECT record FROM turns WHERE id=?1", [id], |row| {
                row.get::<_, String>(0)
            })
            .optional()?
        else {
            return Ok(());
        };
        let mut turn: crate::ChatTurn = decode(&record)?;
        if turn.session_id != session
            || turn.context.is_some_and(|stored| {
                (stored.used_tokens, stored.window_tokens)
                    == (reading.used_tokens, reading.window_tokens)
            })
        {
            return Ok(());
        }
        turn.context = Some(reading);
        transaction.execute(
            "UPDATE turns SET record=?1,rev=?2 WHERE id=?3",
            params![encode(&turn)?, next_value(&transaction, "rev")?, id],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// The highest project change counter currently stored.
    pub fn feed_rev(&self) -> Result<u64, E> {
        Ok(self.connection.query_row(
            "SELECT value FROM feed_counters WHERE name='rev'",
            [],
            |row| row.get(0),
        )?)
    }

    /// Advances the shared feed change counter so live push streams invalidate
    /// clients after out-of-band workspace artifacts (such as `.drawio` diagrams)
    /// are updated.
    pub fn bump_feed_rev(&mut self) -> Result<u64, E> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let rev = next_value(&transaction, "rev")?;
        transaction.commit()?;
        Ok(rev)
    }

    pub fn activity(&self, id: &str) -> Result<ActivityRecord, E> {
        valid_id(id)?;
        activity(
            self.connection
                .query_row(
                    &format!("SELECT {ACTIVITY_COLUMNS} FROM activities WHERE id=?1"),
                    [id],
                    activity_row,
                )
                .optional()?
                .ok_or(E::NotFound)?,
        )
    }

    pub(crate) fn task_activity_page(
        &self,
        task: &str,
        run: &str,
        turn: Option<&str>,
        after: u64,
        limit: usize,
    ) -> Result<Vec<ActivityRecord>, E> {
        valid_id(task)?;
        valid_id(run)?;
        if let Some(turn) = turn {
            valid_id(turn)?;
        }
        if !(1..=51).contains(&limit) {
            return Err(E::InvalidInput);
        }
        let mut query = self.connection.prepare(
            &format!("SELECT {ACTIVITY_COLUMNS} FROM activities WHERE task=?1 AND run=?2 AND (?3 IS NULL OR turn=?3) AND ord>?4 ORDER BY ord LIMIT ?5"),
        )?;
        query
            .query_map(
                params![task, run, turn, bound(after), limit as u64],
                activity_row,
            )?
            .map(|row| activity(row?))
            .collect()
    }

    /// Lab-tool activities for one exact `(task, run)` in first-observed order,
    /// used to project factual on-demand Skill/MCP usage onto the Run DTO.
    pub(crate) fn run_lab_tool_activities(
        &self,
        task: &str,
        run: &str,
    ) -> Result<Vec<ActivityRecord>, E> {
        valid_id(task)?;
        valid_id(run)?;
        let mut query = self.connection.prepare(&format!(
            "SELECT {ACTIVITY_COLUMNS} FROM activities \
             WHERE task=?1 AND run=?2 AND json_extract(record,'$.kind')='lab_tool' \
             ORDER BY ord ASC"
        ))?;
        query
            .query_map(params![task, run], activity_row)?
            .map(|row| activity(row?))
            .collect()
    }

    /// A permission may arrive after its native completion. Attach this
    /// reference without replaying the final snapshot or changing its state.
    pub(crate) fn anchor_final_activity(&mut self, id: &str, approval: &str) -> Result<(), E> {
        let mut record = match self.activity(id) {
            Ok(record) => record,
            Err(E::NotFound) => return Ok(()),
            Err(error) => return Err(error),
        };
        if !record.status.is_terminal() || record.approval_id.is_some() {
            return Ok(());
        }
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        record.approval_id = Some(approval.into());
        record.rev = next_value(&transaction, "rev")?;
        transaction.execute(
            "UPDATE activities SET rev=?1,record=?2,approval_id=?3 WHERE id=?4",
            params![record.rev, encode(&record)?, approval, id],
        )?;
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn display_streams(&self, turn: &str) -> Result<Vec<ActivityRecord>, E> {
        let mut query = self.connection.prepare(
            "SELECT ord,rev,record FROM activities WHERE turn=?1 AND status NOT IN ('completed','failed','declined') AND (id LIKE 'act-reasoning:%' OR id LIKE 'act-plan:%') ORDER BY ord",
        )?;
        query
            .query_map([turn], activity_row)?
            .map(|row| activity(row?))
            .collect()
    }

    pub fn activity_detail(&self, activity: &str, detail: &str) -> Result<ActivityDetailText, E> {
        valid_id(activity)?;
        valid_id(detail)?;
        let (kind, file_path, truncated, text): (String, Option<String>, bool, String) = self
            .connection
            .query_row(
                "SELECT kind,file_path,truncated,text FROM activity_details WHERE activity=?1 AND id=?2",
                [activity, detail],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?
            .ok_or(E::NotFound)?;
        Ok(ActivityDetailText {
            id: detail.into(),
            kind: match kind.as_str() {
                "diff" => ActivityDetailKind::Diff,
                "reasoning" => ActivityDetailKind::Reasoning,
                _ => return Err(E::CorruptStore),
            },
            file_path,
            text,
            truncated,
        })
    }

    /// Persists one already-redacted record and returns whether it changed
    /// storage. The stored lifecycle wins: a final record is never replaced
    /// (`record` becomes the stored one), and an item of a turn whose
    /// observation stopped stays `unresolved` until a final snapshot. A
    /// Diff details share the remaining 1 MB of their turn; reasoning has its
    /// own 32 KB per-item bound and does not consume that budget.
    pub(crate) fn save_activity(
        &mut self,
        record: &mut ActivityRecord,
        details: Option<&[ActivityDetailText]>,
    ) -> Result<bool, E> {
        self.save_activity_inner(record, details, false)
    }

    pub(crate) fn save_reasoning_snapshot(
        &mut self,
        record: &mut ActivityRecord,
        details: Option<&[ActivityDetailText]>,
    ) -> Result<bool, E> {
        self.save_activity_inner(record, details, true)
    }

    fn save_activity_inner(
        &mut self,
        record: &mut ActivityRecord,
        details: Option<&[ActivityDetailText]>,
        final_reasoning: bool,
    ) -> Result<bool, E> {
        valid_id(&record.id)?;
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let stored = transaction
            .query_row(
                "SELECT ord,rev,turn,status,record FROM activities WHERE id=?1",
                [&record.id],
                |row| {
                    Ok((
                        row.get::<_, u64>(0)?,
                        row.get::<_, u64>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                },
            )
            .optional()?;
        let observing: bool = transaction
            .query_row(
                "SELECT active=1 AND json_extract(record,'$.state')!='reconcile' FROM turns WHERE id=?1",
                [&record.turn_id],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(E::NotFound)?;
        let (order, unresolved) = match stored {
            Some((_, _, turn, ..)) if turn != record.turn_id => {
                return Err(E::IdempotencyConflict);
            }
            Some((order, rev, _, status, text))
                if matches!(status.as_str(), "completed" | "failed" | "declined") =>
            {
                let old = activity((order, rev, text))?;
                if final_reasoning
                    && observing
                    && old.kind == crate::ActivityKind::Reasoning
                    && record.kind == crate::ActivityKind::Reasoning
                    && old.status == ActivityStatus::Completed
                    && record.status == ActivityStatus::Completed
                {
                    (order, false)
                } else {
                    *record = old;
                    return Ok(false);
                }
            }
            Some((order, _, _, status, _)) => (order, status == "unresolved"),
            None => (next_value(&transaction, "order")?, false),
        };
        if !record.status.is_terminal() && (unresolved || !observing) {
            record.status = if matches!(
                record.kind,
                crate::ActivityKind::Reasoning | crate::ActivityKind::Plan
            ) {
                ActivityStatus::Completed
            } else {
                ActivityStatus::Unresolved
            };
        }
        if let Some(id) = &record.approval_id {
            let state: LabState = decode(&transaction.query_row(
                "SELECT state FROM lab_state WHERE singleton=1",
                [],
                |row| row.get::<_, String>(0),
            )?)?;
            if let Some(approval) = state.approvals.get(id) {
                approval_status(record, approval, observing);
            }
        }
        record.order = order;
        record.rev = next_value(&transaction, "rev")?;
        let mut stored = vec![];
        if let Some(details) = details {
            let used: u64 = transaction.query_row(
                "SELECT coalesce(sum(bytes),0) FROM activity_details WHERE turn=?1 AND activity!=?2 AND kind='diff'",
                [&record.turn_id, &record.id],
                |row| row.get(0),
            )?;
            let mut remaining = TURN_DETAIL_MAX.saturating_sub(used);
            for detail in details {
                valid_id(&detail.id)?;
                let mut detail = detail.clone();
                let limit = if detail.kind == ActivityDetailKind::Reasoning {
                    crate::activity::REASONING_MAX as u64
                } else {
                    remaining
                };
                if detail.text.len() as u64 > limit {
                    let end = crate::activity::boundary(
                        &detail.text,
                        usize::try_from(limit).unwrap_or(usize::MAX),
                    );
                    detail.text.truncate(end);
                    detail.truncated = true;
                }
                if detail.kind == ActivityDetailKind::Diff {
                    remaining = remaining.saturating_sub(detail.text.len() as u64);
                }
                stored.push(detail);
            }
            record.details = stored
                .iter()
                .map(|detail| ActivityDetailRef {
                    id: detail.id.clone(),
                    kind: detail.kind,
                    file_path: detail.file_path.clone(),
                    bytes: detail.text.len() as u64,
                    truncated: detail.truncated,
                })
                .collect();
        }
        let encoded = encode(record)?;
        if encoded.len() > RECORD_MAX {
            return Err(E::InvalidInput);
        }
        transaction.execute(
            "INSERT INTO activities(id,rev,ord,turn,task,run,role,status,record,approval_id) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10) ON CONFLICT(id) DO UPDATE SET rev=excluded.rev,status=excluded.status,record=excluded.record,approval_id=excluded.approval_id",
            params![
                record.id,
                record.rev,
                record.order,
                record.turn_id,
                record.task_id,
                record.run_id,
                role_name(record.role),
                record.status.name(),
                encoded,
                record.approval_id,
            ],
        )?;
        if details.is_some() {
            transaction.execute(
                "DELETE FROM activity_details WHERE activity=?1",
                [&record.id],
            )?;
            for detail in &stored {
                transaction.execute(
                    "INSERT INTO activity_details(activity,id,turn,kind,file_path,truncated,bytes,text) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                    params![
                        record.id,
                        detail.id,
                        record.turn_id,
                        match detail.kind {
                            ActivityDetailKind::Diff => "diff",
                            ActivityDetailKind::Reasoning => "reasoning",
                        },
                        detail.file_path,
                        detail.truncated,
                        detail.text.len() as u64,
                        detail.text
                    ],
                )?;
            }
        }
        transaction.commit()?;
        Ok(true)
    }

    /// Read-only feed projection; see `FeedCursor` for the three page kinds.
    pub fn feed(&self, query: &FeedQuery) -> Result<FeedPage, E> {
        if !(1..=500).contains(&query.limit) {
            return Err(E::InvalidInput);
        }
        if let FeedScope::Run { task_id, run_id } = &query.scope {
            valid_id(task_id)?;
            valid_id(run_id)?;
        }
        let filter = filter(&query.scope);
        let current = self.feed_rev()?;
        let limit = usize::from(query.limit);
        match query.cursor {
            FeedCursor::Since(since) => {
                let mut items = self.changed(&filter, since, limit)?;
                items.sort_by_key(Item::rev);
                let more = items.len() > limit;
                items.truncate(limit);
                let rev = if more {
                    items.last().map_or(current, Item::rev)
                } else {
                    current
                };
                let mut runs = if query.scope == FeedScope::Main {
                    self.runs("rev>?1 AND rev<=?2", bound(since), bound(rev))?
                } else {
                    vec![]
                };
                let mut seen = runs
                    .iter()
                    .map(|run| (run.task_id.clone(), run.run_id.clone()))
                    .collect::<BTreeSet<_>>();
                for item in &items {
                    if let Item::RunSource {
                        task_id,
                        run_id,
                        instance_id,
                        ..
                    } = item
                        && seen.insert((task_id.clone(), run_id.clone()))
                        && let Some(run) = self.run_view(
                            task_id.clone(),
                            run_id.clone(),
                            Some(instance_id.clone()),
                        )?
                    {
                        runs.push(run);
                    }
                }
                Ok(page(rev, more, None, items, runs))
            }
            FeedCursor::Latest | FeedCursor::Before(_) => {
                let end = match query.cursor {
                    FeedCursor::Before(before) => bound(before),
                    _ => i64::MAX,
                };
                let start = self.window_start(&filter, end)?;
                let mut items = self.window(&filter, start, end, limit)?;
                items.sort_by_key(|item| std::cmp::Reverse(item.order()));
                let mut truncated = false;
                if items.len() > limit {
                    // Never split records that share one order value.
                    let edge = items[limit - 1].order();
                    let keep = items.iter().take_while(|item| item.order() >= edge).count();
                    truncated = keep < items.len();
                    items.truncate(keep);
                }
                let earliest = items.iter().map(Item::order).min();
                let history = match earliest {
                    Some(earliest) if truncated || self.older(&filter, bound(earliest))? => {
                        Some(earliest)
                    }
                    _ => None,
                };
                let runs = if query.scope == FeedScope::Main {
                    let lower = earliest.map_or(start, bound);
                    self.runs("ord>=?1 AND ord<?2", lower, end)?
                } else {
                    vec![]
                };
                Ok(page(current, false, history, items, runs))
            }
        }
    }

    fn changed(&self, filter: &Filter, since: u64, limit: usize) -> Result<Vec<Item>, E> {
        let since = bound(since);
        let fetch = limit as i64 + 1;
        let args = |extra: &[Sql]| {
            let mut values = vec![filter.task.clone(), filter.run.clone()];
            values.extend_from_slice(extra);
            values
        };
        let mut items = vec![];
        let mut query = self.connection.prepare(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages WHERE rev>?3 AND ({}) ORDER BY rev LIMIT ?4",
            filter.messages
        ))?;
        for row in query.query_map(
            rusqlite::params_from_iter(args(&[Sql::Integer(since), Sql::Integer(fetch)])),
            message_row,
        )? {
            items.push(Item::Message(message(row?)?));
        }
        let mut query = self.connection.prepare(&format!(
            "SELECT {TURN_COLUMNS} FROM turns WHERE rev>?3 AND ({}) ORDER BY rev LIMIT ?4",
            filter.turns
        ))?;
        for row in query.query_map(
            rusqlite::params_from_iter(args(&[Sql::Integer(since), Sql::Integer(fetch)])),
            turn_row,
        )? {
            items.push(Item::Turn(turn(row?)?));
        }
        let mut query = self.connection.prepare(&format!(
            "SELECT {ACTIVITY_COLUMNS} FROM activities WHERE rev>?3 AND ({}) ORDER BY rev LIMIT ?4",
            filter.activities
        ))?;
        for row in query.query_map(
            rusqlite::params_from_iter(args(&[Sql::Integer(since), Sql::Integer(fetch)])),
            activity_row,
        )? {
            items.push(Item::Activity(Box::new(activity(row?)?)));
        }
        if matches!(&filter.task, Sql::Null) {
            // Run-bound Lab status stays hidden in main chat. Its exact routing
            // metadata still advances the same bounded delta cursor: native
            // exit feedback and handoff withdrawal both update old queue views.
            let mut query = self.connection.prepare(
                "SELECT seq,rev,task,json_extract(record,'$.run_id'),json_extract(record,'$.instance_id') \
                 FROM messages INDEXED BY message_rev WHERE rev>?1 AND task IS NOT NULL \
                 AND json_extract(record,'$.author')='lab' AND json_extract(record,'$.kind')='status' \
                 AND json_extract(record,'$.run_id') IS NOT NULL AND json_extract(record,'$.instance_id') IS NOT NULL \
                 AND (json_extract(record,'$.source_outbox') IS NOT NULL \
                   OR instr(id,?3)=1 AND recipient IS NULL AND delivery='processed') \
                 ORDER BY rev LIMIT ?2",
            )?;
            let rows =
                query.query_map(params![since, fetch, HANDOFF_WITHDRAWAL_PREFIX], |row| {
                    Ok((
                        row.get::<_, u64>(0)?,
                        row.get::<_, u64>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                })?;
            for row in rows {
                let (order, rev, task_id, run_id, instance_id) = row?;
                for id in [&task_id, &run_id, &instance_id] {
                    valid_id(id).map_err(|_| E::CorruptStore)?;
                }
                items.push(Item::RunSource {
                    rev,
                    order,
                    task_id,
                    run_id,
                    instance_id,
                });
            }
        }
        Ok(items)
    }

    /// Lower bound of a window: the 20th latest scoped turn before `end`,
    /// moved back to include that turn's own input messages.
    fn window_start(&self, filter: &Filter, end: i64) -> Result<i64, E> {
        let mut query = self.connection.prepare(&format!(
            "SELECT ord,json_extract(record,'$.messages') FROM turns WHERE ord<?3 AND ({}) ORDER BY ord DESC LIMIT ?4",
            filter.turns
        ))?;
        let turns = query
            .query_map(
                rusqlite::params_from_iter([
                    filter.task.clone(),
                    filter.run.clone(),
                    Sql::Integer(end),
                    Sql::Integer(WINDOW_TURNS as i64),
                ]),
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?)),
            )?
            .collect::<Result<Vec<_>, _>>()?;
        if turns.len() < WINDOW_TURNS {
            return Ok(0);
        }
        let (order, inputs) = turns.last().cloned().ok_or(E::CorruptStore)?;
        let input: Option<i64> = self.connection.query_row(
            "SELECT min(seq) FROM messages WHERE id IN (SELECT value FROM json_each(?1))",
            [inputs.unwrap_or_else(|| "[]".into())],
            |row| row.get(0),
        )?;
        Ok(input.map_or(order, |input| input.min(order)))
    }

    fn window(&self, filter: &Filter, start: i64, end: i64, limit: usize) -> Result<Vec<Item>, E> {
        let fetch = Sql::Integer(limit as i64 + 1);
        let args = || {
            rusqlite::params_from_iter([
                filter.task.clone(),
                filter.run.clone(),
                Sql::Integer(start),
                Sql::Integer(end),
                fetch.clone(),
            ])
        };
        let mut items = vec![];
        let mut query = self.connection.prepare(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages WHERE seq>=?3 AND seq<?4 AND ({}) ORDER BY seq DESC LIMIT ?5",
            filter.messages
        ))?;
        for row in query.query_map(args(), message_row)? {
            items.push(Item::Message(message(row?)?));
        }
        let mut query = self.connection.prepare(&format!(
            "SELECT {TURN_COLUMNS} FROM turns WHERE ord>=?3 AND ord<?4 AND ({}) ORDER BY ord DESC LIMIT ?5",
            filter.turns
        ))?;
        for row in query.query_map(args(), turn_row)? {
            items.push(Item::Turn(turn(row?)?));
        }
        let mut query = self.connection.prepare(&format!(
            "SELECT {ACTIVITY_COLUMNS} FROM activities WHERE ord>=?3 AND ord<?4 AND ({}) ORDER BY ord DESC LIMIT ?5",
            filter.activities
        ))?;
        for row in query.query_map(args(), activity_row)? {
            items.push(Item::Activity(Box::new(activity(row?)?)));
        }
        Ok(items)
    }

    fn older(&self, filter: &Filter, before: i64) -> Result<bool, E> {
        let sql = format!(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE seq<?3 AND ({})) OR EXISTS(SELECT 1 FROM turns WHERE ord<?3 AND ({})) OR EXISTS(SELECT 1 FROM activities WHERE ord<?3 AND ({}))",
            filter.messages, filter.turns, filter.activities
        );
        Ok(self.connection.query_row(
            &sql,
            rusqlite::params_from_iter([
                filter.task.clone(),
                filter.run.clone(),
                Sql::Integer(before),
            ]),
            |row| row.get(0),
        )?)
    }

    /// Executor Runs with records in the given range, each with its latest
    /// turn state and latest activity, for the main conversation's Run cards.
    fn runs(&self, range: &str, low: i64, high: i64) -> Result<Vec<FeedRun>, E> {
        let mut query = self.connection.prepare(&format!(
            "SELECT task,run FROM activities WHERE {range} AND role='executor' AND task IS NOT NULL AND run IS NOT NULL UNION SELECT task,run FROM turns WHERE {range} AND role='executor' AND task IS NOT NULL AND run IS NOT NULL LIMIT ?3"
        ))?;
        let keys = query
            .query_map(params![low, high, MAX_RUNS as i64], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<Result<BTreeSet<_>, _>>()?;
        let mut runs = vec![];
        for (task_id, run_id) in keys {
            if let Some(run) = self.run_view(task_id, run_id, None)? {
                runs.push(run);
            }
        }
        Ok(runs)
    }

    fn run_view(
        &self,
        task_id: String,
        run_id: String,
        source_instance: Option<String>,
    ) -> Result<Option<FeedRun>, E> {
        let latest_turn = self
                .connection
                .query_row(
                    &format!(
                        "SELECT {TURN_COLUMNS} FROM turns WHERE task=?1 AND run=?2 ORDER BY ord DESC LIMIT 1"
                    ),
                    [&task_id, &run_id],
                    turn_row,
                )
                .optional()?
                .map(turn)
                .transpose()?;
        let latest_activity = self
                .connection
                .query_row(
                    &format!(
                        "SELECT {ACTIVITY_COLUMNS} FROM activities WHERE task=?1 AND run=?2 ORDER BY ord DESC LIMIT 1"
                    ),
                    [&task_id, &run_id],
                    activity_row,
                )
                .optional()?
                .map(activity)
                .transpose()?;
        let Some(instance_id) = latest_turn
            .as_ref()
            .map(|turn| turn.turn.instance_id.clone())
            .or_else(|| {
                latest_activity
                    .as_ref()
                    .map(|item| item.instance_id.clone())
            })
            .or(source_instance)
        else {
            return Ok(None);
        };
        Ok(Some(FeedRun {
            task_id,
            run_id,
            instance_id,
            turn_state: latest_turn.as_ref().map(|turn| turn.turn.state),
            last_activity_at_ms: latest_turn
                .as_ref()
                .and_then(|turn| turn.last_activity_at_ms),
            active_since_ms: latest_turn.and_then(|turn| turn.started_at_ms),
            latest_activity,
        }))
    }
}

fn page(
    rev: u64,
    more: bool,
    history: Option<u64>,
    items: Vec<Item>,
    runs: Vec<FeedRun>,
) -> FeedPage {
    let mut page = FeedPage {
        rev,
        more,
        history_before: history,
        messages: vec![],
        activities: vec![],
        turns: vec![],
        runs,
    };
    for item in items {
        match item {
            Item::Message(item) => page.messages.push(item),
            Item::Turn(item) => page.turns.push(item),
            Item::Activity(item) => page.activities.push(*item),
            Item::RunSource { .. } => {}
        }
    }
    page.messages.sort_by_key(|item| item.message.sequence);
    page.turns.sort_by_key(|item| item.order);
    page.activities.sort_by_key(|item| item.order);
    page
}

#[cfg(test)]
#[path = "tests/activity_store.rs"]
mod tests;
