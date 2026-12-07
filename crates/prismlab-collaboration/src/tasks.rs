//! Explicit user actions and continuation of an existing Task. All execution
//! still passes through the application's authorizations and independent Runs.
use crate::{CollaborationError as E, *};
use prismlab_application::{Command, CommandRequest, Requirements, Review, Role};
use prismlab_domain::TaskId;
use serde_json::{Value, json};

impl ProjectController {
    pub(crate) fn run_coordinator(&self, task: &str, run: &str) -> Result<Option<String>, E> {
        let task = self
            .application
            .task(&TaskId::new(task).map_err(|_| E::InvalidInput)?)
            .map_err(app_error)?
            .task;
        Ok(task
            .runs()
            .iter()
            .find(|r| r.id.as_str() == run)
            .ok_or(E::NotFound)?
            .coordinator
            .as_ref()
            .map(|c| c.as_str().into()))
    }
    pub fn deliver_revision(
        &mut self,
        command: &str,
        request: TaskRevisionRequest,
    ) -> Result<DispatchReceipt, E> {
        let key = format!("user-revision-{command}");
        if let Some(saved) = self.conversation.begin_tool(&key, &request)? {
            return serde_json::from_value(saved).map_err(|_| E::CorruptStore);
        }
        let receipt = self.authorize_revision(&key, &request, None)?;
        self.conversation.finish_tool(&key, &json!(receipt))?;
        Ok(receipt)
    }

    pub(crate) fn authorize_revision(
        &mut self,
        id: &str,
        request: &TaskRevisionRequest,
        coordinator: Option<&str>,
    ) -> Result<DispatchReceipt, E> {
        let materials = self.revision_material_selection(id, request)?;
        self.authorize_revision_with_materials(id, request, coordinator, materials)
    }

    pub(crate) fn revision_material_selection(
        &mut self,
        id: &str,
        request: &TaskRevisionRequest,
    ) -> Result<prismlab_application::MaterialSelectionExpectation, E> {
        let key = format!("{id}-revision-materials");
        if let Some(saved) = self.conversation.begin_tool(&key, request)? {
            return serde_json::from_value(saved).map_err(|_| E::CorruptStore);
        }
        let selected = self
            .application
            .material_input_selection(
                &TaskId::new(&request.task_id).map_err(|_| E::InvalidInput)?,
                request.revision,
            )
            .map_err(app_error)?;
        self.conversation.finish_tool(&key, &json!(selected))?;
        Ok(selected)
    }

    pub(crate) fn authorize_revision_with_materials(
        &mut self,
        id: &str,
        request: &TaskRevisionRequest,
        coordinator: Option<&str>,
        materials: prismlab_application::MaterialSelectionExpectation,
    ) -> Result<DispatchReceipt, E> {
        self.reconcile_member_source_intents()?;
        let payload = self.revision_dispatch_payload(id, request, coordinator)?;
        self.authorize_revision_with_confirmation(&payload, materials, None)
    }

    pub(crate) fn revision_dispatch_payload(
        &self,
        id: &str,
        request: &TaskRevisionRequest,
        coordinator: Option<&str>,
    ) -> Result<Value, E> {
        let view = self
            .application
            .task(&TaskId::new(&request.task_id).map_err(|_| E::InvalidInput)?)
            .map_err(app_error)?;
        let run = view
            .task
            .runs()
            .iter()
            .find(|run| run.id.as_str() == request.run_id)
            .ok_or(E::NotFound)?;
        let mut payload = json!({
            "request": request,
            "task": request.task_id,
            "run": request.run_id,
            "instance": run.instance_id.as_str(),
            "coordinator": coordinator,
            "call": id,
            "version": request.expected_version,
            "revision": request.revision,
        });
        self.freeze_member_dispatch_source(&mut payload)?;
        Ok(payload)
    }

    pub(crate) fn authorize_revision_with_confirmation(
        &mut self,
        payload: &Value,
        materials: prismlab_application::MaterialSelectionExpectation,
        user_confirmation: Option<&str>,
    ) -> Result<DispatchReceipt, E> {
        let id = payload["call"].as_str().ok_or(E::CorruptStore)?;
        let request: TaskRevisionRequest =
            serde_json::from_value(payload["request"].clone()).map_err(|_| E::CorruptStore)?;
        let coordinator = payload["coordinator"].as_str();
        // Older approvals only stored the revision request. Resolve its real
        // Run, while keeping a v14 approval's original assignment source.
        let mut member_payload = self.revision_dispatch_payload(id, &request, coordinator)?;
        if let Some(source) = payload.get("member_assignment") {
            member_payload["member_assignment"] = source.clone();
        }
        valid_text(&request.reason)?;
        let state = self.state()?;
        if state.control != LabControl::Active {
            return Err(E::InvalidTransition);
        }
        if !state.authorization.native_config || !state.authorization.model_calls {
            return Err(E::AuthorizationRequired);
        }
        if state.authorization.turns_exhausted() {
            return Err(E::BudgetExhausted);
        }
        let task_id = TaskId::new(&request.task_id).map_err(|_| E::InvalidInput)?;
        let task = self.application.task(&task_id).map_err(app_error)?.task;
        let run = task
            .runs()
            .iter()
            .find(|r| r.id.as_str() == request.run_id)
            .ok_or(E::NotFound)?;
        if coordinator.is_some_and(|c| {
            task.coordinator().is_none_or(|owner| owner.as_str() != c)
                || !self.in_team(&state, run.instance_id.as_str())
        }) {
            return Err(E::Forbidden);
        }
        self.enforce_member_dispatch(&member_payload, user_confirmation)?;
        self.freeze_member_run_assignment(&member_payload)?;
        let credential = self.task_action_credential(coordinator)?;
        let snapshot = self
            .application
            .run_customization(&task_id, &request.run_id)
            .map_err(app_error)?
            .execution_snapshot;
        let governed = self
            .application
            .run_dispatch_selection(&task_id, &request.run_id)
            .map_err(app_error)?;
        let mode = snapshot
            .as_ref()
            .map(|value| value.mode.as_str())
            .or_else(|| {
                governed
                    .as_ref()
                    .map(|value| value.approval.selection.mode.as_str())
            })
            .map_or(state.mode, |mode| {
                if mode == "fine" {
                    ControlMode::Fine
                } else {
                    ControlMode::Automatic
                }
            });
        let chosen = crate::fine_rules::parse_payload_fine_domains(payload)?;
        let fine_grant = self.execution_fine_grant(
            &task_id,
            &format!("grant-{id}"),
            request.revision,
            run.instance_id.as_str(),
            mode,
            None,
            chosen,
        )?;
        let result = self
            .application
            .execute_approved(
                &credential,
                CommandRequest {
                    id: format!("{id}-authorize-revision"),
                    task_id,
                    expected_version: Some(request.expected_version),
                    command: Command::Authorize {
                        authorization: format!("grant-{id}"),
                        revision: request.revision,
                        instance: run.instance_id.as_str().into(),
                        target: prismlab_application::Target::ExistingRun(request.run_id.clone()),
                    },
                },
                None,
                Some(materials),
                fine_grant,
            )
            .map_err(app_error)?;
        self.finish_member_user_decision(&member_payload, user_confirmation)?;
        self.collect_revision_inputs()?;
        Ok(DispatchReceipt {
            task_id: request.task_id.clone(),
            run_id: request.run_id.clone(),
            revision: request.revision,
            version: result.version,
        })
    }

    pub(crate) fn collect_revision_inputs(&mut self) -> Result<(), E> {
        let mut after = None;
        loop {
            let page = self
                .application
                .queued_page(
                    prismlab_application::MessageKind::AdoptRevision,
                    None,
                    after,
                    256,
                )
                .map_err(app_error)?;
            after = page.next_after;
            for record in page.items {
                if record.message.kind != prismlab_application::MessageKind::AdoptRevision {
                    continue;
                }
                if self
                    .conversation
                    .message_exists(&format!("revision-input-{}", record.id))?
                {
                    continue;
                }
                self.conversation.append(ChatMessage {
                    id: format!("revision-input-{}", record.id), sequence: 0, author: MessageAuthor::Lab, instance_id: None,
                    task_id: Some(record.message.task), run_id: Some(record.message.run.clone()), kind: MessageKind::Status,
                    text: format!("已授权的新要求；送达不代表实际采用。核对后用 lab_adopt_revision 确认，再按新要求工作。\n{}",
                        json!({"revision":record.message.revision,"requirements":record.message.requirements})),
                    delivery: MessageDelivery::Queued, turn_id: None, recipient: Some(record.message.executor),
                    source_outbox: Some(record.id), target_run: Some(record.message.run),
                })?;
            }
            if after.is_none() {
                break;
            }
        }
        Ok(())
    }

    /// Switch input context only at a turn boundary, never while the old revision
    /// is still running. Actual adoption is a separate executor fact.
    pub(crate) fn prepare_revision_turn(
        &mut self,
        session: &str,
    ) -> Result<Option<ChatMessage>, E> {
        let Some(channel) = self.channels.get(session) else {
            return Err(E::NotFound);
        };
        if channel.turn.is_some() || channel.closed || channel.failed || channel.closing {
            return Ok(None);
        }
        let Some(worker) = channel.worker.clone() else {
            return Ok(None);
        };
        let Some((revision, authorization, message)) = self.revision_input_for(&worker)? else {
            return Ok(None);
        };
        match self
            .application
            .check_work_dependencies(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
        {
            Ok(()) => {}
            Err(prismlab_application::ApplicationError::DependencyUnsatisfied) => return Ok(None),
            Err(error) => return Err(app_error(error)),
        }
        let active = self
            .channels
            .get_mut(session)
            .ok_or(E::NotFound)?
            .worker
            .as_mut()
            .ok_or(E::CorruptStore)?;
        active.revision = revision;
        active.authorization_id = authorization;
        Ok(Some(message))
    }

    /// The current authorized revision queued for this exact Run. Reading it
    /// does not adopt it or bypass dependencies; callers check before applying
    /// this context, and the executor reports actual adoption separately.
    pub(crate) fn revision_input_for(
        &self,
        worker: &WorkerAssignment,
    ) -> Result<Option<(u32, String, ChatMessage)>, E> {
        let Some((revision, authorization, outbox)) = self.revision_authorization_for(worker)?
        else {
            return Ok(None);
        };
        let message = self
            .conversation
            .message(&format!("revision-input-{outbox}"))?;
        Ok(Some((revision, authorization, message)))
    }

    /// Exact queued authorization metadata is available before its chat copy
    /// is repaired. Startup/source gates need identity, not the message body.
    pub(crate) fn revision_authorization_for(
        &self,
        worker: &WorkerAssignment,
    ) -> Result<Option<(u32, String, u64)>, E> {
        let task = self
            .application
            .task(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
            .map_err(app_error)?
            .task;
        if task.control() != prismlab_domain::TaskControl::Active {
            return Ok(None);
        }
        let revision = task.current_revision().number.get();
        let mut after = None;
        loop {
            let page = self
                .application
                .queued_page(
                    prismlab_application::MessageKind::AdoptRevision,
                    Some(&worker.task_id),
                    after,
                    256,
                )
                .map_err(app_error)?;
            after = page.next_after;
            for outbox in page.items {
                if outbox.message.kind == prismlab_application::MessageKind::AdoptRevision
                    && outbox.message.task == worker.task_id
                    && outbox.message.run == worker.run_id
                    && outbox.message.revision == revision
                {
                    let Command::Authorize { authorization, .. } = outbox.message.command else {
                        return Err(E::CorruptStore);
                    };
                    return Ok(Some((revision, authorization, outbox.id)));
                }
            }
            if after.is_none() {
                break;
            }
        }
        Ok(None)
    }

    pub fn dispatch_task(
        &mut self,
        command: &str,
        request: TaskDispatchRequest,
    ) -> Result<DispatchReceipt, E> {
        self.dispatch_task_configured(command, request, None)
    }

    pub(crate) fn continuation_payload(
        &mut self,
        id: &str,
        request: &TaskDispatchRequest,
        coordinator: Option<&str>,
    ) -> Result<Value, E> {
        valid_text(&request.reason)?;
        self.reconcile_member_source_intents()?;
        let state = self.state()?;
        if state.control != LabControl::Active {
            return Err(E::InvalidTransition);
        }
        if !state.instances.contains_key(&request.instance_id) {
            return Err(E::NotFound);
        }
        if coordinator.is_some() && !self.in_team(&state, &request.instance_id) {
            return Err(E::Forbidden);
        }
        if !state.authorization.native_config || !state.authorization.model_calls {
            return Err(E::AuthorizationRequired);
        }
        if state.authorization.turns_exhausted() {
            return Err(E::BudgetExhausted);
        }
        let view = self
            .application
            .task(&TaskId::new(&request.task_id).map_err(|_| E::InvalidInput)?)
            .map_err(app_error)?;
        if coordinator.is_some_and(|id| view.task.coordinator().is_none_or(|c| c.as_str() != id)) {
            return Err(E::Forbidden);
        }
        self.check_independent_review_dispatch(
            &request.task_id,
            request.revision,
            &request.instance_id,
        )?;
        let requirements = view
            .task
            .revisions()
            .iter()
            .find(|r| r.number.get() == request.revision)
            .ok_or(E::InvalidInput)?;
        let run = format!("run-{id}");
        // A replay after Dispatch uses the same preceding Run, not its own new Run.
        let previous = view
            .task
            .runs()
            .iter()
            .take_while(|r| r.id.as_str() != run)
            .last();
        let requirements = Requirements {
            goal: requirements.requirements.goal().into(),
            work_scope: requirements.requirements.work_scope().into(),
            deliverables: requirements.requirements.deliverables().to_vec(),
            acceptance_criteria: requirements.requirements.acceptance_criteria().to_vec(),
            fine_rules: Some(
                self.application
                    .task_fine_rules(view.task.id(), request.revision)
                    .map_err(app_error)?,
            ),
        };
        let mut payload = json!({"task":request.task_id,"run":run,"grant":format!("grant-{id}"),
            "instance":request.instance_id,"coordinator":coordinator,
            "requirements":requirements,"call":id,"version":request.expected_version,
            "revision":request.revision,"retry":previous.map(|r|(r.id.as_str(),request.reason.as_str()))});
        self.freeze_member_dispatch_source(&mut payload)?;
        Ok(payload)
    }

    pub fn review_task(&mut self, command: &str, request: &TaskReviewRequest) -> Result<u64, E> {
        let credential = self.task_action_credential(None)?;
        self.application
            .execute(
                &credential,
                CommandRequest {
                    id: format!("user-review-{command}"),
                    task_id: TaskId::new(&request.task_id).map_err(|_| E::InvalidInput)?,
                    expected_version: Some(request.expected_version),
                    command: Command::Review(Review {
                        id: format!("user-review-{command}"),
                        submission_id: request.submission_id.clone(),
                        revision: request.revision,
                        outcome: request.outcome,
                        rationale: request.rationale.clone(),
                        assessments: request.assessments.clone(),
                    }),
                },
            )
            .map(|r| r.version)
            .map_err(app_error)
    }

    pub(crate) fn task_action_credential(&self, coordinator: Option<&str>) -> Result<String, E> {
        self.ensure_handoff_idle()?;
        let (credential, role) = match coordinator {
            Some(instance) => (
                format!("coordinator-{instance}"),
                Role::Coordinator {
                    instance: instance.into(),
                },
            ),
            None => ("manual-user".into(), Role::User),
        };
        self.add_principal(credential.clone(), role)?;
        Ok(credential)
    }

    /// Supplemental information only: requirements change through Revise and a
    /// fresh authorization, never by interpreting this text as a new command.
    pub fn send_worker(
        &mut self,
        command: &str,
        task_id: &str,
        run_id: &str,
        text: &str,
    ) -> Result<(), E> {
        valid_text(text)?;
        let key = format!("user-worker-{command}");
        if self
            .conversation
            .tool_result(&key, &(task_id, run_id, text))?
            .is_some()
        {
            return Ok(());
        }
        self.ensure_handoff_idle()?;
        self.conversation
            .begin_tool(&key, &(task_id, run_id, text))?;
        let task = self
            .application
            .task(&TaskId::new(task_id).map_err(|_| E::InvalidInput)?)
            .map_err(app_error)?
            .task;
        let run = task
            .runs()
            .iter()
            .find(|r| r.id.as_str() == run_id)
            .ok_or(E::NotFound)?;
        let primary_saved = match self.conversation.message(&key) {
            Ok(_) => true,
            Err(E::NotFound) => false,
            Err(error) => return Err(error),
        };
        if !primary_saved
            && (task.control() == prismlab_domain::TaskControl::Cancelled
                || !run.is_live()
                || run.review_closed)
        {
            return Err(E::InvalidTransition);
        }
        let mirror_id = run
            .coordinator
            .as_ref()
            .map(|_| self.conversation.worker_mirror_id(&key, true))
            .transpose()?;
        self.conversation.append(ChatMessage {
            id: key.clone(),
            sequence: 0,
            author: MessageAuthor::User,
            instance_id: None,
            task_id: Some(task_id.into()),
            run_id: Some(run_id.into()),
            kind: MessageKind::Text,
            text: text.into(),
            delivery: MessageDelivery::Queued,
            turn_id: None,
            recipient: Some(run.instance_id.as_str().into()),
            source_outbox: None,
            target_run: Some(run_id.into()),
        })?;
        if let Some(coordinator) = &run.coordinator {
            self.conversation.append(ChatMessage {
                id: mirror_id.ok_or(E::CorruptStore)?, sequence: 0, author: MessageAuthor::User,
                instance_id: None, task_id: Some(task_id.into()), run_id: Some(run_id.into()),
                kind: MessageKind::Text,
                text: format!("用户给执行者的补充信息（不改变任务要求）\n原消息：{key}\n接收运行：{run_id}\n{text}"),
                delivery: MessageDelivery::Queued, turn_id: None, recipient: Some(coordinator.as_str().into()),
                source_outbox: None, target_run: None,
            })?;
        }
        self.conversation
            .finish_tool(&key, &json!({"saved":true}))?;
        Ok(())
    }
}
