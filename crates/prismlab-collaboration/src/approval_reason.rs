//! A single denial reason travels with the original approval and its replies.

use serde_json::{Value, json};

use crate::{CollaborationError as E, *};

pub const MAX_APPROVAL_REASON_CHARS: usize = 2_000;

pub(crate) fn denial_text(approval: &Approval, text: impl Into<String>) -> String {
    let mut text = text.into();
    if let Some(reason) = approval.payload["deny_reason"].as_str() {
        text.push_str(&format!("\n用户拒绝理由：{reason}"));
    }
    text
}

impl ProjectController {
    pub fn approve_with_reason(
        &mut self,
        command: &str,
        id: &str,
        allow: bool,
        reason: Option<&str>,
    ) -> Result<(), E> {
        self.approve_with_configuration_and_reason(command, id, allow, None, reason)
    }

    pub fn approve_with_configuration_and_reason(
        &mut self,
        command: &str,
        id: &str,
        allow: bool,
        expected: Option<ConfigurationExpectation>,
        reason: Option<&str>,
    ) -> Result<(), E> {
        let confirmation = json!({"configuration":expected});
        self.approval_reason_decision(command, id, allow, reason, confirmation, |owner| {
            owner.approve_with_configuration(command, id, allow, expected)
        })
    }

    pub fn approve_plan_with_context_action_and_reason(
        &mut self,
        command: &str,
        id: &str,
        allow: bool,
        context_action: crate::PlanContextAction,
        reason: Option<&str>,
    ) -> Result<(), E> {
        let confirmation = json!({"context_action":context_action});
        self.approval_reason_decision(command, id, allow, reason, confirmation, |owner| {
            owner.approve_plan_with_context_action(command, id, allow, context_action)
        })
    }

    pub fn approve_governed_dispatch_with_reason(
        &mut self,
        command: &str,
        id: &str,
        allow: bool,
        expected: Option<prismlab_application::DispatchSelection>,
        reason: Option<&str>,
    ) -> Result<(), E> {
        let confirmation = json!({"selection":expected});
        self.approval_reason_decision(command, id, allow, reason, confirmation, |owner| {
            owner.approve_governed_dispatch(command, id, allow, expected)
        })
    }

    fn approval_reason_decision(
        &mut self,
        command: &str,
        id: &str,
        allow: bool,
        reason: Option<&str>,
        confirmation: Value,
        execute: impl FnOnce(&mut Self) -> Result<(), E>,
    ) -> Result<(), E> {
        let reason = reason.map(str::trim).filter(|reason| !reason.is_empty());
        let Some(reason) = reason else {
            return execute(self);
        };
        valid_id(command)?;
        valid_id(id)?;
        if allow
            || reason.chars().count() > MAX_APPROVAL_REASON_CHARS
            || reason.chars().any(char::is_control)
            || crate::activity::sensitive(reason)
        {
            return Err(E::InvalidInput);
        }
        let request = json!({
            "operation":"deny_with_reason", "approval_id":id,
            "reason":reason, "confirmation":confirmation,
        });
        // This compound receipt binds reason and confirmation to the user's
        // exact command. Old approval entry points keep their original keys.
        if self.conversation.tool_result(command, &request)?.is_some() {
            return Ok(());
        }
        let approval = self
            .state()?
            .approvals
            .get(id)
            .cloned()
            .ok_or(E::NotFound)?;
        if let Some(previous) = approval.payload["deny_reason"].as_str() {
            if previous != reason {
                return Err(E::IdempotencyConflict);
            }
        } else if !approval.payload["deny_reason"].is_null() {
            return Err(E::CorruptStore);
        } else if approval.decision == Some(false) {
            return Err(E::InvalidTransition);
        }
        self.conversation.begin_tool(command, &request)?;
        if approval.payload["deny_reason"].is_null() {
            let marker = fresh_id("denial-reason-")?;
            self.conversation.decide(&marker, None, &request, |state| {
                let approval = state.approvals.get_mut(id).ok_or(E::NotFound)?;
                approval.payload["deny_reason"] = json!(reason);
                approval.payload["deny_reason_command"] = json!(command);
                approval.payload["deny_reason_id"] = json!(marker);
                Ok(())
            })?;
        }
        let outcome = execute(self);
        let approval = self
            .state()?
            .approvals
            .get(id)
            .cloned()
            .ok_or(E::NotFound)?;
        if approval.decision == Some(false) {
            // A native reply may need reconciliation while the user's decision
            // and reason are already known. Save their return independently.
            self.queue_denial_reason(&approval)?;
        }
        outcome?;
        self.conversation
            .finish_tool(command, &json!({"completed":true}))?;
        Ok(())
    }

    fn queue_denial_reason(&mut self, approval: &Approval) -> Result<(), E> {
        if approval.payload["deny_reason_returns_queued"] == true {
            return Ok(());
        }
        let reason = approval.payload["deny_reason"]
            .as_str()
            .ok_or(E::CorruptStore)?;
        let marker = approval.payload["deny_reason_id"]
            .as_str()
            .ok_or(E::CorruptStore)?;
        let run = approval.payload["run"].as_str();
        let task = approval
            .task_id
            .as_deref()
            .or_else(|| approval.payload["task"].as_str());
        let native = !matches!(
            approval.kind.as_str(),
            "dispatch"
                | "revision"
                | "plan"
                | "task_mutation"
                | "mcp_call"
                | "new_task_rule"
                | "scheduled_check"
        );
        let text = format!("用户拒绝了本次请求（审批 {}）。原因：{reason}", approval.id);
        let missing_mcp_return = approval.kind == "mcp_call"
            && !self
                .conversation
                .message_exists(&format!("{}-denied", approval.id))?;
        if native || missing_mcp_return {
            self.conversation.append(ChatMessage {
                id: format!("{marker}-recipient"),
                sequence: 0,
                author: MessageAuthor::Lab,
                instance_id: None,
                task_id: task.map(str::to_owned),
                run_id: run.map(str::to_owned),
                kind: MessageKind::Status,
                text: text.clone(),
                delivery: MessageDelivery::Queued,
                turn_id: None,
                recipient: Some(approval.instance_id.clone()),
                source_outbox: None,
                target_run: run.map(str::to_owned),
            })?;
        }
        if (native || approval.kind == "mcp_call" || approval.kind == "scheduled_check")
            && let (Some(task), Some(run)) = (task, run)
            && let Some(coordinator) = self.run_coordinator(task, run)?
        {
            self.conversation.append(ChatMessage {
                id: format!("{marker}-coordinator"),
                sequence: 0,
                author: MessageAuthor::Lab,
                instance_id: None,
                task_id: Some(task.into()),
                run_id: Some(run.into()),
                kind: MessageKind::Status,
                text,
                delivery: MessageDelivery::Queued,
                turn_id: None,
                recipient: Some(coordinator),
                source_outbox: None,
                target_run: None,
            })?;
        }
        if native || approval.kind == "mcp_call" || approval.kind == "scheduled_check" {
            self.conversation
                .decide(&format!("{marker}-queued"), None, &approval.id, |state| {
                    state
                        .approvals
                        .get_mut(&approval.id)
                        .ok_or(E::NotFound)?
                        .payload["deny_reason_returns_queued"] = json!(true);
                    Ok(())
                })?;
        }
        Ok(())
    }

    pub(crate) fn repair_denial_reason_returns(&mut self) -> Result<(), E> {
        let pending = self
            .state()?
            .approvals
            .into_values()
            .filter(|approval| {
                approval.decision == Some(false)
                    && approval.payload["deny_reason"].is_string()
                    && approval.payload["auto_denied_invalid_args"] != true
                    && approval.payload["deny_reason_returns_queued"] != true
                    && !matches!(
                        approval.kind.as_str(),
                        "dispatch" | "revision" | "plan" | "task_mutation" | "new_task_rule"
                    )
            })
            .collect::<Vec<_>>();
        for approval in pending {
            self.queue_denial_reason(&approval)?;
        }
        Ok(())
    }
}
