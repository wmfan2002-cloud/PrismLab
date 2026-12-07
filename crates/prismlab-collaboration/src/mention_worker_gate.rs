//! Actual native startup and input admission recheck the saved assignment.
//! Existing queued Runs do not acquire a member exception by being queued.

use super::*;
use prismlab_application::Role;

impl ConversationStore {
    pub(super) fn member_failure_question_id(
        &mut self,
        call: &str,
        source: &AssignmentSource,
    ) -> Result<String, E> {
        let key = encode(&(call, source.messages()))?;
        let state = self.state()?;
        if let Some(record) = self.connection.query_row(
            "SELECT record FROM member_assignment_sources WHERE kind='failure_question' AND id=?1",
            [&key], |row| row.get::<_, String>(0),
        ).optional()? {
            let id: String = decode(&record)?;
            if state.questions.get(&id).is_none_or(|question| question.answer.is_none() && question.closed_reason.is_none()) {
                return Ok(id);
            }
        }
        let legacy = format!("mention-choice-{call}");
        let id = if crate::valid_id(&legacy).is_ok() && !state.questions.contains_key(&legacy) {
            legacy
        } else {
            crate::fresh_id("mention-choice-")?
        };
        self.connection.execute(
            "INSERT INTO member_assignment_sources(kind,id,record) VALUES('failure_question',?1,?2) ON CONFLICT(kind,id) DO UPDATE SET record=excluded.record",
            params![key, encode(&id)?],
        )?;
        Ok(id)
    }
}

impl ProjectController {
    pub(crate) fn member_worker_for_input(
        &self,
        worker: &crate::WorkerAssignment,
    ) -> Result<crate::WorkerAssignment, E> {
        let mut worker = worker.clone();
        if let Some((revision, authorization, _)) = self.revision_authorization_for(&worker)? {
            worker.revision = revision;
            worker.authorization_id = authorization;
        }
        Ok(worker)
    }

    fn member_worker_source(
        &self,
        worker: &crate::WorkerAssignment,
    ) -> Result<AssignmentSource, E> {
        let view = self
            .application
            .task(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
            .map_err(crate::app_error)?;
        let run = view
            .task
            .runs()
            .iter()
            .find(|run| run.id.as_str() == worker.run_id)
            .ok_or(E::CorruptStore)?;
        if run.instance_id.as_str() != worker.instance_id {
            return Err(E::CorruptStore);
        }
        self.conversation
            .assignment_for_run(&worker.task_id, &worker.run_id, worker.revision)
    }

    fn member_worker_user_proof(
        &self,
        worker: &crate::WorkerAssignment,
    ) -> Result<Option<String>, E> {
        let task = TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?;
        let Some(evidence) = self
            .application
            .run_authorization_evidence(
                &task,
                &worker.run_id,
                worker.revision,
                &worker.authorization_id,
            )
            .map_err(crate::app_error)?
        else {
            return Ok(None);
        };
        if evidence.actor == Role::User {
            return Ok(Some(evidence.command_id));
        }
        let Role::Coordinator {
            instance: coordinator,
        } = evidence.actor
        else {
            return Ok(None);
        };
        for approval in self.state()?.approvals.values() {
            if approval.decision != Some(true)
                || !matches!(approval.kind.as_str(), "dispatch" | "revision")
                || approval.payload["automatic"] == true
                || approval.payload["coordinator"].as_str() != Some(coordinator.as_str())
            {
                continue;
            }
            let payload = &approval.payload;
            let Some(call) = payload["call"].as_str() else {
                continue;
            };
            let actual_command = if approval.kind == "dispatch" {
                format!("{call}-authorize")
            } else {
                format!("{call}-authorize-revision")
            };
            let grant = if approval.kind == "dispatch" {
                payload["grant"].as_str().map(str::to_owned)
            } else {
                Some(format!("grant-{call}"))
            };
            let revision = payload["revision"]
                .as_u64()
                .or_else(|| payload["request"]["revision"].as_u64())
                .unwrap_or(1);
            if actual_command != evidence.command_id
                || grant.as_deref() != Some(worker.authorization_id.as_str())
                || payload["task"]
                    .as_str()
                    .or_else(|| payload["request"]["task_id"].as_str())
                    != Some(worker.task_id.as_str())
                || payload["run"]
                    .as_str()
                    .or_else(|| payload["request"]["run_id"].as_str())
                    != Some(worker.run_id.as_str())
                || payload["instance"]
                    .as_str()
                    .unwrap_or(&approval.instance_id)
                    != worker.instance_id
                || revision != u64::from(worker.revision)
            {
                continue;
            }
            let request = encode(&(None::<u64>, &("approve", &approval.id, true)))?;
            if let Some(command) = self
                .conversation
                .connection
                .query_row(
                    "SELECT id FROM lab_commands WHERE request=?1 ORDER BY id LIMIT 1",
                    [request],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
            {
                return Ok(Some(command));
            }
        }
        Ok(None)
    }

    pub(crate) fn member_worker_input_hold(
        &self,
        worker: &crate::WorkerAssignment,
    ) -> Result<Option<&'static str>, E> {
        let worker = self.member_worker_for_input(worker)?;
        if let Some(reason) = self.independent_review_worker_hold(&worker)? {
            return Ok(Some(reason));
        }
        let source = match self.member_worker_source(&worker) {
            Ok(source) => source,
            Err(E::MemberAssignmentSourcePending) => return Ok(Some("member_source_pending")),
            Err(error) => return Err(error),
        };
        if source.permits(&worker.instance_id) || self.member_worker_user_proof(&worker)?.is_some()
        {
            return Ok(None);
        }
        Ok(Some("member_assignment"))
    }

    pub(crate) fn authorize_member_worker_input(
        &mut self,
        worker: &crate::WorkerAssignment,
    ) -> Result<(), E> {
        self.reconcile_member_source_intents()?;
        let worker = self.member_worker_for_input(worker)?;
        if let Some(reason) = self.independent_review_worker_hold(&worker)? {
            return Err(match reason {
                "independent_review_source_changed" => E::IndependentReviewSourceChanged,
                "independent_review_source_paused" => E::IndependentReviewSourcePaused,
                "independent_review_not_independent" => E::IndependentReviewNotIndependent,
                "independent_review_materials_changed" => E::IndependentReviewMaterialsChanged,
                "revision_authorization" => E::IndependentReviewRevisionPending,
                _ => E::CorruptStore,
            });
        }
        let source = self.member_worker_source(&worker)?;
        if source.permits(&worker.instance_id) {
            return Ok(());
        }
        if let Some(command) = self.member_worker_user_proof(&worker)? {
            let label = self
                .state()?
                .instances
                .get(&worker.instance_id)
                .map(|member| member.label.clone())
                .unwrap_or_else(|| worker.instance_id.clone());
            let selected = AssignmentSource::Named {
                messages: source.messages().to_vec(),
                members: vec![MemberMention {
                    instance_id: worker.instance_id.clone(),
                    label,
                }],
                confirmed_by: Some(command),
                original: Some(Box::new(source.request_source())),
            };
            // Keep the original Run source. Only this exact Run/revision gets
            // the exception proven by its authenticated authorization receipt.
            return self.conversation.freeze_assignment_source(
                "run_exception",
                &run_key(&worker.task_id, &worker.run_id, worker.revision)?,
                &selected,
            );
        }
        self.ask_member_failure(
            &format!("gate-{}", worker.run_id), &source, Some(&worker.task_id),
            "这次运行的执行成员不在原消息的点名范围内；本次启动或新输入已阻断。原运行与队列保留，请确认准确的成员决定，并沿原停止／恢复入口核对已有工作。",
        )?;
        Err(E::MemberAssignmentRequired)
    }

    pub(crate) fn note_member_worker_hold(
        &mut self,
        worker: &crate::WorkerAssignment,
        reason: &'static str,
    ) -> Result<(), E> {
        if matches!(
            reason,
            "member_assignment"
                | "member_source_pending"
                | "independent_review_source_changed"
                | "independent_review_source_paused"
                | "independent_review_not_independent"
                | "independent_review_materials_changed"
                | "revision_authorization"
        ) {
            self.held_wakes.insert(worker.run_id.clone(), reason);
            if reason == "member_assignment" {
                match self.authorize_member_worker_input(worker) {
                    Ok(())
                    | Err(E::MemberAssignmentRequired | E::MemberAssignmentSourcePending) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(())
    }
}
