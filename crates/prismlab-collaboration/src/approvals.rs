//! Human confirmation of configured dispatches is separate from the Agent's
//! proposal. An unsuccessful execution never consumes the pending decision.
use crate::{CollaborationError as E, *};
use prismlab_application::{Requirements, customization_version};
use prismlab_domain::TaskId;
use serde::Serialize;
use serde_json::{Value, json};

/// An approval that still needs a user decision or delivery reconciliation.
/// Withdrawn native requests and replies Lab handles automatically are not
/// user work. Both the task stage and the Web snapshot use this predicate.
pub fn approval_requires_user(approval: &Approval) -> bool {
    let lab_answers = (approval.payload["automatic"] == true
        || approval.payload["fine_auto_pending"] == true
        || approval.payload["lab_bridge_auto"] == true
        || approval.payload["auto_denied_invalid_args"] == true)
        && approval.payload["response_delivery"] != "reconcile";
    (approval.decision.is_none()
        || matches!(
            approval.payload["response_delivery"].as_str(),
            Some("not_queued" | "reconcile")
        ))
        && approval.payload["resolved"] != true
        && approval.payload["invalidated"] != true
        && !lab_answers
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ApprovalConfiguration {
    pub proposed_plan: Option<prismlab_application::PlanView>,
    pub plan_blocker: Option<String>,
    pub plan_tasks_created: bool,
    pub execution_preview: Option<ExecutionPreview>,
    pub requirements: Option<Requirements>,
    pub proposed_configuration: Option<ConfigurationExpectation>,
    pub execution_state: Option<&'static str>,
    pub deny_available: bool,
    pub dispatch_preview: Option<DispatchRulePreview>,
    pub proposed_selection: Option<prismlab_application::DispatchSelection>,
}

impl ProjectController {
    pub fn approval_configuration(&self, approval: &Approval) -> Result<ApprovalConfiguration, E> {
        if approval.kind == "scheduled_check" {
            return self.scheduled_check_approval_configuration(approval);
        }
        if approval.kind == "plan" {
            let (plan, blocker, applied) = self.plan_approval(approval)?;
            return Ok(ApprovalConfiguration {
                proposed_plan: Some(plan),
                plan_blocker: blocker,
                plan_tasks_created: applied,
                deny_available: !applied && approval.decision != Some(true),
                ..Default::default()
            });
        }
        if approval.kind == "task_mutation" {
            return Ok(ApprovalConfiguration {
                deny_available: approval.decision.is_none()
                    || (approval.decision == Some(false)
                        && approval.payload["response_delivery"] == "not_queued")
                    || (approval.decision == Some(true)
                        && approval.payload["effect_state"] == "not_applied"),
                ..Default::default()
            });
        }
        let empty = ApprovalConfiguration {
            deny_available: true,
            ..Default::default()
        };
        if approval.kind == "revision" {
            return self.plain_task_approval_configuration(approval);
        }
        if approval.kind != "dispatch" {
            return Ok(empty);
        }
        if !approval.payload["governance"].is_null() {
            return self.governed_approval_configuration(approval);
        }
        let Some(task) = &approval.task_id else {
            return Ok(empty);
        };
        let id = TaskId::new(task).map_err(|_| E::CorruptStore)?;
        if self
            .application
            .task_customization(&id)
            .map_err(app_error)?
            .is_none()
        {
            return self.plain_task_approval_configuration(approval);
        }
        let view = self.application.task(&id).map_err(app_error)?;
        let grant = approval.payload["grant"].as_str().ok_or(E::CorruptStore)?;
        let frozen = self
            .application
            .execution_grant(&id, grant)
            .map_err(app_error)?;
        let mut preview = self.execution_preview(
            task,
            &approval.instance_id,
            view.task.current_revision().number.get(),
        )?;
        if let Some(snapshot) = &frozen {
            let mode = match snapshot.mode.as_str() {
                "automatic" => ControlMode::Automatic,
                "fine" => ControlMode::Fine,
                _ => return Err(E::CorruptStore),
            };
            preview.expected_configuration = Some(ConfigurationExpectation {
                instance_version: snapshot.instance.version.clone(),
                mode,
                reasoning_effort: snapshot.instance.reasoning_effort.clone(),
                service_tier: snapshot.instance.service_tier.clone(),
                fast_mode: snapshot.instance.fast_mode,
                ultracode: snapshot.instance.ultracode,
                pinned_resources: snapshot.tools.requested_resources.clone(),
            });
            preview.model = snapshot.model.clone();
            preview.tools = snapshot.tools.clone();
            preview.per_run_max_turns = snapshot.per_run_max_turns;
            // A later instance edit is not the already authorized selection.
            preview.blockers.retain(|b| {
                !matches!(
                    b.code.as_str(),
                    "unsupported_configuration"
                        | "instance_unavailable"
                        | "pinned_profile_unsupported"
                        | "pinned_resources_changed"
                )
            });
            let state = self.state()?;
            if state.authorization.native_config && state.authorization.model_calls {
                preview
                    .blockers
                    .retain(|b| b.code != "authorization_required");
            }
            let original = state
                .instance_versions
                .get(&approval.instance_id)
                .and_then(|versions| {
                    versions.get(&customization_version(&snapshot.instance.version).ok()?)
                })
                .ok_or(E::CorruptStore)?;
            if self.availability(original).availability != "available" {
                preview.blockers.push(ConfigurationBlocker {
                    code: "instance_unavailable".into(),
                    message: E::UnsupportedConfiguration.to_string(),
                });
            }
            if let Some(set) = &snapshot.tools.frozen_set {
                if !self.factory.pinned_supported(original, mode) {
                    preview.blockers.push(ConfigurationBlocker {
                        code: "pinned_profile_unsupported".into(),
                        message: E::UnsupportedConfiguration.to_string(),
                    });
                }
                if let Err(error) = self.factory.restore_resources(&self.resource_scope(), set) {
                    preview.blockers.push(ConfigurationBlocker {
                        code: "pinned_resources_changed".into(),
                        message: error.to_string(),
                    });
                }
            }
        }
        if approval.payload["revision"].as_u64()
            != Some(u64::from(view.task.current_revision().number.get()))
            || (frozen.is_none() && approval.payload["version"].as_u64() != Some(view.version))
        {
            preview.blockers.push(ConfigurationBlocker {
                code: "version_conflict".into(),
                message: "任务状态或要求已改变；请拒绝旧提案并根据当前状态重新提出。".into(),
            });
        }
        preview.available = preview.blockers.is_empty();
        Ok(ApprovalConfiguration {
            execution_preview: Some(preview),
            requirements: Some(
                serde_json::from_value(approval.payload["requirements"].clone())
                    .map_err(|_| E::CorruptStore)?,
            ),
            proposed_configuration: serde_json::from_value(
                approval.payload["expected_configuration"].clone(),
            )
            .ok(),
            execution_state: Some(if frozen.is_some() {
                "authorization_committed"
            } else {
                "awaiting_confirmation"
            }),
            deny_available: frozen.is_none(),
            ..Default::default()
        })
    }

    pub fn approve_governed_dispatch(
        &mut self,
        command: &str,
        id: &str,
        allow: bool,
        expected: Option<prismlab_application::DispatchSelection>,
    ) -> Result<(), E> {
        valid_id(command)?;
        let approval = self.state()?.approvals.get(id).ok_or(E::NotFound)?.clone();
        if approval.kind != "dispatch" || approval.payload["governance"].is_null() {
            return Err(E::InvalidInput);
        }
        let key = format!("governed-approval-{command}");
        if self
            .conversation
            .begin_tool(&key, &(id, allow, &expected))?
            .is_some()
        {
            return Ok(());
        }
        if self
            .conversation
            .decision_replay(command, None, &("approve", id, allow))?
        {
            if approval.decision != Some(allow) {
                return Err(E::InvalidTransition);
            }
            return self.finish_task_approval(&key, command, &approval, allow);
        }
        if approval.decision == Some(false) && !allow {
            return self.finish_task_approval(&key, command, &approval, false);
        }
        self.ensure_handoff_idle()?;
        if approval.decision.is_some()
            || approval.payload["invalidated"] == true
            || approval.payload["resolved"] == true
        {
            return Err(E::InvalidTransition);
        }
        let configuration = self.governed_approval_configuration(&approval)?;
        let result = (|| {
            if allow {
                let expected = expected
                    .as_ref()
                    .ok_or(E::ConfigurationConfirmationRequired)?;
                if configuration.proposed_selection.as_ref() != Some(expected) {
                    return Err(E::ConfigurationChanged);
                }
                let preview = configuration
                    .dispatch_preview
                    .as_ref()
                    .ok_or(E::CorruptStore)?;
                if preview.status != "selected" || !preview.blockers.is_empty() {
                    return Err(crate::execution_policy::preview_error(preview));
                }
                self.conversation.decide(&format!("{command}-human-confirmation"), None, &(id, expected), |state| {
                    let approval = state.approvals.get_mut(id).ok_or(E::NotFound)?;
                    if approval.payload["human_confirmations"].is_null() { approval.payload["human_confirmations"] = json!([]); }
                    approval.payload["human_confirmations"].as_array_mut().ok_or(E::CorruptStore)?
                        .push(json!({"command_id":command,"expected_selection":expected,"dispatch_preview":preview}));
                    Ok(())
                })?;
                let mut payload = approval.payload.clone();
                // This flag is set only by this authenticated user entry point,
                // never accepted as a tool argument from a coordinator.
                payload["human_confirmed"] = json!(true);
                self.authorize_dispatch_with_confirmation(&payload, Some(command))?;
            } else if !configuration.deny_available {
                return Err(E::InvalidTransition);
            }
            self.record_task_approval_decision(command, id, allow)?;
            Ok(())
        })();
        if let Err(error) = result {
            self.configured_approval_failure(command, id, &approval, error)?;
            return Err(error);
        }
        self.finish_task_approval(&key, command, &approval, allow)
    }

    pub fn approve_with_configuration(
        &mut self,
        command: &str,
        id: &str,
        allow: bool,
        expected: Option<ConfigurationExpectation>,
    ) -> Result<(), E> {
        let state = self.state()?;
        let approval = state.approvals.get(id).ok_or(E::NotFound)?.clone();
        if approval.kind == "new_task_rule" {
            if expected.is_some() {
                return Err(E::InvalidInput);
            }
            return self.approve_new_task_rule(command, id, allow);
        }
        if approval.kind == "scheduled_check" {
            if expected.is_some() {
                return Err(E::InvalidInput);
            }
            return self.approve_scheduled_check(command, id, allow);
        }
        if !approval.payload["governance"].is_null() {
            if expected.is_some() {
                return Err(E::InvalidInput);
            }
            return self.approve_governed_dispatch(command, id, allow, None);
        }
        let configuration = self.approval_configuration(&approval)?;
        if configuration.execution_state.is_none() {
            if expected.is_some() {
                return Err(E::InvalidInput);
            }
            return self.approve_legacy(command, id, allow);
        }
        if configuration.execution_preview.is_none() {
            if expected.is_some() {
                return Err(E::InvalidInput);
            }
            return self.approve_plain_task_request(command, &approval, allow, &configuration);
        }
        let key = format!("configured-approval-{command}");
        if self
            .conversation
            .begin_tool(&key, &(id, allow, &expected))?
            .is_some()
        {
            return Ok(());
        }
        let replay = self
            .conversation
            .decision_replay(command, None, &("approve", id, allow))?;
        if replay {
            if approval.decision != Some(allow) {
                return Err(E::InvalidTransition);
            }
            // The execution/decision already committed. Only repair its receipt
            // (and any missing denial notification), never re-admit old work.
            return self.finish_task_approval(&key, command, &approval, allow);
        }
        if approval.decision == Some(false) && !allow {
            return self.finish_task_approval(&key, command, &approval, false);
        }
        self.ensure_handoff_idle()?;
        if (approval.decision.is_some() && !replay)
            || approval.payload["invalidated"] == true
            || approval.payload["resolved"] == true
        {
            return Err(E::InvalidTransition);
        }
        let result = (|| {
            if allow {
                let expected = expected
                    .as_ref()
                    .ok_or(E::ConfigurationConfirmationRequired)?;
                let preview = configuration
                    .execution_preview
                    .as_ref()
                    .ok_or(E::CorruptStore)?;
                if preview
                    .expected_configuration
                    .as_ref()
                    .is_none_or(|actual| !expected.matches(actual))
                {
                    return Err(E::ConfigurationChanged);
                }
                if let Some(blocker) = preview.blockers.first() {
                    return Err(match blocker.code.as_str() {
                        "authorization_required" => E::AuthorizationRequired,
                        "budget_exhausted" => E::BudgetExhausted,
                        "dependency_unsatisfied" => E::DependencyUnsatisfied,
                        "version_conflict" => E::VersionConflict,
                        "paused_or_cancelled" => E::InvalidTransition,
                        _ => E::UnsupportedConfiguration,
                    });
                }
                self.conversation.decide(&format!("{command}-human-confirmation"),None,&(id,expected),|state| {
                    let approval=state.approvals.get_mut(id).ok_or(E::NotFound)?;
                    if approval.payload["human_confirmations"].is_null() { approval.payload["human_confirmations"]=json!([]); }
                    approval.payload["human_confirmations"].as_array_mut().ok_or(E::CorruptStore)?.push(json!({"command_id":command,"expected_configuration":expected,"execution_preview":preview}));
                    Ok(())
                })?;
                let mut payload = approval.payload.clone();
                payload["expected_configuration"] = json!(expected);
                payload["human_confirmed"] = json!(true);
                self.authorize_dispatch_with_confirmation(&payload, Some(command))?;
            } else if !configuration.deny_available {
                return Err(E::InvalidTransition);
            }
            self.record_task_approval_decision(command, id, allow)?;
            Ok(())
        })();
        if let Err(error) = result {
            self.configured_approval_failure(command, id, &approval, error)?;
            return Err(error);
        }
        self.finish_task_approval(&key, command, &approval, allow)
    }

    fn record_task_approval_decision(
        &mut self,
        command: &str,
        id: &str,
        allow: bool,
    ) -> Result<(), E> {
        self.conversation
            .decide(command, None, &("approve", id, allow), |state| {
                let approval = state.approvals.get_mut(id).ok_or(E::NotFound)?;
                if approval.decision.is_some() {
                    return Err(E::InvalidTransition);
                }
                approval.decision = Some(allow);
                approval.payload["last_error"] = Value::Null;
                if !allow {
                    // A page reload changes the command ID, not the decision or
                    // the coordinator notification still owed by this request.
                    approval.payload["decision_command"] = json!(command);
                    approval.payload["decision_message_id"] = json!(format!("{command}-decision"));
                    approval.payload["response_delivery"] = json!("not_queued");
                }
                Ok(())
            })?;
        Ok(())
    }

    fn finish_task_approval(
        &mut self,
        key: &str,
        command: &str,
        approval: &Approval,
        allow: bool,
    ) -> Result<(), E> {
        if !allow {
            let recorded = self
                .state()?
                .approvals
                .remove(&approval.id)
                .ok_or(E::NotFound)?;
            if recorded.decision != Some(false) {
                return Err(E::InvalidTransition);
            }
            let (original, message) = match (
                recorded.payload["decision_command"].as_str(),
                recorded.payload["decision_message_id"].as_str(),
            ) {
                (Some(original), Some(message)) => (original.to_owned(), message.to_owned()),
                (None, None)
                    if self.conversation.decision_replay(
                        command,
                        None,
                        &("approve", &approval.id, false),
                    )? =>
                {
                    // A receipt retry from before durable denial metadata was
                    // introduced can still name its exact original command.
                    let message = format!("{command}-decision");
                    self.conversation.decide(
                        &format!("{command}-denial-delivery"),
                        None,
                        &(&approval.id, &message),
                        |state| {
                            let approval =
                                state.approvals.get_mut(&approval.id).ok_or(E::NotFound)?;
                            approval.payload["decision_command"] = json!(command);
                            approval.payload["decision_message_id"] = json!(message);
                            approval.payload["response_delivery"] = json!("not_queued");
                            Ok(())
                        },
                    )?;
                    (command.to_owned(), message)
                }
                _ => return Err(E::InvalidTransition),
            };
            self.bind_member_dispatch_message_source(&message, &recorded.payload)?;
            self.conversation.append(ChatMessage {
                id: message.clone(),
                sequence: 0,
                author: MessageAuthor::Lab,
                instance_id: None,
                task_id: approval.task_id.clone(),
                run_id: None,
                kind: MessageKind::Status,
                text: crate::approval_reason::denial_text(
                    &recorded,
                    "用户拒绝了这次派发提案；没有新执行授权。请根据当前要求与配置提出后续建议。",
                ),
                delivery: MessageDelivery::Queued,
                turn_id: None,
                recipient: approval.payload["coordinator"].as_str().map(str::to_owned),
                source_outbox: None,
                target_run: None,
            })?;
            self.conversation.decide(
                &format!("{original}-denial-queued"),
                None,
                &(&approval.id, &message),
                |state| {
                    let approval = state.approvals.get_mut(&approval.id).ok_or(E::NotFound)?;
                    approval.payload["response_delivery"] = json!("queued");
                    approval.payload["last_error"] = Value::Null;
                    Ok(())
                },
            )?;
        }
        self.conversation
            .finish_tool(key, &json!({"completed":true}))?;
        Ok(())
    }

    fn plain_task_approval_configuration(
        &self,
        approval: &Approval,
    ) -> Result<ApprovalConfiguration, E> {
        let task = TaskId::new(approval.task_id.as_deref().ok_or(E::CorruptStore)?)
            .map_err(|_| E::CorruptStore)?;
        let view = self.application.task(&task).map_err(app_error)?;
        let (revision, authorization) = if approval.kind == "revision" {
            let request: TaskRevisionRequest =
                serde_json::from_value(approval.payload["request"].clone())
                    .map_err(|_| E::CorruptStore)?;
            (
                request.revision,
                format!(
                    "grant-{}",
                    approval.payload["call"].as_str().ok_or(E::CorruptStore)?
                ),
            )
        } else {
            (
                approval.payload["revision"].as_u64().unwrap_or(1) as u32,
                approval.payload["grant"]
                    .as_str()
                    .ok_or(E::CorruptStore)?
                    .to_owned(),
            )
        };
        let original = &view
            .task
            .revisions()
            .iter()
            .find(|item| item.number.get() == revision)
            .ok_or(E::CorruptStore)?
            .requirements;
        let frozen = self
            .application
            .fine_rule_grant(&task, &authorization)
            .map_err(app_error)?;
        let rules = match frozen {
            Some(grant) => grant.rules,
            None => self
                .application
                .task_fine_rules(&task, revision)
                .map_err(app_error)?,
        };
        let committed = view
            .task
            .authorizations()
            .iter()
            .any(|grant| grant.id.as_str() == authorization);
        Ok(ApprovalConfiguration {
            requirements: Some(Requirements {
                goal: original.goal().into(),
                work_scope: original.work_scope().into(),
                deliverables: original.deliverables().to_vec(),
                acceptance_criteria: original.acceptance_criteria().to_vec(),
                fine_rules: Some(rules),
            }),
            execution_state: Some(if committed {
                "authorization_committed"
            } else {
                "awaiting_confirmation"
            }),
            deny_available: !committed,
            ..Default::default()
        })
    }

    fn approve_plain_task_request(
        &mut self,
        command: &str,
        approval: &Approval,
        allow: bool,
        configuration: &ApprovalConfiguration,
    ) -> Result<(), E> {
        let id = &approval.id;
        let key = format!("task-approval-{command}");
        if self.conversation.begin_tool(&key, &(id, allow))?.is_some() {
            return Ok(());
        }
        if self
            .conversation
            .decision_replay(command, None, &("approve", id, allow))?
        {
            if approval.decision != Some(allow) {
                return Err(E::InvalidTransition);
            }
            return self.finish_task_approval(&key, command, approval, allow);
        }
        if approval.decision == Some(false) && !allow {
            return self.finish_task_approval(&key, command, approval, false);
        }
        self.ensure_handoff_idle()?;
        if approval.decision.is_some()
            || approval.payload["invalidated"] == true
            || approval.payload["resolved"] == true
        {
            return Err(E::InvalidTransition);
        }
        let result = (|| {
            if allow {
                let state = self.state()?;
                if state.control != LabControl::Active {
                    return Err(E::InvalidTransition);
                }
                if !state.authorization.native_config || !state.authorization.model_calls {
                    return Err(E::AuthorizationRequired);
                }
                if approval.kind == "dispatch" {
                    self.authorize_dispatch_with_confirmation(&approval.payload, Some(command))?;
                } else {
                    let request: TaskRevisionRequest =
                        serde_json::from_value(approval.payload["request"].clone())
                            .map_err(|_| E::CorruptStore)?;
                    let materials = if approval.payload["material_inputs"].is_null() {
                        prismlab_application::MaterialSelectionExpectation {
                            revision: request.revision,
                            version: "0".into(),
                            inputs: vec![],
                        }
                    } else {
                        serde_json::from_value(approval.payload["material_inputs"].clone())
                            .map_err(|_| E::CorruptStore)?
                    };
                    self.authorize_revision_with_confirmation(
                        &approval.payload,
                        materials,
                        Some(command),
                    )?;
                }
            } else if !configuration.deny_available {
                return Err(E::InvalidTransition);
            }
            self.record_task_approval_decision(command, id, allow)?;
            Ok(())
        })();
        if let Err(error) = result {
            self.configured_approval_failure(command, id, approval, error)?;
            return Err(error);
        }
        self.finish_task_approval(&key, command, approval, allow)
    }

    fn configured_approval_failure(
        &mut self,
        command: &str,
        id: &str,
        approval: &Approval,
        error: E,
    ) -> Result<(), E> {
        let message = error.to_string();
        let key = format!("{command}-approval-error-{error:?}");
        self.bind_member_dispatch_message_source(&key, &approval.payload)?;
        self.conversation
            .decide(&key, None, &(id, &message), |state| {
                state.approvals.get_mut(id).ok_or(E::NotFound)?.payload["last_error"] =
                    json!(message);
                Ok(())
            })?;
        self.conversation.append(ChatMessage {id:key,sequence:0,author:MessageAuthor::Lab,instance_id:None,task_id:approval.task_id.clone(),run_id:None,kind:MessageKind::Status,text:format!("执行请求 {id} 尚未完成：{message} 请核对待处理提案；此前已保存的授权或产物保留，不要自动复制任务重试。"),delivery:MessageDelivery::Queued,turn_id:None,recipient:approval.payload["coordinator"].as_str().map(str::to_owned),source_outbox:None,target_run:None})?;
        Ok(())
    }
}
