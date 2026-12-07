//! One durable admission gate for a coordinator's failed request. Returned
//! material is still queued during backoff and after exhaustion; it cannot
//! turn into an uncounted retry of the same upstream failure.

use crate::{
    CollaborationError as E,
    activity_store::next_value,
    store::{decode, encode},
    turn_errors::{TRANSIENT_RETRY_WAITS, TurnError, category_label, not_stopped, transient_turn},
    *,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

pub(crate) const NOTE_PREFIX: &str = "lead-retry-";
const PI_NATIVE_RETRY_PREFIX: &str = "Pi 原生重试计数：本轮累计 ";
const COORDINATOR_RETRY_SCHEMA: u8 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoordinatorRetryPhase {
    Ending,
    Waiting,
    Queued,
    Running,
    Exhausted,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoordinatorRetry {
    /// Retry-count split schema; zero identifies persisted records written
    /// before native/Lab/resume sources were tracked separately.
    #[serde(default)]
    pub schema_version: u8,
    pub session_id: String,
    pub instance_id: String,
    pub failed_turn: String,
    pub category: String,
    /// Total retries used or reserved across Pi-native retries and Lab
    /// continuations. The count can exceed three when one native loop itself
    /// overshoots the remaining budget; that state is terminal.
    pub attempts: u32,
    /// Cumulative Pi-native retry attempts. `None` means an exhausted Pi retry
    /// reported no count that can be used to admit another continuation.
    #[serde(default)]
    pub native_attempts: Option<u32>,
    /// Lab same-session continuations used or reserved.
    #[serde(default)]
    pub lab_attempts: u32,
    /// Extra registered-session restores charged after the current Lab slot.
    #[serde(default)]
    pub resume_attempts: u32,
    /// Historical retry slots whose original Lab/resume split is unavailable.
    #[serde(default)]
    pub unattributed_attempts: u32,
    /// Whether the most recent failed turn used Pi's native retry loop.
    #[serde(default)]
    pub pi_native_retry_used: bool,
    pub phase: CoordinatorRetryPhase,
    pub due_ms: Option<u64>,
    pub continuation_turn: Option<String>,
}

/// Other runtimes and historical errors consume no known Pi-native retry
/// slots. A Pi exhaustion with no parseable count remains unknown and blocks
/// further automatic continuation rather than silently resetting the budget.
pub(crate) fn pi_native_retry_attempts(error: &TurnError) -> Option<u32> {
    if matches!(
        error.code.as_str(),
        "pi_auto_retry_exhausted" | "pi_native_retry_counted"
    ) {
        return error
            .message
            .as_deref()?
            .strip_prefix(PI_NATIVE_RETRY_PREFIX)?
            .split_once(" 次")?
            .0
            .parse()
            .ok();
    }
    if matches!(
        error.code.as_str(),
        "pi_stop_error" | "pi_stop_length" | "pi_stop_incomplete" | "pi_stop_missing"
    ) {
        return Some(0);
    }
    if !error.code.starts_with("pi_") {
        return Some(0);
    }
    None
}

fn pi_native_retry_used(error: &TurnError) -> bool {
    matches!(
        error.code.as_str(),
        "pi_auto_retry_exhausted" | "pi_native_retry_counted"
    ) && pi_native_retry_attempts(error).is_none_or(|attempts| attempts > 0)
}

fn legacy_coordinator_retry(retry: &CoordinatorRetry) -> bool {
    retry.schema_version == 0
}

/// Old persisted `attempts` counted only Lab continuations. Recover that split
/// for other runtimes; an old Pi failure has no native count and must stop
/// rather than silently reopening the same automatic retry budget.
fn migrate_legacy_coordinator_retry(
    connection: &Connection,
    state: &mut LabState,
) -> Result<bool, E> {
    let Some(retry) = state
        .coordinator_retry
        .as_mut()
        .filter(|retry| legacy_coordinator_retry(retry))
    else {
        return Ok(false);
    };
    let legacy_lab_attempts = retry.attempts;
    let error = connection
        .query_row(
            "SELECT record FROM turn_errors WHERE turn=?1",
            [&retry.failed_turn],
            |row| row.get::<_, String>(0),
        )
        .optional()?
        .as_deref()
        .map(decode::<TurnError>)
        .transpose()?;
    let native_attempts = error.as_ref().and_then(pi_native_retry_attempts);
    retry.schema_version = COORDINATOR_RETRY_SCHEMA;
    // Older resume success paths also charged this total field. Without a
    // source record, preserve the known total but do not label every slot as
    // a Lab model continuation.
    retry.lab_attempts = 0;
    retry.resume_attempts = 0;
    retry.unattributed_attempts = legacy_lab_attempts;
    retry.pi_native_retry_used = error.as_ref().is_some_and(pi_native_retry_used);
    if let Some(native_attempts) = native_attempts {
        retry.native_attempts = Some(native_attempts);
        retry.attempts = legacy_lab_attempts.saturating_add(native_attempts);
        if retry.phase != CoordinatorRetryPhase::Blocked
            && retry.attempts >= TRANSIENT_RETRY_WAITS.len() as u32
        {
            retry.phase = CoordinatorRetryPhase::Exhausted;
            retry.due_ms = None;
        }
    } else {
        retry.native_attempts = None;
        retry.phase = CoordinatorRetryPhase::Blocked;
        retry.due_ms = None;
    }
    Ok(true)
}

fn direct(message: &ChatMessage) -> bool {
    message.author == MessageAuthor::User
        && message.kind == MessageKind::Text
        && message.task_id.is_none()
        && message.run_id.is_none()
        && message.target_run.is_none()
        && message.source_outbox.is_none()
}

fn explicit_input(
    connection: &Connection,
    retry: Option<&CoordinatorRetry>,
    messages: &[ChatMessage],
) -> Result<bool, E> {
    let Some(retry) = retry else {
        return Ok(messages.iter().any(direct));
    };
    explicit_input_before(
        connection,
        &retry.session_id,
        &retry.instance_id,
        None,
        messages,
    )
}

/// The saved input IDs are immutable even after delivery updates assign the
/// message itself to a later turn. A prior use without a proven new user
/// decision stays in the existing failure row.
fn previous_input_source(
    connection: &Connection,
    session: &str,
    before: Option<u64>,
    message: &str,
) -> Result<Option<ChatTurn>, E> {
    connection.query_row(
        "SELECT t.record FROM turns t WHERE t.session=?1 AND t.role='coordinator' AND (?2 IS NULL OR t.ord<?2) AND EXISTS(SELECT 1 FROM json_each(t.record,'$.messages') input WHERE input.value=?3) ORDER BY t.ord DESC LIMIT 1",
        params![session, before, message],
        |row| row.get::<_, String>(0),
    ).optional()?.as_deref().map(decode).transpose()
}

fn user_redelivered(connection: &Connection, source: &ChatTurn, message: &str) -> Result<bool, E> {
    if !source.redelivered.iter().any(|id| id == message) {
        return Ok(false);
    }
    // Some(expected), ("redeliver", exact turn) is a user decision. The
    // scheduler's None, turn-ID repair intent does not open a new row.
    Ok(connection.query_row(
        "SELECT EXISTS(SELECT 1 FROM lab_commands WHERE json_type(request,'$[0]')='integer' AND json_type(request,'$[1]')='array' AND json_array_length(request,'$[1]')=2 AND json_extract(request,'$[1][0]')='redeliver' AND json_extract(request,'$[1][1]')=?1)",
        [&source.id], |row| row.get(0),
    )?)
}

fn user_recovery_input(
    connection: &Connection,
    session: &str,
    message: &ChatMessage,
) -> Result<bool, E> {
    if message.author != MessageAuthor::Lab
        || message.kind != MessageKind::Status
        || message.task_id.is_some()
        || message.run_id.is_some()
        || message.target_run.is_some()
        || message.source_outbox.is_some()
    {
        return Ok(false);
    }
    let (command, modern) = if let Some(command) = message.id.strip_suffix("-recovery-handoff") {
        (command, true)
    } else if let Some(command) = message.id.strip_suffix("-handoff") {
        (command, false)
    } else {
        return Ok(false);
    };
    let Some(text) = connection
        .query_row(
            "SELECT request FROM lab_commands WHERE id=?1",
            [command],
            |row| row.get::<_, String>(0),
        )
        .optional()?
    else {
        return Ok(false);
    };
    let (expected, request): (Option<u64>, serde_json::Value) = decode(&text)?;
    if expected.is_none() {
        return Ok(false);
    }
    if modern {
        Ok(request["session_id"].as_str() == Some(session)
            && request["action"].as_str() == Some("resume_original")
            && request["process_stopped"].as_bool() == Some(true)
            && request["effects_checked"].as_bool() == Some(true))
    } else {
        Ok(request.as_array().is_some_and(|request| {
            request.len() == 4
                && request[0].as_str() == Some("recover")
                && request[1].as_str() == Some(session)
                && request[2].as_bool() == Some(true)
                && request[3].as_bool() == Some(true)
        }))
    }
}

/// A historical boundary excludes the current turn from the source lookup;
/// a live admission examines all earlier turns. Recovery handoffs use the
/// same first-use rule, so their automatic replay cannot reset the count.
fn explicit_input_before(
    connection: &Connection,
    session: &str,
    instance: &str,
    before: Option<u64>,
    messages: &[ChatMessage],
) -> Result<bool, E> {
    for message in messages {
        if message.recipient.as_deref() != Some(instance) {
            continue;
        }
        let user = direct(message);
        if !user && !user_recovery_input(connection, session, message)? {
            continue;
        }
        match previous_input_source(connection, session, before, &message.id)? {
            None => return Ok(true),
            Some(source) if user && user_redelivered(connection, &source, &message.id)? => {
                return Ok(true);
            }
            Some(_) => {}
        }
    }
    Ok(false)
}

fn messages(connection: &Connection, turn: &ChatTurn) -> Result<Vec<ChatMessage>, E> {
    turn.messages
        .iter()
        .map(|id| {
            decode(&connection.query_row(
                "SELECT record FROM messages WHERE id=?1",
                [id],
                |row| row.get::<_, String>(0),
            )?)
        })
        .collect()
}

fn retry_note(message: &ChatMessage) -> bool {
    message.author == MessageAuthor::Lab
        && message.kind == MessageKind::Status
        && message.source_outbox.is_none()
        && message.id.starts_with(NOTE_PREFIX)
}

/// Old generated notes remain in history as unissued input, never as a
/// processed native message. Only the currently reserved permit survives.
fn retire_notes(connection: &Connection, retry: Option<&CoordinatorRetry>) -> Result<(), E> {
    let keep = retry
        .filter(|retry| {
            matches!(
                retry.phase,
                CoordinatorRetryPhase::Waiting
                    | CoordinatorRetryPhase::Queued
                    | CoordinatorRetryPhase::Running
            )
        })
        .map(|retry| format!("{NOTE_PREFIX}{}", retry.failed_turn));
    let mut query = connection.prepare(
        "SELECT record FROM messages WHERE delivery='queued' AND id GLOB 'lead-retry-*'",
    )?;
    let rows = query
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(query);
    for text in rows {
        let mut message: ChatMessage = decode(&text)?;
        if !retry_note(&message) || keep.as_deref() == Some(&message.id) {
            continue;
        }
        message.delivery = MessageDelivery::Failed;
        connection.execute(
            "UPDATE messages SET delivery='failed',record=?1,rev=?2 WHERE id=?3",
            params![
                encode(&message)?,
                next_value(connection, "rev")?,
                message.id
            ],
        )?;
    }
    Ok(())
}

fn save(connection: &Connection, state: &mut LabState) -> Result<(), E> {
    state.version = state.version.checked_add(1).ok_or(E::CorruptStore)?;
    connection.execute(
        "UPDATE lab_state SET state=?1 WHERE singleton=1",
        [encode(state)?],
    )?;
    retire_notes(connection, state.coordinator_retry.as_ref())
}

/// Called in the same transaction that stores the native error.
pub(crate) fn arm(connection: &Connection, turn: &ChatTurn, error: &TurnError) -> Result<(), E> {
    if turn.role != MessageAuthor::Coordinator {
        return Ok(());
    }
    let mut state: LabState = decode(&connection.query_row(
        "SELECT state FROM lab_state WHERE singleton=1",
        [],
        |row| row.get::<_, String>(0),
    )?)?;
    migrate_legacy_coordinator_retry(connection, &mut state)?;
    if state.coordinator.as_ref().is_none_or(|lead| {
        lead.instance_id != turn.instance_id || lead.session_id.as_deref() != Some(&turn.session_id)
    }) {
        return Ok(());
    }
    let previous = state.coordinator_retry.as_ref().filter(|retry| {
        retry.session_id == turn.session_id && retry.instance_id == turn.instance_id
    });
    let continuing =
        previous.is_some_and(|retry| retry.continuation_turn.as_deref() == Some(&turn.id));
    let used = previous.map_or(0, |retry| retry.attempts);
    let current_native_attempts = pi_native_retry_attempts(error);
    let consumed = used.saturating_add(current_native_attempts.unwrap_or(0));
    let native_attempts = match (previous, current_native_attempts) {
        (Some(retry), Some(current)) => retry
            .native_attempts
            .map(|used| used.saturating_add(current)),
        (None, Some(current)) => Some(current),
        (_, None) => None,
    };
    let max = TRANSIENT_RETRY_WAITS.len() as u32;
    let may_continue = not_stopped(&state, turn)
        && transient_turn(error)
        && !(turn.summary_only && !continuing)
        && native_attempts.is_some();
    let (attempts, phase) = if !may_continue {
        (consumed, CoordinatorRetryPhase::Blocked)
    } else if consumed >= max {
        (consumed, CoordinatorRetryPhase::Exhausted)
    } else {
        (consumed + 1, CoordinatorRetryPhase::Ending)
    };
    state.coordinator_retry = Some(CoordinatorRetry {
        schema_version: COORDINATOR_RETRY_SCHEMA,
        session_id: turn.session_id.clone(),
        instance_id: turn.instance_id.clone(),
        failed_turn: turn.id.clone(),
        category: error.category.clone(),
        attempts,
        native_attempts,
        lab_attempts: previous.map_or(0, |retry| retry.lab_attempts)
            + if phase == CoordinatorRetryPhase::Ending {
                1
            } else {
                0
            },
        resume_attempts: previous.map_or(0, |retry| retry.resume_attempts),
        unattributed_attempts: previous.map_or(0, |retry| retry.unattributed_attempts),
        pi_native_retry_used: pi_native_retry_used(error),
        phase,
        due_ms: None,
        continuation_turn: None,
    });
    state.coordinator_retry_initialized = true;
    save(connection, &mut state)
}

/// Called before writing the turn/message admission transaction. Both entry
/// points (process launch and an existing native session) use the same gate.
pub(crate) fn admit(
    connection: &Connection,
    state: &mut LabState,
    turn: &ChatTurn,
) -> Result<(), E> {
    if turn.role != MessageAuthor::Coordinator {
        return Ok(());
    }
    let inputs = messages(connection, turn)?;
    if state.coordinator_retry.as_ref().is_some_and(|retry| {
        retry.session_id != turn.session_id || retry.instance_id != turn.instance_id
    }) {
        state.coordinator_retry = None;
    }
    if explicit_input(connection, state.coordinator_retry.as_ref(), &inputs)? {
        state.coordinator_retry = None;
    } else if let Some(retry) = &mut state.coordinator_retry {
        if retry.session_id != turn.session_id
            || retry.instance_id != turn.instance_id
            || retry.phase != CoordinatorRetryPhase::Queued
            || turn.continuation_of.as_deref() != Some(&retry.failed_turn)
            || !inputs
                .iter()
                .any(|message| message.id == format!("{NOTE_PREFIX}{}", retry.failed_turn))
        {
            return Err(E::InvalidTransition);
        }
        retry.phase = CoordinatorRetryPhase::Running;
        retry.continuation_turn = Some(turn.id.clone());
        retry.due_ms = None;
    }
    state.coordinator_retry_initialized = true;
    retire_notes(connection, state.coordinator_retry.as_ref())
}

/// Native terminal observations and the next retry's due time commit together.
pub(crate) fn settle(
    connection: &Connection,
    state: &mut LabState,
    turn: &ChatTurn,
) -> Result<bool, E> {
    if turn.role != MessageAuthor::Coordinator
        || !matches!(
            turn.state,
            TurnState::Completed
                | TurnState::Interrupted
                | TurnState::Abandoned
                | TurnState::Failed
                | TurnState::Reconcile
        )
    {
        return Ok(false);
    }
    let latest = connection.query_row(
        "SELECT id FROM turns WHERE session=?1 AND role='coordinator' ORDER BY ord DESC LIMIT 1",
        [&turn.session_id],
        |row| row.get::<_, String>(0),
    )?;
    if latest != turn.id
        || state.coordinator.as_ref().is_none_or(|lead| {
            lead.instance_id != turn.instance_id
                || lead.session_id.as_deref() != Some(&turn.session_id)
        })
    {
        return Ok(false);
    }
    let previous = state.coordinator_retry.clone();
    match turn.state {
        TurnState::Completed | TurnState::Interrupted | TurnState::Abandoned => {
            if previous.as_ref().is_some_and(|retry| {
                retry.failed_turn == turn.id || retry.continuation_turn.as_deref() == Some(&turn.id)
            }) {
                state.coordinator_retry = None;
            }
        }
        TurnState::Failed => {
            if let Some(retry) = &mut state.coordinator_retry
                && retry.failed_turn == turn.id
                && retry.phase == CoordinatorRetryPhase::Ending
            {
                let ended = connection
                    .query_row(
                        "SELECT ended_ms FROM turns WHERE id=?1",
                        [&turn.id],
                        |row| row.get::<_, Option<u64>>(0),
                    )?
                    .ok_or(E::CorruptStore)?;
                retry.due_ms = Some(ended.saturating_add(
                    TRANSIENT_RETRY_WAITS[retry.attempts.saturating_sub(1) as usize]
                        .as_millis() as u64,
                ));
                retry.phase = CoordinatorRetryPhase::Waiting;
            } else if previous
                .as_ref()
                .is_none_or(|retry| retry.failed_turn != turn.id)
            {
                state.coordinator_retry = Some(CoordinatorRetry {
                    schema_version: COORDINATOR_RETRY_SCHEMA,
                    session_id: turn.session_id.clone(),
                    instance_id: turn.instance_id.clone(),
                    failed_turn: turn.id.clone(),
                    category: "other".into(),
                    attempts: previous.as_ref().map_or(0, |retry| retry.attempts),
                    native_attempts: previous.as_ref().and_then(|retry| retry.native_attempts),
                    lab_attempts: previous.as_ref().map_or(0, |retry| retry.lab_attempts),
                    resume_attempts: previous
                        .as_ref()
                        .map_or(0, |retry| retry.resume_attempts),
                    unattributed_attempts: previous
                        .as_ref()
                        .map_or(0, |retry| retry.unattributed_attempts),
                    pi_native_retry_used: previous
                        .as_ref()
                        .is_some_and(|retry| retry.pi_native_retry_used),
                    phase: CoordinatorRetryPhase::Blocked,
                    due_ms: None,
                    continuation_turn: None,
                });
            }
        }
        TurnState::Reconcile => {
            state.coordinator_retry = Some(CoordinatorRetry {
                schema_version: COORDINATOR_RETRY_SCHEMA,
                session_id: turn.session_id.clone(),
                instance_id: turn.instance_id.clone(),
                failed_turn: turn.id.clone(),
                category: "other".into(),
                attempts: previous.as_ref().map_or(0, |retry| retry.attempts),
                native_attempts: previous.as_ref().and_then(|retry| retry.native_attempts),
                lab_attempts: previous.as_ref().map_or(0, |retry| retry.lab_attempts),
                resume_attempts: previous
                    .as_ref()
                    .map_or(0, |retry| retry.resume_attempts),
                unattributed_attempts: previous
                    .as_ref()
                    .map_or(0, |retry| retry.unattributed_attempts),
                pi_native_retry_used: previous
                    .as_ref()
                    .is_some_and(|retry| retry.pi_native_retry_used),
                phase: CoordinatorRetryPhase::Blocked,
                due_ms: None,
                continuation_turn: None,
            });
        }
        _ => return Ok(false),
    }
    let changed = state.coordinator_retry != previous;
    if changed {
        state.coordinator_retry_initialized = true;
        retire_notes(connection, state.coordinator_retry.as_ref())?;
    }
    Ok(changed)
}

impl ConversationStore {
    /// One-time reconstruction for pre-gate stores. Count at most four latest
    /// failures; original input IDs and user decisions establish the boundary.
    pub(crate) fn initialize_coordinator_retry(&mut self) -> Result<(), E> {
        let initial = self.state()?;
        if initial.coordinator_retry_initialized {
            if !initial
                .coordinator_retry
                .as_ref()
                .is_some_and(legacy_coordinator_retry)
            {
                return Ok(());
            }
            let transaction = self
                .connection
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let mut state: LabState = decode(&transaction.query_row(
                "SELECT state FROM lab_state WHERE singleton=1",
                [],
                |row| row.get::<_, String>(0),
            )?)?;
            if migrate_legacy_coordinator_retry(&transaction, &mut state)? {
                state.coordinator_retry_initialized = true;
                save(&transaction, &mut state)?;
                transaction.commit()?;
            }
            return Ok(());
        }
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut state: LabState = decode(&transaction.query_row(
            "SELECT state FROM lab_state WHERE singleton=1",
            [],
            |row| row.get::<_, String>(0),
        )?)?;
        if let Some(lead) = &state.coordinator
            && let Some(session) = &lead.session_id
        {
            let mut query = transaction.prepare(
                "SELECT t.record,t.ended_ms,e.record,t.ord FROM turns t LEFT JOIN turn_errors e ON e.turn=t.id WHERE t.session=?1 AND t.role='coordinator' ORDER BY t.ord DESC LIMIT 4",
            )?;
            let rows = query
                .query_map([session], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<u64>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, u64>(3)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            drop(query);
            let mut failures = 0u8;
            let mut native_attempts = Some(0u32);
            let mut latest_pi_native_retry_used = false;
            for (text, ended, error, order) in rows {
                let turn: ChatTurn = decode(&text)?;
                if !matches!(turn.state, TurnState::Failed | TurnState::Reconcile) {
                    break;
                }
                let error: Option<TurnError> = error.as_deref().map(decode).transpose()?;
                let turn_native_attempts = error.as_ref().map_or(Some(0), pi_native_retry_attempts);
                native_attempts = native_attempts.and_then(|used| {
                    turn_native_attempts.map(|current| used.saturating_add(current))
                });
                let turn_pi_native_retry_used =
                    error.as_ref().is_some_and(pi_native_retry_used);
                if failures == 0 {
                    latest_pi_native_retry_used = turn_pi_native_retry_used;
                }
                let passing = turn.state == TurnState::Failed
                    && ended.is_some()
                    && !turn.summary_only
                    && not_stopped(&state, &turn)
                    && error.as_ref().is_some_and(transient_turn);
                if failures == 0 {
                    state.coordinator_retry = Some(CoordinatorRetry {
                        schema_version: COORDINATOR_RETRY_SCHEMA,
                        session_id: session.clone(),
                        instance_id: lead.instance_id.clone(),
                        failed_turn: turn.id.clone(),
                        category: error
                            .as_ref()
                            .map_or("other", |error| &error.category)
                            .into(),
                        attempts: 0,
                        native_attempts: turn_native_attempts,
                        lab_attempts: 0,
                        resume_attempts: 0,
                        unattributed_attempts: 0,
                        pi_native_retry_used: turn_pi_native_retry_used,
                        phase: CoordinatorRetryPhase::Blocked,
                        due_ms: if passing { ended } else { None },
                        continuation_turn: None,
                    });
                }
                if !passing {
                    break;
                }
                failures += 1;
                if explicit_input_before(
                    &transaction,
                    session,
                    &lead.instance_id,
                    Some(order),
                    &messages(&transaction, &turn)?,
                )? {
                    break;
                }
            }
            if failures > 0
                && let Some(retry) = &mut state.coordinator_retry
            {
                retry.native_attempts = native_attempts;
                retry.pi_native_retry_used = latest_pi_native_retry_used;
                // The first historical failure is the base turn; each later
                // failed turn consumed one Lab continuation. Reserve one more
                // only when native plus Lab attempts leave room under the cap.
                let already_used = u32::from(failures.saturating_sub(1))
                    .saturating_add(native_attempts.unwrap_or(0));
                let has_budget = native_attempts.is_some()
                    && already_used < TRANSIENT_RETRY_WAITS.len() as u32;
                retry.attempts = if has_budget {
                    already_used + 1
                } else {
                    already_used
                };
                retry.lab_attempts = if has_budget {
                    u32::from(failures)
                } else {
                    u32::from(failures.saturating_sub(1))
                };
                retry.phase = if native_attempts.is_none() {
                    CoordinatorRetryPhase::Blocked
                } else if has_budget {
                    CoordinatorRetryPhase::Waiting
                } else {
                    CoordinatorRetryPhase::Exhausted
                };
                retry.due_ms = if retry.phase == CoordinatorRetryPhase::Waiting {
                    retry.due_ms.map(|ended| {
                        ended.saturating_add(
                            TRANSIENT_RETRY_WAITS[retry.attempts.saturating_sub(1) as usize]
                                .as_millis()
                                as u64,
                        )
                    })
                } else {
                    None
                };
            }
        }
        state.coordinator_retry_initialized = true;
        save(&transaction, &mut state)?;
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn retire_coordinator_retry_notes(&mut self) -> Result<(), E> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state: LabState = decode(&transaction.query_row(
            "SELECT state FROM lab_state WHERE singleton=1",
            [],
            |row| row.get::<_, String>(0),
        )?)?;
        retire_notes(&transaction, state.coordinator_retry.as_ref())?;
        transaction.commit()?;
        Ok(())
    }
}

impl ProjectController {
    /// A due permit is selected independently of the feedback backlog, just
    /// like new user input; it must fit inside the existing actionable bound.
    pub(crate) fn coordinator_retry_candidates(
        &self,
        instance: &str,
        mut inputs: Vec<ChatMessage>,
    ) -> Result<Vec<ChatMessage>, E> {
        let state = self.state()?;
        if let Some(retry) = state.coordinator_retry.as_ref().filter(|retry| {
            retry.instance_id == instance && retry.phase == CoordinatorRetryPhase::Queued
        }) && !explicit_input(&self.conversation.connection, Some(retry), &inputs)?
        {
            let id = format!("{NOTE_PREFIX}{}", retry.failed_turn);
            let note = self.conversation.message(&id)?;
            if note.delivery != MessageDelivery::Queued {
                return Err(E::InvalidTransition);
            }
            inputs.retain(|message| message.id != id);
            inputs.insert(0, note);
        }
        Ok(inputs)
    }

    pub(crate) fn coordinator_retry_inputs(
        &self,
        instance: &str,
        mut inputs: Vec<ChatMessage>,
    ) -> Result<Vec<ChatMessage>, E> {
        let state = self.state()?;
        let retry = state.coordinator_retry.as_ref().filter(|retry| {
            retry.instance_id == instance
                && state.coordinator.as_ref().is_some_and(|lead| {
                    lead.session_id.as_deref() == Some(retry.session_id.as_str())
                })
        });
        let explicit = explicit_input(&self.conversation.connection, retry, &inputs)?;
        let permit = retry
            .filter(|retry| retry.phase == CoordinatorRetryPhase::Queued)
            .map(|retry| format!("{NOTE_PREFIX}{}", retry.failed_turn));
        if !explicit
            && retry.is_some()
            && !inputs
                .iter()
                .any(|message| permit.as_deref() == Some(&message.id))
        {
            return Ok(vec![]);
        }
        inputs.retain(|message| {
            !retry_note(message) || !explicit && permit.as_deref() == Some(&message.id)
        });
        inputs.sort_by_key(|message| message.sequence);
        Ok(inputs)
    }

    pub(crate) fn coordinator_retry_hold(&self, instance: &str) -> Result<Option<&'static str>, E> {
        let state = self.state()?;
        let Some(retry) = state.coordinator_retry.as_ref().filter(|retry| {
            retry.instance_id == instance
                && state
                    .coordinator
                    .as_ref()
                    .is_some_and(|lead| lead.session_id.as_deref() == Some(&retry.session_id))
        }) else {
            return Ok(None);
        };
        if explicit_input(
            &self.conversation.connection,
            Some(retry),
            &self.conversation.pending_direct(instance)?,
        )? {
            return Ok(None);
        }
        Ok(match retry.phase {
            CoordinatorRetryPhase::Exhausted => Some("coordinator_retry_exhausted"),
            CoordinatorRetryPhase::Blocked => Some("coordinator_failure"),
            CoordinatorRetryPhase::Queued => None,
            _ => Some("coordinator_retry_backoff"),
        })
    }

    pub fn coordinator_retry_view(&self) -> Result<Option<serde_json::Value>, E> {
        let now = crate::materials::now_ms()?;
        let state = self.state()?;
        let Some(retry) = state.coordinator_retry.as_ref().filter(|retry| {
            state.coordinator.as_ref().is_some_and(|lead| {
                lead.instance_id == retry.instance_id
                    && lead.session_id.as_deref() == Some(&retry.session_id)
            })
        }) else {
            return Ok(None);
        };
        // When a runtime is retrying a model request, show its native progress
        // as the active state instead of the enclosing Lab continuation.
        if self
            .channels
            .get(&retry.session_id)
            .is_some_and(|channel| channel.channel.retry_progress().is_some())
        {
            return Ok(None);
        }
        let source = if matches!(
            retry.phase,
            CoordinatorRetryPhase::Ending
                | CoordinatorRetryPhase::Waiting
                | CoordinatorRetryPhase::Queued
                | CoordinatorRetryPhase::Running
        ) {
            "lab"
        } else if retry.pi_native_retry_used {
            "pi_native"
        } else if retry.lab_attempts > 0 {
            "lab"
        } else if retry.native_attempts.is_none() || retry.unattributed_attempts > 0 {
            "unknown"
        } else {
            "none"
        };
        let reason = if retry.native_attempts.is_none()
            || retry.native_attempts.is_some_and(|count| count > 0)
            || retry.lab_attempts > 0
            || retry.resume_attempts > 0
            || retry.unattributed_attempts > 0
        {
            format!(
                "{}（Pi 原生 {} 次 + Lab 续跑 {} 次 + 会话恢复 {} 次 + 历史来源未细分 {} 次，累计 {} 次）",
                category_label(&retry.category),
                retry.native_attempts.map_or_else(
                    || "次数未知".to_owned(),
                    |count| count.to_string(),
                ),
                retry.lab_attempts,
                retry.resume_attempts,
                retry.unattributed_attempts,
                retry.attempts
            )
        } else {
            category_label(&retry.category).to_owned()
        };
        Ok(Some(serde_json::json!({
            "attempt":retry.attempts,"max":TRANSIENT_RETRY_WAITS.len(),"reason":reason,
            "failed_turn":retry.failed_turn,"waiting_ms":retry.due_ms.map(|due| due.saturating_sub(now)),
            "phase":retry.phase,"source":source,"native_attempts":retry.native_attempts,"lab_attempts":retry.lab_attempts,"resume_attempts":retry.resume_attempts,"unattributed_attempts":retry.unattributed_attempts,"total_attempts":retry.attempts,
        })))
    }

    pub(crate) fn retry_lead_turn(&mut self) -> Result<(), E> {
        let state = self.state()?;
        let Some(retry) = state.coordinator_retry else {
            return Ok(());
        };
        let now = crate::materials::now_ms()?;
        if retry.phase != CoordinatorRetryPhase::Waiting
            || retry.due_ms.is_none_or(|due| now < due)
            || !self.execution_permitted()?
            || self
                .channels
                .get(&retry.session_id)
                .is_some_and(|channel| channel.turn.is_some() && !channel.closed)
        {
            return Ok(());
        }
        if state.coordinator.as_ref().is_none_or(|lead| {
            lead.instance_id != retry.instance_id
                || lead.session_id.as_deref() != Some(&retry.session_id)
        }) {
            return Ok(());
        }
        if explicit_input(
            &self.conversation.connection,
            Some(&retry),
            &self.conversation.pending_direct(&retry.instance_id)?,
        )? {
            return Ok(());
        }
        let failed = self.conversation.turn(&retry.failed_turn)?;
        if failed.state != TurnState::Failed || !not_stopped(&self.state()?, &failed) {
            return Ok(());
        }
        let id = format!("{NOTE_PREFIX}{}", retry.failed_turn);
        match self.conversation.message(&id) {
            Ok(_) => {}
            Err(E::NotFound) => {
                let requeued = self.redeliver_unreceived_turn(&retry.failed_turn)?;
                let received = failed
                    .messages
                    .iter()
                    .map(|id| self.conversation.message(id))
                    .collect::<Result<Vec<_>, E>>()?
                    .iter()
                    .all(|message| message.delivery == MessageDelivery::Processed);
                let handling = if !requeued.is_empty() {
                    format!(
                        "原生在接收前拒绝了这轮；{} 条输入已按原消息 ID 重新放入本轮，请处理本轮实际输入。",
                        requeued.len()
                    )
                } else if received {
                    "输入已由原生确认接收，未重复发送。先核对已有决定和副作用，再从中断处继续。"
                        .into()
                } else {
                    "原生未确认是否接收了失败轮次的输入，未原样重发。请从登记任务和未答问题核对待处理工作，不重复可能已执行的动作。".into()
                };
                let snapshot = self.coordinator_task_snapshot(&retry.instance_id)?;
                let native_used = retry
                    .native_attempts
                    .map_or_else(|| "次数未知".to_owned(), |count| count.to_string());
                let lab_used = retry.lab_attempts.to_string();
                let resume_used = retry.resume_attempts.to_string();
                let unattributed_used = retry.unattributed_attempts.to_string();
                self.conversation
                    .inherit_member_message_source(&id, &retry.failed_turn)?;
                self.conversation.append(ChatMessage {
                    id, sequence:0, author:MessageAuthor::Lab, instance_id:None, task_id:None, run_id:None,
                    kind:MessageKind::Status, text:format!("上一轮因“{}”失败，没有完成。统一重试预算已用或预留第 {}/{} 次（Pi 原生已重试 {native_used} 次，Lab 原会话继续 {lab_used} 次，会话恢复 {resume_used} 次，历史来源未细分 {unattributed_used} 次）。{handling}\n已登记任务状态（awaiting_review 和 open_questions 仍需处理）：{snapshot}",category_label(&retry.category),retry.attempts,TRANSIENT_RETRY_WAITS.len()),
                    delivery:MessageDelivery::Queued,turn_id:None,recipient:Some(retry.instance_id.clone()),source_outbox:None,target_run:None,
                })?;
            }
            Err(error) => return Err(error),
        }
        self.conversation.decide(
            &format!("lead-retry-{}-queued", retry.failed_turn),
            None,
            &retry.failed_turn,
            |state| {
                if let Some(stored) = &mut state.coordinator_retry
                    && stored.failed_turn == retry.failed_turn
                    && stored.phase == CoordinatorRetryPhase::Waiting
                {
                    stored.phase = CoordinatorRetryPhase::Queued;
                    stored.due_ms = None;
                }
                Ok(())
            },
        )?;
        Ok(())
    }
}
