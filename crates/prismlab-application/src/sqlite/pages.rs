use prismlab_domain::{RunId, TaskId};
use rusqlite::{OptionalExtension, params};

use super::{Database, load, load_inbox};
use crate::{
    ApplicationError, AuditPage, AuditRecord, Command, CommandResult, PendingFactPage, Principal,
    Role, RunAuthorizationEvidence, TaskPage, TaskView,
};

impl Database {
    pub(crate) fn pending_fact_page(
        &self,
        after: Option<&str>,
        limit: u16,
    ) -> Result<PendingFactPage, ApplicationError> {
        let transaction = self.connection.unchecked_transaction()?;
        let mut statement = transaction
            .prepare("SELECT id FROM inbox WHERE state='pending' AND id>?1 ORDER BY id LIMIT ?2")?;
        let ids = statement
            .query_map(params![after.unwrap_or(""), u32::from(limit) + 1], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let more = ids.len() > usize::from(limit);
        let items = ids
            .into_iter()
            .take(usize::from(limit))
            .map(|id| load_inbox(&transaction, &id))
            .collect::<Result<Vec<_>, _>>()?;
        let next_after = if more {
            items.last().map(|item| item.id.clone())
        } else {
            None
        };
        drop(statement);
        transaction.commit()?;
        Ok(PendingFactPage { items, next_after })
    }
    pub(crate) fn task_page(
        &self,
        after: Option<&str>,
        limit: u16,
    ) -> Result<TaskPage, ApplicationError> {
        let transaction = self.connection.unchecked_transaction()?;
        let mut statement =
            transaction.prepare("SELECT id FROM tasks WHERE id>?1 ORDER BY id LIMIT ?2")?;
        let ids = statement
            .query_map(params![after.unwrap_or(""), u32::from(limit) + 1], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let more = ids.len() > usize::from(limit);
        let items = ids
            .into_iter()
            .take(usize::from(limit))
            .map(|id| load(&transaction, &self.project, &id))
            .collect::<Result<Vec<_>, _>>()?;
        let next_after = if more {
            items.last().map(|item| item.task.id().as_str().into())
        } else {
            None
        };
        drop(statement);
        transaction.commit()?;
        Ok(TaskPage { items, next_after })
    }

    pub(crate) fn tasks_for_runs(&self, runs: &[RunId]) -> Result<Vec<TaskView>, ApplicationError> {
        let runs = serde_json::to_string(&runs.iter().map(RunId::as_str).collect::<Vec<_>>())
            .map_err(|_| ApplicationError::Storage)?;
        let transaction = self.connection.unchecked_transaction()?;
        // The journal lookup only narrows candidates. `load` remains the
        // authority for domain facts, Project binding and projection checks.
        let mut statement = transaction.prepare(
            "SELECT DISTINCT task_id FROM task_steps WHERE json_extract(operation,'$.Dispatch.run') \
             IN (SELECT value FROM json_each(?1)) ORDER BY task_id",
        )?;
        let ids = statement
            .query_map([runs], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let views = ids
            .into_iter()
            .map(|id| load(&transaction, &self.project, &id))
            .collect::<Result<Vec<_>, _>>()?;
        drop(statement);
        transaction.commit()?;
        Ok(views)
    }

    pub(crate) fn audit_page(
        &self,
        task_id: &TaskId,
        after: Option<u64>,
        limit: u16,
    ) -> Result<AuditPage, ApplicationError> {
        let transaction = self.connection.unchecked_transaction()?;
        let exists: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1)",
            [task_id.as_str()],
            |row| row.get(0),
        )?;
        if !exists {
            return Err(ApplicationError::NotFound);
        }
        let mut statement = transaction.prepare(
            "SELECT seq,command_id,operation,version FROM audit WHERE task_id=?1 AND seq>?2 ORDER BY seq LIMIT ?3",
        )?;
        let mut items = statement
            .query_map(
                params![task_id.as_str(), after.unwrap_or(0), u32::from(limit) + 1],
                |row| {
                    Ok(AuditRecord {
                        sequence: row.get(0)?,
                        command_id: row.get(1)?,
                        operation: row.get(2)?,
                        version: row.get(3)?,
                    })
                },
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let more = items.len() > usize::from(limit);
        items.truncate(usize::from(limit));
        let next_after = if more {
            items.last().map(|item| item.sequence)
        } else {
            None
        };
        drop(statement);
        transaction.commit()?;
        Ok(AuditPage { items, next_after })
    }

    pub(crate) fn task_audit_command(
        &self,
        task_id: &TaskId,
        command_id: &str,
    ) -> Result<AuditRecord, ApplicationError> {
        self.connection
            .query_row(
                "SELECT seq,command_id,operation,version FROM audit WHERE task_id=?1 AND command_id=?2",
                params![task_id.as_str(), command_id],
                |row| {
                    Ok(AuditRecord {
                        sequence: row.get(0)?,
                        command_id: row.get(1)?,
                        operation: row.get(2)?,
                        version: row.get(3)?,
                    })
                },
            )
            .optional()?
            .ok_or(ApplicationError::NotFound)
    }

    pub(crate) fn run_authorization_evidence(
        &self,
        task: &str,
        run: &str,
        revision: u32,
        authorization: &str,
        instance: &str,
    ) -> Result<Option<RunAuthorizationEvidence>, ApplicationError> {
        let mut statement = self.connection.prepare(
            "SELECT id,request,result FROM commands WHERE task_id=?1 AND json_extract(request,'$[2].Authorize.authorization')=?2 AND json_extract(request,'$[2].Authorize.revision')=?3 ORDER BY id",
        )?;
        let mut rows = statement.query(params![task, authorization, revision])?;
        let mut evidence = None;
        while let Some(row) = rows.next()? {
            let (owner, _, command, principal): (String, Option<u64>, Command, Principal) =
                super::decode(&row.get::<_, String>(1)?)?;
            let _: CommandResult = super::decode(&row.get::<_, String>(2)?)?;
            let Command::Authorize {
                authorization: grant,
                revision: version,
                instance: member,
                target,
            } = command
            else {
                return Err(ApplicationError::CorruptStore);
            };
            if owner != task
                || principal.project != self.project.as_str()
                || grant != authorization
                || version != revision
                || member != instance
                || !matches!(principal.role, Role::User | Role::Coordinator { .. })
                || matches!(target, crate::Target::ExistingRun(ref target) if target != run)
                || evidence.is_some()
            {
                return Err(ApplicationError::CorruptStore);
            }
            evidence = Some(RunAuthorizationEvidence {
                command_id: row.get(0)?,
                actor: principal.role,
            });
        }
        Ok(evidence)
    }
}
