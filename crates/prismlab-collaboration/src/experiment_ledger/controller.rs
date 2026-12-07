use std::collections::BTreeSet;

use prismlab_application::{
    MaterialAuthor, MaterialContentView, MaterialDraft, MaterialOrigin, MaterialRef,
    MaterialSource, MaterialView, PreparedMaterialContent,
};
use prismlab_domain::{TaskControl, TaskId};

use super::{
    E, EXPERIMENT_LEDGER_BYTES, ExperimentLedgerAccept, ExperimentLedgerActor,
    ExperimentLedgerChange, ExperimentLedgerCreate, ExperimentLedgerDecision,
    ExperimentLedgerDecline, ExperimentLedgerEntry, ExperimentLedgerList, ExperimentLedgerPending,
    ExperimentLedgerProposal, ExperimentLedgerPropose, ExperimentLedgerSource,
    ExperimentLedgerView, LedgerCommand, LedgerIntent, document,
};
use crate::{
    ChatMessage, LabControl, MessageAuthor, MessageDelivery, MessageKind, ProjectController,
    WorkerAssignment, app_error, fresh_id, materials::now_ms, store::encode, valid_id,
};

impl ProjectController {
    pub fn experiment_ledgers(&self) -> Result<ExperimentLedgerList, E> {
        let mut items = Vec::new();
        // Directory rows omit inline text. Identify the exact saved version,
        // then return the same metadata-only row rather than every ledger body.
        for summary in self
            .materials()?
            .into_iter()
            .filter(|material| material.kind == "markdown")
        {
            let saved = self.material(&summary.material_id, Some(&summary.version))?;
            if super::is_managed_experiment_ledger(&saved) {
                items.push(summary);
            }
        }
        let pending = self
            .conversation
            .ledger_pending_commands()?
            .into_iter()
            .map(|(command_id, value)| {
                let intent = value.intent.ok_or(E::CorruptStore)?;
                Ok(ExperimentLedgerPending {
                    command_id,
                    material_id: intent.material_id,
                    title: intent.draft.title,
                    action: if intent.proposal_id.is_some() {
                        "accept"
                    } else {
                        "create"
                    }
                    .into(),
                })
            })
            .collect::<Result<_, E>>()?;
        Ok(ExperimentLedgerList { items, pending })
    }

    pub fn experiment_ledger(
        &self,
        id: &str,
        version: Option<&str>,
    ) -> Result<ExperimentLedgerView, E> {
        self.experiment_ledger_page(id, version, None, 20)
    }

    pub fn experiment_ledger_page(
        &self,
        id: &str,
        version: Option<&str>,
        after: Option<&str>,
        limit: usize,
    ) -> Result<ExperimentLedgerView, E> {
        if !(1..=50).contains(&limit) {
            return Err(E::InvalidInput);
        }
        if let Some(after) = after {
            valid_id(after)?;
        }
        let material = self.material(id, version)?;
        let document = super::experiment_ledger_document(&material)?;
        let all = self.conversation.ledger_proposals(id)?;
        let proposals_total = all.len();
        let proposals_pending = all.iter().filter(|value| value.decision.is_none()).count();
        let mut bytes = 0usize;
        let mut proposals = Vec::new();
        let mut more = false;
        for proposal in all
            .into_iter()
            .filter(|proposal| after.is_none_or(|after| proposal.proposal_id.as_str() > after))
        {
            let size = serde_json::to_vec(&proposal).map_err(|_| E::Storage)?.len();
            if proposals.len() == limit || !proposals.is_empty() && bytes + size > 64 * 1024 {
                more = true;
                break;
            }
            bytes += size;
            proposals.push(proposal);
        }
        let proposals_next_after = more
            .then(|| proposals.last().map(|value| value.proposal_id.clone()))
            .flatten();
        Ok(ExperimentLedgerView {
            material,
            document,
            proposals,
            proposals_total,
            proposals_pending,
            proposals_next_after,
            pending_command_id: self.conversation.ledger_pending(id)?,
            max_utf8_bytes: EXPERIMENT_LEDGER_BYTES,
        })
    }

    pub fn create_experiment_ledger(
        &mut self,
        command: &str,
        request: ExperimentLedgerCreate,
    ) -> Result<MaterialView, E> {
        self.task_action_credential(None)?;
        self.create_ledger_as(command, request, self.ledger_actor("user", None, None)?)
    }

    pub(super) fn ledger_actor(
        &self,
        role: &str,
        instance: Option<&str>,
        turn: Option<&str>,
    ) -> Result<ExperimentLedgerActor, E> {
        Ok(ExperimentLedgerActor {
            actor: MaterialAuthor {
                role: role.into(),
                instance_id: instance.map(str::to_owned),
            },
            project_id: self.registration.project_id.clone(),
            conversation_id: self.conversation_registration.conversation_id.clone(),
            source_turn_id: turn.map(str::to_owned),
            at_ms: now_ms()?.to_string(),
        })
    }

    pub(super) fn create_ledger_as(
        &mut self,
        command: &str,
        request: ExperimentLedgerCreate,
        actor: ExperimentLedgerActor,
    ) -> Result<MaterialView, E> {
        valid_id(command)?;
        valid_id(&request.material_id)?;
        super::text(&request.title, 800, false)?;
        let canonical = encode(&("create", &request, &actor.actor, &actor.source_turn_id))?;
        if let Some(saved) = self
            .conversation
            .ledger_command(command, Some(&canonical))?
        {
            return self.finish_ledger_intent(command, saved);
        }
        match self.material(&request.material_id, None) {
            Ok(_) => return Err(E::VersionConflict),
            Err(E::NotFound) => {}
            Err(error) => return Err(error),
        }
        let draft = MaterialDraft {
            title: request.title,
            category: "实验台账".into(),
            tags: Vec::new(),
            content: MaterialSource::Markdown {
                text: document::render(&document::empty(actor.clone()))?,
            },
            change_note: "创建实验台账".into(),
            origin: None,
            inputs: Vec::new(),
        };
        draft.validate().map_err(app_error)?;
        let record = LedgerCommand {
            canonical,
            intent: Some(LedgerIntent {
                material_id: request.material_id,
                expected_version: None,
                draft,
                actor,
                proposal_id: None,
            }),
            material: None,
            proposal: None,
            failure: None,
        };
        self.ensure_handoff_idle()?;
        self.conversation.begin_ledger_write(command, &record)?;
        self.finish_ledger_intent(command, record)
    }

    pub fn propose_experiment_ledger(
        &mut self,
        command: &str,
        request: ExperimentLedgerPropose,
    ) -> Result<ExperimentLedgerProposal, E> {
        self.task_action_credential(None)?;
        self.propose_ledger_as(
            command,
            request,
            self.ledger_actor("user", None, None)?,
            None,
        )
    }

    pub(super) fn propose_ledger_as(
        &mut self,
        command: &str,
        mut request: ExperimentLedgerPropose,
        actor: ExperimentLedgerActor,
        worker: Option<&WorkerAssignment>,
    ) -> Result<ExperimentLedgerProposal, E> {
        valid_id(command)?;
        request.normalize();
        request.validate()?;
        let canonical = encode(&("propose", &request, &actor.actor, &actor.source_turn_id))?;
        if let Some(saved) = self
            .conversation
            .ledger_command(command, Some(&canonical))?
        {
            return saved.proposal.ok_or(E::CorruptStore);
        }
        self.ensure_handoff_idle()?;
        let base = self.experiment_ledger(&request.material_id, None)?;
        if base.pending_command_id.is_some() {
            return Err(E::Busy);
        }
        if base.material.version != request.base_version {
            return Err(E::VersionConflict);
        }
        if let Some(entry) = &request.entry_id
            && !base
                .document
                .entries
                .iter()
                .any(|value| &value.entry_id == entry)
        {
            return Err(E::NotFound);
        }
        if let Some(worker) = worker {
            let origin = self.ledger_worker_origin(worker)?;
            if request
                .origin
                .as_ref()
                .is_some_and(|value| value != &origin)
            {
                return Err(E::Forbidden);
            }
            request.origin = Some(origin);
        } else if let Some(origin) = &request.origin {
            self.validate_ledger_origin(origin, &actor)?;
        }
        let sources = self.ledger_sources(&request.sources, worker)?;
        if let Some(prior) = &request.revises_proposal_id {
            let prior = self.conversation.ledger_proposal(prior)?;
            if prior.request.material_id != request.material_id || prior.decision.is_some() {
                return Err(E::InvalidTransition);
            }
            if prior.request.entry_id != request.entry_id {
                return Err(E::InvalidInput);
            }
            if actor.actor.role == "executor" && prior.proposed_by.actor != actor.actor {
                return Err(E::Forbidden);
            }
        }
        let entry_id = match &request.entry_id {
            Some(id) => id.clone(),
            None => fresh_id("ledger-entry-")?,
        };
        let mut proposal = ExperimentLedgerProposal {
            proposal_id: fresh_id("ledger-proposal-")?,
            entry_id,
            request,
            proposed_by: actor,
            sources,
            decision: None,
            coordinator_notice: None,
        };
        let recipient = if let Some(worker) = worker {
            self.application
                .task(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
                .map_err(app_error)?
                .task
                .runs()
                .iter()
                .find(|run| run.id.as_str() == worker.run_id)
                .and_then(|run| run.coordinator.as_ref())
                .map(|instance| instance.as_str().to_owned())
        } else if proposal.proposed_by.actor.role == "user" {
            self.state()?
                .coordinator
                .map(|coordinator| coordinator.instance_id)
        } else {
            None
        };
        let notice = recipient.map(|recipient| {
            let message_id = format!("{}-notice", proposal.proposal_id);
            proposal.coordinator_notice = Some(message_id.clone());
            ChatMessage { id: message_id, sequence: 0, author: MessageAuthor::Lab, instance_id: proposal.proposed_by.actor.instance_id.clone(), task_id: proposal.request.origin.as_ref().map(|origin| origin.task_id.clone()), run_id: proposal.request.origin.as_ref().and_then(|origin| origin.run_id.clone()), kind: MessageKind::Status, text: format!("实验台账结果提案已保存，等待核对采纳。\n台账：{} v{}\n提案：{}\n实验／指标：{} / {}\n原值：{}\n{}理由：{}\n用 lab_experiment_ledger_read 读取确切台账版本及提案，再按原控制模式决定采纳或不采纳。保存提案没有改变台账或Task要求。", proposal.request.material_id, proposal.request.base_version, proposal.proposal_id, proposal.request.values.experiment, proposal.request.values.metric, proposal.request.values.value, proposal.request.values.environment_summary.as_deref().map(|env| format!("环境：{env}\n")).unwrap_or_default(), proposal.request.change_note), delivery: MessageDelivery::Queued, turn_id: None, recipient: Some(recipient), source_outbox: None, target_run: None }
        });
        let record = LedgerCommand {
            canonical,
            intent: None,
            material: None,
            proposal: Some(proposal.clone()),
            failure: None,
        };
        self.conversation
            .commit_ledger_proposal(command, &record, &proposal, notice.as_ref())?;
        Ok(proposal)
    }

    fn validate_ledger_origin(
        &self,
        origin: &MaterialOrigin,
        actor: &ExperimentLedgerActor,
    ) -> Result<(), E> {
        let task = self
            .application
            .task(&TaskId::new(&origin.task_id).map_err(|_| E::InvalidInput)?)
            .map_err(app_error)?
            .task;
        if !task
            .revisions()
            .iter()
            .any(|revision| revision.number.get() == origin.revision)
        {
            return Err(E::InvalidInput);
        }
        if let Some(run) = &origin.run_id
            && !task.runs().iter().any(|value| {
                value.id.as_str() == run
                    && (value.dispatched_revision.get() == origin.revision
                        || value
                            .adopted_revisions
                            .iter()
                            .any(|revision| revision.get() == origin.revision))
            })
        {
            return Err(E::InvalidInput);
        }
        if actor.actor.role == "coordinator"
            && task.coordinator().map(|value| value.as_str()) != actor.actor.instance_id.as_deref()
        {
            return Err(E::Forbidden);
        }
        Ok(())
    }

    pub(super) fn ledger_worker_origin(
        &self,
        worker: &WorkerAssignment,
    ) -> Result<MaterialOrigin, E> {
        let task = self
            .application
            .task(&TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?)
            .map_err(app_error)?
            .task;
        if task.control() != TaskControl::Active {
            return Err(E::InvalidTransition);
        }
        let run = task
            .runs()
            .iter()
            .find(|run| run.id.as_str() == worker.run_id)
            .ok_or(E::NotFound)?;
        if !run.is_live()
            || run.instance_id.as_str() != worker.instance_id
            || run.revision_for_progress().get() != worker.revision
        {
            return Err(E::Forbidden);
        }
        Ok(MaterialOrigin {
            task_id: worker.task_id.clone(),
            run_id: Some(worker.run_id.clone()),
            revision: run.revision_for_progress().get(),
        })
    }

    fn ledger_sources(
        &self,
        sources: &[MaterialRef],
        worker: Option<&WorkerAssignment>,
    ) -> Result<Vec<ExperimentLedgerSource>, E> {
        let assigned = if let Some(worker) = worker {
            let origin = self.ledger_worker_origin(worker)?;
            let before = origin.revision.checked_add(1).ok_or(E::InvalidInput)?;
            let page = self
                .application
                .run_material_page(
                    &TaskId::new(&worker.task_id).map_err(|_| E::InvalidInput)?,
                    &worker.run_id,
                    Some(before),
                    1,
                    None,
                    1,
                )
                .map_err(app_error)?;
            page.input_groups
                .into_iter()
                .find(|group| group.revision == origin.revision)
                .map(|group| group.inputs)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        sources
            .iter()
            .map(|reference| {
                let value = self.material(&reference.material_id, Some(&reference.version))?;
                if let Some(worker) = worker {
                    let own_output = value.origin.as_ref().is_some_and(|origin| {
                        origin.task_id == worker.task_id
                            && origin.run_id.as_deref() == Some(worker.run_id.as_str())
                    });
                    let adopted_input = assigned.iter().any(|input| {
                        input.material_id == reference.material_id
                            && input.version == reference.version
                            && input.adopted_turn_id.is_some()
                    });
                    if !own_output && !adopted_input {
                        return Err(E::Forbidden);
                    }
                }
                Ok(ExperimentLedgerSource {
                    project_id: self.registration.project_id.clone(),
                    conversation_id: self.conversation_registration.conversation_id.clone(),
                    material: reference.clone(),
                    title: value.title,
                    origin: value.origin,
                    shared_source: value.shared_source,
                })
            })
            .collect()
    }

    pub fn accept_experiment_ledger(
        &mut self,
        command: &str,
        request: ExperimentLedgerAccept,
    ) -> Result<MaterialView, E> {
        self.task_action_credential(None)?;
        self.accept_ledger_as(command, request, self.ledger_actor("user", None, None)?)
    }

    pub(super) fn accept_ledger_as(
        &mut self,
        command: &str,
        request: ExperimentLedgerAccept,
        actor: ExperimentLedgerActor,
    ) -> Result<MaterialView, E> {
        valid_id(command)?;
        request.validate()?;
        let canonical = encode(&("accept", &request, &actor.actor, &actor.source_turn_id))?;
        if let Some(saved) = self
            .conversation
            .ledger_command(command, Some(&canonical))?
        {
            return self.finish_ledger_intent(command, saved);
        }
        self.ensure_handoff_idle()?;
        let proposal = self.conversation.ledger_proposal(&request.proposal_id)?;
        if proposal.decision.is_some() {
            return Err(E::InvalidTransition);
        }
        let base = self.experiment_ledger(&proposal.request.material_id, None)?;
        if base.pending_command_id.is_some() {
            return Err(E::Busy);
        }
        if base.material.version != request.expected_version
            || proposal.request.base_version != request.expected_version
        {
            return Err(E::VersionConflict);
        }
        let expected = prismlab_application::customization_version(&request.expected_version)
            .map_err(app_error)?;
        let version = expected
            .checked_add(1)
            .filter(|value| *value <= i64::MAX as u64)
            .ok_or(E::InvalidInput)?
            .to_string();
        let mut document = base.document;
        let mut values = proposal.request.values.clone();
        values.normalize();
        let change = ExperimentLedgerChange {
            proposal_id: proposal.proposal_id.clone(),
            values,
            change_note: proposal.request.change_note.clone(),
            acceptance_note: request.change_note.clone(),
            base: MaterialRef {
                material_id: base.material.material_id.clone(),
                version: base.material.version,
            },
            result: MaterialRef {
                material_id: base.material.material_id.clone(),
                version,
            },
            proposed_by: proposal.proposed_by.clone(),
            accepted_by: actor.clone(),
            origin: proposal.request.origin.clone(),
            sources: proposal.sources.clone(),
        };
        if proposal.request.entry_id.is_some() {
            document
                .entries
                .iter_mut()
                .find(|entry| entry.entry_id == proposal.entry_id)
                .ok_or(E::NotFound)?
                .history
                .push(change);
        } else {
            document.entries.push(ExperimentLedgerEntry {
                entry_id: proposal.entry_id.clone(),
                history: vec![change],
            });
        }
        // Input relations only contain references in this conversation. Full
        // imported provenance stays namespaced in the structured document.
        let mut inputs = BTreeSet::new();
        for entry in &document.entries {
            for history in &entry.history {
                for source in &history.sources {
                    if source.project_id == self.registration.project_id
                        && source.conversation_id == self.conversation_registration.conversation_id
                    {
                        inputs.insert(source.material.clone());
                    }
                }
            }
        }
        if inputs.len() > 100 {
            return Err(E::ExperimentLedgerCapacity);
        }
        let draft = MaterialDraft {
            title: base.material.title,
            category: base.material.category,
            tags: base.material.tags,
            content: MaterialSource::Markdown {
                text: document::render(&document)?,
            },
            change_note: request.change_note,
            origin: None,
            inputs: inputs.into_iter().collect(),
        };
        draft.validate().map_err(app_error)?;
        let record = LedgerCommand {
            canonical,
            intent: Some(LedgerIntent {
                material_id: proposal.request.material_id,
                expected_version: Some(expected),
                draft,
                actor,
                proposal_id: Some(proposal.proposal_id),
            }),
            material: None,
            proposal: None,
            failure: None,
        };
        self.conversation.begin_ledger_write(command, &record)?;
        self.finish_ledger_intent(command, record)
    }

    pub fn decline_experiment_ledger(
        &mut self,
        command: &str,
        request: ExperimentLedgerDecline,
    ) -> Result<ExperimentLedgerProposal, E> {
        self.task_action_credential(None)?;
        self.decline_ledger_as(command, request, self.ledger_actor("user", None, None)?)
    }

    pub(super) fn decline_ledger_as(
        &mut self,
        command: &str,
        request: ExperimentLedgerDecline,
        actor: ExperimentLedgerActor,
    ) -> Result<ExperimentLedgerProposal, E> {
        valid_id(command)?;
        valid_id(&request.proposal_id)?;
        super::text(&request.change_note, 4096, false)?;
        let canonical = encode(&("decline", &request, &actor.actor, &actor.source_turn_id))?;
        if let Some(saved) = self
            .conversation
            .ledger_command(command, Some(&canonical))?
        {
            return saved.proposal.ok_or(E::CorruptStore);
        }
        let mut proposal = self.conversation.ledger_proposal(&request.proposal_id)?;
        if proposal.decision.is_some() {
            return Err(E::InvalidTransition);
        }
        proposal.decision = Some(ExperimentLedgerDecision {
            outcome: "declined".into(),
            decided_by: actor,
            change_note: request.change_note,
            material: None,
            superseded_by: None,
        });
        let record = LedgerCommand {
            canonical,
            intent: None,
            material: None,
            proposal: Some(proposal.clone()),
            failure: None,
        };
        self.conversation
            .decline_ledger_proposal(command, &record, &proposal)?;
        Ok(proposal)
    }

    /// Completes one already recorded user/coordinator decision. It never
    /// reinterprets a new proposal or changes the saved base/actor/body.
    pub fn resume_experiment_ledger(&mut self, command: &str) -> Result<MaterialView, E> {
        self.task_action_credential(None)?;
        valid_id(command)?;
        let record = self
            .conversation
            .ledger_command(command, None)?
            .ok_or(E::NotFound)?;
        self.finish_ledger_intent(command, record)
    }

    fn finish_ledger_intent(
        &mut self,
        command: &str,
        mut record: LedgerCommand,
    ) -> Result<MaterialView, E> {
        if let Some(material) = &record.material {
            return Ok(material.clone());
        }
        if let Some(failure) = &record.failure {
            return Err(match failure.as_str() {
                "version_conflict" => E::VersionConflict,
                "forbidden" => E::Forbidden,
                "not_found" => E::NotFound,
                "idempotency_conflict" => E::IdempotencyConflict,
                _ => E::InvalidInput,
            });
        }
        let intent = record.intent.as_ref().ok_or(E::InvalidInput)?.clone();
        self.ensure_handoff_idle()?;
        let credential = match intent.actor.actor.role.as_str() {
            "user" => self.task_action_credential(None)?,
            "coordinator" => self.task_action_credential(Some(
                intent
                    .actor
                    .actor
                    .instance_id
                    .as_deref()
                    .ok_or(E::CorruptStore)?,
            ))?,
            _ => return Err(E::CorruptStore),
        };
        // Replay is checked before CAS, preserving a committed Material after
        // a crash between the application commit and the control receipt.
        let outcome = match self.application.material_replay(
            &credential,
            command,
            &intent.material_id,
            intent.expected_version,
            &intent.draft,
        ) {
            Ok(Some(saved)) => Ok(saved),
            Ok(None) => {
                let text = match &intent.draft.content {
                    MaterialSource::Markdown { text } => text,
                    _ => return Err(E::CorruptStore),
                };
                let prepared = PreparedMaterialContent {
                    view: MaterialContentView {
                        media_type: "text/markdown; charset=utf-8".into(),
                        byte_length: text.len().to_string(),
                        file_name: None,
                        source_path: None,
                        external_url: None,
                        preview: "text".into(),
                        text: Some(text.clone()),
                    },
                    snapshot_file: None,
                    captured_digest: None,
                };
                self.application
                    .write_material(
                        &credential,
                        command,
                        &intent.material_id,
                        intent.expected_version,
                        intent.draft.clone(),
                        prepared,
                        intent.actor.at_ms.parse().map_err(|_| E::CorruptStore)?,
                    )
                    .map_err(app_error)
            }
            Err(error) => Err(app_error(error)),
        };
        match outcome {
            Ok(material) => {
                let decision = intent
                    .proposal_id
                    .as_ref()
                    .map(|_| ExperimentLedgerDecision {
                        outcome: "accepted".into(),
                        decided_by: intent.actor,
                        change_note: intent.draft.change_note,
                        material: Some(MaterialRef {
                            material_id: material.material_id.clone(),
                            version: material.version.clone(),
                        }),
                        superseded_by: None,
                    });
                record.material = Some(material.clone());
                self.conversation
                    .finish_ledger_write(command, &record, decision)?;
                Ok(material)
            }
            Err(
                error @ (E::VersionConflict
                | E::Forbidden
                | E::InvalidInput
                | E::NotFound
                | E::IdempotencyConflict),
            ) => {
                record.failure = Some(
                    match error {
                        E::VersionConflict => "version_conflict",
                        E::Forbidden => "forbidden",
                        E::NotFound => "not_found",
                        E::IdempotencyConflict => "idempotency_conflict",
                        _ => "invalid_input",
                    }
                    .into(),
                );
                self.conversation
                    .finish_ledger_write(command, &record, None)?;
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn experiment_ledger_tool(
        &mut self,
        command: &str,
        turn: &str,
        name: &str,
        args: serde_json::Value,
        role: MessageAuthor,
        instance: &str,
        worker: Option<&WorkerAssignment>,
    ) -> Result<serde_json::Value, E> {
        if self.state()?.control != LabControl::Active {
            return Err(E::InvalidTransition);
        }
        if !matches!(role, MessageAuthor::Coordinator | MessageAuthor::Executor) {
            return Err(E::Forbidden);
        }
        if role == MessageAuthor::Executor {
            let worker = worker.ok_or(E::Forbidden)?;
            if worker.instance_id != instance {
                return Err(E::Forbidden);
            }
            self.ledger_worker_origin(worker)?;
        }
        if role == MessageAuthor::Coordinator {
            self.task_action_credential(Some(instance))?;
        }
        let actor = self.ledger_actor(
            if role == MessageAuthor::Coordinator {
                "coordinator"
            } else {
                "executor"
            },
            Some(instance),
            Some(turn),
        )?;
        tools_dispatch(self, command, name, args, role, actor, worker)
    }
}

fn tools_dispatch(
    owner: &mut ProjectController,
    command: &str,
    name: &str,
    args: serde_json::Value,
    role: MessageAuthor,
    actor: ExperimentLedgerActor,
    worker: Option<&WorkerAssignment>,
) -> Result<serde_json::Value, E> {
    use serde_json::json;
    match name {
        "lab_experiment_ledger_list" => {
            if args.as_object().is_none_or(|fields| !fields.is_empty()) {
                return Err(E::InvalidInput);
            }
            let list = owner.experiment_ledgers()?;
            Ok(
                json!({"items":list.items.into_iter().map(|value|json!({"material_id":value.material_id,"version":value.version,"title":value.title})).collect::<Vec<_>>(),"pending":list.pending}),
            )
        }
        "lab_experiment_ledger_read" => {
            let request: super::ExperimentLedgerRead =
                serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
            request.validate()?;
            Ok(json!(owner.experiment_ledger_page(
                &request.material_id,
                Some(&request.version),
                request.after.as_deref(),
                request.limit.unwrap_or(20)
            )?))
        }
        "lab_create_experiment_ledger" if role == MessageAuthor::Coordinator => {
            Ok(json!(owner.create_ledger_as(
                command,
                serde_json::from_value(args).map_err(|_| E::InvalidInput)?,
                actor
            )?))
        }
        "lab_propose_experiment_ledger" => Ok(json!(owner.propose_ledger_as(
            command,
            serde_json::from_value(args).map_err(|_| E::InvalidInput)?,
            actor,
            worker
        )?)),
        "lab_accept_experiment_ledger_proposal" if role == MessageAuthor::Coordinator => {
            Ok(json!(owner.accept_ledger_as(
                command,
                serde_json::from_value(args).map_err(|_| E::InvalidInput)?,
                actor
            )?))
        }
        "lab_decline_experiment_ledger_proposal" if role == MessageAuthor::Coordinator => {
            Ok(json!(owner.decline_ledger_as(
                command,
                serde_json::from_value(args).map_err(|_| E::InvalidInput)?,
                actor
            )?))
        }
        _ => Err(E::Forbidden),
    }
}
