use prismlab_domain::{RunId, TaskId};

use crate::{Application, ApplicationError, AuditRecord, InboxRecord, Policy, Role, TaskView};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskPage {
    pub items: Vec<TaskView>,
    pub next_after: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditPage {
    pub items: Vec<AuditRecord>,
    pub next_after: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingFactPage {
    pub items: Vec<InboxRecord>,
    pub next_after: Option<String>,
}

/// The author of the exact committed Run authorization; no credential data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunAuthorizationEvidence {
    pub command_id: String,
    pub actor: Role,
}

impl<P: Policy> Application<P> {
    /// Durable pending facts survive a host crash after their original receipt.
    /// Reading them does not apply them; hosts still reconcile by command/CAS.
    pub fn pending_fact_page(
        &self,
        after: Option<&str>,
        limit: u16,
    ) -> Result<PendingFactPage, ApplicationError> {
        validate_limit(limit)?;
        if let Some(id) = after {
            TaskId::new(id)?;
        }
        self.database.pending_fact_page(after, limit)
    }
    /// A bounded, ID-ordered snapshot. Hosts exposing this read over a network
    /// must authenticate it independently of the command credential boundary.
    pub fn task_page(&self, after: Option<&str>, limit: u16) -> Result<TaskPage, ApplicationError> {
        validate_limit(limit)?;
        if let Some(id) = after {
            TaskId::new(id)?;
        }
        self.database.task_page(after, limit)
    }

    /// Find the tasks whose applied dispatch journal names these Runs, then
    /// replay and verify each task. A Run need not have started a session.
    /// Run IDs are task-local, so a caller must resolve the exact recipient
    /// and keep ambiguous matches distinct from a proven terminal Run.
    pub fn tasks_for_runs(&self, runs: &[RunId]) -> Result<Vec<TaskView>, ApplicationError> {
        if runs.is_empty() {
            return Ok(Vec::new());
        }
        if runs.len() > 256 {
            return Err(ApplicationError::InvalidInput);
        }
        self.database.tasks_for_runs(runs)
    }

    /// Stable ascending audit sequence; a missing task is an error, not an empty
    /// history. This does not change the existing complete `audit` API.
    pub fn audit_page(
        &self,
        task_id: &TaskId,
        after: Option<u64>,
        limit: u16,
    ) -> Result<AuditPage, ApplicationError> {
        validate_limit(limit)?;
        if after.is_some_and(|value| value > i64::MAX as u64) {
            return Err(ApplicationError::InvalidInput);
        }
        self.database.audit_page(task_id, after, limit)
    }

    /// One exact saved command receipt, using the audit command identity rather
    /// than scanning task history. Its sequence is a persistent source ID.
    pub fn task_audit_command(
        &self,
        task_id: &TaskId,
        command_id: &str,
    ) -> Result<AuditRecord, ApplicationError> {
        TaskId::new(command_id)?;
        self.database.task_audit_command(task_id, command_id)
    }

    pub fn run_authorization_evidence(
        &self,
        task: &TaskId,
        run: &str,
        revision: u32,
        authorization: &str,
    ) -> Result<Option<RunAuthorizationEvidence>, ApplicationError> {
        TaskId::new(run)?;
        TaskId::new(authorization)?;
        let view = self.task(task)?;
        let record = view
            .task
            .runs()
            .iter()
            .find(|record| record.id.as_str() == run)
            .ok_or(ApplicationError::NotFound)?;
        let approved = view.task.authorizations().iter().any(|grant| {
            grant.id.as_str() == authorization
                && grant.revision.get() == revision
                && grant.instance_id == record.instance_id
                && grant.revoked.is_none()
                && match &grant.target {
                    prismlab_domain::ExecutionTarget::NewRun => {
                        grant.used_by.as_ref() == Some(&record.id)
                    }
                    prismlab_domain::ExecutionTarget::ExistingRun(target) => target == &record.id,
                }
        });
        if !approved {
            return Ok(None);
        }
        self.database.run_authorization_evidence(
            task.as_str(),
            run,
            revision,
            authorization,
            record.instance_id.as_str(),
        )
    }
}

fn validate_limit(limit: u16) -> Result<(), ApplicationError> {
    if !(1..=256).contains(&limit) {
        return Err(ApplicationError::InvalidInput);
    }
    Ok(())
}
