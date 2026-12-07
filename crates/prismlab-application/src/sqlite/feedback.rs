use super::StoreTransaction;
use crate::{ApplicationError, DeliveryClaim, FeedbackTarget};
use rusqlite::{OptionalExtension, params};

impl StoreTransaction<'_> {
    /// A saved source message retains its original recipient. After an audited
    /// coordinator rebind it may be received by the task's current coordinator.
    pub(crate) fn feedback_recipient_matches(
        &self,
        task: &str,
        recipient: &crate::Recipient,
        instance: &str,
    ) -> Result<bool, ApplicationError> {
        let crate::Recipient::Instance(original) = recipient else {
            return Ok(false);
        };
        if original == instance {
            return Ok(true);
        }
        let task = self.task(task)?.task;
        Ok(task.coordinator().is_some_and(|id| id.as_str() == instance)
            && task.coordinator_history().iter().any(|record| {
                record
                    .from
                    .as_ref()
                    .is_some_and(|id| id.as_str() == original)
            }))
    }
    pub(crate) fn requeue_rejected_feedback(
        &self,
        message: u64,
        target: &FeedbackTarget,
        code: &str,
    ) -> Result<bool, ApplicationError> {
        let route = self.inner.query_row(
            "SELECT attempt,acknowledged,rejected FROM feedback_routes WHERE message_id=?1 AND session_id=?2 AND session_attempt=?3 AND turn_id=?4 ORDER BY attempt DESC LIMIT 1",
            params![message, target.session, target.attempt, target.turn],
            |row| Ok((row.get::<_, u64>(0)?, row.get::<_, bool>(1)?, row.get::<_, Option<String>>(2)?)),
        ).optional()?.ok_or(ApplicationError::BindingMismatch)?;
        if route.1 {
            return Err(ApplicationError::InvalidTransition);
        }
        if let Some(previous) = route.2 {
            return if previous == code {
                Ok(false)
            } else {
                Err(ApplicationError::IdempotencyConflict)
            };
        }
        let record = self.outbox(message)?;
        if record.attempt != route.0
            || !matches!(
                record.state,
                crate::DeliveryState::Writing
                    | crate::DeliveryState::Written
                    | crate::DeliveryState::Reconcile
            )
        {
            return Err(ApplicationError::InvalidTransition);
        }
        // Keep the real pipe receipt. Native rejection is a distinct fact;
        // it must not be disguised as a transport NotWritten result.
        self.inner.execute(
            "UPDATE feedback_routes SET rejected=?1 WHERE message_id=?2 AND attempt=?3 AND acknowledged=0",
            params![code, message, route.0],
        )?;
        self.inner.execute(
            "UPDATE outbox SET state='queued' WHERE id=?1 AND attempt=?2",
            params![message, route.0],
        )?;
        self.inner.execute("UPDATE delivery_attempts SET state='native_rejected' WHERE message_id=?1 AND number=?2", params![message, route.0])?;
        Ok(true)
    }

    pub(crate) fn route_feedback(
        &self,
        claim: &DeliveryClaim,
        target: &FeedbackTarget,
    ) -> Result<(), ApplicationError> {
        let previous=self.inner.query_row("SELECT session_id,session_attempt,turn_id FROM feedback_routes WHERE message_id=?1 AND attempt=?2",params![claim.message_id,claim.attempt],|r|Ok(FeedbackTarget{session:r.get(0)?,attempt:r.get(1)?,turn:r.get(2)?})).optional()?;
        if let Some(previous) = previous {
            return if previous == *target {
                Ok(())
            } else {
                Err(ApplicationError::IdempotencyConflict)
            };
        }
        self.inner.execute("INSERT INTO feedback_routes(message_id,attempt,session_id,session_attempt,turn_id) VALUES(?1,?2,?3,?4,?5)",params![claim.message_id,claim.attempt,target.session,target.attempt,target.turn])?;
        Ok(())
    }
    pub(crate) fn acknowledge_feedback(
        &self,
        claim: &DeliveryClaim,
        target: &FeedbackTarget,
    ) -> Result<(), ApplicationError> {
        let count=self.inner.execute("UPDATE feedback_routes SET acknowledged=1 WHERE message_id=?1 AND attempt=?2 AND session_id=?3 AND session_attempt=?4 AND turn_id=?5",params![claim.message_id,claim.attempt,target.session,target.attempt,target.turn])?;
        if count != 1 {
            return Err(ApplicationError::BindingMismatch);
        }
        Ok(())
    }
}
