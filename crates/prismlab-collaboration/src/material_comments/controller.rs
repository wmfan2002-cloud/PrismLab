use prismlab_application::{EvidenceLocation, MaterialOrigin, MaterialRef};
use prismlab_domain::{TaskControl, TaskId};

use super::{
    E, MATERIAL_COMMENT_RESOLUTION_BYTES, MATERIAL_COMMENT_TEXT_BYTES,
    MATERIAL_COMMENT_THREAD_BYTES, MaterialCommentActor, MaterialCommentAnchor,
    MaterialCommentCreate, MaterialCommentDelivery, MaterialCommentEvent, MaterialCommentNotice,
    MaterialCommentPage, MaterialCommentPending, MaterialCommentReply, MaterialCommentRoute,
    MaterialCommentSetStatus, MaterialCommentSource, MaterialCommentStatus, MaterialCommentThread,
    MaterialCommentThreadView, version,
};
use crate::{
    ChatMessage, LabControl, MaterialReadIdentity, MaterialReadPlan, MessageAuthor,
    MessageDelivery, MessageKind, MessageReferences, ProjectController, ResolvedMessageReferences,
    TurnState, WorkerAssignment, app_error, fresh_id, materials::now_ms, store::encode, valid_id,
};

/// The Web owner may take the opened material plan and resolve its exact
/// reference outside the controller lock. Identity is rechecked on commit.
pub struct MaterialCommentPreparation {
    command: String,
    canonical: String,
    request: MaterialCommentCreate,
    actor: MaterialCommentActor,
    source: Option<MaterialCommentSource>,
    saved: Option<String>,
    identity: Option<MaterialReadIdentity>,
    plan: Option<MaterialReadPlan>,
}
impl MaterialCommentPreparation {
    pub fn take_read_plan(&mut self) -> Option<MaterialReadPlan> {
        self.plan.take()
    }
    pub fn reference(&self) -> Option<&prismlab_application::MaterialEvidenceRef> {
        match &self.request.anchor {
            MaterialCommentAnchor::Excerpt { reference } => Some(reference),
            _ => None,
        }
    }
}
impl std::fmt::Debug for MaterialCommentPreparation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MaterialCommentPreparation")
            .field("command", &self.command)
            .finish_non_exhaustive()
    }
}

impl ProjectController {
    pub fn open_material_comment_count(&self) -> Result<u64, E> {
        self.conversation.comment_open_count()
    }

    /// A cancelled Task can remain the source of a saved handling notice,
    /// while its execution and any exact-Run input stay cancelled.
    pub(crate) fn material_comment_handling_for(
        &self,
        message: &ChatMessage,
        instance: &str,
    ) -> Result<bool, E> {
        if message.author != MessageAuthor::Lab
            || message.kind != MessageKind::Status
            || message.target_run.is_some()
            || message.recipient.as_deref() != Some(instance)
            || self
                .state()?
                .coordinator
                .as_ref()
                .is_none_or(|coordinator| coordinator.instance_id != instance)
        {
            return Ok(false);
        }
        Ok(
            super::saved_material_comment_notice(&self.conversation, message)?.is_some_and(
                |notice| {
                    notice.route.destination == "coordinator"
                        && notice.route.target_run.is_none()
                        && notice.route.recipient.as_deref() == Some(instance)
                },
            ),
        )
    }

    pub fn material_comments(
        &self,
        material: &str,
        version: &str,
        after: Option<&str>,
        limit: usize,
    ) -> Result<MaterialCommentPage, E> {
        self.comment_page(material, version, after, limit, None)
    }

    pub(super) fn comment_page(
        &self,
        material: &str,
        version: &str,
        after: Option<&str>,
        limit: usize,
        worker: Option<&WorkerAssignment>,
    ) -> Result<MaterialCommentPage, E> {
        if !(1..=50).contains(&limit) {
            return Err(E::InvalidInput);
        }
        if let Some(after) = after {
            valid_id(after)?;
        }
        let value = self.material(material, Some(version))?;
        let material_access = if let Some(worker) = worker {
            match self.comment_worker_material_allowed(
                worker,
                &MaterialRef {
                    material_id: material.into(),
                    version: version.into(),
                },
            ) {
                Ok(()) => true,
                Err(E::Forbidden) => false,
                Err(error) => return Err(error),
            }
        } else {
            true
        };
        let all = self
            .conversation
            .comment_threads(material, version)?
            .into_iter()
            .filter(|thread| {
                material_access || worker.is_some_and(|worker| routed_thread(worker, thread))
            })
            .collect::<Vec<_>>();
        if !material_access && all.is_empty() {
            return Err(E::Forbidden);
        }
        let total = all.len();
        let open = all
            .iter()
            .filter(|thread| thread.status == MaterialCommentStatus::Open)
            .count();
        let (items, next_after) = self.comment_view_page(
            all.into_iter()
                .filter(|thread| after.is_none_or(|after| thread.thread_id.as_str() > after)),
            limit,
            worker.is_none(),
        )?;
        Ok(MaterialCommentPage {
            material: MaterialRef {
                material_id: material.into(),
                version: version.into(),
            },
            latest_material_version: value.latest_version,
            items,
            total,
            open,
            next_after,
            max_text_bytes: MATERIAL_COMMENT_TEXT_BYTES,
        })
    }

    pub fn material_comment_pending(
        &self,
        after: Option<&str>,
        limit: usize,
    ) -> Result<MaterialCommentPending, E> {
        if !(1..=50).contains(&limit) {
            return Err(E::InvalidInput);
        }
        if let Some(after) = after {
            valid_id(after)?;
        }
        let total = self.conversation.comment_open_count()?;
        let (items, next_after) = self.comment_view_page(
            self.conversation.comment_pending_threads(after, limit)?,
            limit,
            true,
        )?;
        Ok(MaterialCommentPending {
            items,
            total,
            next_after,
            max_text_bytes: MATERIAL_COMMENT_TEXT_BYTES,
        })
    }

    fn comment_view_page(
        &self,
        threads: impl IntoIterator<Item = MaterialCommentThread>,
        limit: usize,
        can_resolve: bool,
    ) -> Result<(Vec<MaterialCommentThreadView>, Option<String>), E> {
        let mut items = Vec::new();
        let mut bytes = 0usize;
        let mut more = false;
        for thread in threads {
            if items.len() == limit {
                more = true;
                break;
            }
            let item = self.comment_view(thread, true, can_resolve)?;
            let size = serde_json::to_vec(&item).map_err(|_| E::Storage)?.len();
            if !items.is_empty() && bytes + size > 64 * 1024 {
                more = true;
                break;
            }
            bytes += size;
            items.push(item);
        }
        let next_after = more
            .then(|| items.last().map(|item| item.thread.thread_id.clone()))
            .flatten();
        Ok((items, next_after))
    }

    pub fn material_comment(&self, thread: &str) -> Result<MaterialCommentThreadView, E> {
        valid_id(thread)?;
        self.comment_view(self.conversation.comment_thread(thread)?, true, true)
    }

    fn comment_view(
        &self,
        thread: MaterialCommentThread,
        can_reply: bool,
        can_resolve: bool,
    ) -> Result<MaterialCommentThreadView, E> {
        let value = self.material(
            &thread.source.material.material_id,
            Some(&thread.source.material.version),
        )?;
        let routes = self.conversation.comment_routes(&thread.thread_id)?;
        let mut messages = Vec::new();
        for route in &routes {
            let message = self.conversation.message(&route.route.message_id)?;
            if message.recipient != route.route.recipient
                || message.target_run != route.route.target_run
            {
                return Err(E::CorruptStore);
            }
            messages.push(message);
        }
        let mut views = self.message_delivery_views(&messages)?;
        let deliveries = routes
            .into_iter()
            .zip(messages)
            .map(|(route, message)| {
                Ok(MaterialCommentDelivery {
                    route: route.route,
                    delivery: message.delivery,
                    turn_id: message.turn_id,
                    delivery_view: views.remove(&message.id).ok_or(E::CorruptStore)?,
                })
            })
            .collect::<Result<_, E>>()?;
        Ok(MaterialCommentThreadView {
            thread,
            latest_material_version: value.latest_version,
            can_reply: can_reply && !self.shutdown_requested,
            can_resolve: can_resolve && !self.shutdown_requested,
            deliveries,
        })
    }

    fn comment_actor(
        &self,
        role: &str,
        instance: Option<&str>,
        turn: Option<&str>,
        worker: Option<&WorkerAssignment>,
    ) -> Result<MaterialCommentActor, E> {
        Ok(MaterialCommentActor {
            role: role.into(),
            instance_id: instance.map(str::to_owned),
            source_turn_id: turn.map(str::to_owned),
            origin: worker
                .map(|worker| self.comment_worker_origin(worker))
                .transpose()?,
            at_ms: now_ms()?.to_string(),
        })
    }

    pub(super) fn comment_worker_origin(
        &self,
        worker: &WorkerAssignment,
    ) -> Result<MaterialOrigin, E> {
        let task = self
            .application
            .task(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
            .map_err(app_error)?
            .task;
        let run = task
            .runs()
            .iter()
            .find(|run| run.id.as_str() == worker.run_id)
            .ok_or(E::NotFound)?;
        if task.control() != TaskControl::Active
            || !run.is_live()
            || run.review_closed
            || run.instance_id.as_str() != worker.instance_id
            || task.current_revision().number.get() != worker.revision
            || run.revision_for_progress().get() != worker.revision
        {
            return Err(E::InvalidTransition);
        }
        Ok(MaterialOrigin {
            task_id: worker.task_id.clone(),
            run_id: Some(worker.run_id.clone()),
            revision: worker.revision,
        })
    }

    pub(super) fn comment_tool_actor(
        &self,
        role: MessageAuthor,
        instance: &str,
        turn: &str,
        worker: Option<&WorkerAssignment>,
    ) -> Result<MaterialCommentActor, E> {
        self.ensure_handoff_idle()?;
        let state = self.state()?;
        if self.shutdown_requested || state.control != LabControl::Active {
            return Err(E::InvalidTransition);
        }
        if !state.authorization.native_config || !state.authorization.model_calls {
            return Err(E::AuthorizationRequired);
        }
        let saved = self.conversation.turn(turn)?;
        let active = self.channels.get(&saved.session_id).ok_or(E::Forbidden)?;
        if saved.instance_id != instance
            || saved.role != role
            || saved.summary_only
            || active.context.summary_only
            || active.context.attempt_id != saved.attempt_id
            || active.context.instance.instance_id != instance
            || active.role != role
            || active.turn.as_deref() != Some(turn)
            || active.closed
            || active.failed
            || active.closing
            || active.stopping()
            || active.interruption_requested()
            || !matches!(
                saved.state,
                TurnState::Writing | TurnState::Accepted | TurnState::Running
            )
            || state.scoped_controls.values().flatten().any(|scope| {
                scope.session_id == saved.session_id
                    && scope.attempt_id == saved.attempt_id
                    && scope.turn_id.as_deref() == Some(turn)
            })
        {
            return Err(E::InvalidTransition);
        }
        if saved.task_id != worker.map(|worker| worker.task_id.clone())
            || saved.run_id != worker.map(|worker| worker.run_id.clone())
            || saved.revision != worker.map(|worker| worker.revision)
        {
            return Err(E::Forbidden);
        }
        match role {
            MessageAuthor::Coordinator => {
                if worker.is_some()
                    || state.coordinator.as_ref().is_none_or(|coordinator| {
                        coordinator.instance_id != instance
                            || coordinator.session_id.as_deref() != Some(saved.session_id.as_str())
                    })
                {
                    return Err(E::Forbidden);
                }
                self.comment_actor("coordinator", Some(instance), Some(turn), None)
            }
            MessageAuthor::Executor => {
                let worker = worker
                    .filter(|worker| worker.instance_id == instance)
                    .ok_or(E::Forbidden)?;
                self.comment_actor("executor", Some(instance), Some(turn), Some(worker))
            }
            _ => Err(E::Forbidden),
        }
    }

    fn comment_source(&self, anchor: &MaterialCommentAnchor) -> Result<MaterialCommentSource, E> {
        let reference = anchor.material();
        if let MaterialCommentAnchor::Excerpt { reference } = anchor {
            if reference.owner.project_id != self.registration.project_id
                || reference.owner.conversation_id != self.conversation_registration.conversation_id
            {
                return Err(E::Forbidden);
            }
        }
        let value = self.material(&reference.material_id, Some(&reference.version))?;
        let (producer_instance_id, producer_coordinator_id) = if let Some(origin) = &value.origin {
            let task = self
                .application
                .task(&TaskId::new(&origin.task_id).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?
                .task;
            if !task
                .revisions()
                .iter()
                .any(|revision| revision.number.get() == origin.revision)
            {
                return Err(E::CorruptStore);
            }
            if let Some(run_id) = &origin.run_id {
                let run = task
                    .runs()
                    .iter()
                    .find(|run| run.id.as_str() == run_id)
                    .ok_or(E::CorruptStore)?;
                (
                    Some(run.instance_id.as_str().to_owned()),
                    run.coordinator
                        .as_ref()
                        .map(|coordinator| coordinator.as_str().to_owned()),
                )
            } else {
                (
                    None,
                    task.coordinator()
                        .map(|coordinator| coordinator.as_str().to_owned()),
                )
            }
        } else {
            (None, None)
        };
        // Existing capture evidence may be attached to whole-version comments;
        // no content hashing or parsing is introduced for that ordinary path.
        let content_digest = match anchor {
            MaterialCommentAnchor::Excerpt { reference } => {
                Some(reference.content_digest.as_str().into())
            }
            MaterialCommentAnchor::MaterialVersion { material } => self
                .application
                .material_captured_digest(&material.material_id, &material.version)
                .map_err(app_error)?
                .map(|digest| digest.as_str().to_owned()),
        };
        Ok(MaterialCommentSource {
            project_id: self.registration.project_id.clone(),
            conversation_id: self.conversation_registration.conversation_id.clone(),
            material: reference.clone(),
            title: value.title,
            author: value.author,
            origin: value.origin,
            shared_source: value.shared_source,
            producer_instance_id,
            producer_coordinator_id,
            content_digest,
        })
    }

    pub fn prepare_material_comment(
        &self,
        command: &str,
        request: MaterialCommentCreate,
    ) -> Result<MaterialCommentPreparation, E> {
        self.task_action_credential(None)?;
        self.prepare_comment_as(
            command,
            request,
            self.comment_actor("user", None, None, None)?,
            true,
        )
    }

    fn prepare_comment_as(
        &self,
        command: &str,
        request: MaterialCommentCreate,
        actor: MaterialCommentActor,
        open_excerpt: bool,
    ) -> Result<MaterialCommentPreparation, E> {
        valid_id(command)?;
        request.validate()?;
        let canonical = encode(&(
            "comment",
            &request,
            &actor.role,
            &actor.instance_id,
            &actor.source_turn_id,
            &actor.origin,
        ))?;
        if let Some(saved) = self.conversation.comment_command(command, &canonical)? {
            return Ok(MaterialCommentPreparation {
                command: command.into(),
                canonical,
                request,
                actor,
                source: None,
                saved: Some(saved),
                identity: None,
                plan: None,
            });
        }
        self.ensure_handoff_idle()?;
        if self.shutdown_requested {
            return Err(E::InvalidTransition);
        }
        let source = self.comment_source(&request.anchor)?;
        let plan =
            if open_excerpt && matches!(request.anchor, MaterialCommentAnchor::Excerpt { .. }) {
                Some(self.material_evidence_plan(
                    &source.material.material_id,
                    &source.material.version,
                )?)
            } else {
                None
            };
        let identity = plan.as_ref().map(MaterialReadPlan::identity);
        Ok(MaterialCommentPreparation {
            command: command.into(),
            canonical,
            request,
            actor,
            source: Some(source),
            saved: None,
            identity,
            plan,
        })
    }

    pub fn finish_material_comment(
        &mut self,
        preparation: MaterialCommentPreparation,
        verified_excerpt: Option<String>,
    ) -> Result<MaterialCommentThreadView, E> {
        self.finish_comment_as(preparation, verified_excerpt, None)
    }

    fn finish_comment_as(
        &mut self,
        preparation: MaterialCommentPreparation,
        verified_excerpt: Option<String>,
        worker: Option<&WorkerAssignment>,
    ) -> Result<MaterialCommentThreadView, E> {
        self.ensure_handoff_idle()?;
        if let Some(saved) = self
            .conversation
            .comment_command(&preparation.command, &preparation.canonical)?
        {
            return self.comment_view(
                self.conversation.comment_thread(&saved)?,
                true,
                preparation.actor.role != "executor",
            );
        }
        if preparation.saved.is_some() {
            return Err(E::CorruptStore);
        }
        if self.shutdown_requested {
            return Err(E::InvalidTransition);
        }
        if let Some(identity) = &preparation.identity {
            self.confirm_material_read(identity)?;
        }
        let source = preparation.source.ok_or(E::CorruptStore)?;
        if self.comment_source(&preparation.request.anchor)? != source {
            return Err(E::MaterialSourceChanged);
        }
        let (excerpt, location_label) = match &preparation.request.anchor {
            MaterialCommentAnchor::Excerpt { reference } => {
                let value = verified_excerpt.ok_or(E::InvalidInput)?;
                if value.trim().is_empty()
                    || value.chars().count() > 4000
                    || value.len() > 20 * 1024
                    || value.contains('\0')
                {
                    return Err(E::InvalidInput);
                }
                let label = match &reference.location {
                    EvidenceLocation::TextSpan {
                        start_byte,
                        end_byte,
                    } => format!("原文 UTF-8 字节 {start_byte}–{end_byte}"),
                    EvidenceLocation::PdfPageText {
                        page,
                        start_byte,
                        end_byte,
                        ..
                    } => format!("PDF 第{page}页 · 页内原文 UTF-8 字节 {start_byte}–{end_byte}"),
                };
                (Some(value), label)
            }
            MaterialCommentAnchor::MaterialVersion { .. } => {
                if verified_excerpt.is_some() {
                    return Err(E::InvalidInput);
                }
                (None, "整份资料保存版本".into())
            }
        };
        if let Some(worker) = worker {
            self.comment_worker_material_allowed(worker, &source.material)?;
        }
        let mut thread = MaterialCommentThread {
            thread_id: fresh_id("material-comment-")?,
            version: "1".into(),
            status: MaterialCommentStatus::Open,
            anchor: preparation.request.anchor,
            excerpt,
            location_label,
            source,
            events: Vec::new(),
        };
        let mut event = MaterialCommentEvent {
            event_id: fresh_id("material-comment-event-")?,
            action: "comment".into(),
            text: preparation.request.text,
            actor: preparation.actor,
            routes: Vec::new(),
        };
        let messages = self.comment_messages(&thread, &mut event)?;
        thread.events.push(event.clone());
        check_capacity(&thread)?;
        self.conversation.commit_comment(
            &preparation.command,
            &preparation.canonical,
            &thread,
            None,
            &event,
            &messages,
        )?;
        self.comment_view(thread, true, worker.is_none())
    }

    pub fn reply_material_comment(
        &mut self,
        command: &str,
        request: MaterialCommentReply,
    ) -> Result<MaterialCommentThreadView, E> {
        self.task_action_credential(None)?;
        self.reply_comment_as(
            command,
            request,
            self.comment_actor("user", None, None, None)?,
            None,
        )
    }

    pub(super) fn reply_comment_as(
        &mut self,
        command: &str,
        request: MaterialCommentReply,
        actor: MaterialCommentActor,
        worker: Option<&WorkerAssignment>,
    ) -> Result<MaterialCommentThreadView, E> {
        valid_id(command)?;
        request.validate()?;
        let canonical = encode(&(
            "reply",
            &request,
            &actor.role,
            &actor.instance_id,
            &actor.source_turn_id,
            &actor.origin,
        ))?;
        if let Some(saved) = self.conversation.comment_command(command, &canonical)? {
            return self.comment_view(
                self.conversation.comment_thread(&saved)?,
                true,
                worker.is_none(),
            );
        }
        self.ensure_handoff_idle()?;
        if self.shutdown_requested {
            return Err(E::InvalidTransition);
        }
        let mut thread = self.conversation.comment_thread(&request.thread_id)?;
        if let Some(worker) = worker {
            self.comment_worker_thread_allowed(worker, &thread)?;
        }
        if thread.version != request.expected_version {
            return Err(E::VersionConflict);
        }
        thread.version = version(&thread.version)?
            .checked_add(1)
            .filter(|version| *version <= i64::MAX as u64)
            .ok_or(E::MaterialCommentCapacity)?
            .to_string();
        let mut event = MaterialCommentEvent {
            event_id: fresh_id("material-comment-event-")?,
            action: if request.suggest_resolve {
                "suggest_resolve"
            } else {
                "reply"
            }
            .into(),
            text: request.text,
            actor,
            routes: Vec::new(),
        };
        let messages = self.comment_messages(&thread, &mut event)?;
        thread.events.push(event.clone());
        check_capacity(&thread)?;
        self.conversation.commit_comment(
            command,
            &canonical,
            &thread,
            Some(&request.expected_version),
            &event,
            &messages,
        )?;
        self.comment_view(thread, true, worker.is_none())
    }

    pub fn set_material_comment_status(
        &mut self,
        command: &str,
        request: MaterialCommentSetStatus,
    ) -> Result<MaterialCommentThreadView, E> {
        self.task_action_credential(None)?;
        self.set_comment_status_as(
            command,
            request,
            self.comment_actor("user", None, None, None)?,
        )
    }

    pub(super) fn set_comment_status_as(
        &mut self,
        command: &str,
        request: MaterialCommentSetStatus,
        actor: MaterialCommentActor,
    ) -> Result<MaterialCommentThreadView, E> {
        valid_id(command)?;
        request.validate()?;
        if !matches!(actor.role.as_str(), "user" | "coordinator") {
            return Err(E::Forbidden);
        }
        let canonical = encode(&(
            "status",
            &request,
            &actor.role,
            &actor.instance_id,
            &actor.source_turn_id,
        ))?;
        if let Some(saved) = self.conversation.comment_command(command, &canonical)? {
            return self.comment_view(self.conversation.comment_thread(&saved)?, true, true);
        }
        self.ensure_handoff_idle()?;
        if self.shutdown_requested {
            return Err(E::InvalidTransition);
        }
        let mut thread = self.conversation.comment_thread(&request.thread_id)?;
        if thread.version != request.expected_version {
            return Err(E::VersionConflict);
        }
        if thread.status == request.status {
            return Err(E::InvalidTransition);
        }
        thread.version = version(&thread.version)?
            .checked_add(1)
            .filter(|version| *version <= i64::MAX as u64)
            .ok_or(E::MaterialCommentCapacity)?
            .to_string();
        thread.status = request.status;
        let mut event = MaterialCommentEvent {
            event_id: fresh_id("material-comment-event-")?,
            action: if request.status == MaterialCommentStatus::Resolved {
                "resolve"
            } else {
                "reopen"
            }
            .into(),
            text: request.note,
            actor,
            routes: Vec::new(),
        };
        let messages = self.comment_messages(&thread, &mut event)?;
        thread.events.push(event.clone());
        check_capacity(&thread)?;
        self.conversation.commit_comment(
            command,
            &canonical,
            &thread,
            Some(&request.expected_version),
            &event,
            &messages,
        )?;
        self.comment_view(thread, true, true)
    }

    fn comment_messages(
        &self,
        thread: &MaterialCommentThread,
        event: &mut MaterialCommentEvent,
    ) -> Result<Vec<(ChatMessage, ResolvedMessageReferences)>, E> {
        let current_coordinator = self
            .state()?
            .coordinator
            .map(|coordinator| coordinator.instance_id);
        let origin = thread.source.origin.as_ref();
        let mut live_producer = None;
        if event.actor.role != "executor"
            && let Some(origin) = origin
            && let Some(run_id) = &origin.run_id
        {
            let task = self
                .application
                .task(&TaskId::new(&origin.task_id).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?
                .task;
            let run = task
                .runs()
                .iter()
                .find(|run| run.id.as_str() == run_id)
                .ok_or(E::CorruptStore)?;
            if run.is_live() && !run.review_closed && task.control() != TaskControl::Cancelled {
                live_producer = Some((
                    run_id.clone(),
                    run.instance_id.as_str().to_owned(),
                    run.coordinator
                        .as_ref()
                        .map(|coordinator| coordinator.as_str().to_owned()),
                ));
            }
        }
        let mut targets = Vec::new();
        let handling = if let Some((run_id, instance, coordinator)) = &live_producer {
            targets.push((
                Some(instance.clone()),
                Some(run_id.clone()),
                "producer",
                "live_producer",
            ));
            coordinator.clone()
        } else {
            current_coordinator
        };
        // The coordinator already observes its own event in the saved thread
        // and tool reply. Sending it back as handling input would self-wake.
        // The exact live-producer route above remains independently queued.
        let own_handling = event.actor.role == "coordinator"
            && handling
                .as_deref()
                .is_some_and(|recipient| event.actor.instance_id.as_deref() == Some(recipient));
        if !own_handling {
            let reason = if event.actor.role == "executor" {
                "executor_reply"
            } else if matches!(event.action.as_str(), "resolve" | "reopen") {
                "thread_status"
            } else if live_producer.is_some() {
                "coordinator_copy"
            } else if origin
                .as_ref()
                .is_some_and(|origin| origin.run_id.is_some())
            {
                "historical_producer"
            } else {
                "material_without_run"
            };
            let destination = if handling.is_some() {
                "coordinator"
            } else {
                "user"
            };
            targets.push((handling, None, destination, reason));
        }
        let mut messages = Vec::new();
        for (recipient, target_run, destination, reason) in targets {
            let message_id = fresh_id("material-comment-notice-")?;
            let route = MaterialCommentRoute {
                message_id: message_id.clone(),
                recipient: recipient.clone(),
                target_run: target_run.clone(),
                destination: destination.into(),
                reason: reason.into(),
            };
            let body = encode(&MaterialCommentNotice {
                kind: "material_comment_notice".into(),
                schema: 1,
                thread_id: thread.thread_id.clone(),
                thread_version: thread.version.clone(),
                event_id: event.event_id.clone(),
                action: event.action.clone(),
                text: event.text.clone(),
                anchor: thread.anchor.clone(),
                excerpt: thread.excerpt.clone(),
                location_label: thread.location_label.clone(),
                source: thread.source.clone(),
                actor: event.actor.clone(),
                route: route.clone(),
            })?;
            let source_origin = event.actor.origin.as_ref().or(origin);
            let message = ChatMessage {
                id: message_id,
                sequence: 0,
                author: MessageAuthor::Lab,
                instance_id: event.actor.instance_id.clone(),
                task_id: source_origin.map(|origin| origin.task_id.clone()),
                run_id: source_origin.and_then(|origin| origin.run_id.clone()),
                kind: MessageKind::Status,
                text: body,
                delivery: MessageDelivery::Queued,
                turn_id: None,
                recipient,
                source_outbox: None,
                target_run,
            };
            let references = match &thread.anchor {
                MaterialCommentAnchor::Excerpt { reference } => ResolvedMessageReferences {
                    references: MessageReferences {
                        evidence_refs: vec![reference.clone()],
                        ..Default::default()
                    },
                    excerpts: vec![thread.excerpt.clone().ok_or(E::CorruptStore)?],
                },
                _ => ResolvedMessageReferences::default(),
            };
            event.routes.push(route);
            messages.push((message, references));
        }
        Ok(messages)
    }

    pub(super) fn comment_worker_material_allowed(
        &self,
        worker: &WorkerAssignment,
        material: &MaterialRef,
    ) -> Result<(), E> {
        self.comment_worker_origin(worker)?;
        let value = self.material(&material.material_id, Some(&material.version))?;
        if value.origin.as_ref().is_some_and(|origin| {
            origin.task_id == worker.task_id
                && origin.run_id.as_deref() == Some(worker.run_id.as_str())
        }) {
            return Ok(());
        }
        let group = self
            .application
            .material_input_group(
                &TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?,
                &worker.run_id,
                worker.revision,
            )
            .map_err(app_error)?;
        if group.is_some_and(|group| {
            group.inputs.into_iter().any(|input| {
                input.material_id == material.material_id
                    && input.version == material.version
                    && input.adopted_turn_id.is_some()
            })
        }) {
            Ok(())
        } else {
            Err(E::Forbidden)
        }
    }

    pub(super) fn comment_worker_thread_allowed(
        &self,
        worker: &WorkerAssignment,
        thread: &MaterialCommentThread,
    ) -> Result<(), E> {
        match self.comment_worker_material_allowed(worker, &thread.source.material) {
            Ok(()) => return Ok(()),
            Err(E::Forbidden) => {}
            Err(error) => return Err(error),
        }
        self.comment_worker_origin(worker)?;
        if routed_thread(worker, thread) {
            Ok(())
        } else {
            Err(E::Forbidden)
        }
    }

    pub(super) fn tool_comment_create(
        &mut self,
        command: &str,
        request: MaterialCommentCreate,
        actor: MaterialCommentActor,
        worker: Option<&WorkerAssignment>,
        verified_excerpt: Option<String>,
    ) -> Result<MaterialCommentThreadView, E> {
        if let Some(worker) = worker {
            self.comment_worker_material_allowed(worker, request.anchor.material())?;
        }
        let preparation = self.prepare_comment_as(command, request, actor, false)?;
        // The native evidence tool already performed lock-free preparation;
        // this create path consumes its exact persisted reference/text.
        self.finish_comment_as(preparation, verified_excerpt, worker)
    }

    pub(super) fn tool_comment_read(
        &self,
        thread: &str,
        worker: Option<&WorkerAssignment>,
    ) -> Result<MaterialCommentThreadView, E> {
        valid_id(thread)?;
        let thread = self.conversation.comment_thread(thread)?;
        if let Some(worker) = worker {
            self.comment_worker_thread_allowed(worker, &thread)?;
        }
        self.comment_view(thread, true, worker.is_none())
    }
}

fn check_capacity(thread: &MaterialCommentThread) -> Result<(), E> {
    let bytes = encode(thread)?.len();
    if bytes > MATERIAL_COMMENT_THREAD_BYTES {
        return Err(E::MaterialCommentCapacity);
    }
    // Every open thread must retain room for a maximum-sized explicit status
    // note, its authenticated actor and up to two original queued routes.
    if thread.status == MaterialCommentStatus::Open
        && bytes > MATERIAL_COMMENT_THREAD_BYTES - MATERIAL_COMMENT_RESOLUTION_BYTES
    {
        return Err(E::MaterialCommentReplyCapacity);
    }
    Ok(())
}

fn routed_thread(worker: &WorkerAssignment, thread: &MaterialCommentThread) -> bool {
    thread
        .events
        .iter()
        .flat_map(|event| &event.routes)
        .any(|route| {
            route.recipient.as_deref() == Some(worker.instance_id.as_str())
                && route.target_run.as_deref() == Some(worker.run_id.as_str())
        })
}
