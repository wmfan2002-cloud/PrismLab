use crate::{
    Application, ApplicationError, DeliveryClaim, DeliveryState, MessageKind, Policy, Role,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FeedbackTarget {
    pub session: String,
    pub attempt: String,
    pub turn: String,
}

impl<P: Policy> Application<P> {
    /// A coordinator prompt was positively rejected before native receipt.
    /// Only the trusted dispatcher may requeue that exact routed feedback;
    /// the old attempt retains both its pipe receipt and rejection evidence.
    pub fn requeue_rejected_feedback(
        &mut self,
        credential: &str,
        message: u64,
        target: &FeedbackTarget,
        evidence_code: &str,
    ) -> Result<bool, ApplicationError> {
        if self.authenticate(credential)?.role != Role::Dispatcher {
            return Err(ApplicationError::Forbidden);
        }
        if !matches!(
            evidence_code,
            "pi_prompt_rejected" | "codex_turn_start_rejected"
        ) {
            return Err(ApplicationError::InvalidInput);
        }
        let tx = self.database.write()?;
        let record = tx.outbox(message)?;
        let session = tx
            .find_session(&target.session)?
            .ok_or(ApplicationError::NotFound)?;
        if record.message.kind != MessageKind::Feedback
            || !tx.feedback_recipient_matches(
                &record.message.task,
                &record.message.recipient,
                &session.intent.instance,
            )?
        {
            return Err(ApplicationError::BindingMismatch);
        }
        let changed = tx.requeue_rejected_feedback(message, target, evidence_code)?;
        tx.commit()?;
        Ok(changed)
    }

    /// Pins a source feedback attempt to a distinct receiving conversation turn
    /// before writing. It is routing evidence, not a native receipt.
    pub fn route_feedback(
        &mut self,
        credential: &str,
        claim: &DeliveryClaim,
        target: &FeedbackTarget,
    ) -> Result<(), ApplicationError> {
        if self.authenticate(credential)?.role != Role::Dispatcher {
            return Err(ApplicationError::Forbidden);
        }
        for id in [&target.session, &target.attempt, &target.turn] {
            prismlab_domain::SessionId::new(id.clone())?;
        }
        let transaction = self.database.write()?;
        let record = transaction.check_claim(claim)?;
        if record.message.kind != MessageKind::Feedback || record.state != DeliveryState::Claimed {
            return Err(ApplicationError::InvalidTransition);
        }
        let session = transaction
            .find_session(&target.session)?
            .ok_or(ApplicationError::NotFound)?;
        if !transaction.feedback_recipient_matches(
            &record.message.task,
            &record.message.recipient,
            &session.intent.instance,
        )? || session.current_attempt().id != target.attempt
        {
            return Err(ApplicationError::BindingMismatch);
        }
        transaction.route_feedback(claim, target)?;
        transaction.commit()
    }

    /// Confirms actual native acceptance by the recipient session/attempt/turn.
    /// The source worker Task/Run remains unchanged; ordinary Runtime credentials
    /// cannot masquerade as this separate conversation.
    pub fn acknowledge_feedback(
        &mut self,
        credential: &str,
        claim: &DeliveryClaim,
        receiver_turn: &str,
    ) -> Result<(), ApplicationError> {
        let principal = self.authenticate(credential)?;
        let Role::SessionRuntime {
            session,
            attempt,
            instance,
        } = principal.role
        else {
            return Err(ApplicationError::Forbidden);
        };
        let transaction = self.database.write()?;
        let record = transaction.check_claim(claim)?;
        if record.message.kind != MessageKind::Feedback
            || !transaction.feedback_recipient_matches(
                &record.message.task,
                &record.message.recipient,
                &instance,
            )?
        {
            return Err(ApplicationError::BindingMismatch);
        }
        let receiver = transaction
            .find_session(&session)?
            .ok_or(ApplicationError::NotFound)?;
        if receiver.native_session_id.is_none()
            || receiver.intent.instance != instance
            || receiver.current_attempt().id != attempt
            || receiver.current_attempt().state != crate::SessionAttemptState::Active
        {
            return Err(ApplicationError::BindingMismatch);
        }
        if !matches!(
            record.state,
            DeliveryState::Writing
                | DeliveryState::Written
                | DeliveryState::Reconcile
                | DeliveryState::Confirmed
        ) {
            return Err(ApplicationError::InvalidTransition);
        }
        transaction.acknowledge_feedback(
            claim,
            &FeedbackTarget {
                session,
                attempt,
                turn: receiver_turn.into(),
            },
        )?;
        transaction.transition(claim, "confirmed", "confirmed", None)?;
        transaction.commit()
    }
}
