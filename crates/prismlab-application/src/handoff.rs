//! Host-certified Task ownership transitions. The whole frozen task set is
//! checked and transferred in one application transaction.
use crate::{
    Application, ApplicationError as E, Command, CommandRequest, CommandResult, Policy, Role,
    records,
};
use prismlab_domain::{RunId, TaskId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffTask {
    pub task_id: String,
    pub version: u64,
    pub transfer: bool,
}

impl<P: Policy> Application<P> {
    /// A false result includes startup intentions and input/write uncertainty,
    /// not merely the absence of a native Started fact.
    pub fn run_never_started(&self, task: &TaskId, run: &str) -> Result<bool, E> {
        self.database.run_never_started(task.as_str(), run)
    }

    /// Atomically withdraws one Run whose startup, delivery and input boundaries
    /// have not been crossed. The timestamp and authenticated principal are kept
    /// in the persisted command step together with its reason.
    pub fn withdraw_unstarted_run(
        &mut self,
        credential: &str,
        request: CommandRequest,
    ) -> Result<CommandResult, E> {
        let Command::WithdrawRun {
            run,
            command_id,
            at_ms,
            ..
        } = &request.command
        else {
            return Err(E::InvalidInput);
        };
        if request.expected_version.is_none()
            || command_id != &request.id
            || *at_ms > i64::MAX as u64
        {
            return Err(E::InvalidInput);
        }
        TaskId::new(request.id.clone())?;
        let run_id = RunId::new(run.clone())?;
        let principal = self.authenticate(credential)?;
        if !matches!(&principal.role, Role::User | Role::Coordinator { .. }) {
            return Err(E::Forbidden);
        }
        let tx = self.database.write()?;
        if let Some(result) = tx.existing_command(&request, &principal)? {
            return Ok(result);
        }
        let expected_version = request.expected_version.ok_or(E::InvalidInput)?;
        let mut view = tx.task(request.task_id.as_str())?;
        if view.version != expected_version {
            return Err(E::VersionConflict);
        }
        let target = view
            .task
            .runs()
            .iter()
            .find(|saved| saved.id == run_id)
            .ok_or(E::NotFound)?;
        if !target.is_live() || !tx.run_never_started(request.task_id.as_str(), run)? {
            return Err(E::InvalidTransition);
        }
        crate::validate_role(&principal, &view.task, &request.command)?;
        self.policy
            .authorize(
                &principal,
                crate::PolicyOperation::Command {
                    task: &view.task,
                    command: &request.command,
                },
            )
            .map_err(|_| E::PolicyDenied)?;
        records::apply(&mut view.task, &request.command, &principal)?;
        let version = tx.save_task(
            &view.task,
            view.version,
            Some((&request.command, &principal)),
        )?;
        tx.retire_unstarted_run_outbox(request.task_id.as_str(), run, *at_ms)?;
        let result = CommandResult {
            version,
            fact: None,
            outbox_ids: vec![],
        };
        tx.reserve_command(&request, &principal)?;
        tx.finish_command(&request, &principal, &result)?;
        tx.commit()?;
        Ok(result)
    }

    pub fn handoff_tasks(
        &mut self,
        credential: &str,
        command: &str,
        tasks: &[HandoffTask],
        coordinator: Option<String>,
    ) -> Result<(), E> {
        self.handoff_tasks_inner(credential, command, tasks, coordinator, false)
    }

    /// Unstarted work transfers through the original withdrawal transition;
    /// work with execution history only changes its coordinator binding.
    pub fn seamless_handoff_tasks(
        &mut self,
        credential: &str,
        command: &str,
        tasks: &[HandoffTask],
        coordinator: Option<String>,
    ) -> Result<(), E> {
        self.handoff_tasks_inner(credential, command, tasks, coordinator, true)
    }

    fn handoff_tasks_inner(
        &mut self,
        credential: &str,
        command: &str,
        tasks: &[HandoffTask],
        coordinator: Option<String>,
        seamless: bool,
    ) -> Result<(), E> {
        TaskId::new(command)?;
        let actor = self.authenticate(credential)?;
        if actor.role != Role::User {
            return Err(E::Forbidden);
        }
        let canonical = crate::sqlite::encode(&(
            if seamless {
                "seamless_coordinator_handoff"
            } else {
                "coordinator_handoff"
            },
            tasks,
            &coordinator,
            &actor,
        ))?;
        let tx = self.database.write()?;
        if tx
            .customization_replay::<bool>(command, &canonical)?
            .is_some()
        {
            return Ok(());
        }
        let ids = tx.handoff_task_ids()?;
        if ids != tasks.iter().map(|t| t.task_id.clone()).collect::<Vec<_>>() {
            return Err(E::VersionConflict);
        }
        for (index, expected) in tasks.iter().enumerate() {
            let mut view = tx.task(&expected.task_id)?;
            if view.version != expected.version {
                return Err(E::VersionConflict);
            }
            let operation = if expected.transfer {
                for run in view.task.runs() {
                    if !tx.run_never_started(&expected.task_id, run.id.as_str())? {
                        return Err(E::InvalidTransition);
                    }
                }
                Command::Handoff {
                    command_id: command.into(),
                    coordinator: coordinator.clone(),
                    reason: "主控已切换；未开始的派发已转交，后续执行沿用任务授权入口。".into(),
                }
            } else if seamless
                && view.task.coordinator().map(|id| id.as_str()) != coordinator.as_deref()
            {
                Command::RebindCoordinator {
                    command_id: command.into(),
                    coordinator: coordinator.clone(),
                    reason: "主控已切换；既有运行、结果与任务状态保持。".into(),
                }
            } else {
                continue;
            };
            self.policy
                .authorize(
                    &actor,
                    crate::PolicyOperation::Command {
                        task: &view.task,
                        command: &operation,
                    },
                )
                .map_err(|_| E::PolicyDenied)?;
            records::apply(&mut view.task, &operation, &actor)?;
            let request = CommandRequest {
                id: format!("{command}-task-{index}"),
                task_id: TaskId::new(&expected.task_id)?,
                expected_version: Some(expected.version),
                command: operation,
            };
            let version =
                tx.save_task(&view.task, view.version, Some((&request.command, &actor)))?;
            tx.reserve_command(&request, &actor)?;
            tx.finish_command(
                &request,
                &actor,
                &CommandResult {
                    version,
                    fact: None,
                    outbox_ids: vec![],
                },
            )?;
        }
        tx.customization_finish(command, &canonical, &true)?;
        tx.commit()
    }
}
