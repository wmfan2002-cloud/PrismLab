use prismlab_application::{Application, Policy, RunTurnAdmissionResolution};

use crate::{CollaborationError as E, ConversationStore, app_error};

/// Called by the sole Project writer between scheduling operations. Native send
/// is always after the Conversation commit; a missing turn is therefore the only
/// refundable boundary. Finished and uncertain turns both retain their count.
pub(crate) fn reconcile_pending(
    application: &mut Application<impl Policy>,
    conversation: &ConversationStore,
) -> Result<(), E> {
    for admission in application
        .pending_run_turn_admissions()
        .map_err(app_error)?
    {
        if admission.conversation_store_id != conversation.store_id() {
            return Err(E::CorruptStore);
        }
        let resolution = match conversation.turn(&admission.turn_id) {
            Ok(turn)
                if turn.id == admission.turn_id
                    && turn.task_id.as_deref() == Some(admission.task_id.as_str())
                    && turn.run_id.as_deref() == Some(admission.run_id.as_str()) =>
            {
                RunTurnAdmissionResolution::ConversationRecorded
            }
            Ok(_) => return Err(E::CorruptStore),
            Err(E::NotFound) => RunTurnAdmissionResolution::ConversationAbsent,
            Err(error) => return Err(error),
        };
        application
            .resolve_run_turn_admission(&admission, resolution)
            .map_err(app_error)?;
    }
    Ok(())
}
