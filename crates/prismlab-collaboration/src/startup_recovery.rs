//! Retain startup process ownership and admission until bounded native cleanup
//! confirms closure, or the user reconciles that exact attempt.

use crate::{CollaborationError as E, admission_pool::AdmissionPermit, *};
use prismlab_application::{Exit, FactKind, SessionCommand};
use prismlab_host::StartupClosureId;
use std::time::Duration;

pub(crate) struct UnconfirmedStartup {
    pub(crate) attempt_id: String,
    pub(crate) instance_id: String,
    pub(crate) worker: Option<WorkerAssignment>,
    pub(crate) closure_id: StartupClosureId,
    pub(crate) complete: bool,
    resumed: bool,
    permit: AdmissionPermit,
}

impl ProjectController {
    pub(crate) fn retain_unconfirmed_startup(
        &mut self,
        context: &ChannelContext,
        worker: Option<&WorkerAssignment>,
        mut permit: AdmissionPermit,
        closure_id: StartupClosureId,
    ) -> Result<(), E> {
        permit.retain_until_confirmation();
        self.unconfirmed_startups.insert(
            context.session_id.clone(),
            UnconfirmedStartup {
                attempt_id: context.attempt_id.clone(),
                instance_id: context.instance.instance_id.clone(),
                worker: worker.cloned(),
                closure_id,
                complete: false,
                resumed: context.resume_native.is_some(),
                permit,
            },
        );
        self.session_command(format!("{}-startup-unconfirmed",context.attempt_id),&context.session_id,SessionCommand::MarkInterrupted {
            attempt:context.attempt_id.clone(),reason:"Native startup failed after creating an owned process; bounded cleanup has not confirmed closure. No Lab task input was sent.".into(),
        },false)?;
        self.conversation.decide(
            &format!("{}-startup-unconfirmed", context.attempt_id),
            None,
            &(&context.session_id, &context.attempt_id),
            |state| {
                state.session_startup_failures.insert(
                    context.session_id.clone(),
                    SessionStartupFailure {
                        attempt_id: context.attempt_id.clone(),
                        code: "native_startup_closure_unconfirmed".into(),
                        error: None,
                    },
                );
                if worker.is_none() {
                    let coordinator = state.coordinator.as_mut().ok_or(E::InvalidTransition)?;
                    if coordinator.instance_id != context.instance.instance_id
                        || coordinator
                            .session_id
                            .as_ref()
                            .is_some_and(|id| id != &context.session_id)
                    {
                        return Err(E::InvalidTransition);
                    }
                    coordinator.session_id = Some(context.session_id.clone());
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    /// Native cleanup proceeds while paused too: it sends no model input.
    /// Missing ownership or an incomplete report retains both slot and recovery.
    pub(crate) fn advance_unconfirmed_startups(&mut self) -> Result<(), E> {
        let sessions = self
            .unconfirmed_startups
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        for session in sessions {
            let pending = self
                .unconfirmed_startups
                .get(&session)
                .ok_or(E::CorruptStore)?;
            if !pending.complete {
                let report = match self
                    .factory
                    .reconcile_startup_closure(pending.closure_id, Duration::from_millis(5))
                {
                    Ok(report) => report,
                    Err(_) => continue,
                };
                if report.closure_id != pending.closure_id
                    || !report.complete
                    || report.termination_error.is_some()
                    || report.wait_error.is_some()
                {
                    continue;
                }
                self.unconfirmed_startups
                    .get_mut(&session)
                    .ok_or(E::CorruptStore)?
                    .complete = true;
            }
            let pending = self
                .unconfirmed_startups
                .get(&session)
                .ok_or(E::CorruptStore)?;
            let attempt = pending.attempt_id.clone();
            let instance = pending.instance_id.clone();
            let worker = pending.worker.clone();
            let resumed = pending.resumed;
            let record = self.application.session(&session).map_err(app_error)?;
            if record.current_attempt().id == attempt {
                self.session_command(format!("{attempt}-startup-closed"),&session,SessionCommand::CloseAttempt {
                    attempt:attempt.clone(),evidence:"The original retained startup process owner confirmed complete bounded closure, with no termination/wait error. No Lab task input was sent.".into(),
                },false)?;
                self.conversation.decide(
                    &format!("{attempt}-startup-closed"),
                    None,
                    &session,
                    |state| {
                        state.worker_resumes.remove(&session);
                        if worker.is_some() && !resumed {
                            state.session_startup_failures.remove(&session);
                        } else {
                            state.session_startup_failures.insert(
                                session.clone(),
                                SessionStartupFailure {
                                    attempt_id: attempt.clone(),
                                    code: if resumed {
                                        "native_resume_startup_closed"
                                    } else {
                                        "native_startup_closed"
                                    }
                                    .into(),
                                    error: None,
                                },
                            );
                        }
                        Ok(())
                    },
                )?;
                if let Some(worker) = &worker {
                    self.record_worker_fact(worker,&format!("{attempt}-startup-closed-exit"),if resumed {FactKind::Observation {category:"native_resume_startup_failed".into(),detail:"恢复阶段的失败进程已确认关闭；本次没有任务输入，原 Run 与登记会话保留待恢复。".into()}} else {FactKind::Exited(Exit::Failed)})?;
                    self.recent_failures.note(&instance, "启动失败");
                    self.notify_run_coordinator(format!("{attempt}-startup-closed-note"),worker,format!(
                        "执行者 {instance} 的启动失败后，原受管理进程已确认关闭（task_id={}，run_id={}，session_id={session}）；本次未投递任务输入。{}",worker.task_id,worker.run_id,if resumed {"原 Run 与登记会话保留，请按恢复入口处理。"} else {"Run 已按失败结束，处理原因后按当前控制模式继续同一任务。"}
                    ))?;
                } else {
                    self.conversation.append(ChatMessage {
                        id:format!("{attempt}-startup-closed-note"),sequence:0,author:MessageAuthor::Lab,instance_id:Some(instance),task_id:None,run_id:None,kind:MessageKind::Status,
                        text:"原生启动失败后的受管理进程已确认关闭；输入保留，可按恢复入口重新启动同一主控实例。".into(),delivery:MessageDelivery::Processed,turn_id:None,recipient:None,source_outbox:None,target_run:None,
                    })?;
                }
            }
            if let Some(pending) = self.unconfirmed_startups.remove(&session) {
                pending.permit.confirm_closed();
            }
        }
        Ok(())
    }

    pub(crate) fn confirm_startup_closed(&mut self, session: &str, attempt: &str) {
        if self
            .unconfirmed_startups
            .get(session)
            .is_some_and(|pending| pending.attempt_id == attempt)
            && let Some(pending) = self.unconfirmed_startups.remove(session)
        {
            pending.permit.confirm_closed();
        }
    }
}
