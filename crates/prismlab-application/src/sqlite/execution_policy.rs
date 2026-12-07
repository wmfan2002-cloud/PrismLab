use super::*;
use crate::{
    DispatchRule, DispatchRuleRef, DispatchSelectionGrant, RunSideEffectCheck, RunSideEffectInput,
    TaskExecutionPolicy, TaskExecutionPolicyView,
};

pub(super) const EXECUTION_POLICY_SCHEMA: &str = "
CREATE TABLE dispatch_rule_versions(rule_id TEXT NOT NULL,version INTEGER NOT NULL CHECK(version>0),record TEXT NOT NULL,PRIMARY KEY(rule_id,version));
CREATE TABLE task_execution_policies(task_id TEXT NOT NULL REFERENCES tasks(id),version INTEGER NOT NULL CHECK(version>0),record TEXT NOT NULL,PRIMARY KEY(task_id,version));
CREATE TABLE execution_policy_commands(id TEXT PRIMARY KEY,request TEXT NOT NULL,result TEXT NOT NULL);
CREATE TABLE dispatch_selection_grants(task_id TEXT NOT NULL REFERENCES tasks(id),authorization TEXT NOT NULL,record TEXT NOT NULL,PRIMARY KEY(task_id,authorization));
CREATE TABLE run_dispatch_selections(task_id TEXT NOT NULL REFERENCES tasks(id),run_id TEXT NOT NULL,authorization TEXT NOT NULL,PRIMARY KEY(task_id,run_id),FOREIGN KEY(task_id,authorization) REFERENCES dispatch_selection_grants(task_id,authorization));
CREATE TABLE run_side_effect_checks(seq INTEGER PRIMARY KEY AUTOINCREMENT,id TEXT NOT NULL UNIQUE,task_id TEXT NOT NULL REFERENCES tasks(id),run_id TEXT NOT NULL,record TEXT NOT NULL);
CREATE INDEX run_side_effect_history ON run_side_effect_checks(task_id,run_id,seq);
";

fn dispatch_rule(
    connection: &Connection,
    reference: &DispatchRuleRef,
) -> Result<DispatchRule, ApplicationError> {
    let value: String = connection
        .query_row(
            "SELECT record FROM dispatch_rule_versions WHERE rule_id=?1 AND version=?2",
            params![
                reference.rule_id,
                crate::customization_version(&reference.version)?
            ],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(ApplicationError::NotFound)?;
    decode(&value)
}

fn task_execution_policy(
    connection: &Connection,
    task: &str,
) -> Result<Option<TaskExecutionPolicy>, ApplicationError> {
    let value: Option<String> = connection.query_row(
        "SELECT record FROM task_execution_policies WHERE task_id=?1 ORDER BY version DESC LIMIT 1",
        [task], |row| row.get(0),
    ).optional()?;
    value.map(|value| decode(&value)).transpose()
}

fn selection_grant(
    connection: &Connection,
    task: &str,
    authorization: &str,
) -> Result<Option<DispatchSelectionGrant>, ApplicationError> {
    let value: Option<String> = connection
        .query_row(
            "SELECT record FROM dispatch_selection_grants WHERE task_id=?1 AND authorization=?2",
            params![task, authorization],
            |row| row.get(0),
        )
        .optional()?;
    value.map(|value| decode(&value)).transpose()
}

pub(super) fn run_dispatch_selection(
    connection: &Connection,
    task: &str,
    run: &str,
) -> Result<Option<DispatchSelectionGrant>, ApplicationError> {
    let value: Option<String> = connection.query_row(
        "SELECT g.record FROM run_dispatch_selections r JOIN dispatch_selection_grants g ON g.task_id=r.task_id AND g.authorization=r.authorization WHERE r.task_id=?1 AND r.run_id=?2",
        params![task, run], |row| row.get(0),
    ).optional()?;
    value.map(|value| decode(&value)).transpose()
}

fn side_effect_checks(
    connection: &Connection,
    task: &str,
    run: &str,
) -> Result<Vec<RunSideEffectCheck>, ApplicationError> {
    let mut query = connection.prepare(
        "SELECT record FROM run_side_effect_checks WHERE task_id=?1 AND run_id=?2 ORDER BY seq",
    )?;
    query
        .query_map(params![task, run], |row| row.get::<_, String>(0))?
        .map(|row| decode(&row?))
        .collect()
}

impl Database {
    pub(crate) fn check_run_side_effect_check(
        &self,
        task: &str,
        check_id: &str,
    ) -> Result<(), ApplicationError> {
        let tx = StoreTransaction {
            inner: self.connection.unchecked_transaction()?,
            project: &self.project,
        };
        let view = tx.task(task)?;
        crate::execution_policy::validate_side_effect_check(&tx, &view.task, check_id)?;
        tx.commit()
    }
    pub(crate) fn dispatch_rules(&self) -> Result<Vec<DispatchRule>, ApplicationError> {
        let mut query = self.connection.prepare(
            "SELECT r.record FROM dispatch_rule_versions r JOIN (SELECT rule_id,max(version) AS version FROM dispatch_rule_versions GROUP BY rule_id) latest ON latest.rule_id=r.rule_id AND latest.version=r.version ORDER BY r.rule_id",
        )?;
        query
            .query_map([], |row| row.get::<_, String>(0))?
            .map(|row| decode(&row?))
            .collect()
    }

    pub(crate) fn dispatch_rule(
        &self,
        reference: &DispatchRuleRef,
    ) -> Result<DispatchRule, ApplicationError> {
        dispatch_rule(&self.connection, reference)
    }

    pub(crate) fn task_execution_policy_view(
        &self,
        task: &str,
    ) -> Result<TaskExecutionPolicyView, ApplicationError> {
        let tx = self.connection.unchecked_transaction()?;
        let task_record = load(&tx, &self.project, task)?;
        let policy = task_execution_policy(&tx, task)?;
        let used_retries = crate::execution_policy::retry_count(&task_record.task)?;
        let remaining_retries = policy
            .as_ref()
            .map_or(0, |p| p.authorized_retry_limit.saturating_sub(used_retries));
        tx.commit()?;
        Ok(TaskExecutionPolicyView {
            policy,
            used_retries,
            remaining_retries,
        })
    }

    pub(crate) fn dispatch_selection_grant(
        &self,
        task: &str,
        authorization: &str,
    ) -> Result<Option<DispatchSelectionGrant>, ApplicationError> {
        selection_grant(&self.connection, task, authorization)
    }

    pub(crate) fn run_dispatch_selection(
        &self,
        task: &str,
        run: &str,
    ) -> Result<Option<DispatchSelectionGrant>, ApplicationError> {
        run_dispatch_selection(&self.connection, task, run)
    }

    pub(crate) fn run_side_effect_checks(
        &self,
        task: &str,
        run: &str,
    ) -> Result<Vec<RunSideEffectCheck>, ApplicationError> {
        side_effect_checks(&self.connection, task, run)
    }
}

impl StoreTransaction<'_> {
    pub(crate) fn initial_task_execution_policy(
        &self,
        task: &str,
    ) -> Result<Option<TaskExecutionPolicy>, ApplicationError> {
        let record: Option<String> = self
            .inner
            .query_row(
                "SELECT record FROM task_execution_policies WHERE task_id=?1 AND version=1",
                [task],
                |row| row.get(0),
            )
            .optional()?;
        record.map(|record| decode(&record)).transpose()
    }
    pub(crate) fn execution_policy_replay<T: DeserializeOwned>(
        &self,
        id: &str,
        canonical: &str,
    ) -> Result<Option<T>, ApplicationError> {
        let row = self
            .inner
            .query_row(
                "SELECT request,result FROM execution_policy_commands WHERE id=?1",
                [id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        row.map(|(request, result)| {
            if request != canonical {
                return Err(ApplicationError::IdempotencyConflict);
            }
            decode(&result)
        })
        .transpose()
    }

    pub(crate) fn execution_policy_finish<T: Serialize>(
        &self,
        id: &str,
        canonical: &str,
        result: &T,
    ) -> Result<(), ApplicationError> {
        self.inner.execute(
            "INSERT INTO execution_policy_commands(id,request,result) VALUES(?1,?2,?3)",
            params![id, canonical, encode(result)?],
        )?;
        Ok(())
    }

    pub(crate) fn dispatch_rule_version(&self, rule: &str) -> Result<u64, ApplicationError> {
        self.inner
            .query_row(
                "SELECT coalesce(max(version),0) FROM dispatch_rule_versions WHERE rule_id=?1",
                [rule],
                |row| row.get(0),
            )
            .map_err(Into::into)
    }

    pub(crate) fn dispatch_rule(
        &self,
        reference: &DispatchRuleRef,
    ) -> Result<DispatchRule, ApplicationError> {
        dispatch_rule(&self.inner, reference)
    }

    pub(crate) fn save_dispatch_rule(&self, rule: &DispatchRule) -> Result<(), ApplicationError> {
        self.inner.execute(
            "INSERT INTO dispatch_rule_versions(rule_id,version,record) VALUES(?1,?2,?3)",
            params![
                rule.rule_id,
                crate::customization_version(&rule.version)?,
                encode(rule)?
            ],
        )?;
        Ok(())
    }

    pub(crate) fn task_execution_policy(
        &self,
        task: &str,
    ) -> Result<Option<TaskExecutionPolicy>, ApplicationError> {
        task_execution_policy(&self.inner, task)
    }

    pub(crate) fn save_task_execution_policy(
        &self,
        task: &str,
        policy: &TaskExecutionPolicy,
    ) -> Result<(), ApplicationError> {
        self.inner.execute(
            "INSERT INTO task_execution_policies(task_id,version,record) VALUES(?1,?2,?3)",
            params![
                task,
                crate::customization_version(&policy.version)?,
                encode(policy)?
            ],
        )?;
        Ok(())
    }

    pub(crate) fn dispatch_selection_grant(
        &self,
        task: &str,
        authorization: &str,
    ) -> Result<Option<DispatchSelectionGrant>, ApplicationError> {
        selection_grant(&self.inner, task, authorization)
    }

    pub(crate) fn save_dispatch_selection_grant(
        &self,
        task: &str,
        grant: &DispatchSelectionGrant,
    ) -> Result<(), ApplicationError> {
        self.inner.execute(
            "INSERT INTO dispatch_selection_grants(task_id,authorization,record) VALUES(?1,?2,?3)",
            params![task, grant.authorization_id, encode(grant)?],
        )?;
        Ok(())
    }

    pub(crate) fn bind_dispatch_selection(
        &self,
        task: &str,
        run: &str,
        authorization: &str,
    ) -> Result<(), ApplicationError> {
        self.inner.execute(
            "INSERT INTO run_dispatch_selections(task_id,run_id,authorization) VALUES(?1,?2,?3)",
            params![task, run, authorization],
        )?;
        Ok(())
    }

    pub(crate) fn dispatch_selection_has_run(
        &self,
        task: &str,
        authorization: &str,
    ) -> Result<bool, ApplicationError> {
        self.inner.query_row(
            "SELECT EXISTS(SELECT 1 FROM run_dispatch_selections WHERE task_id=?1 AND authorization=?2)",
            params![task, authorization], |row| row.get(0),
        ).map_err(Into::into)
    }

    pub(crate) fn latest_run_side_effect_check(
        &self,
        task: &str,
        run: &str,
    ) -> Result<Option<RunSideEffectCheck>, ApplicationError> {
        let value: Option<String> = self.inner.query_row(
            "SELECT record FROM run_side_effect_checks WHERE task_id=?1 AND run_id=?2 ORDER BY seq DESC LIMIT 1",
            params![task, run], |row| row.get(0),
        ).optional()?;
        value.map(|value| decode(&value)).transpose()
    }

    pub(crate) fn save_run_side_effect_check(
        &self,
        check: &RunSideEffectCheck,
    ) -> Result<(), ApplicationError> {
        let exists: bool = self.inner.query_row(
            "SELECT EXISTS(SELECT 1 FROM run_side_effect_checks WHERE id=?1)",
            [&check.check_id],
            |row| row.get(0),
        )?;
        if exists {
            return Err(ApplicationError::IdempotencyConflict);
        }
        self.inner.execute(
            "INSERT INTO run_side_effect_checks(id,task_id,run_id,record) VALUES(?1,?2,?3,?4)",
            params![check.check_id, check.task_id, check.run_id, encode(check)?],
        )?;
        Ok(())
    }

    pub(crate) fn run_unconfirmed_inputs(
        &self,
        task: &str,
        run: &str,
    ) -> Result<Vec<RunSideEffectInput>, ApplicationError> {
        let mut query = self.inner.prepare(
            "SELECT id,attempt,state FROM outbox WHERE task_id=?1 AND json_extract(message,'$.run')=?2 AND json_extract(message,'$.kind') IN ('Execute','AdoptRevision') AND state IN ('written','reconcile') ORDER BY id",
        )?;
        Ok(query
            .query_map(params![task, run], |row| {
                Ok(RunSideEffectInput {
                    message_id: row.get(0)?,
                    attempt: row.get(1)?,
                    state: row.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?)
    }

    /// A terminal Task fact does not close an owned native attempt or an active
    /// writer. Historical uncertain writes are assessed explicitly by the side
    /// effect check, bound to their exact unconfirmed attempts.
    pub(crate) fn ensure_run_execution_quiescent(
        &self,
        task: &str,
        run: &str,
    ) -> Result<(), ApplicationError> {
        let unresolved: bool = self.inner.query_row(
            "SELECT EXISTS(SELECT 1 FROM session_records s,json_each(s.record,'$.attempts') a WHERE json_extract(a.value,'$.run_binding.task')=?1 AND json_extract(a.value,'$.run_binding.run')=?2 AND json_extract(a.value,'$.state')!='Closed')
             OR EXISTS(SELECT 1 FROM run_turn_admissions WHERE task_id=?1 AND run_id=?2 AND pending_conversation=1)
             OR EXISTS(SELECT 1 FROM outbox WHERE task_id=?1 AND json_extract(message,'$.run')=?2 AND json_extract(message,'$.kind') IN ('Execute','AdoptRevision') AND state='writing')
             OR EXISTS(SELECT 1 FROM inbox WHERE task_id=?1 AND json_extract(fact,'$.run_id')=?2 AND state='pending' AND (json_extract(fact,'$.kind') IN ('Started','Delivery') OR json_type(fact,'$.kind.Exited') IS NOT NULL OR json_type(fact,'$.kind.Adoption') IS NOT NULL))",
            params![task, run], |row| row.get(0),
        )?;
        if unresolved {
            return Err(ApplicationError::SideEffectCheckRequired);
        }
        Ok(())
    }
}
