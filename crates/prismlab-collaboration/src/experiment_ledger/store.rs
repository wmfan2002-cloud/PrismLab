use rusqlite::{OptionalExtension, TransactionBehavior, params};

use super::{
    COMMAND_KIND, E, ExperimentLedgerDecision, ExperimentLedgerProposal, LedgerCommand,
    PENDING_KIND, PROPOSAL_KIND,
};
use crate::{
    ChatMessage, ConversationStore,
    activity_store::{next_value, now_ms},
    store::{decode, delivery_name, encode},
};

impl ConversationStore {
    pub(super) fn ledger_command(
        &self,
        command: &str,
        canonical: Option<&str>,
    ) -> Result<Option<LedgerCommand>, E> {
        let value = self.control_record::<LedgerCommand>(COMMAND_KIND, command)?;
        if value
            .as_ref()
            .is_some_and(|value| canonical.is_some_and(|request| request != value.canonical))
        {
            return Err(E::IdempotencyConflict);
        }
        Ok(value)
    }

    pub(super) fn ledger_pending(&self, material: &str) -> Result<Option<String>, E> {
        Ok(self
            .control_record::<Option<String>>(PENDING_KIND, material)?
            .flatten())
    }

    pub(super) fn ledger_proposal(&self, proposal: &str) -> Result<ExperimentLedgerProposal, E> {
        self.control_record(PROPOSAL_KIND, proposal)?
            .ok_or(E::NotFound)
    }

    pub(super) fn ledger_proposals(
        &self,
        material: &str,
    ) -> Result<Vec<ExperimentLedgerProposal>, E> {
        let mut statement = self
            .connection
            .prepare("SELECT record FROM execution_control_records WHERE kind=?1 ORDER BY id")?;
        let rows = statement.query_map([PROPOSAL_KIND], |row| row.get::<_, String>(0))?;
        rows.map(|row| decode::<ExperimentLedgerProposal>(&row?))
            .filter_map(|value| match value {
                Ok(value) if value.request.material_id == material => Some(Ok(value)),
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            })
            .collect()
    }

    pub(super) fn ledger_pending_commands(&self) -> Result<Vec<(String, LedgerCommand)>, E> {
        let mut statement = self
            .connection
            .prepare("SELECT id,record FROM execution_control_records WHERE kind=?1 ORDER BY id")?;
        let rows = statement.query_map([COMMAND_KIND], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.filter_map(|row| match row {
            Ok((id, record)) => match decode::<LedgerCommand>(&record) {
                Ok(value)
                    if value.intent.is_some()
                        && value.material.is_none()
                        && value.failure.is_none() =>
                {
                    Some(Ok((id, value)))
                }
                Ok(_) => None,
                Err(error) => Some(Err(error)),
            },
            Err(error) => Some(Err(error.into())),
        })
        .collect()
    }

    pub(super) fn begin_ledger_write(
        &mut self,
        command: &str,
        value: &LedgerCommand,
    ) -> Result<(), E> {
        let intent = value.intent.as_ref().ok_or(E::CorruptStore)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let pending: Option<String> = tx
            .query_row(
                "SELECT record FROM execution_control_records WHERE kind=?1 AND id=?2",
                params![PENDING_KIND, &intent.material_id],
                |row| row.get(0),
            )
            .optional()?;
        if pending
            .map(|record| decode::<Option<String>>(&record))
            .transpose()?
            .flatten()
            .is_some()
        {
            return Err(E::Busy);
        }
        if let Some(id) = &intent.proposal_id {
            let record: String = tx.query_row(
                "SELECT record FROM execution_control_records WHERE kind=?1 AND id=?2",
                params![PROPOSAL_KIND, id],
                |row| row.get(0),
            )?;
            if decode::<ExperimentLedgerProposal>(&record)?
                .decision
                .is_some()
            {
                return Err(E::InvalidTransition);
            }
        }
        tx.execute(
            "INSERT INTO execution_control_records(kind,id,record) VALUES(?1,?2,?3)",
            params![COMMAND_KIND, command, encode(value)?],
        )?;
        tx.execute("INSERT INTO execution_control_records(kind,id,record) VALUES(?1,?2,?3) ON CONFLICT(kind,id) DO UPDATE SET record=excluded.record", params![PENDING_KIND, &intent.material_id, encode(&Some(command))?])?;
        tx.commit()?;
        Ok(())
    }

    pub(super) fn finish_ledger_write(
        &mut self,
        command: &str,
        value: &LedgerCommand,
        decision: Option<ExperimentLedgerDecision>,
    ) -> Result<(), E> {
        let intent = value.intent.as_ref().ok_or(E::CorruptStore)?;
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let record: String = tx.query_row(
            "SELECT record FROM execution_control_records WHERE kind=?1 AND id=?2",
            params![PENDING_KIND, &intent.material_id],
            |row| row.get(0),
        )?;
        if decode::<Option<String>>(&record)?.as_deref() != Some(command) {
            return Err(E::CorruptStore);
        }
        if let Some(id) = &intent.proposal_id {
            let record: String = tx.query_row(
                "SELECT record FROM execution_control_records WHERE kind=?1 AND id=?2",
                params![PROPOSAL_KIND, id],
                |row| row.get(0),
            )?;
            let mut proposal: ExperimentLedgerProposal = decode(&record)?;
            if proposal.decision.is_some() {
                return Err(E::CorruptStore);
            }
            // A deterministic failed write leaves the proposal available for a
            // reviewed replacement. Success closes it exactly once.
            if let Some(decision) = decision {
                proposal.decision = Some(decision);
                tx.execute(
                    "UPDATE execution_control_records SET record=?3 WHERE kind=?1 AND id=?2",
                    params![PROPOSAL_KIND, id, encode(&proposal)?],
                )?;
            }
        }
        tx.execute(
            "UPDATE execution_control_records SET record=?3 WHERE kind=?1 AND id=?2",
            params![COMMAND_KIND, command, encode(value)?],
        )?;
        tx.execute(
            "UPDATE execution_control_records SET record=?3 WHERE kind=?1 AND id=?2",
            params![
                PENDING_KIND,
                &intent.material_id,
                encode(&Option::<String>::None)?
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(super) fn commit_ledger_proposal(
        &mut self,
        command: &str,
        value: &LedgerCommand,
        proposal: &ExperimentLedgerProposal,
        notice: Option<&ChatMessage>,
    ) -> Result<(), E> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let pending: Option<String> = tx
            .query_row(
                "SELECT record FROM execution_control_records WHERE kind=?1 AND id=?2",
                params![PENDING_KIND, &proposal.request.material_id],
                |row| row.get(0),
            )
            .optional()?;
        if pending
            .map(|record| decode::<Option<String>>(&record))
            .transpose()?
            .flatten()
            .is_some()
        {
            return Err(E::Busy);
        }
        if let Some(id) = &proposal.request.revises_proposal_id {
            let record: String = tx.query_row(
                "SELECT record FROM execution_control_records WHERE kind=?1 AND id=?2",
                params![PROPOSAL_KIND, id],
                |row| row.get(0),
            )?;
            let mut prior: ExperimentLedgerProposal = decode(&record)?;
            if prior.request.material_id != proposal.request.material_id || prior.decision.is_some()
            {
                return Err(E::InvalidTransition);
            }
            prior.decision = Some(ExperimentLedgerDecision {
                outcome: "superseded".into(),
                decided_by: proposal.proposed_by.clone(),
                change_note: proposal.request.change_note.clone(),
                material: None,
                superseded_by: Some(proposal.proposal_id.clone()),
            });
            tx.execute(
                "UPDATE execution_control_records SET record=?3 WHERE kind=?1 AND id=?2",
                params![PROPOSAL_KIND, id, encode(&prior)?],
            )?;
        }
        tx.execute(
            "INSERT INTO execution_control_records(kind,id,record) VALUES(?1,?2,?3)",
            params![PROPOSAL_KIND, &proposal.proposal_id, encode(proposal)?],
        )?;
        tx.execute(
            "INSERT INTO execution_control_records(kind,id,record) VALUES(?1,?2,?3)",
            params![COMMAND_KIND, command, encode(value)?],
        )?;
        if let Some(notice) = notice {
            crate::valid_id(&notice.id)?;
            let order = next_value(&tx, "order")?;
            let rev = next_value(&tx, "rev")?;
            tx.execute("INSERT INTO messages(seq,id,task,recipient,delivery,record,rev,observed_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)", params![order, &notice.id, &notice.task_id, &notice.recipient, delivery_name(notice.delivery), encode(notice)?, rev, now_ms()])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub(super) fn decline_ledger_proposal(
        &mut self,
        command: &str,
        value: &LedgerCommand,
        proposal: &ExperimentLedgerProposal,
    ) -> Result<(), E> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let pending: Option<String> = tx
            .query_row(
                "SELECT record FROM execution_control_records WHERE kind=?1 AND id=?2",
                params![PENDING_KIND, &proposal.request.material_id],
                |row| row.get(0),
            )
            .optional()?;
        if pending
            .map(|record| decode::<Option<String>>(&record))
            .transpose()?
            .flatten()
            .is_some()
        {
            return Err(E::Busy);
        }
        let record: String = tx.query_row(
            "SELECT record FROM execution_control_records WHERE kind=?1 AND id=?2",
            params![PROPOSAL_KIND, &proposal.proposal_id],
            |row| row.get(0),
        )?;
        if decode::<ExperimentLedgerProposal>(&record)?
            .decision
            .is_some()
        {
            return Err(E::InvalidTransition);
        }
        tx.execute(
            "UPDATE execution_control_records SET record=?3 WHERE kind=?1 AND id=?2",
            params![PROPOSAL_KIND, &proposal.proposal_id, encode(proposal)?],
        )?;
        tx.execute(
            "INSERT INTO execution_control_records(kind,id,record) VALUES(?1,?2,?3)",
            params![COMMAND_KIND, command, encode(value)?],
        )?;
        tx.commit()?;
        Ok(())
    }
}
