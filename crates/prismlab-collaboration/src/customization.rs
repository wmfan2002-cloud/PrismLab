use crate::{CollaborationError as E, *};
use prismlab_application::{
    ExecutionSnapshot, ModelSelection, PlanCommand, PlanTask, PlanView, ResolvedModel,
    ResolvedTools, SnapshotInstance, ToolSelection,
};
use prismlab_domain::TaskId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub(crate) type WorkerConfiguration = (
    AgentInstance,
    ControlMode,
    Option<Vec<String>>,
    Option<prismlab_application::FrozenToolSet>,
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigurationExpectation {
    pub instance_version: String,
    pub mode: ControlMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_mode: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ultracode: Option<bool>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_resources: Vec<prismlab_application::FrozenToolResource>,
}
impl ConfigurationExpectation {
    /// The immutable version is authoritative; older clients omit the additive
    /// effort display field, while an explicit contradictory value is refused.
    pub(crate) fn matches(&self, actual: &Self) -> bool {
        self.instance_version == actual.instance_version
            && self.mode == actual.mode
            && self.pinned_resources == actual.pinned_resources
            && self
                .reasoning_effort
                .as_ref()
                .is_none_or(|effort| actual.reasoning_effort.as_ref() == Some(effort))
            && self
                .service_tier
                .as_ref()
                .is_none_or(|tier| actual.service_tier.as_ref() == Some(tier))
            && self
                .fast_mode
                .is_none_or(|value| actual.fast_mode == Some(value))
            && self
                .ultracode
                .is_none_or(|value| actual.ultracode == Some(value))
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigurationBlocker {
    pub code: String,
    pub message: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionPreview {
    pub configured_task: bool,
    pub instance_id: String,
    pub expected_configuration: Option<ConfigurationExpectation>,
    pub available: bool,
    pub blockers: Vec<ConfigurationBlocker>,
    pub model: ResolvedModel,
    pub tools: ResolvedTools,
    pub per_run_max_turns: Option<u32>,
    pub project_turns_remaining: Option<u32>,
}

impl ProjectController {
    pub(crate) fn resource_scope(&self) -> prismlab_application::ToolResourceScope {
        prismlab_application::ToolResourceScope {
            project_id: self.registration.project_id.clone(),
            conversation_id: self.conversation_registration.conversation_id.clone(),
        }
    }

    fn tool_selection(&self, task: &TaskId) -> Result<Option<ToolSelection>, E> {
        let plan = self
            .application
            .task_customization(task)
            .map_err(app_error)?;
        let policy = self
            .application
            .task_execution_policy(task)
            .map_err(app_error)?
            .policy;
        // A user task policy overrides the plan intent explicitly; omission preserves it.
        Ok(policy
            .and_then(|value| value.tools)
            .or_else(|| plan.map(|value| value.execution.tools)))
    }

    pub(crate) fn pinned_confirmation_required(&self, payload: &Value) -> Result<bool, E> {
        let task = TaskId::new(payload["task"].as_str().ok_or(E::InvalidInput)?)
            .map_err(|_| E::InvalidInput)?;
        Ok(matches!(
            self.tool_selection(&task)?,
            Some(ToolSelection::InheritPlusPinned { .. })
        ))
    }

    pub(crate) fn freeze_tools(
        &self,
        command: &str,
        mut tools: ResolvedTools,
    ) -> Result<ResolvedTools, E> {
        if tools.strategy == "inherit_plus_pinned" {
            if tools.requested_resources.is_empty() {
                return Err(E::InvalidInput);
            }
            if let Some(set) = &tools.frozen_set {
                self.factory
                    .restore_resources(&self.resource_scope(), set)?;
            } else {
                tools.frozen_set = Some(self.factory.freeze_resources(
                    &self.resource_scope(),
                    command,
                    &tools.requested_resources,
                )?);
            }
        }
        Ok(tools)
    }
    pub(crate) fn worker_input_available(&self, worker: &WorkerAssignment) -> Result<bool, E> {
        Ok(self.worker_input_hold(worker)?.is_none())
    }

    pub(crate) fn worker_input_hold(
        &self,
        worker: &WorkerAssignment,
    ) -> Result<Option<&'static str>, E> {
        if let Some(reason) = self.member_worker_input_hold(worker)? {
            return Ok(Some(reason));
        }
        if let Some(reason) = self.usage_reservation_reason(&worker.instance_id, Some(worker))? {
            return Ok(Some(reason));
        }
        let task = TaskId::new(&worker.task_id).map_err(|_| E::CorruptStore)?;
        let view = self.application.task(&task).map_err(app_error)?;
        let run = view
            .task
            .runs()
            .iter()
            .find(|r| r.id.as_str() == worker.run_id)
            .ok_or(E::CorruptStore)?;
        if !run.started || worker.revision > run.revision_for_progress().get() {
            match self.application.check_work_dependencies(&task) {
                Ok(()) => {}
                Err(prismlab_application::ApplicationError::DependencyUnsatisfied) => {
                    return Ok(Some("dependencies"));
                }
                Err(error) => return Err(app_error(error)),
            }
        }
        Ok(self
            .application
            .run_customization(&task, &worker.run_id)
            .map_err(app_error)?
            .turn_budget_exhausted
            .then_some("budget"))
    }
    pub fn change_plan(
        &mut self,
        command: &str,
        plan: &str,
        expected_version: u64,
        change: PlanCommand,
    ) -> Result<PlanView, E> {
        self.change_plan_with_rule_confirmation(command, plan, expected_version, change, false)
    }

    fn change_plan_with_rule_confirmation(
        &mut self,
        command: &str,
        plan: &str,
        expected_version: u64,
        change: PlanCommand,
        rule_exception: bool,
    ) -> Result<PlanView, E> {
        let state = self.state()?;
        if matches!(
            &change,
            PlanCommand::Materialize { .. } | PlanCommand::MaterializeWithRules { .. }
        ) {
            let current = self.application.plan(plan).map_err(app_error)?;
            if current.state != prismlab_application::PlanState::Materialized {
                let rules = match &change {
                    PlanCommand::MaterializeWithRules { rule_refs, .. } => rule_refs.clone(),
                    _ => Default::default(),
                };
                self.validate_plan_rules(&current, &rules)?;
                if state.require_dispatch_rule
                    && rules.len() != current.definition.steps.len()
                    && !rule_exception
                {
                    return Err(E::TaskRuleRequired);
                }
                let choice = json!({"plan":plan,"version":expected_version,"command":change,"exception":rule_exception});
                if let Some(saved) = self
                    .conversation
                    .control_record::<Value>("user_plan_rule_choice", command)?
                {
                    if saved != choice {
                        return Err(E::IdempotencyConflict);
                    }
                } else {
                    self.conversation.save_control_record(
                        "user_plan_rule_choice",
                        command,
                        &choice,
                    )?;
                }
            }
        }
        let bindings = match &change {
            PlanCommand::Create { role_bindings, .. }
            | PlanCommand::Update { role_bindings, .. } => Some(role_bindings),
            _ => None,
        };
        if bindings.is_some_and(|bindings| {
            bindings
                .values()
                .any(|id| !state.instances.contains_key(id))
        }) {
            return Err(E::InvalidPlan);
        }
        self.task_action_credential(None)?;
        self.change_plan_with_member_source(command, plan, expected_version, change, None, None)
    }
    pub fn materialize_plan(
        &mut self,
        command: &str,
        id: &str,
        expected: u64,
    ) -> Result<PlanView, E> {
        self.materialize_plan_with_rules(command, id, expected, Default::default(), false)
    }

    pub fn materialize_plan_with_rules(
        &mut self,
        command: &str,
        id: &str,
        expected: u64,
        rules: BTreeMap<String, prismlab_application::DispatchRuleRef>,
        rule_exception: bool,
    ) -> Result<PlanView, E> {
        self.reconcile_member_source_intents()?;
        let key = format!("materialize-{command}");
        let canonical = if rules.is_empty() && !rule_exception {
            json!((id, expected))
        } else {
            json!((id, expected, &rules, rule_exception))
        };
        if let Some(saved) = self.conversation.begin_tool(&key, &canonical)? {
            return serde_json::from_value(saved).map_err(|_| E::CorruptStore);
        }
        let plan = self.application.plan(id).map_err(app_error)?;
        if plan.state == prismlab_application::PlanState::Materialized {
            self.conversation.finish_tool(&key, &json!(plan))?;
            return Ok(plan);
        }
        let state = self.state()?;
        if plan
            .role_bindings
            .values()
            .any(|id| !state.instances.contains_key(id))
        {
            return Err(E::InvalidPlan);
        }
        if let Some(change) = self.saved_member_plan_command(command, id, expected)? {
            let result = self.change_plan_with_rule_confirmation(
                command,
                id,
                expected,
                change,
                rule_exception,
            )?;
            self.conversation.finish_tool(&key, &json!(result))?;
            return Ok(result);
        }
        let tasks = if plan.tasks.is_empty() {
            plan.definition
                .steps
                .iter()
                .map(|step| {
                    Ok(PlanTask {
                        step_id: step.step_id.clone(),
                        task_id: fresh_id("task-")?,
                    })
                })
                .collect::<Result<_, E>>()?
        } else {
            plan.tasks.clone()
        };
        let change = if rules.is_empty() {
            PlanCommand::Materialize {
                coordinator: state.coordinator.map(|c| c.instance_id),
                tasks,
            }
        } else {
            PlanCommand::MaterializeWithRules {
                coordinator: state.coordinator.map(|c| c.instance_id),
                tasks,
                rule_refs: rules,
            }
        };
        let result =
            self.change_plan_with_rule_confirmation(command, id, expected, change, rule_exception)?;
        self.conversation.finish_tool(&key, &json!(result))?;
        Ok(result)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn grant_task_run_budget(
        &mut self,
        command: &str,
        task: &TaskId,
        run: &str,
        expected: u64,
        expected_limit: u32,
        new_limit: u32,
        reason: &str,
    ) -> Result<u64, E> {
        let credential = self.task_action_credential(None)?;
        self.application
            .grant_run_budget(
                &credential,
                command,
                task,
                run,
                expected,
                expected_limit,
                new_limit,
                reason,
            )
            .map(|result| result.version)
            .map_err(app_error)
    }

    pub fn execution_preview(
        &self,
        task: &str,
        instance: &str,
        revision: u32,
    ) -> Result<ExecutionPreview, E> {
        let id = TaskId::new(task).map_err(|_| E::InvalidInput)?;
        let view = self.application.task(&id).map_err(app_error)?;
        if view.task.current_revision().number.get() != revision {
            return Err(E::VersionConflict);
        }
        let config = self
            .application
            .task_customization(&id)
            .map_err(app_error)?;
        let state = self.state()?;
        let selected = state.instances.get(instance).ok_or(E::NotFound)?;
        let model = match config.as_ref().map(|c| &c.execution.model) {
            Some(ModelSelection::Explicit { id }) => ResolvedModel {
                kind: "explicit".into(),
                id: Some(id.clone()),
                source: "task".into(),
            },
            _ => match &selected.model {
                Some(id) => ResolvedModel {
                    kind: "explicit".into(),
                    id: Some(id.clone()),
                    source: "instance".into(),
                },
                None => ResolvedModel {
                    kind: "inherit".into(),
                    id: None,
                    source: "native".into(),
                },
            },
        };
        let mut blockers = vec![];
        let mut block = |error: E, code: &str| {
            blockers.push(ConfigurationBlocker {
                code: code.into(),
                message: error.to_string(),
            })
        };
        let selection = self.tool_selection(&id)?;
        let tools = resolve_tools(&selected.runtime, state.mode, selection.as_ref());
        let mut tools = match tools {
            Ok(tools) => tools,
            Err(error) => {
                block(error, "unsupported_configuration");
                native_tools()
            }
        };
        if let Some(ToolSelection::InheritPlusPinned { resources }) = &selection {
            if !self.factory.pinned_supported(selected, state.mode) {
                block(E::UnsupportedConfiguration, "pinned_profile_unsupported");
            } else {
                let previous = view
                    .task
                    .runs()
                    .last()
                    .map(|run| {
                        let snapshot = self
                            .application
                            .run_customization(&id, run.id.as_str())
                            .map_err(app_error)?
                            .execution_snapshot
                            .map(|value| value.tools);
                        Ok::<_, E>(
                            snapshot
                                .or(self
                                    .application
                                    .run_dispatch_selection(&id, run.id.as_str())
                                    .map_err(app_error)?
                                    .map(|grant| grant.approval.selection.tools))
                                .and_then(|tools| tools.frozen_set),
                        )
                    })
                    .transpose()?
                    .flatten()
                    .filter(|set| {
                        set.resources
                            .iter()
                            .map(|item| &item.reference)
                            .eq(resources.iter())
                    });
                let metadata = if let Some(set) = previous {
                    self.factory
                        .restore_resources(&self.resource_scope(), &set)
                        .map(|()| {
                            tools.frozen_set = Some(set.clone());
                            set.resources
                        })
                } else {
                    self.factory
                        .preview_resources(&self.resource_scope(), resources)
                };
                match metadata {
                    Ok(resources) => tools.requested_resources = resources,
                    Err(error) => block(error, "pinned_resources_changed"),
                }
            }
        }
        if self.availability(selected).availability != "available" {
            block(E::UnsupportedConfiguration, "instance_unavailable");
        }
        if selected.profile.is_none()
            || !state.authorization.native_config
            || !state.authorization.model_calls
        {
            block(E::AuthorizationRequired, "authorization_required");
        }
        if state.control != LabControl::Active
            || view.task.control() != prismlab_domain::TaskControl::Active
        {
            block(E::InvalidTransition, "paused_or_cancelled");
        }
        if state.authorization.turns_exhausted() {
            block(E::BudgetExhausted, "budget_exhausted");
        }
        if let Err(error) = self.application.check_work_dependencies(&id) {
            block(app_error(error), "dependency_unsatisfied");
        }
        Ok(ExecutionPreview {
            configured_task: config.is_some(),
            instance_id: instance.into(),
            expected_configuration: config.as_ref().map(|_| ConfigurationExpectation {
                instance_version: selected.version.to_string(),
                mode: state.mode,
                reasoning_effort: selected.reasoning_effort.clone(),
                service_tier: selected.service_tier.clone(),
                fast_mode: selected.fast_mode,
                ultracode: selected.ultracode,
                pinned_resources: tools.requested_resources.clone(),
            }),
            available: blockers.is_empty(),
            blockers,
            model,
            tools,
            per_run_max_turns: config.and_then(|c| c.execution.per_run_max_turns),
            project_turns_remaining: state.authorization.turns_remaining(),
        })
    }

    pub(crate) fn dispatch_snapshot(
        &mut self,
        payload: &Value,
    ) -> Result<Option<ExecutionSnapshot>, E> {
        let task = payload["task"].as_str().ok_or(E::CorruptStore)?;
        let task_id = TaskId::new(task).map_err(|_| E::InvalidInput)?;
        let grant = payload["grant"].as_str().ok_or(E::CorruptStore)?;
        // The original command owns its already-approved selection even when a
        // different window has since updated that instance or Project mode.
        if let Some(saved) = self
            .application
            .execution_grant(&task_id, grant)
            .map_err(app_error)?
        {
            return Ok(Some(saved));
        }
        let Some(config) = self
            .application
            .task_customization(&task_id)
            .map_err(app_error)?
        else {
            return Ok(None);
        };
        let expected: ConfigurationExpectation =
            serde_json::from_value(payload["expected_configuration"].clone())
                .map_err(|_| E::ConfigurationConfirmationRequired)?;
        let instance_id = payload["instance"].as_str().ok_or(E::CorruptStore)?;
        let state = self.state()?;
        let instance = state.instances.get(instance_id).ok_or(E::NotFound)?.clone();
        let revision = u32::try_from(payload["revision"].as_u64().ok_or(E::CorruptStore)?)
            .map_err(|_| E::InvalidInput)?;
        let preview = self.execution_preview(task, instance_id, revision)?;
        // The immutable instance version freezes effort too. Legacy confirmations that omit the new display field
        // remain valid for that exact version; callers cannot silently choose a newer effort.
        if !expected.matches(&ConfigurationExpectation {
            instance_version: instance.version.to_string(),
            mode: state.mode,
            reasoning_effort: instance.reasoning_effort.clone(),
            service_tier: instance.service_tier.clone(),
            fast_mode: instance.fast_mode,
            ultracode: instance.ultracode,
            pinned_resources: preview.tools.requested_resources.clone(),
        }) {
            return Err(E::ConfigurationChanged);
        }
        if !preview.tools.requested_resources.is_empty()
            && payload["coordinator"].is_string()
            && payload["human_confirmed"] != true
        {
            return Err(E::ConfigurationConfirmationRequired);
        }
        if let Some(blocker) = preview.blockers.first() {
            return Err(match blocker.code.as_str() {
                "authorization_required" => E::AuthorizationRequired,
                "dependency_unsatisfied" => E::DependencyUnsatisfied,
                "budget_exhausted" => E::BudgetExhausted,
                "paused_or_cancelled" => E::InvalidTransition,
                _ => E::UnsupportedConfiguration,
            });
        }
        self.conversation.decide(
            &format!("{grant}-instance-{}", instance.version),
            None,
            &instance,
            |state| {
                state
                    .instance_versions
                    .entry(instance_id.into())
                    .or_default()
                    .insert(instance.version, instance.clone());
                Ok(())
            },
        )?;
        Ok(Some(ExecutionSnapshot {
            template_ref: config.template_ref,
            plan_id: config.plan_id,
            plan_version: config.plan_version,
            step_id: config.step_id,
            instance: SnapshotInstance {
                instance_id: instance_id.into(),
                version: instance.version.to_string(),
                label: instance.label,
                runtime: instance.runtime.as_str().into(),
                reasoning_effort: instance.reasoning_effort.clone(),
                service_tier: instance.service_tier.clone(),
                fast_mode: instance.fast_mode,
                ultracode: instance.ultracode,
            },
            role: config.role,
            mode: match state.mode {
                ControlMode::Automatic => "automatic",
                ControlMode::Fine => "fine",
            }
            .into(),
            model: preview.model,
            tools: self.freeze_tools(grant, preview.tools)?,
            per_run_max_turns: preview.per_run_max_turns,
            project_max_turns_at_dispatch: state.authorization.max_turns,
            dependencies: vec![],
            native_configuration_source: "owned_instance_profile".into(),
        }))
    }

    pub(crate) fn worker_configuration(
        &self,
        instance: &str,
        worker: Option<&WorkerAssignment>,
    ) -> Result<WorkerConfiguration, E> {
        let selected = self.selected_worker_configuration(instance, worker)?;
        if let Some(set) = &selected.3 {
            if !self.factory.pinned_supported(&selected.0, selected.1) {
                return Err(E::UnsupportedConfiguration);
            }
            self.factory
                .restore_resources(&self.resource_scope(), set)?;
        }
        Ok(selected)
    }

    /// Capacity reads the same frozen instance as launch, without preparing or
    /// restoring its native resources just to explain a queue hold.
    pub(crate) fn worker_admission_instance(
        &self,
        instance: &str,
        worker: Option<&WorkerAssignment>,
    ) -> Result<AgentInstance, E> {
        Ok(self.selected_worker_configuration(instance, worker)?.0)
    }

    fn selected_worker_configuration(
        &self,
        instance: &str,
        worker: Option<&WorkerAssignment>,
    ) -> Result<WorkerConfiguration, E> {
        let state = self.state()?;
        let frozen = if let Some(worker) = worker {
            let task = TaskId::new(&worker.task_id).map_err(|_| E::InvalidInput)?;
            let template = self
                .application
                .run_customization(&task, &worker.run_id)
                .map_err(app_error)?
                .execution_snapshot;
            if let Some(snapshot) = template {
                Some((
                    snapshot.instance,
                    snapshot.model,
                    snapshot.mode,
                    snapshot.tools,
                ))
            } else {
                self.application
                    .run_dispatch_selection(&task, &worker.run_id)
                    .map_err(app_error)?
                    .map(|grant| {
                        let selection = grant.approval.selection;
                        (
                            selection.instance,
                            selection.model,
                            selection.mode,
                            selection.tools,
                        )
                    })
            }
        } else {
            None
        };
        if let Some((frozen_instance, model, mode, tools)) = frozen {
            if frozen_instance.instance_id != instance {
                return Err(E::CorruptStore);
            }
            let version = frozen_instance
                .version
                .parse::<u64>()
                .map_err(|_| E::CorruptStore)?;
            let mut selected = state
                .instance_versions
                .get(instance)
                .and_then(|versions| versions.get(&version))
                .cloned()
                .ok_or(E::CorruptStore)?;
            selected.model = model.id;
            let mode = match mode.as_str() {
                "fine" => ControlMode::Fine,
                "automatic" => ControlMode::Automatic,
                _ => return Err(E::CorruptStore),
            };
            let builtin_tools = if tools.strategy == "claude_fine_restricted" {
                tools.builtin_tools.clone()
            } else {
                None
            };
            let frozen_tools = if tools.strategy == "inherit_plus_pinned" {
                Some(tools.frozen_set.ok_or(E::CorruptStore)?)
            } else {
                None
            };
            Ok((selected, mode, builtin_tools, frozen_tools))
        } else {
            let mut selected = state.instances.get(instance).cloned().ok_or(E::NotFound)?;
            // The model and thinking level the coordinator chose for this
            // Run within the user's set (`model_choice`).
            if let Some(chosen) = worker.and_then(|worker| state.run_models.get(&worker.run_id)) {
                chosen.apply(&mut selected);
            }
            Ok((selected, state.mode, None, None))
        }
    }

    /// Resolve only the model used to estimate resource input space. Preparing
    /// a proposal must not capture fixed resources or require its later approval.
    pub(crate) fn prepare_task_resource_model(&self, payload: &mut Value) -> Result<(), E> {
        if payload["model"].is_string() || payload["model_choice"]["model"].is_string() {
            return Ok(());
        }
        let task = TaskId::new(payload["task"].as_str().ok_or(E::CorruptStore)?)
            .map_err(|_| E::InvalidInput)?;
        if let Some(config) = self
            .application
            .task_customization(&task)
            .map_err(app_error)?
            && let ModelSelection::Explicit { id } = config.execution.model
        {
            payload["model"] = json!(id);
        }
        Ok(())
    }

    pub fn dispatch_task_configured(
        &mut self,
        command: &str,
        request: TaskDispatchRequest,
        expected: Option<ConfigurationExpectation>,
    ) -> Result<DispatchReceipt, E> {
        self.dispatch_task_configured_with_resources(command, request, expected, Default::default())
    }

    pub fn dispatch_task_configured_with_resources(
        &mut self,
        command: &str,
        request: TaskDispatchRequest,
        expected: Option<ConfigurationExpectation>,
        resources: crate::DispatchResources,
    ) -> Result<DispatchReceipt, E> {
        resources.validate()?;
        let key = format!("user-dispatch-{command}");
        let canonical = if !resources.is_default() {
            json!({"request":request,"expected_configuration":expected,"resource_options":resources})
        } else if expected.is_some() {
            json!({"request":request,"expected_configuration":expected})
        } else {
            json!(request)
        };
        if let Some(saved) = self.conversation.begin_tool(&key, &canonical)? {
            return serde_json::from_value(saved).map_err(|_| E::CorruptStore);
        }
        let mut payload = self.continuation_payload(&key, &request, None)?;
        payload["expected_configuration"] = json!(expected);
        resources.apply(&mut payload)?;
        self.prepare_task_resource_model(&mut payload)?;
        self.freeze_dispatch_resources(&mut payload)?;
        let version = self.authorize_dispatch(&payload)?;
        let receipt = DispatchReceipt {
            task_id: request.task_id,
            run_id: payload["run"].as_str().ok_or(E::CorruptStore)?.into(),
            revision: request.revision,
            version,
        };
        self.conversation.finish_tool(&key, &json!(receipt))?;
        Ok(receipt)
    }
}

fn native_tools() -> ResolvedTools {
    ResolvedTools {
        strategy: "native_inherited".into(),
        builtin_tools: None,
        external_mcp: "inherited_unknown".into(),
        skills: "inherited_unknown".into(),
        selection_supported: false,
        requested_resources: vec![],
        frozen_set: None,
    }
}
fn resolve_tools(
    runtime: &AgentRuntime,
    mode: ControlMode,
    selection: Option<&ToolSelection>,
) -> Result<ResolvedTools, E> {
    // Only the restricted Claude launch enforces Fine before execution; Codex
    // and catalog (ACP) Agents are refused rather than run with tools.
    if *runtime != AgentRuntime::Claude && mode == ControlMode::Fine {
        return Err(E::UnsupportedConfiguration);
    }
    let selected = match selection {
        Some(ToolSelection::InheritPlusPinned { .. }) => {
            if *runtime != AgentRuntime::Codex || mode != ControlMode::Automatic {
                return Err(E::UnsupportedConfiguration);
            }
            return Ok(ResolvedTools {
                strategy: "inherit_plus_pinned".into(),
                selection_supported: true,
                ..native_tools()
            });
        }
        Some(ToolSelection::Selected {
            builtin_tools,
            mcp_servers,
            skills,
        }) => {
            if *runtime != AgentRuntime::Claude
                || mode != ControlMode::Fine
                || !mcp_servers.is_empty()
                || !skills.is_empty()
            {
                return Err(E::UnsupportedConfiguration);
            }
            Some(builtin_tools.clone())
        }
        _ => None,
    };
    if *runtime == AgentRuntime::Claude && mode == ControlMode::Fine {
        Ok(ResolvedTools {
            strategy: "claude_fine_restricted".into(),
            builtin_tools: Some(selected.unwrap_or_else(|| {
                vec![
                    "Read".into(),
                    "Edit".into(),
                    "Bash".into(),
                    "PowerShell".into(),
                ]
            })),
            external_mcp: "disabled".into(),
            skills: "disabled".into(),
            selection_supported: true,
            requested_resources: vec![],
            frozen_set: None,
        })
    } else {
        Ok(native_tools())
    }
}
