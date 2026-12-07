//! Coordinator proposals that change an existing Task, never its execution.
//! Application commands remain the sole owner of revisions and reopen history.

use prismlab_application::{Command, CommandRequest, ReopenTo, Requirements, ReviewPolicy};
use prismlab_domain::{
    DecisionActor, InstanceId, ReopenDestination, RevisionNumber, Task, TaskControl, TaskId,
    TaskRequirements,
};
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{CollaborationError as E, *};

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RequirementsInput {
    goal: String,
    work_scope: String,
    deliverables: Vec<String>,
    acceptance_criteria: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fine_rules: Option<prismlab_application::FineToolRules>,
}

impl RequirementsInput {
    fn domain(&self) -> Result<TaskRequirements, E> {
        if let Some(rules) = &self.fine_rules {
            rules.validate().map_err(app_error)?;
        }
        valid_text(&self.goal)?;
        valid_text(&self.work_scope)?;
        for values in [&self.deliverables, &self.acceptance_criteria] {
            if values.len() > 100 {
                return Err(E::InvalidInput);
            }
            for value in values {
                valid_text(value)?;
            }
        }
        TaskRequirements::new(
            self.goal.clone(),
            self.work_scope.clone(),
            self.deliverables.clone(),
            self.acceptance_criteria.clone(),
        )
        .map_err(|error| app_error(error.into()))
    }
    fn application(&self) -> Requirements {
        Requirements {
            goal: self.goal.clone(),
            work_scope: self.work_scope.clone(),
            deliverables: self.deliverables.clone(),
            acceptance_criteria: self.acceptance_criteria.clone(),
            fine_rules: self.fine_rules.clone(),
        }
    }
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Destination {
    Review,
    Rework,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReopenRequest {
    task_id: String,
    expected_version: String,
    destination: Destination,
    reason: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReviseRequest {
    task_id: String,
    expected_version: String,
    expected_revision: u32,
    requirements: RequirementsInput,
    reason: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "operation", content = "request", rename_all = "snake_case")]
enum Mutation {
    Reopen(ReopenRequest),
    Revise(ReviseRequest),
}

impl Mutation {
    fn parse(name: &str, args: Value) -> Result<Self, E> {
        let value = match name {
            "lab_reopen_task" => {
                Self::Reopen(serde_json::from_value(args).map_err(|_| E::InvalidInput)?)
            }
            "lab_revise_task" => {
                Self::Revise(serde_json::from_value(args).map_err(|_| E::InvalidInput)?)
            }
            _ => return Err(E::InvalidInput),
        };
        // Existing Task identities keep the domain contract, including length.
        TaskId::new(value.task()).map_err(|_| E::InvalidInput)?;
        value.version()?;
        valid_text(value.reason())?;
        if let Self::Revise(request) = &value {
            RevisionNumber::new(request.expected_revision).map_err(|_| E::InvalidInput)?;
            request.requirements.domain()?;
        }
        Ok(value)
    }
    fn task(&self) -> &str {
        match self {
            Self::Reopen(r) => &r.task_id,
            Self::Revise(r) => &r.task_id,
        }
    }
    fn reason(&self) -> &str {
        match self {
            Self::Reopen(r) => &r.reason,
            Self::Revise(r) => &r.reason,
        }
    }
    fn version(&self) -> Result<u64, E> {
        let value = match self {
            Self::Reopen(r) => &r.expected_version,
            Self::Revise(r) => &r.expected_version,
        };
        let parsed = prismlab_application::customization_version(value).map_err(app_error)?;
        if value != &parsed.to_string() {
            return Err(E::InvalidInput);
        }
        Ok(parsed)
    }
    fn label(&self) -> &'static str {
        match self {
            Self::Reopen(_) => "重新打开任务",
            Self::Revise(_) => "修订任务要求",
        }
    }
    fn name(&self) -> &'static str {
        match self {
            Self::Reopen(_) => "reopen",
            Self::Revise(_) => "revise",
        }
    }
    fn command(&self) -> Command {
        match self {
            Self::Reopen(r) => Command::Reopen {
                destination: match r.destination {
                    Destination::Review => ReopenTo::Review,
                    Destination::Rework => ReopenTo::Rework,
                },
                reason: r.reason.clone(),
            },
            Self::Revise(r) => Command::Revise {
                revision: r.expected_revision,
                requirements: r.requirements.application(),
                reason: r.reason.clone(),
            },
        }
    }
    fn preview(&self, task: &Task, coordinator: &str) -> Result<u32, E> {
        let mut candidate = task.clone();
        match self {
            Self::Reopen(r) => {
                candidate
                    .reopen(
                        DecisionActor::Coordinator(
                            InstanceId::new(coordinator).map_err(|_| E::InvalidInput)?,
                        ),
                        match r.destination {
                            Destination::Review => ReopenDestination::Review,
                            Destination::Rework => ReopenDestination::Rework,
                        },
                        r.reason.clone(),
                    )
                    .map_err(|error| app_error(error.into()))?;
                Ok(candidate.current_revision().number.get())
            }
            Self::Revise(r) => candidate
                .revise(
                    RevisionNumber::new(r.expected_revision).map_err(|_| E::InvalidInput)?,
                    r.requirements.domain()?,
                    r.reason.clone(),
                )
                .map(|revision| revision.get())
                .map_err(|error| app_error(error.into())),
        }
    }
    fn changes_protected_requirements(
        &self,
        task: &Task,
        fine_rules: &prismlab_application::FineToolRules,
    ) -> bool {
        let Self::Revise(r) = self else {
            return false;
        };
        let original = &task.current_revision().requirements;
        r.requirements.goal != original.goal()
            || r.requirements.work_scope != original.work_scope()
            || r.requirements.acceptance_criteria != original.acceptance_criteria()
            || r.requirements
                .fine_rules
                .as_ref()
                .is_some_and(|rules| rules != fine_rules)
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct MutationIntent {
    coordinator: String,
    mutation: Mutation,
    revision: u32,
    requires_approval: bool,
    summary: String,
}

impl MutationIntent {
    fn command_request(&self, call: &str) -> Result<CommandRequest, E> {
        Ok(CommandRequest {
            id: format!("{call}-task-mutation"),
            task_id: TaskId::new(self.mutation.task()).map_err(|_| E::InvalidInput)?,
            expected_version: Some(self.mutation.version()?),
            command: self.mutation.command(),
        })
    }
    fn receipt(&self, version: u64) -> Value {
        json!({"task_id":self.mutation.task(),"operation":self.mutation.name(),"version":version.to_string(),
            "revision":self.revision,"state":match &self.mutation {
                Mutation::Reopen(r) => match r.destination { Destination::Review => "reopened_for_review", Destination::Rework => "reopened_for_rework" },
                Mutation::Revise(_) => "revised",
            },"applied":true})
    }
}

pub(crate) fn task_mutation_permission_summary(kind: &str, payload: &Value) -> Option<String> {
    let name = kind.strip_prefix("mcp__prismlab__")?;
    let mut normalized_payload = payload.clone();
    if name == "lab_revise_task" {
        crate::tools::merge_flat_requirements(&mut normalized_payload).ok()?;
    }
    let mutation = Mutation::parse(name, normalized_payload.clone()).ok()?;
    Some(format!(
        "{}提案（{kind}）\n{}",
        mutation.label(),
        serde_json::to_string_pretty(&normalized_payload).ok()?
    ))
}

impl ProjectController {
    pub(crate) fn mutation_admission(&self, call: &str, coordinator: &str) -> Result<(), E> {
        self.coordinator_tool_admission(call, coordinator)?;
        let state = self.state()?;
        if state.authorization.turns_exhausted() {
            return Err(E::BudgetExhausted);
        }
        Ok(())
    }

    /// Validate a mutation from the original coordinator turn. Persisting its
    /// plan consumes no further input; callers that schedule work check budget separately.
    pub(crate) fn coordinator_tool_admission(
        &self,
        call: &str,
        coordinator: &str,
    ) -> Result<(), E> {
        self.ensure_handoff_idle()?;
        let state = self.state()?;
        if self.shutdown_requested || state.control != LabControl::Active {
            return Err(E::InvalidTransition);
        }
        if state
            .coordinator
            .as_ref()
            .is_none_or(|value| value.instance_id != coordinator)
        {
            return Err(E::Forbidden);
        }
        if !state.authorization.native_config || !state.authorization.model_calls {
            return Err(E::AuthorizationRequired);
        }
        // The bridge journal binds this proposal to its original native turn.
        // A scoped stop is authoritative even if interrupt enqueue failed, and
        // must not be replaced by the coordinator's later session or turn.
        let (session, turn, _, _) = self
            .conversation
            .tool_request::<(String, String, IgnoredAny, IgnoredAny)>(call)?
            .ok_or(E::CorruptStore)?;
        let source = self.conversation.turn(&turn)?;
        if source.session_id != session
            || source.instance_id != coordinator
            || source.role != MessageAuthor::Coordinator
        {
            return Err(E::Forbidden);
        }
        let binding = ControlBinding {
            session_id: session,
            attempt_id: source.attempt_id,
            turn_id: Some(turn),
        };
        if state
            .scoped_controls
            .values()
            .flatten()
            .any(|stopped| stopped == &binding)
            || self
                .channels
                .get(&binding.session_id)
                .is_some_and(|channel| {
                    channel.context.attempt_id == binding.attempt_id
                        && channel.turn == binding.turn_id
                        && channel.interruption_requested()
                })
        {
            return Err(E::InvalidTransition);
        }
        Ok(())
    }

    fn mutation_needs_approval(&self, mutation: &Mutation, task: &Task) -> Result<bool, E> {
        let fine_rules = self
            .application
            .task_fine_rules(task.id(), task.current_revision().number.get())
            .map_err(app_error)?;
        Ok(self.state()?.mode == ControlMode::Fine
            || mutation.changes_protected_requirements(task, &fine_rules)
            || matches!(mutation, Mutation::Reopen(_))
                && self
                    .application
                    .task_customization(task.id())
                    .map_err(app_error)?
                    .is_some_and(|value| value.review_policy == ReviewPolicy::UserRequired))
    }

    pub(crate) fn task_mutation_tool(
        &mut self,
        call: &str,
        name: &str,
        args: Value,
        coordinator: &str,
    ) -> Result<Value, E> {
        let mutation = Mutation::parse(name, args)?;
        let key = format!("{call}-mutation-intent");
        let intent: MutationIntent = if let Some(saved) = self
            .conversation
            .begin_tool(&key, &(coordinator, &mutation))?
        {
            serde_json::from_value(saved).map_err(|_| E::CorruptStore)?
        } else {
            self.mutation_admission(call, coordinator)?;
            let view = self
                .application
                .task(&TaskId::new(mutation.task()).map_err(|_| E::InvalidInput)?)
                .map_err(app_error)?;
            if view
                .task
                .coordinator()
                .is_none_or(|value| value.as_str() != coordinator)
            {
                return Err(E::Forbidden);
            }
            if view.task.control() != TaskControl::Active {
                return Err(E::InvalidTransition);
            }
            if mutation.version()? != view.version {
                return Err(E::VersionConflict);
            }
            let revision = mutation.preview(&view.task, coordinator)?;
            let requires_approval = self.mutation_needs_approval(&mutation, &view.task)?;
            let summary = format!(
                "{}\n{}\n当前要求：{}\n批准本请求不派发新运行，也不投递新要求。",
                mutation.label(),
                serde_json::to_string_pretty(&mutation).map_err(|_| E::InvalidInput)?,
                json!({"revision":view.task.current_revision().number.get(),"goal":view.task.current_revision().requirements.goal(),
                    "work_scope":view.task.current_revision().requirements.work_scope(),"deliverables":view.task.current_revision().requirements.deliverables(),
                    "acceptance_criteria":view.task.current_revision().requirements.acceptance_criteria()})
            );
            let intent = MutationIntent {
                coordinator: coordinator.into(),
                mutation,
                revision,
                requires_approval,
                summary,
            };
            self.conversation.finish_tool(&key, &json!(intent))?;
            intent
        };
        if intent.requires_approval {
            let payload = json!({"intent":intent,"call":call,"allow_available":true});
            let proposal = format!("{call}-mutation-proposal");
            if !self
                .conversation
                .decision_replay(&proposal, None, &payload)?
            {
                self.mutation_admission(call, coordinator)?;
                let view = self
                    .application
                    .task(&TaskId::new(intent.mutation.task()).map_err(|_| E::InvalidInput)?)
                    .map_err(app_error)?;
                if view.version != intent.mutation.version()? {
                    return Err(E::VersionConflict);
                }
                if view.task.control() != TaskControl::Active {
                    return Err(E::InvalidTransition);
                }
            }
            self.conversation
                .decide(&proposal, None, &payload, |state| {
                    state.approvals.insert(
                        call.into(),
                        Approval {
                            id: call.into(),
                            task_id: Some(intent.mutation.task().into()),
                            instance_id: coordinator.into(),
                            kind: "task_mutation".into(),
                            summary: intent.summary.clone(),
                            payload: payload.clone(),
                            decision: None,
                        },
                    );
                    Ok(())
                })?;
            let approval = self
                .state()?
                .approvals
                .remove(call)
                .ok_or(E::CorruptStore)?;
            if approval.decision == Some(true) && !approval.payload["result"].is_null() {
                return Ok(approval.payload["result"].clone());
            }
            Ok(
                json!({"task_id":intent.mutation.task(),"approval_id":call,"operation":intent.mutation.name(),"state":match approval.decision { None => "awaiting_approval", Some(false) => "denied", Some(true) => "approved_pending_apply" }}),
            )
        } else {
            let result = self.apply_task_mutation(call, &intent, false)?;
            self.mutation_feedback(call, &intent, true, Some(&result), None)?;
            Ok(result)
        }
    }

    fn apply_task_mutation(
        &mut self,
        call: &str,
        intent: &MutationIntent,
        human_approved: bool,
    ) -> Result<Value, E> {
        let credential = self.task_action_credential(if human_approved {
            None
        } else {
            Some(&intent.coordinator)
        })?;
        let request = intent.command_request(call)?;
        if let Some(result) = self
            .application
            .command_result(&credential, &request)
            .map_err(app_error)?
        {
            if matches!(&intent.mutation, Mutation::Revise(_)) {
                self.recover_member_revision_command(
                    call,
                    &request,
                    intent.revision,
                    if human_approved {
                        None
                    } else {
                        Some(&intent.coordinator)
                    },
                )?;
            }
            return Ok(intent.receipt(result.version));
        }
        self.mutation_admission(call, &intent.coordinator)?;
        let view = self.application.task(&request.task_id).map_err(app_error)?;
        if view
            .task
            .coordinator()
            .is_none_or(|value| value.as_str() != intent.coordinator)
        {
            return Err(E::Forbidden);
        }
        if view.task.control() != TaskControl::Active {
            return Err(E::InvalidTransition);
        }
        if !human_approved && self.mutation_needs_approval(&intent.mutation, &view.task)? {
            return Err(E::AuthorizationRequired);
        }
        let result = if matches!(&intent.mutation, Mutation::Revise(_)) {
            self.execute_member_revision_command(
                call,
                request,
                intent.revision,
                if human_approved {
                    None
                } else {
                    Some(&intent.coordinator)
                },
            )?
        } else {
            self.application
                .execute(&credential, request)
                .map_err(app_error)?
        };
        Ok(intent.receipt(result.version))
    }

    pub(crate) fn bootstrap_member_revision_sources(&mut self) -> Result<(), E> {
        let records = {
            let mut statement = self.conversation.connection.prepare(
                "SELECT id,request,result FROM tool_calls WHERE substr(id,-16)='-mutation-intent' AND result IS NOT NULL",
            )?;
            statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?
        };
        let mut intents = Vec::new();
        for (id, request, record) in records {
            let call = id
                .strip_suffix("-mutation-intent")
                .ok_or(E::CorruptStore)?
                .to_owned();
            let Some((source, args)) = self
                .conversation
                .native_member_source_call(&call, "lab_revise_task")?
            else {
                continue;
            };
            let Ok(mutation) = Mutation::parse("lab_revise_task", args) else {
                continue;
            };
            if request != crate::store::encode(&(source.instance_id.as_str(), &mutation))? {
                continue;
            }
            let intent: MutationIntent =
                serde_json::from_str(&record).map_err(|_| E::CorruptStore)?;
            if intent.coordinator != source.instance_id
                || crate::store::encode(&intent.mutation)? != crate::store::encode(&mutation)?
            {
                return Err(E::CorruptStore);
            }
            if matches!(&intent.mutation, Mutation::Revise(_)) {
                intents.push((call, intent));
            }
        }
        intents.sort_by(|a, b| {
            (a.1.mutation.task(), a.1.revision).cmp(&(b.1.mutation.task(), b.1.revision))
        });
        for (call, intent) in intents {
            let request = intent.command_request(&call)?;
            for coordinator in [None, Some(intent.coordinator.as_str())] {
                match self.recover_member_revision_command(
                    &call,
                    &request,
                    intent.revision,
                    coordinator,
                ) {
                    Ok(true) => break,
                    Ok(false) | Err(E::IdempotencyConflict) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(())
    }

    pub(crate) fn approve_task_mutation(
        &mut self,
        command: &str,
        id: &str,
        allow: bool,
    ) -> Result<(), E> {
        let key = format!("task-mutation-approval-{command}");
        if self.conversation.begin_tool(&key, &(id, allow))?.is_some() {
            return Ok(());
        }
        let approval = self
            .state()?
            .approvals
            .get(id)
            .cloned()
            .ok_or(E::NotFound)?;
        if approval.kind != "task_mutation"
            || approval.payload["resolved"] == true
            || approval.payload["invalidated"] == true
        {
            return Err(E::InvalidTransition);
        }
        let intent: MutationIntent = serde_json::from_value(approval.payload["intent"].clone())
            .map_err(|_| E::CorruptStore)?;
        let call = approval.payload["call"].as_str().ok_or(E::CorruptStore)?;
        if !intent.requires_approval || approval.task_id.as_deref() != Some(intent.mutation.task())
        {
            return Err(E::CorruptStore);
        }
        self.conversation
            .decision_replay(command, None, &("task-mutation-approval", id, allow))?;
        let changing_decision = match approval.decision {
            None => true,
            Some(previous) if previous == allow => false,
            Some(true) if !allow => {
                // A failed, unapplied approval can be withdrawn. Never infer
                // that from a transport error: read the application journal.
                let credential = self.task_action_credential(None)?;
                if self
                    .application
                    .command_result(&credential, &intent.command_request(call)?)
                    .map_err(app_error)?
                    .is_some()
                {
                    return Err(E::InvalidTransition);
                }
                true
            }
            _ => return Err(E::InvalidTransition),
        };
        if changing_decision {
            self.ensure_handoff_idle()?;
            if allow {
                self.mutation_admission(call, &intent.coordinator)?;
            }
            self.conversation.decide(
                command,
                None,
                &("task-mutation-approval", id, allow),
                |state| {
                    let approval = state.approvals.get_mut(id).ok_or(E::NotFound)?;
                    if approval.payload["human_decisions"].is_null() {
                        approval.payload["human_decisions"] = json!([]);
                        if let Some(previous) = approval.decision {
                            let prior = json!({"command_id":approval.payload["decision_command"],"allow":previous});
                            approval.payload["human_decisions"].as_array_mut().ok_or(E::CorruptStore)?.push(prior);
                        }
                    }
                    approval.payload["human_decisions"].as_array_mut().ok_or(E::CorruptStore)?.push(json!({"command_id":command,"allow":allow}));
                    approval.decision = Some(allow);
                    approval.payload["decision_command"] = json!(command);
                    approval.payload["response_delivery"] = json!("not_queued");
                    approval.payload["effect_state"] = json!(if allow { "unknown" } else { "not_applied" });
                    Ok(())
                },
            )?;
        }
        let result = if allow {
            match self.apply_task_mutation(call, &intent, true) {
                Ok(result) => Some(result),
                Err(error) => {
                    let effect_state =
                        match self.task_action_credential(None).and_then(|credential| {
                            self.application
                                .command_result(&credential, &intent.command_request(call)?)
                                .map_err(app_error)
                        }) {
                            Ok(Some(_)) => "applied",
                            Ok(None) => "not_applied",
                            Err(_) => "unknown",
                        };
                    self.conversation.decide(
                        &format!("{key}-error-{error:?}-{effect_state}"),
                        None,
                        &error.to_string(),
                        |state| {
                            let approval = state.approvals.get_mut(id).ok_or(E::NotFound)?;
                            approval.payload["last_error"] = json!(error.to_string());
                            approval.payload["effect_state"] = json!(effect_state);
                            Ok(())
                        },
                    )?;
                    self.mutation_message(
                        &format!("{call}-task-mutation-failure-{error:?}"),
                        &intent,
                        format!("任务 {} 的{}请求尚未完成：{error}。请读取原任务的当前状态后处理；本次失败没有批准新的运行或替代任务。", intent.mutation.task(), intent.mutation.label()),
                    )?;
                    return Err(error);
                }
            }
        } else {
            None
        };
        self.mutation_feedback(
            call,
            &intent,
            allow,
            result.as_ref(),
            approval.payload["deny_reason"].as_str(),
        )?;
        self.conversation.decide(
            &format!("{key}-completed"),
            None,
            &(id, allow, &result),
            |state| {
                let approval = state.approvals.get_mut(id).ok_or(E::NotFound)?;
                approval.payload["response_delivery"] = json!("queued");
                approval.payload["effect_state"] =
                    json!(if allow { "applied" } else { "not_applied" });
                approval.payload["last_error"] = Value::Null;
                approval.payload["result"] = json!(result);
                Ok(())
            },
        )?;
        self.conversation
            .finish_tool(&key, &json!({"completed":true}))?;
        Ok(())
    }

    fn mutation_feedback(
        &mut self,
        call: &str,
        intent: &MutationIntent,
        allow: bool,
        result: Option<&Value>,
        reason: Option<&str>,
    ) -> Result<(), E> {
        let mut text = if allow {
            let version = result.ok_or(E::CorruptStore)?["version"]
                .as_str()
                .ok_or(E::CorruptStore)?;
            format!(
                "原任务 {} 的{}已生效（要求 r{}，任务版本 {}）。\n后续执行仍需独立派发或修订投递。",
                intent.mutation.task(),
                intent.mutation.label(),
                intent.revision,
                version
            )
        } else {
            format!(
                "用户拒绝了任务 {} 的{}提案；任务没有因本请求改变。请根据当前要求继续，不把拒绝视为执行授权。",
                intent.mutation.task(),
                intent.mutation.label()
            )
        };
        if !allow && let Some(reason) = reason {
            text.push_str(&format!("\n用户拒绝理由：{reason}"));
        }
        self.mutation_message(&format!("{call}-task-mutation-feedback"), intent, text)
    }

    fn mutation_message(
        &mut self,
        id: &str,
        intent: &MutationIntent,
        text: String,
    ) -> Result<(), E> {
        self.conversation.append(ChatMessage {
            id: id.into(),
            sequence: 0,
            author: MessageAuthor::Lab,
            instance_id: None,
            task_id: Some(intent.mutation.task().into()),
            run_id: None,
            kind: MessageKind::Status,
            text,
            delivery: MessageDelivery::Queued,
            turn_id: None,
            recipient: Some(intent.coordinator.clone()),
            source_outbox: None,
            target_run: None,
        })?;
        Ok(())
    }
}
