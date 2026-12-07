//! Conversation-local rule selection and explicit execution confirmations.
use crate::{CollaborationError as E, *};
use prismlab_application::{
    DispatchApproval, DispatchCandidateSkip, DispatchCandidateSkipKind, DispatchRule,
    DispatchRuleDefinition, DispatchRuleRef, DispatchSelection, Requirements, RetryDispatchCheck,
    RunSideEffectCheckInput, RunSideEffectCheckReceipt, SnapshotInstance, TaskExecutionPolicy,
    TaskExecutionPolicyInput, TaskExecutionPolicyReceipt,
};
use prismlab_domain::{TaskControl, TaskId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchCandidatePreview {
    pub instance_id: String,
    pub status: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DispatchRulePreview {
    pub status: String,
    pub blockers: Vec<ConfigurationBlocker>,
    pub candidates: Vec<DispatchCandidatePreview>,
    pub selection: Option<DispatchSelection>,
    pub expected_version: String,
    pub policy: Option<TaskExecutionPolicy>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GovernedDispatchRequest {
    pub task_id: String,
    pub expected_version: u64,
    pub revision: u32,
    pub reason: String,
    pub expected_selection: DispatchSelection,
    pub side_effect_check_id: Option<String>,
}

fn same_confirmed_selection(proposed: &DispatchSelection, saved: &DispatchSelection) -> bool {
    let mut comparison = saved.clone();
    // First confirmation adds the private capture. A retry proposal that
    // already named a capture must retain that exact identity as well.
    if proposed.tools.frozen_set.is_none() {
        comparison.tools.frozen_set = None;
    }
    proposed == &comparison
}

fn blocker(error: E, code: &str) -> ConfigurationBlocker {
    ConfigurationBlocker {
        code: code.into(),
        message: error.to_string(),
    }
}

pub(crate) fn preview_error(preview: &DispatchRulePreview) -> E {
    match preview.blockers.first().map(|b| b.code.as_str()) {
        Some("authorization_required") => E::AuthorizationRequired,
        Some("budget_exhausted") => E::BudgetExhausted,
        Some("reported_budget_exhausted") => E::ReportedBudgetExhausted,
        Some("budget_usage_unknown") => E::BudgetUsageUnknown,
        Some("retry_limit_exhausted") => E::RetryLimitExhausted,
        Some("side_effect_check_required") => E::SideEffectCheckRequired,
        Some("version_conflict") => E::VersionConflict,
        Some("configuration_changed") => E::ConfigurationChanged,
        Some("dependency_unsatisfied") => E::DependencyUnsatisfied,
        Some("forbidden") => E::Forbidden,
        Some(
            "paused_or_cancelled" | "run_in_progress" | "review_required" | "authorization_pending",
        ) => E::InvalidTransition,
        _ => E::UnsupportedConfiguration,
    }
}

impl ProjectController {
    pub fn put_dispatch_rule(
        &mut self,
        command: &str,
        rule: &str,
        expected: u64,
        definition: DispatchRuleDefinition,
    ) -> Result<DispatchRule, E> {
        definition.validate().map_err(app_error)?;
        let state = self.state()?;
        if std::iter::once(&definition.primary_instance_id)
            .chain(definition.fallback_instance_ids.iter())
            .any(|id| !state.instances.contains_key(id))
        {
            return Err(E::NotFound);
        }
        let credential = self.task_action_credential(None)?;
        self.application
            .change_dispatch_rule(&credential, command, rule, expected, definition)
            .map_err(app_error)
    }

    pub fn set_execution_policy(
        &mut self,
        command: &str,
        task: &TaskId,
        expected: u64,
        policy_version: u64,
        input: TaskExecutionPolicyInput,
    ) -> Result<TaskExecutionPolicyReceipt, E> {
        let credential = self.task_action_credential(None)?;
        self.application
            .set_task_execution_policy(&credential, command, task, expected, policy_version, input)
            .map_err(app_error)
    }

    pub fn record_side_effect_check(
        &mut self,
        command: &str,
        task: &TaskId,
        expected: u64,
        input: RunSideEffectCheckInput,
    ) -> Result<RunSideEffectCheckReceipt, E> {
        let credential = self.task_action_credential(None)?;
        self.application
            .record_run_side_effect_check(&credential, command, task, expected, input)
            .map_err(app_error)
    }

    pub fn revoke_execution_authorization(
        &mut self,
        command: &str,
        task: &TaskId,
        expected: u64,
        authorization: &str,
        reason: &str,
    ) -> Result<u64, E> {
        let credential = self.task_action_credential(None)?;
        self.application
            .revoke_governed_authorization(
                &credential,
                command,
                task,
                expected,
                authorization,
                reason,
            )
            .map(|r| r.version)
            .map_err(app_error)
    }

    fn governed_common_blockers(
        &self,
        task: &TaskId,
        revision: u32,
        allowed_grant: Option<&str>,
    ) -> Result<Vec<ConfigurationBlocker>, E> {
        self.ensure_handoff_idle()?;
        let state = self.state()?;
        let view = self.application.task(task).map_err(app_error)?;
        let mut blockers = vec![];
        if view.task.current_revision().number.get() != revision {
            blockers.push(blocker(E::VersionConflict, "version_conflict"));
        }
        if state.control != LabControl::Active || view.task.control() != TaskControl::Active {
            blockers.push(blocker(E::InvalidTransition, "paused_or_cancelled"));
        }
        if view.task.current_acceptance().is_some()
            || view.task.current_review_candidate().is_some()
        {
            blockers.push(blocker(E::InvalidTransition, "review_required"));
        }
        if view.task.runs().iter().any(|r| r.is_live()) {
            blockers.push(blocker(E::InvalidTransition, "run_in_progress"));
        }
        if view.task.authorizations().iter().any(|a| {
            a.used_by.is_none()
                && a.revoked.is_none()
                && a.revision.get() == revision
                && a.target == prismlab_domain::ExecutionTarget::NewRun
                && Some(a.id.as_str()) != allowed_grant
        }) {
            blockers.push(blocker(E::InvalidTransition, "authorization_pending"));
        }
        if !state.authorization.native_config || !state.authorization.model_calls {
            blockers.push(blocker(E::AuthorizationRequired, "authorization_required"));
        }
        if state.authorization.turns_exhausted() {
            blockers.push(blocker(E::BudgetExhausted, "budget_exhausted"));
        }
        if let Err(error) = self.conversation.reported_budget()?.check() {
            blockers.push(blocker(
                error,
                if error == E::BudgetUsageUnknown {
                    "budget_usage_unknown"
                } else {
                    "reported_budget_exhausted"
                },
            ));
        }
        if let Err(error) = self.application.check_work_dependencies(task) {
            blockers.push(blocker(app_error(error), "dependency_unsatisfied"));
        }
        Ok(blockers)
    }

    /// `instance` is the user's one-dispatch choice, never a policy mutation.
    pub fn dispatch_rule_preview(
        &self,
        task: &str,
        revision: u32,
        instance: Option<&str>,
    ) -> Result<DispatchRulePreview, E> {
        self.rule_preview_inner(task, revision, instance, None)
    }

    fn rule_preview_inner(
        &self,
        task: &str,
        revision: u32,
        explicit: Option<&str>,
        coordinator: Option<&str>,
    ) -> Result<DispatchRulePreview, E> {
        let id = TaskId::new(task).map_err(|_| E::InvalidInput)?;
        let view = self.application.task(&id).map_err(app_error)?;
        let governance = self
            .application
            .task_execution_policy(&id)
            .map_err(app_error)?;
        let policy = governance.policy.ok_or(E::ExecutionPolicyRequired)?;
        if coordinator.is_some_and(|c| {
            view.task
                .coordinator()
                .is_none_or(|owner| owner.as_str() != c)
        }) {
            return Err(E::Forbidden);
        }
        if coordinator.is_some() && explicit.is_some() && policy.rule_ref.is_some() {
            return Err(E::Forbidden);
        }
        let mut preview = DispatchRulePreview {
            status: "common_blocked".into(),
            blockers: self.governed_common_blockers(&id, revision, None)?,
            candidates: vec![],
            selection: None,
            expected_version: view.version.to_string(),
            policy: Some(policy.clone()),
        };
        if coordinator.is_some()
            && self.state()?.mode == ControlMode::Automatic
            && !view.task.runs().is_empty()
            && governance.remaining_retries == 0
        {
            preview
                .blockers
                .push(blocker(E::RetryLimitExhausted, "retry_limit_exhausted"));
        }
        if !preview.blockers.is_empty() {
            return Ok(preview);
        }
        if let Some(previous) = view.task.runs().last() {
            let checks = self
                .application
                .run_side_effect_checks(&id, previous.id.as_str())
                .map_err(app_error)?;
            if let Some(check) = checks.last() {
                if self
                    .application
                    .check_run_side_effect_check(&id, &check.check_id)
                    .is_err()
                {
                    preview.blockers.push(blocker(
                        E::SideEffectCheckRequired,
                        "side_effect_check_required",
                    ));
                }
            } else {
                preview.blockers.push(blocker(
                    E::SideEffectCheckRequired,
                    "side_effect_check_required",
                ));
            }
            if !preview.blockers.is_empty() {
                preview.status = "needs_check".into();
                return Ok(preview);
            }
        }
        let (reference, candidates, allow_fallback) = if let Some(instance) = explicit {
            valid_id(instance)?;
            (None, vec![instance.to_owned()], false)
        } else if let Some(reference) = &policy.rule_ref {
            let rule = self
                .application
                .dispatch_rule(reference)
                .map_err(app_error)?;
            let mut candidates = vec![rule.definition.primary_instance_id];
            candidates.extend(rule.definition.fallback_instance_ids);
            (
                Some(reference.clone()),
                candidates,
                rule.definition.allow_pre_start_fallback,
            )
        } else {
            preview.status = "no_candidate".into();
            preview.blockers.push(ConfigurationBlocker {
                code: "instance_required".into(),
                message: "此任务未指定规则，请明确选择本次协作助手。".into(),
            });
            return Ok(preview);
        };
        let state = self.state()?;
        let mut skipped = vec![];
        for candidate in candidates {
            if !self.in_team(&state, &candidate) {
                preview.blockers.push(blocker(E::Forbidden, "forbidden"));
                return Ok(preview);
            }
            let Some(instance) = state.instances.get(&candidate) else {
                preview.blockers.push(blocker(E::Forbidden, "forbidden"));
                return Ok(preview);
            };
            let availability = self.availability(instance);
            if instance.profile.is_none() || availability.availability == "requires_authorization" {
                preview
                    .blockers
                    .push(blocker(E::AuthorizationRequired, "authorization_required"));
                return Ok(preview);
            }
            let (candidate_status, reason) = if availability.availability == "missing" {
                (
                    "confirmed_unavailable",
                    "已确认未找到此实例的运行时。".to_owned(),
                )
            } else if availability.availability == "unsupported" {
                (
                    "incompatible",
                    availability
                        .detail
                        .unwrap_or_else(|| E::UnsupportedConfiguration.to_string()),
                )
            } else if availability.availability != "available" {
                preview.status = "needs_check".into();
                preview.candidates.push(DispatchCandidatePreview {
                    instance_id: candidate,
                    status: "needs_check".into(),
                    reason: "运行时可用性未能确认；不会自动改派。".into(),
                });
                return Ok(preview);
            } else if !self.supports_execution_mode(instance, state.mode) {
                ("incompatible", E::UnsupportedConfiguration.to_string())
            } else {
                let configuration = self.execution_preview(task, &candidate, revision)?;
                if configuration
                    .blockers
                    .iter()
                    .any(|b| b.code == "unsupported_configuration")
                {
                    ("incompatible", E::UnsupportedConfiguration.to_string())
                } else if let Some(problem) = configuration.blockers.first() {
                    preview.blockers.push(problem.clone());
                    return Ok(preview);
                } else {
                    let cap = match (policy.per_run_max_turns, configuration.per_run_max_turns) {
                        (Some(a), Some(b)) => Some(a.min(b)),
                        (a, b) => a.or(b),
                    };
                    preview.status = "selected".into();
                    preview.candidates.push(DispatchCandidatePreview {
                        instance_id: candidate.clone(),
                        status: "selected".into(),
                        reason: String::new(),
                    });
                    preview.selection = Some(DispatchSelection {
                        policy_version: policy.version,
                        rule_ref: reference,
                        instance: SnapshotInstance {
                            instance_id: candidate,
                            version: instance.version.to_string(),
                            label: instance.label.clone(),
                            runtime: instance.runtime.as_str().into(),
                            reasoning_effort: instance.reasoning_effort.clone(),
                            service_tier: instance.service_tier.clone(),
                            fast_mode: instance.fast_mode,
                            ultracode: instance.ultracode,
                        },
                        mode: mode_name(state.mode).into(),
                        model: configuration.model,
                        tools: configuration.tools,
                        per_run_max_turns: cap,
                        project_max_turns_at_dispatch: state.authorization.max_turns,
                        native_configuration_source: "owned_instance_profile".into(),
                        skipped_candidates: skipped,
                    });
                    return Ok(preview);
                }
            };
            preview.candidates.push(DispatchCandidatePreview {
                instance_id: candidate.clone(),
                status: candidate_status.into(),
                reason: reason.clone(),
            });
            skipped.push(DispatchCandidateSkip {
                instance_id: candidate,
                kind: if candidate_status == "confirmed_unavailable" {
                    DispatchCandidateSkipKind::ConfirmedUnavailable
                } else {
                    DispatchCandidateSkipKind::Incompatible
                },
                reason,
            });
            if !allow_fallback {
                break;
            }
        }
        preview.status = "no_candidate".into();
        Ok(preview)
    }

    pub fn dispatch_task_by_rule(
        &mut self,
        command: &str,
        request: GovernedDispatchRequest,
    ) -> Result<DispatchReceipt, E> {
        self.dispatch_task_by_rule_with_resources(command, request, Default::default())
    }

    pub fn dispatch_task_by_rule_with_resources(
        &mut self,
        command: &str,
        request: GovernedDispatchRequest,
        resources: crate::DispatchResources,
    ) -> Result<DispatchReceipt, E> {
        valid_id(command)?;
        resources.validate()?;
        let key = format!("user-governed-dispatch-{command}");
        let canonical = if resources.is_default() {
            json!(request)
        } else {
            json!({"request":request,"resource_options":resources})
        };
        if let Some(saved) = self.conversation.begin_tool(&key, &canonical)? {
            return serde_json::from_value(saved).map_err(|_| E::CorruptStore);
        }
        let mut payload = self.governed_payload(&key, &request, None)?;
        resources.apply(&mut payload)?;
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

    fn governed_payload(
        &mut self,
        id: &str,
        request: &GovernedDispatchRequest,
        coordinator: Option<&str>,
    ) -> Result<Value, E> {
        valid_text(&request.reason)?;
        request.expected_selection.validate().map_err(app_error)?;
        let intent = format!("{id}-governed-intent");
        if let Some(saved) = self
            .conversation
            .begin_tool(&intent, &(request, coordinator))?
        {
            return Ok(saved);
        }
        let plain = TaskDispatchRequest {
            task_id: request.task_id.clone(),
            expected_version: request.expected_version,
            revision: request.revision,
            instance_id: request.expected_selection.instance.instance_id.clone(),
            reason: request.reason.clone(),
        };
        let mut payload = self.continuation_payload(id, &plain, coordinator)?;
        let retry = if let Some((after, reason)) =
            serde_json::from_value::<Option<(String, String)>>(payload["retry"].clone())
                .map_err(|_| E::CorruptStore)?
        {
            Some(RetryDispatchCheck {
                after,
                reason,
                side_effect_check_id: request
                    .side_effect_check_id
                    .clone()
                    .ok_or(E::SideEffectCheckRequired)?,
            })
        } else {
            if request.side_effect_check_id.is_some() {
                return Err(E::InvalidInput);
            }
            None
        };
        payload["governance"] = json!(DispatchApproval {
            selection: request.expected_selection.clone(),
            retry
        });
        payload["expected_configuration"] = json!(ConfigurationExpectation {
            instance_version: request.expected_selection.instance.version.clone(),
            mode: parse_mode(&request.expected_selection.mode)?,
            reasoning_effort: request.expected_selection.instance.reasoning_effort.clone(),
            service_tier: request.expected_selection.instance.service_tier.clone(),
            fast_mode: request.expected_selection.instance.fast_mode,
            ultracode: request.expected_selection.instance.ultracode,
            pinned_resources: request.expected_selection.tools.requested_resources.clone(),
        });
        self.conversation.finish_tool(&intent, &payload)?;
        Ok(payload)
    }

    /// Called by the common Authorize/Dispatch path, including old entry points.
    pub(crate) fn governance_for_payload(
        &mut self,
        payload: &Value,
    ) -> Result<Option<DispatchApproval>, E> {
        let task = TaskId::new(payload["task"].as_str().ok_or(E::CorruptStore)?)
            .map_err(|_| E::CorruptStore)?;
        let policy = self
            .application
            .task_execution_policy(&task)
            .map_err(app_error)?
            .policy;
        if policy.is_none() {
            return if payload["governance"].is_null() {
                Ok(None)
            } else {
                Err(E::ExecutionPolicyRequired)
            };
        }
        let mut proposed: DispatchApproval = serde_json::from_value(payload["governance"].clone())
            .map_err(|_| E::ExecutionPolicyRequired)?;
        let grant_id = payload["grant"].as_str().ok_or(E::CorruptStore)?;
        let run = payload["run"].as_str().ok_or(E::CorruptStore)?;
        let revision = payload["revision"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or(E::CorruptStore)?;
        let coordinator = if payload["human_confirmed"] == true {
            None
        } else {
            payload["coordinator"].as_str()
        };
        if let Some(saved) = self
            .application
            .dispatch_selection_grant(&task, grant_id)
            .map_err(app_error)?
        {
            if saved.approval.retry != proposed.retry
                || !same_confirmed_selection(&proposed.selection, &saved.approval.selection)
            {
                return Err(E::ConfigurationChanged);
            }
            if let Some(set) = &saved.approval.selection.tools.frozen_set {
                self.factory
                    .restore_resources(&self.resource_scope(), set)?;
            }
            let view = self.application.task(&task).map_err(app_error)?;
            if view
                .task
                .runs()
                .iter()
                .any(|r| r.id.as_str() == run && r.authorization_id.as_str() == grant_id)
            {
                return Ok(Some(saved.approval));
            }
            if !view
                .task
                .authorizations()
                .iter()
                .any(|a| a.id.as_str() == grant_id && a.used_by.is_none() && a.revoked.is_none())
            {
                return Err(E::InvalidTransition);
            }
            let blockers = self.governed_common_blockers(&task, revision, Some(grant_id))?;
            if !blockers.is_empty() {
                return Err(preview_error(&DispatchRulePreview {
                    status: "common_blocked".into(),
                    blockers,
                    candidates: vec![],
                    selection: None,
                    expected_version: view.version.to_string(),
                    policy,
                }));
            }
            let state = self.state()?;
            let selected = &saved.approval.selection;
            if !self.in_team(&state, &selected.instance.instance_id) {
                return Err(E::Forbidden);
            }
            let version = prismlab_application::customization_version(&selected.instance.version)
                .map_err(app_error)?;
            let original = state
                .instance_versions
                .get(&selected.instance.instance_id)
                .and_then(|v| v.get(&version))
                .ok_or(E::CorruptStore)?;
            if self.availability(original).availability != "available"
                || !self.supports_execution_mode(original, parse_mode(&selected.mode)?)
            {
                return Err(E::UnsupportedConfiguration);
            }
            return Ok(Some(saved.approval));
        }
        let explicit = proposed
            .selection
            .rule_ref
            .is_none()
            .then_some(proposed.selection.instance.instance_id.as_str());
        let preview = self.rule_preview_inner(task.as_str(), revision, explicit, coordinator)?;
        if preview.expected_version
            != payload["version"]
                .as_u64()
                .ok_or(E::CorruptStore)?
                .to_string()
        {
            return Err(E::VersionConflict);
        }
        if preview.status != "selected" || !preview.blockers.is_empty() {
            return Err(preview_error(&preview));
        }
        if preview.selection.as_ref() != Some(&proposed.selection) {
            return Err(E::ConfigurationChanged);
        }
        if !proposed.selection.tools.requested_resources.is_empty()
            && payload["coordinator"].is_string()
            && payload["human_confirmed"] != true
        {
            return Err(E::ConfigurationConfirmationRequired);
        }
        proposed.selection.tools = self.freeze_tools(grant_id, proposed.selection.tools)?;
        let instance = self
            .state()?
            .instances
            .get(&proposed.selection.instance.instance_id)
            .cloned()
            .ok_or(E::NotFound)?;
        self.conversation.decide(
            &format!("{grant_id}-instance-{}", instance.version),
            None,
            &instance,
            |state| {
                state
                    .instance_versions
                    .entry(instance.instance_id.clone())
                    .or_default()
                    .insert(instance.version, instance.clone());
                Ok(())
            },
        )?;
        Ok(Some(proposed))
    }

    pub(crate) fn governed_approval_configuration(
        &self,
        approval: &Approval,
    ) -> Result<ApprovalConfiguration, E> {
        let original: DispatchApproval =
            serde_json::from_value(approval.payload["governance"].clone())
                .map_err(|_| E::CorruptStore)?;
        let task = TaskId::new(approval.task_id.as_deref().ok_or(E::CorruptStore)?)
            .map_err(|_| E::CorruptStore)?;
        let revision = approval.payload["revision"]
            .as_u64()
            .ok_or(E::CorruptStore)? as u32;
        let view = self.application.task(&task).map_err(app_error)?;
        let grant = approval.payload["grant"].as_str().ok_or(E::CorruptStore)?;
        let frozen = self
            .application
            .dispatch_selection_grant(&task, grant)
            .map_err(app_error)?;
        if frozen.as_ref().is_some_and(|saved| {
            saved.approval.retry != original.retry
                || !same_confirmed_selection(&original.selection, &saved.approval.selection)
        }) {
            return Err(E::CorruptStore);
        }
        let run = approval.payload["run"].as_str().ok_or(E::CorruptStore)?;
        let dispatched =
            frozen.is_some()
                && view.task.runs().iter().any(|saved| {
                    saved.id.as_str() == run && saved.authorization_id.as_str() == grant
                });
        let withdrawn = view.task.authorizations().iter().any(|saved| {
            saved.id.as_str() == grant && saved.revoked.is_some() && saved.used_by.is_none()
        });
        let mut preview = if frozen.is_some() {
            // A Dispatch may have committed before the approval receipt. Its own
            // live Run (or a later pause/review) cannot block repairing that receipt.
            let mut blockers = if dispatched {
                vec![]
            } else {
                self.governed_common_blockers(&task, revision, Some(grant))?
            };
            if view
                .task
                .authorizations()
                .iter()
                .any(|a| a.id.as_str() == grant && a.revoked.is_some())
            {
                blockers.push(blocker(E::InvalidTransition, "authorization_revoked"));
            }
            DispatchRulePreview {
                status: if blockers.is_empty() {
                    "selected"
                } else {
                    "common_blocked"
                }
                .into(),
                blockers,
                candidates: vec![],
                selection: frozen
                    .as_ref()
                    .map(|saved| saved.approval.selection.clone()),
                expected_version: view.version.to_string(),
                policy: self
                    .application
                    .task_execution_policy(&task)
                    .map_err(app_error)?
                    .policy,
            }
        } else {
            self.dispatch_rule_preview(
                task.as_str(),
                revision,
                original
                    .selection
                    .rule_ref
                    .is_none()
                    .then_some(original.selection.instance.instance_id.as_str()),
            )?
        };
        if frozen.is_none()
            && (preview.selection.as_ref() != Some(&original.selection)
                || preview.expected_version
                    != approval.payload["version"]
                        .as_u64()
                        .ok_or(E::CorruptStore)?
                        .to_string())
        {
            preview
                .blockers
                .push(blocker(E::ConfigurationChanged, "configuration_changed"));
            preview.status = "common_blocked".into();
        }
        // The proposal is immutable; a refreshed card must not silently approve
        // another candidate just because it is currently available.
        preview.selection = Some(frozen.as_ref().map_or_else(
            || original.selection.clone(),
            |saved| saved.approval.selection.clone(),
        ));
        Ok(ApprovalConfiguration {
            dispatch_preview: Some(preview),
            proposed_selection: Some(original.selection),
            requirements: Some(
                serde_json::from_value(approval.payload["requirements"].clone())
                    .map_err(|_| E::CorruptStore)?,
            ),
            execution_state: Some(if frozen.is_some() {
                "authorization_committed"
            } else {
                "awaiting_confirmation"
            }),
            deny_available: frozen.is_none() || withdrawn,
            ..Default::default()
        })
    }

    pub(crate) fn execution_policy_tool(
        &mut self,
        id: &str,
        name: &str,
        args: Value,
        coordinator: &str,
    ) -> Result<Value, E> {
        match name {
            "lab_dispatch_rules" => Ok(
                json!({"items":self.application.dispatch_rules().map_err(app_error)?,"new_tasks_require_rule":self.state()?.require_dispatch_rule}),
            ),
            "lab_execution_policy" => {
                let task = TaskId::new(args["task_id"].as_str().ok_or(E::InvalidInput)?)
                    .map_err(|_| E::InvalidInput)?;
                self.ensure_governed_task_owner(&task, coordinator)?;
                Ok(json!(
                    self.application
                        .task_execution_policy(&task)
                        .map_err(app_error)?
                ))
            }
            "lab_dispatch_preview" | "lab_dispatch_by_rule" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {
                    task_id: String,
                    revision: u32,
                    expected_version: Option<String>,
                    reason: Option<String>,
                    instance_id: Option<String>,
                    side_effect_check_id: Option<String>,
                    expected_selection: Option<DispatchSelection>,
                    #[serde(default)]
                    resources: Vec<String>,
                    resource_selection: Option<String>,
                    #[serde(default)]
                    resource_reasons: std::collections::BTreeMap<String, String>,
                }
                let input: Input = serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
                if name == "lab_dispatch_preview" {
                    if !input.resources.is_empty()
                        || input.resource_selection.is_some()
                        || !input.resource_reasons.is_empty()
                    {
                        return Err(E::InvalidInput);
                    }
                    return Ok(json!(self.rule_preview_inner(
                        &input.task_id,
                        input.revision,
                        input.instance_id.as_deref(),
                        Some(coordinator)
                    )?));
                }
                let resource_request = json!({"resources":input.resources,"resource_selection":input.resource_selection,"resource_reasons":input.resource_reasons});
                crate::library::dispatch_resource_selection(&resource_request)?;
                let intent_key = format!("{id}-rule-choice");
                let choice = self.conversation.begin_tool(&intent_key, &input.task_id)?;
                let request: GovernedDispatchRequest = if let Some(choice) = choice {
                    serde_json::from_value(choice).map_err(|_| E::CorruptStore)?
                } else {
                    let preview = self.rule_preview_inner(
                        &input.task_id,
                        input.revision,
                        input.instance_id.as_deref(),
                        Some(coordinator),
                    )?;
                    if preview.status != "selected" {
                        return Err(preview_error(&preview));
                    }
                    let selected = preview.selection.ok_or(E::UnsupportedConfiguration)?;
                    if input
                        .expected_selection
                        .as_ref()
                        .is_some_and(|expected| expected != &selected)
                    {
                        return Err(E::ConfigurationChanged);
                    }
                    let expected_version =
                        parse_version(input.expected_version.as_deref().ok_or(E::InvalidInput)?)?;
                    if expected_version.to_string() != preview.expected_version {
                        return Err(E::VersionConflict);
                    }
                    let request = GovernedDispatchRequest {
                        task_id: input.task_id,
                        expected_version,
                        revision: input.revision,
                        reason: input.reason.ok_or(E::InvalidInput)?,
                        expected_selection: selected,
                        side_effect_check_id: input.side_effect_check_id,
                    };
                    self.conversation
                        .finish_tool(&intent_key, &json!(request))?;
                    request
                };
                let mut payload = self.governed_payload(id, &request, Some(coordinator))?;
                payload["resources"] = resource_request["resources"].clone();
                payload["resource_selection"] = resource_request["resource_selection"].clone();
                if !input.resource_reasons.is_empty() {
                    payload["resource_reasons"] = resource_request["resource_reasons"].clone();
                }
                self.freeze_dispatch_resources(&mut payload)?;
                self.propose_or_dispatch_governed(id, request.task_id, &request.reason, payload)
            }
            "lab_record_side_effect_check" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {
                    task_id: String,
                    expected_version: String,
                    check_id: String,
                    run_id: String,
                    observed_terminal_state: prismlab_application::RunTerminalState,
                    conclusion: prismlab_application::SideEffectConclusion,
                    evidence: Vec<String>,
                }
                let input: Input = serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
                let task = TaskId::new(&input.task_id).map_err(|_| E::InvalidInput)?;
                self.ensure_governed_task_owner(&task, coordinator)?;
                let credential = self.task_action_credential(Some(coordinator))?;
                let check = RunSideEffectCheckInput {
                    check_id: input.check_id,
                    run_id: input.run_id,
                    observed_terminal_state: input.observed_terminal_state,
                    conclusion: input.conclusion,
                    evidence: input.evidence,
                };
                Ok(json!(
                    self.application
                        .record_run_side_effect_check(
                            &credential,
                            id,
                            &task,
                            parse_version(&input.expected_version)?,
                            check
                        )
                        .map_err(app_error)?
                ))
            }
            "lab_revoke_execution_authorization" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Input {
                    task_id: String,
                    expected_version: String,
                    authorization_id: String,
                    reason: String,
                }
                let input: Input = serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
                let task = TaskId::new(&input.task_id).map_err(|_| E::InvalidInput)?;
                self.ensure_governed_task_owner(&task, coordinator)?;
                let credential = self.task_action_credential(Some(coordinator))?;
                Ok(json!(
                    self.application
                        .revoke_governed_authorization(
                            &credential,
                            id,
                            &task,
                            parse_version(&input.expected_version)?,
                            &input.authorization_id,
                            &input.reason
                        )
                        .map_err(app_error)?
                ))
            }
            "lab_dispatch_rule_task" => self.dispatch_rule_task_tool(id, args, coordinator),
            _ => Err(E::InvalidInput),
        }
    }

    fn ensure_governed_task_owner(&self, task: &TaskId, coordinator: &str) -> Result<(), E> {
        let view = self.application.task(task).map_err(app_error)?;
        if view
            .task
            .coordinator()
            .is_none_or(|c| c.as_str() != coordinator)
        {
            return Err(E::Forbidden);
        }
        Ok(())
    }

    fn propose_or_dispatch_governed(
        &mut self,
        id: &str,
        task: String,
        reason: &str,
        payload: Value,
    ) -> Result<Value, E> {
        self.check_member_dispatch_executor(&payload)?;
        let member_confirmation = self.member_dispatch_confirmation(&payload)?.is_some();
        if self.state()?.mode == ControlMode::Fine
            || self.pinned_confirmation_required(&payload)?
            || member_confirmation
        {
            let summary = self.member_dispatch_summary(&payload, reason)?;
            let summary = self.resource_dispatch_summary(&payload, &summary)?;
            self.conversation
                .decide(&format!("{id}-approval"), None, &payload, |state| {
                    state.approvals.insert(
                        id.into(),
                        Approval {
                            id: id.into(),
                            task_id: Some(task.clone()),
                            instance_id: payload["instance"]
                                .as_str()
                                .ok_or(E::CorruptStore)?
                                .into(),
                            kind: "dispatch".into(),
                            summary: summary.clone(),
                            payload: payload.clone(),
                            decision: None,
                        },
                    );
                    Ok(())
                })?;
            Ok(json!({"task_id":task,"approval_id":id,"state":"awaiting_approval"}))
        } else {
            let version = self.authorize_dispatch(&payload)?;
            Ok(
                json!({"task_id":task,"run_id":payload["run"],"version":version.to_string(),"state":"queued"}),
            )
        }
    }

    pub(crate) fn dispatch_rule_task_tool(
        &mut self,
        id: &str,
        args: Value,
        coordinator: &str,
    ) -> Result<Value, E> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Input {
            rule_ref: DispatchRuleRef,
            requirements: Requirements,
            inputs: Option<Vec<prismlab_application::MaterialRef>>,
            #[serde(default)]
            resources: Vec<String>,
            resource_selection: Option<String>,
            #[serde(default)]
            resource_reasons: std::collections::BTreeMap<String, String>,
            /// Optional origin and scope (`dispatch_guard`).
            #[serde(default)]
            origin_key: Option<String>,
            #[serde(default)]
            plan_step: Option<PlanStepRef>,
            #[serde(default)]
            scope_paths: Vec<String>,
        }
        let mut input: Input = serde_json::from_value(args).map_err(|_| E::InvalidInput)?;
        let resource_request = json!({"resources":input.resources,"resource_selection":input.resource_selection,"resource_reasons":input.resource_reasons});
        crate::library::dispatch_resource_selection(&resource_request)?;
        let origin = crate::dispatch_guard::DispatchOrigin {
            origin_key: input.origin_key.take(),
            plan_step: input.plan_step.take(),
            scope_paths: std::mem::take(&mut input.scope_paths),
        };
        self.application
            .dispatch_rule(&input.rule_ref)
            .map_err(app_error)?;
        if let Some(inputs) = &input.inputs {
            prismlab_application::validate_material_refs(inputs).map_err(app_error)?;
            for material in inputs {
                self.material(&material.material_id, Some(&material.version))?;
            }
        }
        self.validate_origin(&origin)?;
        if input.requirements.fine_rules.is_none() {
            input.requirements.fine_rules =
                Some(prismlab_application::FineToolRules::task_default());
        }
        let credential = self.task_action_credential(Some(coordinator))?;
        let task = TaskId::new(format!("task-{id}")).map_err(|_| E::InvalidInput)?;
        // Work that already has a task gets that task back; nothing is created.
        let mut guard =
            self.dispatch_guard(id, coordinator, &task, &origin, &input.requirements)?;
        if let Some(repeat) = guard.repeat.take() {
            return Ok(self.repeat_answer(repeat, coordinator));
        }
        let source_plan = origin
            .plan_step
            .as_ref()
            .map(|step| {
                self.application
                    .plan(&step.plan_id)
                    .map(|plan| (step.plan_id.clone(), plan.version))
                    .map_err(app_error)
            })
            .transpose()?;
        self.bind_member_task_source(
            id,
            task.as_str(),
            source_plan
                .as_ref()
                .map(|(plan, version)| (plan.as_str(), version.as_str())),
        )?;
        let created = self
            .application
            .create_task_with_dispatch_rule(
                &credential,
                prismlab_application::CommandRequest {
                    id: format!("{id}-create"),
                    task_id: task.clone(),
                    expected_version: Some(0),
                    command: prismlab_application::Command::Create {
                        coordinator: Some(coordinator.into()),
                        requirements: input.requirements.clone(),
                    },
                },
                input.rule_ref,
            )
            .map_err(app_error)?;
        // Saved before the rule's choice, so a task whose choice fails is
        // still found by a later dispatch of the same work.
        self.record_dispatch_guard(id, task.as_str(), &origin, &guard)?;
        let choice_key = format!("{id}-new-rule-choice");
        let request: GovernedDispatchRequest =
            if let Some(saved) = self.conversation.begin_tool(&choice_key, &task.as_str())? {
                serde_json::from_value(saved).map_err(|_| E::CorruptStore)?
            } else {
                let preview = self.rule_preview_inner(task.as_str(), 1, None, Some(coordinator))?;
                if preview.status != "selected" {
                    let error = preview_error(&preview);
                    self.note_member_rule_refusal(id, task.as_str(), 1, &error.to_string())?;
                    return Err(error);
                }
                let request = GovernedDispatchRequest {
                    task_id: task.as_str().into(),
                    expected_version: created.version,
                    revision: 1,
                    reason: format!("按用户已批准任务类型规则派发：{}", input.requirements.goal),
                    expected_selection: preview.selection.ok_or(E::UnsupportedConfiguration)?,
                    side_effect_check_id: None,
                };
                self.conversation
                    .finish_tool(&choice_key, &json!(request))?;
                request
            };
        let mut payload = self.governed_payload(id, &request, Some(coordinator))?;
        payload["resources"] = resource_request["resources"].clone();
        payload["resource_selection"] = resource_request["resource_selection"].clone();
        if !input.resource_reasons.is_empty() {
            payload["resource_reasons"] = resource_request["resource_reasons"].clone();
        }
        self.freeze_dispatch_resources(&mut payload)?;
        if let Some(inputs) = input.inputs {
            payload["inputs"] = json!(inputs);
            payload["material_inputs_version"] = json!("0");
        }
        self.note_scope_overlap(id, task.as_str(), payload["instance"].as_str(), &guard)?;
        let result =
            self.propose_or_dispatch_governed(id, request.task_id, &request.reason, payload)?;
        Ok(self.with_guard_facts(result, coordinator, &[task.as_str()], &guard))
    }
}

fn mode_name(mode: ControlMode) -> &'static str {
    match mode {
        ControlMode::Automatic => "automatic",
        ControlMode::Fine => "fine",
    }
}
fn parse_mode(mode: &str) -> Result<ControlMode, E> {
    match mode {
        "automatic" => Ok(ControlMode::Automatic),
        "fine" => Ok(ControlMode::Fine),
        _ => Err(E::InvalidInput),
    }
}
fn parse_version(version: &str) -> Result<u64, E> {
    if version.is_empty() || !version.bytes().all(|c| c.is_ascii_digit()) {
        return Err(E::InvalidInput);
    }
    version.parse().map_err(|_| E::InvalidInput)
}

pub(crate) fn execution_policy_tool_descriptions(role: MessageAuthor) -> Vec<Value> {
    if role != MessageAuthor::Coordinator {
        return vec![];
    }
    let string = json!({"type":"string"});
    let revision = json!({"type":"integer","minimum":1});
    let requirement = json!({"type":"object","properties":{"goal":string,"work_scope":string,"deliverables":{"type":"array","items":string},"acceptance_criteria":{"type":"array","items":string},"fine_rules":crate::fine_rules::tool_rule_schema()},"required":["goal","work_scope","deliverables","acceptance_criteria"],"additionalProperties":false});
    let specs = vec![
        (
            "lab_dispatch_rules",
            "Read the user's approved task-type rules. Choose by the rule's name/purpose; do not invent candidates or retry permissions.",
            json!({}),
            vec![],
        ),
        (
            "lab_execution_policy",
            "Read one owned task's frozen rule reference, automatic retry allowance and historical usage.",
            json!({"task_id":string}),
            vec!["task_id"],
        ),
        (
            "lab_dispatch_rule_task",
            "Create a task under an existing user-approved task-type rule, optionally selecting exact local material versions as inputs. New policy has zero automatic retries and inherits conversation budget. Fine mode only proposes human approval.",
            json!({"rule_ref":{"type":"object","properties":{"rule_id":string,"version":string},"required":["rule_id","version"],"additionalProperties":false},"requirements":requirement,"inputs":{"type":"array","maxItems":100,"items":{"type":"object","properties":{"material_id":string,"version":string},"required":["material_id","version"],"additionalProperties":false}}}),
            vec!["rule_ref", "requirements"],
        ),
        (
            "lab_dispatch_preview",
            "Preview an owned task's rule. Shared permission/budget/control blockers and unknown availability never justify fallback.",
            json!({"task_id":string,"revision":revision,"instance_id":string}),
            vec!["task_id", "revision"],
        ),
        (
            "lab_dispatch_by_rule",
            "Dispatch an owned task by its approved rule, or propose the exact choice in Fine mode. Retries require the latest ended-run side-effect check and remaining automatic allowance.",
            json!({"task_id":string,"revision":revision,"expected_version":string,"reason":string,"instance_id":string,"side_effect_check_id":string,"expected_selection":{"type":"object"}}),
            vec!["task_id", "revision", "expected_version", "reason"],
        ),
        (
            "lab_record_side_effect_check",
            "Record an evidence-based check of an ended run. Rework is not process exit; unknown/active effects must remain needs_reconciliation.",
            json!({"task_id":string,"expected_version":string,"check_id":string,"run_id":string,"observed_terminal_state":{"enum":["succeeded","failed","interrupted","withdrawn"]},"conclusion":{"enum":["safe_to_retry","needs_reconciliation"]},"evidence":{"type":"array","minItems":1,"items":string}}),
            vec![
                "task_id",
                "expected_version",
                "check_id",
                "run_id",
                "observed_terminal_state",
                "conclusion",
                "evidence",
            ],
        ),
        (
            "lab_revoke_execution_authorization",
            "Explicitly withdraw your own unused governed grant before a new proposal. Never withdraw a dispatched or user-approved grant; preserve its reason and history.",
            json!({"task_id":string,"expected_version":string,"authorization_id":string,"reason":string}),
            vec!["task_id", "expected_version", "authorization_id", "reason"],
        ),
    ];
    specs
        .into_iter()
        .map(|(name, description, properties, required)| {
            let mut tool = json!({"name":name,"description":description,"inputSchema":{"type":"object","properties":properties,"required":required,"additionalProperties":false}});
            if name == "lab_dispatch_rule_task" {
                crate::dispatch_guard::add_origin_schema(&mut tool);
            }
            if matches!(name, "lab_dispatch_rule_task" | "lab_dispatch_by_rule") {
                crate::tools::add_dispatch_resource_schema(&mut tool);
            }
            tool
        })
        .collect()
}
