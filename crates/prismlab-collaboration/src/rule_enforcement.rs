//! The switch governs creation of new work, not existing Task policies.
use crate::{CollaborationError as E, *};
use prismlab_application::{Command, CommandRequest, CommandResult, DispatchRuleRef};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Serialize, Deserialize)]
struct RuleExceptionDelivery {
    message: String,
    finish: String,
    #[serde(default)]
    result: Option<Value>,
}

impl ProjectController {
    pub fn set_rule_enforcement(
        &mut self,
        command: &str,
        expected: u64,
        enabled: bool,
    ) -> Result<(), E> {
        if self.conversation.decision_replay(
            command,
            Some(expected),
            &("require_dispatch_rule", enabled),
        )? {
            return Ok(());
        }
        self.ensure_handoff_idle()?;
        self.conversation.decide(
            command,
            Some(expected),
            &("require_dispatch_rule", enabled),
            |state| {
                state.require_dispatch_rule = enabled;
                Ok(())
            },
        )?;
        Ok(())
    }

    /// Called after duplicate-work resolution, before choosing or creating an
    /// executor. User exceptions are exact saved decisions, never tool flags.
    pub(crate) fn propose_unruled_task(
        &mut self,
        call: &str,
        args: &Value,
        coordinator: &str,
        task: &str,
    ) -> Result<Option<Value>, E> {
        let mut approval_id = self
            .conversation
            .control_record::<String>("rule_proposal_id", call)?
            .unwrap_or_else(|| format!("rule-{call}"));
        if let Some(approval) = self.state()?.approvals.get(&approval_id) {
            if approval.kind == "new_task_rule" {
                if approval.payload["arguments"] != *args
                    || approval.payload["task"].as_str() != Some(task)
                    || approval.payload["coordinator"].as_str() != Some(coordinator)
                {
                    return Err(E::IdempotencyConflict);
                }
                if approval.decision == Some(false) {
                    return Err(E::AuthorizationRequired);
                }
                if approval.decision == Some(true) {
                    let command = approval.payload["decision_command"]
                        .as_str()
                        .ok_or(E::CorruptStore)?;
                    if self.conversation.decision_replay(
                        command,
                        None,
                        &("approve", &approval_id, true),
                    )? {
                        return Ok(None);
                    }
                    return Err(E::CorruptStore);
                }
                return Ok(Some(
                    json!({"task_id":task,"approval_id":approval_id,"state":"awaiting_rule_exception","task_created":false}),
                ));
            }
            approval_id = fresh_id("rule-proposal-")?;
        }
        match self
            .application
            .task(&prismlab_domain::TaskId::new(task).map_err(|_| E::InvalidInput)?)
        {
            Ok(_) => return Ok(None),
            Err(prismlab_application::ApplicationError::NotFound) => {}
            Err(error) => return Err(app_error(error)),
        }
        if !self.state()?.require_dispatch_rule {
            return Ok(None);
        }
        if crate::valid_id(&approval_id).is_err() {
            approval_id = fresh_id("rule-proposal-")?;
        }
        self.conversation
            .save_control_record("rule_proposal_id", call, &approval_id)?;
        let proposal_command = match self
            .conversation
            .control_record::<String>("rule_proposal_command", call)?
        {
            Some(command) => command,
            None => {
                let legacy = format!("{call}-rule-proposal");
                let command = if valid_id(&legacy).is_ok() {
                    legacy
                } else {
                    fresh_id("rule-proposed-")?
                };
                self.conversation
                    .save_control_record("rule_proposal_command", call, &command)?;
                command
            }
        };
        let payload = json!({"call":call,"task":task,"coordinator":coordinator,"arguments":args,"allow_available":true});
        self.conversation.decide(&proposal_command, None, &payload, |state| {
            state.approvals.insert(approval_id.clone(), Approval {
                id:approval_id.clone(),task_id:None,instance_id:coordinator.into(),kind:"new_task_rule".into(),
                summary:format!("确认规则外新任务：{}\n{}\n这次确认只允许创建这一项规则外任务；成员、模型、预算与实际派工审批继续按原入口。",args["requirements"]["goal"].as_str().unwrap_or(task),args["requirements"]),
                payload:payload.clone(),decision:None,
            }); Ok(())
        })?;
        Ok(Some(
            json!({"task_id":task,"approval_id":approval_id,"state":"awaiting_rule_exception","task_created":false}),
        ))
    }

    pub(crate) fn approve_new_task_rule(
        &mut self,
        command: &str,
        id: &str,
        allow: bool,
    ) -> Result<(), E> {
        let approval = self
            .state()?
            .approvals
            .get(id)
            .cloned()
            .ok_or(E::NotFound)?;
        if approval.kind != "new_task_rule" || approval.payload["invalidated"] == true {
            return Err(E::InvalidTransition);
        }
        let replay = self
            .conversation
            .decision_replay(command, None, &("approve", id, allow))?;
        if !replay {
            self.ensure_handoff_idle()?;
            if approval.decision.is_some() {
                return Err(E::InvalidTransition);
            }
            self.conversation
                .decide(command, None, &("approve", id, allow), |state| {
                    let approval = state.approvals.get_mut(id).ok_or(E::NotFound)?;
                    approval.decision = Some(allow);
                    approval.payload["decision_command"] = json!(command);
                    approval.payload["response_delivery"] = json!("not_queued");
                    Ok(())
                })?;
        }
        if approval.payload["resolved"] == true {
            return Ok(());
        }
        let call = approval.payload["call"].as_str().ok_or(E::CorruptStore)?;
        let coordinator = approval.payload["coordinator"]
            .as_str()
            .ok_or(E::CorruptStore)?;
        let mut delivery = match self
            .conversation
            .control_record::<RuleExceptionDelivery>("rule_exception_delivery", command)?
        {
            Some(saved) => saved,
            None => {
                let saved = RuleExceptionDelivery {
                    message: fresh_id("rule-decision-")?,
                    finish: fresh_id("rule-resolved-")?,
                    result: None,
                };
                self.conversation.save_control_record(
                    "rule_exception_delivery",
                    command,
                    &saved,
                )?;
                saved
            }
        };
        // Save the effect's response before publishing it. A receipt retry
        // repairs only the original message, even when the team load changes
        // or the user pauses the conversation after the dispatch commits.
        let result = match delivery.result.clone() {
            Some(result) => result,
            None => {
                let result = if allow {
                    if !self.execution_permitted()? {
                        return Err(E::InvalidTransition);
                    }
                    self.repair_batch_dispatch_call(call)?;
                    self.repair_independent_review_dispatch_call(call)?;
                    self.coordinator_tool_admission(call, coordinator)?;
                    self.dispatch_tool(call, approval.payload["arguments"].clone(), coordinator)?
                } else {
                    json!({"task_id":approval.payload["task"],"state":"rule_exception_denied","task_created":false})
                };
                delivery.result = Some(result.clone());
                self.conversation.save_control_record(
                    "rule_exception_delivery",
                    command,
                    &delivery,
                )?;
                result
            }
        };
        self.bind_member_call_message_source(&delivery.message, call)?;
        self.conversation.append(ChatMessage {
            id: delivery.message,
            sequence: 0,
            author: MessageAuthor::Lab,
            instance_id: None,
            task_id: None,
            run_id: None,
            kind: MessageKind::Status,
            text: crate::approval_reason::denial_text(
                &approval,
                json!({"rule_exception":allow,"result":result}).to_string(),
            ),
            delivery: MessageDelivery::Queued,
            turn_id: None,
            recipient: Some(coordinator.into()),
            source_outbox: None,
            target_run: None,
        })?;
        self.conversation
            .decide(&delivery.finish, None, &(id, allow, &result), |state| {
                let approval = state.approvals.get_mut(id).ok_or(E::NotFound)?;
                approval.payload["resolved"] = json!(true);
                approval.payload["response_delivery"] = json!("queued");
                approval.payload["result"] = result.clone();
                Ok(())
            })?;
        Ok(())
    }

    pub(crate) fn reconcile_rule_exceptions(&mut self) -> Result<(), E> {
        let pending: Vec<_> = self
            .state()?
            .approvals
            .into_values()
            .filter(|approval| {
                approval.kind == "new_task_rule"
                    && approval.decision.is_some()
                    && approval.payload["resolved"] != true
                    && approval.payload["invalidated"] != true
            })
            .collect();
        for approval in pending {
            let command = approval.payload["decision_command"]
                .as_str()
                .ok_or(E::CorruptStore)?;
            if approval.decision == Some(true)
                && !self.execution_permitted()?
                && self
                    .conversation
                    .control_record::<RuleExceptionDelivery>("rule_exception_delivery", command)?
                    .is_none_or(|saved| saved.result.is_none())
            {
                continue;
            }
            match self.approve_new_task_rule(
                command,
                &approval.id,
                approval.decision.ok_or(E::CorruptStore)?,
            ) {
                Ok(()) => {}
                Err(error @ (E::Storage | E::CorruptStore)) => return Err(error),
                Err(error) => {
                    let key = fresh_id("rule-exception-held-")?;
                    if approval.payload["last_error"].as_str() == Some(error.to_string().as_str()) {
                        continue;
                    }
                    self.conversation.decide(
                        &key,
                        None,
                        &(approval.id.clone(), error.code()),
                        |state| {
                            if let Some(saved) = state.approvals.get_mut(&approval.id) {
                                saved.payload["last_error"] = json!(error.to_string());
                            }
                            Ok(())
                        },
                    )?;
                }
            }
        }
        Ok(())
    }

    pub fn create_user_task(
        &mut self,
        credential: &str,
        request: CommandRequest,
        rule: Option<DispatchRuleRef>,
        rule_exception: bool,
    ) -> Result<CommandResult, E> {
        self.ensure_handoff_idle()?;
        self.require_user_credential(credential)?;
        if !matches!(&request.command, Command::Create { .. }) {
            return Err(E::InvalidInput);
        }
        let exists = self
            .application
            .command_result(credential, &request)
            .map_err(app_error)?
            .is_some();
        if !exists && self.state()?.require_dispatch_rule && rule.is_none() && !rule_exception {
            return Err(E::TaskRuleRequired);
        }
        let choice = json!({"task":request.task_id.as_str(),"expected":request.expected_version,"command":request.command,"rule":rule,"exception":rule_exception});
        if let Some(saved) = self
            .conversation
            .control_record::<Value>("user_task_rule_choice", &request.id)?
        {
            if saved != choice {
                return Err(E::IdempotencyConflict);
            }
        } else if !exists {
            self.conversation
                .save_control_record("user_task_rule_choice", &request.id, &choice)?;
        }
        match rule {
            Some(rule) => self
                .application
                .create_task_with_dispatch_rule(credential, request, rule)
                .map_err(app_error),
            None => {
                let coordinator = self.state()?.coordinator.map(|record| record.instance_id);
                self.application
                    .execute_with_coordinator(credential, request, coordinator)
                    .map_err(app_error)
            }
        }
    }

    pub(crate) fn validate_plan_rules(
        &self,
        plan: &prismlab_application::PlanView,
        rules: &BTreeMap<String, DispatchRuleRef>,
    ) -> Result<(), E> {
        if rules.keys().any(|step| {
            !plan
                .definition
                .steps
                .iter()
                .any(|record| &record.step_id == step)
        }) {
            return Err(E::InvalidPlan);
        }
        for reference in rules.values() {
            self.application
                .dispatch_rule(reference)
                .map_err(app_error)?;
        }
        Ok(())
    }
}
