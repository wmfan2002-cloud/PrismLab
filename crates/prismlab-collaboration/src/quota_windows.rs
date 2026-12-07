//! Passive native quota facts and user-only reset notices. Exact native attempts
//! supply the facts; their registered session retains pending reset deadlines.

use prismlab_domain::NativeSessionId;
use prismlab_host::{
    NativeQuotaCredits, NativeQuotaOverageUpdate, NativeQuotaSource, NativeQuotaUpdate,
    NativeQuotaWindowUpdate,
};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{
    AgentRuntime, AttemptObservation, ChatMessage, CollaborationError as E, ConversationStore,
    MessageAuthor, MessageDelivery, MessageKind, ProcessResourceScope, ProjectController,
    activity_store::{next_value, now_ms},
    app_error,
    store::{decode, encode},
    valid_id,
};

const BUCKET_LIMIT: usize = 64;
const EVENT_LIMIT: usize = 64;
const NOTICE_LIMIT: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeQuotaResetNotice {
    pub message_id: String,
    pub notified_at_ms: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeQuotaWindow {
    #[serde(flatten)]
    pub values: NativeQuotaWindowUpdate,
    pub observed_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_notice: Option<NativeQuotaResetNotice>,
    /// Obsolete scopes are settled once, without publishing a user notice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_retired_at_ms: Option<u64>,
}

impl NativeQuotaWindow {
    fn update(&mut self, update: NativeQuotaWindowUpdate, now: Option<u64>, sparse: bool) {
        if (!sparse || update.reset_at_ms.is_some())
            && update.reset_at_ms != self.values.reset_at_ms
        {
            self.reset_notice = None;
            self.reset_retired_at_ms = None;
        }
        let reported = update.utilization.is_some()
            || update.duration_minutes.is_some()
            || update.reset_at_ms.is_some()
            || update.status.is_some();
        if sparse {
            self.values.utilization = update.utilization.or(self.values.utilization.take());
            self.values.duration_minutes = update.duration_minutes.or(self.values.duration_minutes);
            self.values.reset_at_ms = update.reset_at_ms.or(self.values.reset_at_ms);
            self.values.status = update.status.or(self.values.status);
        } else {
            self.values = update;
        }
        if reported || !sparse {
            self.observed_at_ms = now;
        }
    }

    fn is_due(&self, now: u64) -> bool {
        self.reset_notice.is_none()
            && self.reset_retired_at_ms.is_none()
            && self.values.reset_at_ms.is_some_and(|reset| {
                reset <= now && self.observed_at_ms.is_some_and(|observed| observed < reset)
            })
    }

    fn supersedes_reset(&self, reset: u64) -> bool {
        self.observed_at_ms
            .is_some_and(|observed| observed >= reset)
            || self
                .values
                .reset_at_ms
                .is_some_and(|reported| reported != reset)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeQuotaOverage {
    pub window: NativeQuotaWindow,
    pub in_use: Option<bool>,
    pub disabled_reason: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeQuotaBucket {
    /// Lab-assigned identity, stable across exact resumes of a named bucket.
    pub bucket_key: String,
    pub bucket_id: Option<String>,
    pub limit_name: Option<String>,
    pub model_alias: Option<String>,
    pub plan_type: Option<String>,
    pub primary: Option<NativeQuotaWindow>,
    pub secondary: Option<NativeQuotaWindow>,
    pub credits: Option<NativeQuotaCredits>,
    pub spend_control_reached: Option<bool>,
    pub reached_type: Option<String>,
    pub overage: Option<NativeQuotaOverage>,
    pub surpassed_threshold: Option<String>,
    pub observed_at_ms: Option<u64>,
}

impl NativeQuotaBucket {
    fn update(&mut self, update: NativeQuotaUpdate, now: Option<u64>) {
        let sparse = update.source == NativeQuotaSource::CodexRateLimits;
        self.limit_name = update.limit_name.or(self.limit_name.take());
        self.model_alias = update.model_alias.or(self.model_alias.take());
        self.plan_type = update.plan_type.or(self.plan_type.take());
        self.spend_control_reached = update.spend_control_reached.or(self.spend_control_reached);
        self.reached_type = update.reached_type.or(self.reached_type.take());
        self.surpassed_threshold = if sparse {
            update
                .surpassed_threshold
                .or(self.surpassed_threshold.take())
        } else {
            update.surpassed_threshold
        };
        for (saved, update) in [
            (&mut self.primary, update.primary),
            (&mut self.secondary, update.secondary),
        ] {
            if let Some(update) = update {
                saved
                    .get_or_insert_with(Default::default)
                    .update(update, now, sparse);
            } else if !sparse {
                *saved = None;
            }
        }
        if let Some(update) = update.credits {
            let saved = self.credits.get_or_insert_with(Default::default);
            saved.has_credits = update.has_credits.or(saved.has_credits);
            saved.unlimited = update.unlimited.or(saved.unlimited);
            saved.balance = update.balance.or(saved.balance.take());
        }
        if let Some(NativeQuotaOverageUpdate {
            window,
            in_use,
            disabled_reason,
        }) = update.overage
        {
            let saved = self.overage.get_or_insert_with(Default::default);
            saved.window.update(window, now, sparse);
            saved.in_use = if sparse {
                in_use.or(saved.in_use)
            } else {
                in_use
            };
            saved.disabled_reason = if sparse {
                disabled_reason.or(saved.disabled_reason.take())
            } else {
                disabled_reason
            };
        } else if !sparse {
            self.overage = None;
        }
        self.observed_at_ms = now;
    }

    fn windows(&self) -> Vec<(&'static str, &NativeQuotaWindow)> {
        [
            self.primary.as_ref().map(|window| ("primary", window)),
            self.secondary.as_ref().map(|window| ("secondary", window)),
            self.overage
                .as_ref()
                .map(|overage| ("overage", &overage.window)),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn window_mut(&mut self, kind: &str) -> Option<&mut NativeQuotaWindow> {
        match kind {
            "primary" => self.primary.as_mut(),
            "secondary" => self.secondary.as_mut(),
            "overage" => self.overage.as_mut().map(|overage| &mut overage.window),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeQuotaEvidence {
    pub source: NativeQuotaSource,
    pub incomplete: bool,
    pub buckets: Vec<NativeQuotaBucket>,
    /// A bounded native notification deduplication window, not UI labels.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    recent_events: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NativeQuotaAttempt {
    pub attempt_id: String,
    pub session_id: String,
    pub instance_id: String,
    pub observation_current: bool,
    pub evidence: Option<NativeQuotaEvidence>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NativeQuotaView {
    pub project_id: String,
    pub conversation_id: String,
    pub scope: ProcessResourceScope,
    pub coverage: &'static str,
    pub attempts: Vec<NativeQuotaAttempt>,
}

impl ConversationStore {
    pub(crate) fn record_native_quota(
        &mut self,
        attempt: &str,
        mut update: NativeQuotaUpdate,
        now: Option<u64>,
    ) -> Result<bool, E> {
        let original_id = update.bucket_id.clone();
        // Reuse the actor's final line redactor after exact launch-secret
        // substitution in the host. No free native string bypasses it.
        for value in [
            &mut update.bucket_id,
            &mut update.limit_name,
            &mut update.model_alias,
            &mut update.plan_type,
            &mut update.reached_type,
            &mut update.native_event_id,
            &mut update.surpassed_threshold,
        ] {
            redact(value, &mut update.incomplete);
        }
        if let Some(credits) = &mut update.credits {
            redact(&mut credits.balance, &mut update.incomplete);
        }
        if let Some(overage) = &mut update.overage {
            redact(&mut overage.disabled_reason, &mut update.incomplete);
        }
        let identity_withheld = original_id.is_some() && original_id != update.bucket_id;
        let bucket_key = if identity_withheld {
            None
        } else {
            Some(self.native_quota_bucket_key(
                attempt,
                update.source,
                update.bucket_id.as_deref(),
            )?)
        };
        self.update_tool_evidence(attempt, |evidence| {
            let quota = evidence.quota.get_or_insert_with(|| NativeQuotaEvidence {
                source: update.source,
                incomplete: false,
                buckets: vec![],
                recent_events: vec![],
            });
            if quota.source != update.source {
                return false;
            }
            if update
                .native_event_id
                .as_ref()
                .is_some_and(|id| quota.recent_events.contains(id))
            {
                return false;
            }
            let before = quota.clone();
            if let Some(id) = &update.native_event_id {
                quota.recent_events.push(id.clone());
                if quota.recent_events.len() > EVENT_LIMIT {
                    quota.recent_events.remove(0);
                }
            }
            quota.incomplete |= update.incomplete;
            if identity_withheld {
                return *quota != before;
            }
            if let Some(bucket) = quota
                .buckets
                .iter_mut()
                .find(|bucket| bucket.bucket_id == update.bucket_id)
            {
                bucket.update(update, now);
            } else if quota.buckets.len() < BUCKET_LIMIT {
                let mut bucket = NativeQuotaBucket {
                    bucket_key: bucket_key.expect("visible bucket identity"),
                    bucket_id: update.bucket_id.clone(),
                    ..Default::default()
                };
                bucket.update(update, now);
                quota.buckets.push(bucket);
            } else {
                quota.incomplete = true;
            }
            *quota != before
        })
    }

    fn native_quota_bucket_key(
        &self,
        attempt: &str,
        source: NativeQuotaSource,
        bucket: Option<&str>,
    ) -> Result<String, E> {
        let current = self.attempt_observation(attempt)?.ok_or(E::NotFound)?;
        if let Some(quota) = current
            .tool_evidence
            .as_ref()
            .and_then(|evidence| evidence.quota.as_ref())
            && quota.source == source
            && let Some(saved) = quota
                .buckets
                .iter()
                .find(|saved| saved.bucket_id.as_deref() == bucket)
        {
            return Ok(saved.bucket_key.clone());
        }
        if bucket.is_some() {
            let mut query = self.connection.prepare("SELECT record FROM attempt_observations
                WHERE session=?1 AND json_type(record,'$.tool_evidence.quota')='object' ORDER BY seq")?;
            let records = query
                .query_map([current.session_id], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            for record in records {
                let observation: AttemptObservation = decode(&record)?;
                if let Some(quota) = observation
                    .tool_evidence
                    .and_then(|evidence| evidence.quota)
                    && quota.source == source
                    && let Some(saved) = quota
                        .buckets
                        .iter()
                        .find(|saved| saved.bucket_id.as_deref() == bucket)
                {
                    return Ok(saved.bucket_key.clone());
                }
            }
        }
        crate::fresh_id("quota-bucket-")
    }

    fn due_native_quota(&self, now: u64) -> Result<Vec<AttemptObservation>, E> {
        let mut query = self.connection.prepare(
            "SELECT DISTINCT o.record FROM attempt_observations o,
             json_each(o.record,'$.tool_evidence.quota.buckets') b,
             json_each(json_object('primary',json_extract(b.value,'$.primary'),
             'secondary',json_extract(b.value,'$.secondary'),
             'overage',json_extract(b.value,'$.overage.window'))) w
             WHERE w.type='object' AND json_extract(w.value,'$.reset_at_ms')<=?1
             AND json_extract(w.value,'$.observed_at_ms')<json_extract(w.value,'$.reset_at_ms')
             AND coalesce(json_type(w.value,'$.reset_notice'),'null')='null'
             AND coalesce(json_type(w.value,'$.reset_retired_at_ms'),'null')='null' ORDER BY o.seq",
        )?;
        query
            .query_map([now], |row| row.get::<_, String>(0))?
            .map(|record| decode(&record?))
            .collect()
    }

    fn retire_native_quota_resets(&mut self, attempt: &str, now: u64) -> Result<(), E> {
        self.update_tool_evidence(attempt, |evidence| {
            let Some(quota) = &mut evidence.quota else {
                return false;
            };
            let mut changed = false;
            for bucket in &mut quota.buckets {
                let due = bucket
                    .windows()
                    .into_iter()
                    .filter(|(_, window)| window.is_due(now))
                    .map(|(kind, _)| kind)
                    .collect::<Vec<_>>();
                for kind in due {
                    if let Some(window) = bucket.window_mut(kind) {
                        window.reset_retired_at_ms = Some(now);
                        changed = true;
                    }
                }
            }
            changed
        })?;
        Ok(())
    }

    /// The message and its notice receipt commit in the same SQLite transaction.
    /// A failed write remains due; a cold reopen cannot lose or duplicate it.
    fn publish_native_quota_resets(
        &mut self,
        attempt: &str,
        newer_attempts: &[&str],
        now: u64,
        budget: usize,
    ) -> Result<usize, E> {
        valid_id(attempt)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let record: Option<String> = tx
            .query_row(
                "SELECT record FROM attempt_observations WHERE attempt=?1",
                [attempt],
                |row| row.get(0),
            )
            .optional()?;
        let Some(record) = record else {
            return Ok(0);
        };
        let mut observation: AttemptObservation = decode(&record)?;
        let mut newer_reports = Vec::new();
        if !newer_attempts.is_empty() {
            let mut query = tx.prepare(
                "SELECT record FROM attempt_observations WHERE session=?1
                 AND seq>(SELECT seq FROM attempt_observations WHERE attempt=?2)
                 AND json_type(record,'$.tool_evidence.quota')='object' ORDER BY seq",
            )?;
            let records = query
                .query_map(params![observation.session_id, attempt], |row| {
                    row.get::<_, String>(0)
                })?
                .collect::<Result<Vec<_>, _>>()?;
            for record in records {
                let newer: AttemptObservation = decode(&record)?;
                if newer_attempts.contains(&newer.attempt_id.as_str())
                    && newer.confirmed
                    && newer.session_id == observation.session_id
                    && newer.instance_id == observation.instance_id
                    && newer.task_id == observation.task_id
                    && newer.run_id == observation.run_id
                    && let Some(quota) = newer.tool_evidence.and_then(|evidence| evidence.quota)
                {
                    newer_reports.push(quota);
                }
            }
        }
        let Some(quota) = observation
            .tool_evidence
            .as_mut()
            .and_then(|evidence| evidence.quota.as_mut())
        else {
            return Ok(0);
        };
        let previous = quota.clone();
        let mut published = 0;
        for bucket in &mut quota.buckets {
            let due = bucket
                .windows()
                .into_iter()
                .filter(|(_, window)| window.is_due(now))
                .map(|(kind, window)| (kind, window.values.reset_at_ms.expect("due reset")))
                .collect::<Vec<_>>();
            for (kind, reset) in due {
                if published >= budget {
                    break;
                }
                // A reconnect without a report does not revoke a saved
                // deadline. Only the exact bucket/window in a later registered
                // attempt can replace it; older balances never become current.
                if newer_reports.iter().any(|newer| {
                    newer.source == quota.source
                        && newer.buckets.iter().any(|reported| {
                            reported.bucket_key == bucket.bucket_key
                                && reported
                                    .windows()
                                    .into_iter()
                                    .any(|(reported_kind, window)| {
                                        reported_kind == kind && window.supersedes_reset(reset)
                                    })
                        })
                }) {
                    bucket
                        .window_mut(kind)
                        .ok_or(E::CorruptStore)?
                        .reset_retired_at_ms = Some(now);
                    continue;
                }
                // A stable message ID keeps each exact deadline deduplicated
                // even if native updates change reset time and later replay it.
                let id = format!("quota-reset:{}:{kind}:{reset}", bucket.bucket_key);
                valid_id(&id)?;
                let existing = tx
                    .query_row(
                        "SELECT record,observed_ms FROM messages WHERE id=?1",
                        [&id],
                        |row| Ok((row.get::<_, String>(0)?, row.get::<_, u64>(1)?)),
                    )
                    .optional()?;
                let receipt = if let Some((record, notified_at_ms)) = existing {
                    let message: ChatMessage = decode(&record)?;
                    if message.author != MessageAuthor::Lab
                        || message.kind != MessageKind::Status
                        || message.instance_id.as_deref() != Some(observation.instance_id.as_str())
                        || message.recipient.is_some()
                        || message.task_id.is_some()
                        || message.run_id.is_some()
                    {
                        return Err(E::CorruptStore);
                    }
                    NativeQuotaResetNotice {
                        message_id: id,
                        notified_at_ms,
                    }
                } else {
                    let message = ChatMessage {
                        id: id.clone(),
                        sequence: 0,
                        author: MessageAuthor::Lab,
                        instance_id: Some(observation.instance_id.clone()),
                        task_id: None,
                        run_id: None,
                        kind: MessageKind::Status,
                        text: format!(
                            "{}原生额度（{}）：原生报告的重置时间已到，等待新报告。",
                            source_label(quota.source),
                            window_label(quota.source, bucket, kind)
                        ),
                        delivery: MessageDelivery::Processed,
                        turn_id: None,
                        recipient: None,
                        source_outbox: None,
                        target_run: None,
                    };
                    let order = next_value(&tx, "order")?;
                    let rev = next_value(&tx, "rev")?;
                    tx.execute("INSERT INTO messages(seq,id,task,recipient,delivery,record,rev,observed_ms)
                        VALUES(?1,?2,NULL,NULL,'processed',?3,?4,?5)",
                        params![order, id, encode(&message)?, rev, now])?;
                    published += 1;
                    NativeQuotaResetNotice {
                        message_id: id,
                        notified_at_ms: now,
                    }
                };
                bucket.window_mut(kind).ok_or(E::CorruptStore)?.reset_notice = Some(receipt);
            }
        }
        if *quota != previous {
            tx.execute(
                "UPDATE attempt_observations SET record=?2 WHERE attempt=?1",
                params![attempt, encode(&observation)?],
            )?;
            next_value(&tx, "rev")?;
        }
        tx.commit()?;
        Ok(published)
    }
}

fn redact(value: &mut Option<String>, incomplete: &mut bool) {
    if let Some(text) = value {
        let redacted = crate::activity::Redactor::default().line(text);
        if redacted != *text {
            *value = None;
            *incomplete = true;
        }
    }
}

fn source_label(source: NativeQuotaSource) -> &'static str {
    match source {
        NativeQuotaSource::CodexRateLimits => "Codex ",
        NativeQuotaSource::ClaudeRateLimitEvent => "Claude Code ",
    }
}

fn window_label(source: NativeQuotaSource, bucket: &NativeQuotaBucket, kind: &str) -> String {
    if kind == "overage" {
        return "额外用量".into();
    }
    if source == NativeQuotaSource::ClaudeRateLimitEvent {
        return match bucket.bucket_id.as_deref() {
            Some("five_hour") => "5 小时窗口",
            Some("seven_day") => "7 天窗口",
            Some("seven_day_opus") => "Opus 7 天窗口",
            Some("seven_day_sonnet") => "Sonnet 7 天窗口",
            Some("overage") => "额外用量",
            _ => "未标明的窗口",
        }
        .into();
    }
    let name = bucket
        .limit_name
        .as_deref()
        .or(bucket.bucket_id.as_deref())
        .unwrap_or("未标明的额度桶");
    format!(
        "{name} · {}",
        if kind == "primary" {
            "主窗口"
        } else {
            "次窗口"
        }
    )
}

impl ProjectController {
    /// Called by the engine's NativeQuotaUpdated arm; no active turn is needed.
    pub(crate) fn observe_native_quota(
        &mut self,
        session: &str,
        native: &NativeSessionId,
        update: NativeQuotaUpdate,
    ) -> Result<(), E> {
        let active = self.channels.get(session).ok_or(E::NotFound)?;
        let record = self.application.session(session).map_err(app_error)?;
        let source_matches = matches!(
            (&active.context.instance.runtime, update.source),
            (AgentRuntime::Codex, NativeQuotaSource::CodexRateLimits)
                | (
                    AgentRuntime::Claude,
                    NativeQuotaSource::ClaudeRateLimitEvent
                )
        );
        if active.confirmed
            && !active.closed
            && source_matches
            && record.intent.project == self.registration.project_id
            && record.intent.instance == active.context.instance.instance_id
            && record.current_attempt().id == active.context.attempt_id
            && record.native_session_id.as_deref() == Some(native.as_str())
        {
            self.conversation
                .record_native_quota(&active.context.attempt_id, update, now_ms())?;
        }
        Ok(())
    }

    /// User-only notices remain available while paused or awaiting recovery.
    /// The current coordinator and unfinished latest Runs are the live scopes.
    pub(crate) fn notify_due_native_quota(&mut self) -> Result<(), E> {
        let Some(now) = now_ms() else {
            return Ok(());
        };
        let state = self.state()?;
        let coordinator = state
            .coordinator
            .and_then(|coordinator| coordinator.session_id);
        let mut budget = NOTICE_LIMIT;
        for observation in self.conversation.due_native_quota(now)? {
            if budget == 0 {
                break;
            }
            let record = self
                .application
                .session(&observation.session_id)
                .map_err(app_error)?;
            let registered_attempt = record
                .attempts
                .iter()
                .position(|attempt| attempt.id == observation.attempt_id);
            if record.intent.project != self.registration.project_id
                || record.intent.instance != observation.instance_id
                || record.native_session_id.is_none()
                || registered_attempt.is_none()
                || !observation.confirmed
            {
                self.conversation
                    .retire_native_quota_resets(&observation.attempt_id, now)?;
                continue;
            }
            let relevant = match (&observation.task_id, &observation.run_id) {
                (Some(task), Some(run)) => {
                    let task_id =
                        prismlab_domain::TaskId::new(task.clone()).map_err(|_| E::CorruptStore)?;
                    let view = self.application.task(&task_id).map_err(app_error)?;
                    view.task.project_id().as_str() == self.registration.project_id
                        && !matches!(
                            view.task.status(),
                            prismlab_domain::TaskStatus::Completed
                                | prismlab_domain::TaskStatus::Cancelled
                        )
                        && view
                            .task
                            .runs()
                            .last()
                            .is_some_and(|current| current.id.as_str() == run)
                        && record
                            .current_attempt()
                            .run_binding
                            .as_ref()
                            .is_some_and(|binding| binding.task == *task && binding.run == *run)
                }
                (None, None) => coordinator.as_deref() == Some(observation.session_id.as_str()),
                _ => return Err(E::CorruptStore),
            };
            if relevant {
                let newer_attempts = record.attempts
                    [registered_attempt.expect("registered quota attempt") + 1..]
                    .iter()
                    .map(|attempt| attempt.id.as_str())
                    .collect::<Vec<_>>();
                budget -= self.conversation.publish_native_quota_resets(
                    &observation.attempt_id,
                    &newer_attempts,
                    now,
                    budget,
                )?;
            } else {
                self.conversation
                    .retire_native_quota_resets(&observation.attempt_id, now)?;
            }
        }
        Ok(())
    }

    pub fn native_quota(&self, scope: ProcessResourceScope) -> Result<NativeQuotaView, E> {
        // The established background view supplies only exact attempt bindings.
        // Quota facts below are independently read from those same attempts.
        let binding = self.native_background(scope)?;
        let mut attempts = Vec::with_capacity(binding.attempts.len());
        for attempt in binding.attempts {
            let evidence = self
                .conversation
                .attempt_observation(&attempt.attempt_id)?
                .and_then(|observation| observation.tool_evidence)
                .and_then(|evidence| evidence.quota)
                .map(|mut evidence| {
                    evidence.recent_events.clear();
                    evidence
                });
            attempts.push(NativeQuotaAttempt {
                attempt_id: attempt.attempt_id,
                session_id: attempt.session_id,
                instance_id: attempt.instance_id,
                observation_current: attempt.observation_current,
                evidence,
            });
        }
        Ok(NativeQuotaView {
            project_id: binding.project_id,
            conversation_id: binding.conversation_id,
            scope: binding.scope,
            coverage: "reported_only",
            attempts,
        })
    }
}
