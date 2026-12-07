use super::*;
use crate::{
    DependencyAcceptance, ExecutionSnapshot, PlanView, RunBudgetGrant, RunCustomization,
    RunTurnAdmission, RunTurnAdmissionResolution, TaskCustomization,
};

pub(super) const CUSTOMIZATION_SCHEMA: &str = "
CREATE TABLE plans(id TEXT PRIMARY KEY,record TEXT NOT NULL);
CREATE TABLE customization_commands(id TEXT PRIMARY KEY,request TEXT NOT NULL,result TEXT NOT NULL);
CREATE TABLE task_customizations(task_id TEXT PRIMARY KEY REFERENCES tasks(id),record TEXT NOT NULL);
CREATE TABLE execution_grants(task_id TEXT NOT NULL REFERENCES tasks(id),authorization TEXT NOT NULL,record TEXT NOT NULL,PRIMARY KEY(task_id,authorization));
CREATE TABLE run_execution(task_id TEXT NOT NULL REFERENCES tasks(id),run_id TEXT NOT NULL,record TEXT NOT NULL,PRIMARY KEY(task_id,run_id));
CREATE TABLE run_turn_admissions(turn_id TEXT PRIMARY KEY,task_id TEXT NOT NULL REFERENCES tasks(id),run_id TEXT NOT NULL);
CREATE INDEX run_turn_counts ON run_turn_admissions(task_id,run_id);
CREATE TABLE run_budget_grants(seq INTEGER PRIMARY KEY AUTOINCREMENT,task_id TEXT NOT NULL REFERENCES tasks(id),run_id TEXT NOT NULL,command_id TEXT NOT NULL UNIQUE,record TEXT NOT NULL);
";

pub(super) const RUN_ADMISSION_SCHEMA: &str = "
ALTER TABLE run_turn_admissions ADD COLUMN pending_conversation INTEGER NOT NULL DEFAULT 0 CHECK(pending_conversation IN (0,1));
ALTER TABLE run_turn_admissions ADD COLUMN conversation_store_id TEXT CHECK(pending_conversation=0 OR conversation_store_id IS NOT NULL);
CREATE INDEX pending_run_turn_admissions ON run_turn_admissions(turn_id) WHERE pending_conversation=1;
";

fn plan(connection: &Connection, id: &str) -> Result<PlanView, ApplicationError> {
    let value: String = connection
        .query_row("SELECT record FROM plans WHERE id=?1", [id], |r| r.get(0))
        .optional()?
        .ok_or(ApplicationError::NotFound)?;
    decode(&value)
}
fn task_customization(
    connection: &Connection,
    project: &ProjectId,
    task: &str,
) -> Result<Option<TaskCustomization>, ApplicationError> {
    let value: Option<String> = connection
        .query_row(
            "SELECT record FROM task_customizations WHERE task_id=?1",
            [task],
            |r| r.get(0),
        )
        .optional()?;
    value
        .map(|text| {
            let mut config: TaskCustomization = decode(&text)?;
            for dep in &mut config.dependencies {
                if dep.title.is_empty() {
                    dep.title = plan(connection, &config.plan_id)?
                        .definition
                        .steps
                        .into_iter()
                        .find(|step| step.step_id == dep.step_id)
                        .ok_or(ApplicationError::CorruptStore)?
                        .title;
                }
                let current = load(connection, project, &dep.task_id)?.task;
                dep.current_revision = current.current_revision().number.get();
                dep.acceptance_id = current.current_acceptance().map(|a| a.id.as_str().into());
                dep.satisfied = dep.acceptance_id.is_some();
            }
            Ok(config)
        })
        .transpose()
}
fn dependencies(
    connection: &Connection,
    project: &ProjectId,
    task: &str,
) -> Result<Vec<DependencyAcceptance>, ApplicationError> {
    let Some(config) = task_customization(connection, project, task)? else {
        return Ok(vec![]);
    };
    config
        .dependencies
        .into_iter()
        .map(|dep| {
            Ok(DependencyAcceptance {
                task_id: dep.task_id,
                revision: dep.current_revision,
                acceptance_id: dep
                    .acceptance_id
                    .ok_or(ApplicationError::DependencyUnsatisfied)?,
            })
        })
        .collect()
}
fn execution_grant(
    connection: &Connection,
    task: &str,
    authorization: &str,
) -> Result<Option<ExecutionSnapshot>, ApplicationError> {
    let text: Option<String> = connection
        .query_row(
            "SELECT record FROM execution_grants WHERE task_id=?1 AND authorization=?2",
            params![task, authorization],
            |r| r.get(0),
        )
        .optional()?;
    text.map(|s| decode(&s)).transpose()
}
fn run_customization(
    connection: &Connection,
    project: &ProjectId,
    task: &str,
    run: &str,
) -> Result<RunCustomization, ApplicationError> {
    let value: Option<String> = connection
        .query_row(
            "SELECT record FROM run_execution WHERE task_id=?1 AND run_id=?2",
            params![task, run],
            |r| r.get(0),
        )
        .optional()?;
    let snapshot: Option<ExecutionSnapshot> = value.map(|s| decode(&s)).transpose()?;
    let selection = super::execution_policy::run_dispatch_selection(connection, task, run)?;
    let mut statement = connection.prepare(
        "SELECT record FROM run_budget_grants WHERE task_id=?1 AND run_id=?2 ORDER BY seq",
    )?;
    let grants = statement
        .query_map(params![task, run], |r| r.get::<_, String>(0))?
        .map(|row| decode::<RunBudgetGrant>(&row?))
        .collect::<Result<Vec<_>, _>>()?;
    let admitted: u32 = connection.query_row(
        "SELECT count(*) FROM run_turn_admissions WHERE task_id=?1 AND run_id=?2",
        params![task, run],
        |r| r.get(0),
    )?;
    let limit = grants
        .last()
        .map(|g| g.new_limit)
        .or_else(|| {
            selection
                .as_ref()
                .and_then(|grant| grant.approval.selection.per_run_max_turns)
        })
        .or_else(|| snapshot.as_ref().and_then(|s| s.per_run_max_turns));
    let changed = match &snapshot {
        None => false,
        Some(snapshot) => match dependencies(connection, project, task) {
            Ok(current) => current != snapshot.dependencies,
            Err(ApplicationError::DependencyUnsatisfied) => true,
            Err(error) => return Err(error),
        },
    };
    Ok(RunCustomization {
        execution_snapshot: snapshot,
        dependency_premise_changed: changed,
        admitted_turns: admitted,
        authorized_turn_limit: limit,
        turn_budget_exhausted: limit.is_some_and(|n| admitted >= n),
        budget_grants: grants,
    })
}

impl Database {
    pub(crate) fn plan_command_result(
        &self,
        id: &str,
        canonical: &str,
    ) -> Result<Option<PlanView>, ApplicationError> {
        let row = self
            .connection
            .query_row(
                "SELECT request,result FROM customization_commands WHERE id=?1",
                [id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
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
    pub(crate) fn plans(&self) -> Result<Vec<PlanView>, ApplicationError> {
        let mut query = self
            .connection
            .prepare("SELECT record FROM plans ORDER BY id")?;
        query
            .query_map([], |r| r.get::<_, String>(0))?
            .map(|row| decode(&row?))
            .collect()
    }
    pub(crate) fn plan(&self, id: &str) -> Result<PlanView, ApplicationError> {
        plan(&self.connection, id)
    }
    pub(crate) fn task_customization(
        &self,
        task: &str,
    ) -> Result<Option<TaskCustomization>, ApplicationError> {
        task_customization(&self.connection, &self.project, task)
    }
    pub(crate) fn run_customization(
        &self,
        task: &str,
        run: &str,
    ) -> Result<RunCustomization, ApplicationError> {
        run_customization(&self.connection, &self.project, task, run)
    }
    pub(crate) fn execution_grant(
        &self,
        task: &str,
        authorization: &str,
    ) -> Result<Option<ExecutionSnapshot>, ApplicationError> {
        execution_grant(&self.connection, task, authorization)
    }
    pub(crate) fn check_work_dependencies(&self, task: &str) -> Result<(), ApplicationError> {
        dependencies(&self.connection, &self.project, task).map(|_| ())
    }

    pub(crate) fn pending_run_turn_admissions(
        &self,
    ) -> Result<Vec<RunTurnAdmission>, ApplicationError> {
        let mut query = self.connection.prepare(
            "SELECT task_id,run_id,turn_id,conversation_store_id FROM run_turn_admissions WHERE pending_conversation=1 ORDER BY turn_id",
        )?;
        Ok(query
            .query_map([], |row| {
                Ok(RunTurnAdmission {
                    task_id: row.get(0)?,
                    run_id: row.get(1)?,
                    turn_id: row.get(2)?,
                    conversation_store_id: row.get(3)?,
                })
            })?
            .collect::<Result<_, _>>()?)
    }
}
impl StoreTransaction<'_> {
    pub(crate) fn customization_replay<T: DeserializeOwned>(
        &self,
        id: &str,
        canonical: &str,
    ) -> Result<Option<T>, ApplicationError> {
        let row = self
            .inner
            .query_row(
                "SELECT request,result FROM customization_commands WHERE id=?1",
                [id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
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
    pub(crate) fn customization_finish<T: Serialize>(
        &self,
        id: &str,
        canonical: &str,
        result: &T,
    ) -> Result<(), ApplicationError> {
        self.inner.execute(
            "INSERT INTO customization_commands(id,request,result) VALUES(?1,?2,?3)",
            params![id, canonical, encode(result)?],
        )?;
        Ok(())
    }
    pub(crate) fn has_plan(&self, id: &str) -> Result<bool, ApplicationError> {
        Ok(self.inner.query_row(
            "SELECT EXISTS(SELECT 1 FROM plans WHERE id=?1)",
            [id],
            |r| r.get(0),
        )?)
    }
    pub(crate) fn plan(&self, id: &str) -> Result<PlanView, ApplicationError> {
        plan(&self.inner, id)
    }
    pub(crate) fn save_plan(&self, plan: &PlanView) -> Result<(), ApplicationError> {
        self.inner.execute("INSERT INTO plans(id,record) VALUES(?1,?2) ON CONFLICT(id) DO UPDATE SET record=excluded.record",params![plan.plan_id,encode(plan)?])?;
        Ok(())
    }
    pub(crate) fn save_customization(
        &self,
        task: &str,
        config: &TaskCustomization,
    ) -> Result<(), ApplicationError> {
        self.inner.execute(
            "INSERT INTO task_customizations(task_id,record) VALUES(?1,?2)",
            params![task, encode(config)?],
        )?;
        Ok(())
    }
    pub(crate) fn task_customization(
        &self,
        task: &str,
    ) -> Result<Option<TaskCustomization>, ApplicationError> {
        task_customization(&self.inner, self.project, task)
    }
    pub(crate) fn dependency_acceptances(
        &self,
        task: &str,
    ) -> Result<Vec<DependencyAcceptance>, ApplicationError> {
        dependencies(&self.inner, self.project, task)
    }
    pub(crate) fn execution_grant(
        &self,
        task: &str,
        authorization: &str,
    ) -> Result<Option<ExecutionSnapshot>, ApplicationError> {
        execution_grant(&self.inner, task, authorization)
    }
    pub(crate) fn save_execution_grant(
        &self,
        task: &str,
        authorization: &str,
        snapshot: &ExecutionSnapshot,
    ) -> Result<(), ApplicationError> {
        self.inner.execute(
            "INSERT INTO execution_grants(task_id,authorization,record) VALUES(?1,?2,?3)",
            params![task, authorization, encode(snapshot)?],
        )?;
        Ok(())
    }
    pub(crate) fn bind_execution(
        &self,
        task: &str,
        run: &str,
        snapshot: &ExecutionSnapshot,
    ) -> Result<(), ApplicationError> {
        self.inner.execute(
            "INSERT INTO run_execution(task_id,run_id,record) VALUES(?1,?2,?3)",
            params![task, run, encode(snapshot)?],
        )?;
        Ok(())
    }
    pub(crate) fn run_customization(
        &self,
        task: &str,
        run: &str,
    ) -> Result<RunCustomization, ApplicationError> {
        run_customization(&self.inner, self.project, task, run)
    }
    pub(crate) fn save_budget_grant(
        &self,
        task: &str,
        run: &str,
        grant: &RunBudgetGrant,
    ) -> Result<(), ApplicationError> {
        self.inner.execute(
            "INSERT INTO run_budget_grants(task_id,run_id,command_id,record) VALUES(?1,?2,?3,?4)",
            params![task, run, grant.command_id, encode(grant)?],
        )?;
        Ok(())
    }
    pub(crate) fn admit_run_turn(
        &self,
        task: &str,
        run: &str,
        turn: &str,
        conversation_store_id: Option<&str>,
    ) -> Result<(), ApplicationError> {
        let previous: Option<(String, String, Option<String>)> = self
            .inner
            .query_row(
                "SELECT task_id,run_id,conversation_store_id FROM run_turn_admissions WHERE turn_id=?1",
                [turn],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((previous_task, previous_run, source)) = previous {
            if previous_task != task || previous_run != run {
                return Err(ApplicationError::IdempotencyConflict);
            }
            if let (Some(source), Some(requested)) = (source, conversation_store_id)
                && source != requested
            {
                return Err(ApplicationError::IdempotencyConflict);
            }
            if conversation_store_id.is_none() {
                // The original public API finalizes immediately, including a
                // matching input first reserved through the pending API.
                self.inner.execute(
                    "UPDATE run_turn_admissions SET pending_conversation=0 WHERE turn_id=?1 AND pending_conversation=1",
                    [turn],
                )?;
            }
            return Ok(());
        }
        let view = self.task(task)?;
        let record = view
            .task
            .runs()
            .iter()
            .find(|r| r.id.as_str() == run)
            .ok_or(ApplicationError::NotFound)?;
        // Ordinary follow-up inputs retain a Started Run's original premise.
        // New revision inputs have their own authorization and outbox write gate.
        if !record.started {
            self.dependency_acceptances(task)?;
        }
        if self.run_customization(task, run)?.turn_budget_exhausted {
            return Err(ApplicationError::BudgetExhausted);
        }
        self.inner.execute(
            "INSERT INTO run_turn_admissions(turn_id,task_id,run_id,pending_conversation,conversation_store_id) VALUES(?1,?2,?3,?4,?5)",
            params![turn, task, run, conversation_store_id.is_some(), conversation_store_id],
        )?;
        Ok(())
    }

    pub(crate) fn resolve_run_turn_admission(
        &self,
        admission: &RunTurnAdmission,
        resolution: RunTurnAdmissionResolution,
    ) -> Result<(), ApplicationError> {
        let previous: Option<(String, String, Option<String>)> = self
            .inner
            .query_row(
                "SELECT task_id,run_id,conversation_store_id FROM run_turn_admissions WHERE turn_id=?1",
                [&admission.turn_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        if let Some((task, run, source)) = previous {
            if task != admission.task_id
                || run != admission.run_id
                || source.is_some_and(|id| id != admission.conversation_store_id)
            {
                return Err(ApplicationError::IdempotencyConflict);
            }
            let sql = match resolution {
                RunTurnAdmissionResolution::ConversationRecorded => {
                    "UPDATE run_turn_admissions SET pending_conversation=0 WHERE turn_id=?1 AND pending_conversation=1 AND conversation_store_id=?2"
                }
                RunTurnAdmissionResolution::ConversationAbsent => {
                    "DELETE FROM run_turn_admissions WHERE turn_id=?1 AND pending_conversation=1 AND conversation_store_id=?2"
                }
            };
            self.inner.execute(
                sql,
                params![admission.turn_id, admission.conversation_store_id],
            )?;
        }
        Ok(())
    }
}
