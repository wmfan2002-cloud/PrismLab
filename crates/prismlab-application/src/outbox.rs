use std::fmt;

use prismlab_domain::{RunId, Task, TaskControl, TaskStatus};
use serde::{Deserialize, Serialize};

use crate::{
    Application, ApplicationError, Command, Policy, PolicyOperation, Principal, Requirements, Role,
    Target, sqlite::StoreTransaction,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Recipient {
    User,
    Instance(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageKind {
    Execute,
    AdoptRevision,
    Stop,
    Feedback,
}

impl MessageKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Execute => "Execute",
            Self::AdoptRevision => "AdoptRevision",
            Self::Stop => "Stop",
            Self::Feedback => "Feedback",
        }
    }
}

/// Why a queued record left the scheduler's working set. Its original
/// message and delivery attempts remain readable for history and recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetireReason {
    MirroredToUser,
    RunEnded,
    RunWithdrawn,
    RevisionSuperseded,
}

impl RetireReason {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::MirroredToUser => "mirrored_to_user",
            Self::RunEnded => "run_ended",
            Self::RunWithdrawn => "run_withdrawn",
            Self::RevisionSuperseded => "revision_superseded",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self, ApplicationError> {
        match value {
            "mirrored_to_user" => Ok(Self::MirroredToUser),
            "run_ended" => Ok(Self::RunEnded),
            "run_withdrawn" => Ok(Self::RunWithdrawn),
            "revision_superseded" => Ok(Self::RevisionSuperseded),
            _ => Err(ApplicationError::CorruptStore),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct OutboxRetirement {
    pub reason: RetireReason,
    pub at_ms: u64,
}

/// Fixed routing captured in the command transaction; not a lookup of the most
/// recent coordinator, execution attempt or revision at delivery time.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboundMessage {
    pub project: String,
    pub task: String,
    pub run: String,
    pub revision: u32,
    pub executor: String,
    pub recipient: Recipient,
    pub reply_to: Recipient,
    pub kind: MessageKind,
    /// Immutable authorized requirements for execution inputs, never a lookup of
    /// whatever happens to be the task's latest text when an adapter consumes it.
    pub requirements: Option<Requirements>,
    /// Structured Lab data for a runtime adapter, not a ready-to-execute shell string.
    pub command: Command,
}

impl fmt::Debug for OutboundMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OutboundMessage")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryState {
    Queued,
    Claimed,
    Writing,
    Written,
    Confirmed,
    Reconcile,
}

impl DeliveryState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Claimed => "claimed",
            Self::Writing => "writing",
            Self::Written => "written",
            Self::Confirmed => "confirmed",
            Self::Reconcile => "reconcile",
        }
    }
    pub(crate) fn parse(value: &str) -> Result<Self, ApplicationError> {
        match value {
            "queued" => Ok(Self::Queued),
            "claimed" => Ok(Self::Claimed),
            "writing" => Ok(Self::Writing),
            "written" => Ok(Self::Written),
            "confirmed" => Ok(Self::Confirmed),
            "reconcile" => Ok(Self::Reconcile),
            _ => Err(ApplicationError::CorruptStore),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxRecord {
    pub id: u64,
    pub message: OutboundMessage,
    pub state: DeliveryState,
    pub attempt: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxPage {
    pub items: Vec<OutboxRecord>,
    pub next_after: Option<u64>,
}

/// An owned, non-cloneable write-fence receipt. The single host writer sends
/// immediately after `begin_delivery`, then retains this until its real result
/// is durably recorded. Reusing it to persist a receipt does not authorize sending.
/// Dropping a ticket never resets Writing or authorizes automatic resending.
#[derive(Debug)]
pub struct DeliveryTicket {
    claim: DeliveryClaim,
    message: OutboundMessage,
}

impl DeliveryTicket {
    pub fn claim(&self) -> &DeliveryClaim {
        &self.claim
    }
    pub fn message(&self) -> &OutboundMessage {
        &self.message
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct DeliveryClaim {
    pub message_id: u64,
    pub attempt: u64,
    pub token: String,
    pub lease_until: u64,
}

impl fmt::Debug for DeliveryClaim {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeliveryClaim")
            .field("message_id", &self.message_id)
            .field("attempt", &self.attempt)
            .field("lease_until", &self.lease_until)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum WriteReceipt {
    Written {
        bytes: u64,
    },
    /// The transport positively knows it never attempted this frame.
    NotWritten,
    /// Includes a failed write with zero confirmed bytes; it is not safe to replay.
    Indeterminate {
        bytes_confirmed: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptRecord {
    pub number: u64,
    pub state: String,
    pub receipt: Option<WriteReceipt>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoveryResult {
    pub safely_requeued: usize,
    pub needs_reconciliation: usize,
}

pub(crate) fn enqueue(
    transaction: &StoreTransaction<'_>,
    command_id: &str,
    task: &Task,
    command: &Command,
) -> Result<Vec<u64>, ApplicationError> {
    let mut messages = vec![];
    match command {
        Command::Dispatch { run, .. } => messages.push(message(
            task,
            run,
            task.current_revision().number.get(),
            MessageKind::Execute,
            command,
        )?),
        Command::Authorize {
            revision,
            target: Target::ExistingRun(run),
            ..
        } => {
            messages.push(message(
                task,
                run,
                *revision,
                MessageKind::AdoptRevision,
                command,
            )?);
        }
        Command::Pause { .. } | Command::Cancel { .. } => {
            for run in task.runs().iter().filter(|run| run.is_live()) {
                messages.push(message(
                    task,
                    run.id.as_str(),
                    run.dispatched_revision.get(),
                    MessageKind::Stop,
                    command,
                )?);
            }
        }
        Command::RecordFact(fact) => messages.push(message(
            task,
            &fact.run_id,
            fact.revision,
            MessageKind::Feedback,
            command,
        )?),
        _ => {}
    }
    let mut ids = vec![];
    for message in messages {
        ids.push(transaction.enqueue(command_id, &message)?);
    }
    Ok(ids)
}

fn message(
    task: &Task,
    run_id: &str,
    revision: u32,
    kind: MessageKind,
    command: &Command,
) -> Result<OutboundMessage, ApplicationError> {
    let run = task
        .runs()
        .iter()
        .find(|run| run.id.as_str() == run_id)
        .ok_or(ApplicationError::CorruptStore)?;
    let reply_to = run
        .coordinator
        .as_ref()
        .map(|id| Recipient::Instance(id.as_str().into()))
        .unwrap_or(Recipient::User);
    Ok(OutboundMessage {
        project: task.project_id().as_str().into(),
        task: task.id().as_str().into(),
        run: run_id.into(),
        revision,
        executor: run.instance_id.as_str().into(),
        recipient: if kind == MessageKind::Feedback {
            reply_to.clone()
        } else {
            Recipient::Instance(run.instance_id.as_str().into())
        },
        reply_to,
        kind,
        requirements: if matches!(kind, MessageKind::Execute | MessageKind::AdoptRevision) {
            let requirements = &task
                .revisions()
                .iter()
                .find(|r| r.number.get() == revision)
                .ok_or(ApplicationError::CorruptStore)?
                .requirements;
            Some(Requirements {
                goal: requirements.goal().into(),
                work_scope: requirements.work_scope().into(),
                deliverables: requirements.deliverables().to_vec(),
                acceptance_criteria: requirements.acceptance_criteria().to_vec(),
                fine_rules: None,
            })
        } else {
            None
        },
        command: command.clone(),
    })
}

impl<P: Policy> Application<P> {
    pub fn outbox(&self, id: u64) -> Result<OutboxRecord, ApplicationError> {
        self.database.outbox(id)
    }

    pub fn attempts(&self, message_id: u64) -> Result<Vec<AttemptRecord>, ApplicationError> {
        self.database.attempts(message_id)
    }

    /// Keyset page of persisted state; it does not claim, send, or promise that a
    /// record remains eligible. Restart a scan from None to see changed older rows.
    pub fn outbox_page(
        &self,
        state: DeliveryState,
        after: Option<u64>,
        limit: u16,
    ) -> Result<OutboxPage, ApplicationError> {
        if !(1..=256).contains(&limit) || after.is_some_and(|id| id > i64::MAX as u64) {
            return Err(ApplicationError::InvalidInput);
        }
        self.database.outbox_page(state, after, limit)
    }

    /// The scheduler's live queued working set, filtered before decoding.
    /// `outbox_page` retains its complete historical-state read contract.
    pub fn queued_page(
        &self,
        kind: MessageKind,
        task: Option<&str>,
        after: Option<u64>,
        limit: u16,
    ) -> Result<OutboxPage, ApplicationError> {
        if !(1..=256).contains(&limit) || after.is_some_and(|id| id > i64::MAX as u64) {
            return Err(ApplicationError::InvalidInput);
        }
        if let Some(task) = task {
            prismlab_domain::TaskId::new(task)?;
        }
        self.database.queued_page(kind, task, after, limit)
    }

    pub fn outbox_retirement(&self, id: u64) -> Result<Option<OutboxRetirement>, ApplicationError> {
        self.database.outbox_retirement(id)
    }

    /// Retires only permanent blockers, never a pause, an unmet dependency or
    /// feedback owed to a coordinator. All rows are retained.
    pub fn retire_undeliverable(
        &mut self,
        credential: &str,
        ids: &[u64],
        now: u64,
    ) -> Result<usize, ApplicationError> {
        require_dispatcher(&self.authenticate(credential)?)?;
        if ids.len() > 256 || now > i64::MAX as u64 {
            return Err(ApplicationError::InvalidInput);
        }
        let tx = self.database.write()?;
        let mut retired = 0;
        for id in ids {
            let record = tx.outbox(*id)?;
            if record.state != DeliveryState::Queued || tx.outbox_retired(*id)? {
                continue;
            }
            let task = tx.task(&record.message.task)?.task;
            if let Some(reason) = permanent_block(&task, &record.message) {
                retired += usize::from(tx.retire_outbox(*id, reason, now)?);
            }
        }
        tx.commit()?;
        Ok(retired)
    }

    pub fn retire_mirrored_feedback(
        &mut self,
        credential: &str,
        id: u64,
        now: u64,
    ) -> Result<bool, ApplicationError> {
        require_dispatcher(&self.authenticate(credential)?)?;
        if now > i64::MAX as u64 {
            return Err(ApplicationError::InvalidInput);
        }
        let tx = self.database.write()?;
        let record = tx.outbox(id)?;
        let retired = if record.message.kind == MessageKind::Feedback
            && record.message.recipient == Recipient::User
        {
            tx.retire_outbox(id, RetireReason::MirroredToUser, now)?
        } else {
            false
        };
        tx.commit()?;
        Ok(retired)
    }

    /// Claims without sending. The token must be globally fresh in this database.
    /// Time is a trusted host monotonicized clock; callers must not move it backward.
    pub fn claim_message(
        &mut self,
        credential: &str,
        id: u64,
        token: String,
        now: u64,
        lease_duration: u64,
    ) -> Result<DeliveryClaim, ApplicationError> {
        prismlab_domain::TaskId::new(token.clone())?;
        let lease_until = now
            .checked_add(lease_duration)
            .filter(|v| *v <= i64::MAX as u64)
            .filter(|_| lease_duration > 0)
            .ok_or(ApplicationError::InvalidInput)?;
        let principal = self.authenticate(credential)?;
        require_dispatcher(&principal)?;
        let transaction = self.database.write()?;
        let record = transaction.outbox(id)?;
        if record.state != DeliveryState::Queued {
            return Err(ApplicationError::InvalidTransition);
        }
        if transaction.outbox_retired(id)? {
            return Err(ApplicationError::DeliveryBlocked);
        }
        let view = transaction.task(&record.message.task)?;
        eligible(&view.task, &record.message)?;
        if matches!(
            record.message.kind,
            MessageKind::Execute | MessageKind::AdoptRevision
        ) {
            transaction.dependency_acceptances(&record.message.task)?;
        }
        self.policy
            .authorize(
                &principal,
                PolicyOperation::Delivery {
                    task: &view.task,
                    message: &record.message,
                },
            )
            .map_err(|_| ApplicationError::PolicyDenied)?;
        let claim = transaction.claim(&record, token, lease_until)?;
        transaction.commit()?;
        Ok(claim)
    }

    /// Rechecks control, revision, current claim and execution policy immediately
    /// before the write fence. Commits `writing` before invoking the callback,
    /// outside the DB transaction. A crash/panic therefore requires reconciliation.
    /// The host must serialize transport ownership; the callback must not retain
    /// the message for deferred sending or start a second concurrent writer.
    pub fn deliver_claim<F>(
        &mut self,
        credential: &str,
        claim: &DeliveryClaim,
        now: u64,
        send: F,
    ) -> Result<DeliveryState, ApplicationError>
    where
        F: FnOnce(&OutboundMessage) -> WriteReceipt,
    {
        let ticket = self.begin_delivery(credential, claim, now)?;
        let receipt = send(ticket.message());
        Ok(self.finish_write(&ticket, receipt)?.state)
    }

    /// Commits the write fence for an immediately following send by the owned
    /// host writer. Tickets cannot be forged/cloned, and are not restart permits.
    pub fn begin_delivery(
        &mut self,
        credential: &str,
        claim: &DeliveryClaim,
        now: u64,
    ) -> Result<DeliveryTicket, ApplicationError> {
        let principal = self.authenticate(credential)?;
        require_dispatcher(&principal)?;
        let transaction = self.database.write()?;
        let record = transaction.check_claim(claim)?;
        if record.state != DeliveryState::Claimed || now >= claim.lease_until {
            return Err(ApplicationError::StaleClaim);
        }
        let view = transaction.task(&record.message.task)?;
        eligible(&view.task, &record.message)?;
        if matches!(
            record.message.kind,
            MessageKind::Execute | MessageKind::AdoptRevision
        ) {
            transaction.dependency_acceptances(&record.message.task)?;
        }
        self.policy
            .authorize(
                &principal,
                PolicyOperation::Delivery {
                    task: &view.task,
                    message: &record.message,
                },
            )
            .map_err(|_| ApplicationError::PolicyDenied)?;
        transaction.transition(claim, "writing", "writing", None)?;
        transaction.commit()?;
        Ok(DeliveryTicket {
            claim: claim.clone(),
            message: record.message,
        })
    }

    pub fn finish_write(
        &mut self,
        ticket: &DeliveryTicket,
        receipt: WriteReceipt,
    ) -> Result<OutboxRecord, ApplicationError> {
        if ticket.message.project != self.database.project.as_str() {
            return Err(ApplicationError::ProjectMismatch);
        }
        self.record_write(&ticket.claim, receipt)?;
        self.database.outbox(ticket.claim.message_id)
    }

    fn record_write(
        &mut self,
        claim: &DeliveryClaim,
        receipt: WriteReceipt,
    ) -> Result<DeliveryState, ApplicationError> {
        let transaction = self.database.write()?;
        let record = transaction.check_claim(claim)?;
        if let Some(previous) = transaction.write_receipt(claim)? {
            if previous != receipt {
                return Err(ApplicationError::IdempotencyConflict);
            }
            return Ok(record.state);
        }
        if !matches!(
            record.state,
            DeliveryState::Writing | DeliveryState::Reconcile | DeliveryState::Confirmed
        ) {
            return Err(ApplicationError::StaleClaim);
        }
        let (state, attempt) = match receipt {
            WriteReceipt::Written { bytes: 0 } => return Err(ApplicationError::InvalidInput),
            WriteReceipt::Written { .. } => ("written", "written"),
            WriteReceipt::NotWritten => ("queued", "not_written"),
            WriteReceipt::Indeterminate { .. } => ("reconcile", "indeterminate"),
        };
        // A native acknowledgement can beat the write-result consumer. Preserve
        // that stronger fact, while retaining the later pipe receipt independently.
        // Likewise recovery must not discard a receipt from the same live attempt.
        let (state, attempt) = if record.state == DeliveryState::Confirmed {
            ("confirmed", "confirmed")
        } else if record.state == DeliveryState::Reconcile
            && !matches!(receipt, WriteReceipt::NotWritten)
        {
            ("reconcile", "reconcile")
        } else {
            (state, attempt)
        };
        transaction.transition(claim, state, attempt, Some(&receipt))?;
        transaction.commit()?;
        DeliveryState::parse(state)
    }

    /// Confirms only this attempt's native receipt. It does not mark Task delivery,
    /// native start, adoption, submission or acceptance; those are separate facts.
    pub fn acknowledge_native(
        &mut self,
        credential: &str,
        claim: &DeliveryClaim,
    ) -> Result<(), ApplicationError> {
        let principal = self.authenticate(credential)?;
        let transaction = self.database.write()?;
        let record = transaction.check_claim(claim)?;
        match (&principal.role, &record.message.recipient) {
            (
                Role::Runtime {
                    task,
                    run,
                    instance,
                },
                Recipient::Instance(recipient),
            ) if task == &record.message.task
                && run == &record.message.run
                && instance == recipient => {}
            (Role::User, Recipient::User) => {}
            _ => return Err(ApplicationError::Forbidden),
        }
        if record.state == DeliveryState::Confirmed {
            return Ok(());
        }
        if !matches!(
            record.state,
            DeliveryState::Writing | DeliveryState::Written | DeliveryState::Reconcile
        ) {
            return Err(ApplicationError::InvalidTransition);
        }
        transaction.transition(claim, "confirmed", "confirmed", None)?;
        transaction.commit()?;
        Ok(())
    }

    /// Explicit recovery, never startup sending. Only expired claims for which no
    /// write fence was crossed can requeue. Writing/written attempts are retained
    /// for reconciliation even with zero known bytes; attempts/tokens are preserved.
    pub fn recover_expired(
        &mut self,
        credential: &str,
        now: u64,
    ) -> Result<RecoveryResult, ApplicationError> {
        if now > i64::MAX as u64 {
            return Err(ApplicationError::InvalidInput);
        }
        require_dispatcher(&self.authenticate(credential)?)?;
        let transaction = self.database.write()?;
        let expired = transaction.expired_claims(now)?;
        let mut result = RecoveryResult {
            safely_requeued: 0,
            needs_reconciliation: 0,
        };
        for (claim, state) in expired {
            if state == DeliveryState::Claimed {
                transaction.transition(&claim, "queued", "expired_unattempted", None)?;
                result.safely_requeued += 1;
            } else {
                transaction.transition(&claim, "reconcile", "reconcile", None)?;
                result.needs_reconciliation += 1;
            }
        }
        transaction.commit()?;
        Ok(result)
    }
}

fn require_dispatcher(principal: &Principal) -> Result<(), ApplicationError> {
    if principal.role != Role::Dispatcher {
        return Err(ApplicationError::Forbidden);
    }
    Ok(())
}

fn permanent_block(task: &Task, message: &OutboundMessage) -> Option<RetireReason> {
    if message.kind == MessageKind::Feedback {
        return None;
    }
    let run = task
        .runs()
        .iter()
        .find(|run| run.id.as_str() == message.run)?;
    if run.exit.is_some() {
        Some(RetireReason::RunEnded)
    } else if run.withdrawal.is_some() {
        Some(RetireReason::RunWithdrawn)
    } else if matches!(
        message.kind,
        MessageKind::Execute | MessageKind::AdoptRevision
    ) && message.revision < task.current_revision().number.get()
    {
        Some(RetireReason::RevisionSuperseded)
    } else {
        None
    }
}

fn eligible(task: &Task, message: &OutboundMessage) -> Result<(), ApplicationError> {
    if message.project != task.project_id().as_str() || message.task != task.id().as_str() {
        return Err(ApplicationError::CorruptStore);
    }
    let run = task
        .runs()
        .iter()
        .find(|run| run.id.as_str() == message.run)
        .ok_or(ApplicationError::CorruptStore)?;
    if run.instance_id.as_str() != message.executor {
        return Err(ApplicationError::CorruptStore);
    }
    if run.withdrawal.is_some() {
        return Err(ApplicationError::DeliveryBlocked);
    }
    match message.kind {
        MessageKind::Stop => {
            if run.exit.is_some() || task.control() == TaskControl::Active {
                return Err(ApplicationError::DeliveryBlocked);
            }
        }
        MessageKind::Feedback => {
            if task.control() != TaskControl::Active {
                return Err(ApplicationError::DeliveryBlocked);
            }
        }
        MessageKind::Execute | MessageKind::AdoptRevision => {
            if task.control() != TaskControl::Active
                || task.status() == TaskStatus::Completed
                || task.current_revision().number.get() != message.revision
                || run.exit.is_some()
                || run.review_closed
            {
                return Err(ApplicationError::DeliveryBlocked);
            }
            let authorized = task.authorizations().iter().any(|grant| {
                grant.revision.get() == message.revision
                    && grant.instance_id == run.instance_id
                    && match &grant.target {
                        prismlab_domain::ExecutionTarget::NewRun => {
                            grant.used_by.as_ref() == Some(&run.id)
                        }
                        prismlab_domain::ExecutionTarget::ExistingRun(id) => {
                            id == &RunId::new(message.run.clone()).expect("validated run")
                        }
                    }
            });
            if !authorized {
                return Err(ApplicationError::DeliveryBlocked);
            }
        }
    }
    Ok(())
}
