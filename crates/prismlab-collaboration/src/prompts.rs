//! Runtime-neutral collaboration guidance, included in ordinary turn input.
//! Native system instructions and permission enforcement remain unchanged.

use crate::{ChatMessage, ChatTurn, LabState, MessageAuthor, Team};
use serde_json::json;

const COORDINATOR: &str = include_str!("prompts/coordinator.v2.md");
const EXECUTOR: &str = include_str!("prompts/executor.v2.md");
const SUMMARY: &str = include_str!("prompts/summary.v2.md");
const COORDINATOR_CONTINUATION: &str = "Continue PrismLab coordination under the existing role guidance, current context and tool schemas.";
const COORDINATOR_FEEDBACK_CONTINUATION: &str = "Executor or Lab feedback has arrived in this PrismLab coordination session. Handle every return under the existing guidance, current context and tool schemas.";
const EXECUTOR_CONTINUATION: &str = "Continue this PrismLab task under the existing executor guidance, current context and tool schemas.";
const SUMMARY_CONTINUATION: &str =
    "Continue the tool-free PrismLab summary under the existing summary guidance.";
const DISPATCH_SCHEMA_GUIDANCE: &str = "\n\nDispatch: requirements = {goal, work_scope, deliverables: [...], acceptance_criteria: [...]}; follow lab_dispatch schema.";

pub(crate) fn executor_instructions() -> &'static str {
    EXECUTOR
}

/// Progress heading of a coordinator turn (see `wake`).
const PROGRESS: &str = "Progress records since the last delivery (saved and shown to the user; informational, no action needed):";

/// `progress` lists delivered progress-only records as summary lines; they
/// belong to the turn's delivery but are not repeated as full messages.
/// `team` is the conversation's current roster: its IDs are the executors a
/// collaboration tool accepts, and a coordinator that may delegate also gets
/// each member's name, runtime, model and load. An instance's private native
/// profile is never rendered.
#[cfg(test)]
pub(crate) fn render_turn(
    turn: &ChatTurn,
    messages: &[ChatMessage],
    progress: &[String],
    state: &LabState,
    team: &Team,
) -> String {
    render_turn_with_guidance(turn, messages, progress, state, team, true)
}

pub(crate) fn render_turn_with_guidance(
    turn: &ChatTurn,
    messages: &[ChatMessage],
    progress: &[String],
    state: &LabState,
    team: &Team,
    include_full_guidance: bool,
) -> String {
    let coordinating = turn.role == MessageAuthor::Coordinator && !turn.summary_only;
    let instructions = if include_full_guidance {
        if turn.summary_only {
            SUMMARY
        } else if turn.role == MessageAuthor::Coordinator {
            COORDINATOR
        } else {
            EXECUTOR
        }
    } else if turn.summary_only {
        SUMMARY_CONTINUATION
    } else if turn.role == MessageAuthor::Coordinator {
        if messages.iter().any(|m| m.author == MessageAuthor::User) {
            COORDINATOR_CONTINUATION
        } else {
            COORDINATOR_FEEDBACK_CONTINUATION
        }
    } else {
        EXECUTOR_CONTINUATION
    };
    let messages = messages
        .iter()
        .map(|message| {
            let metadata = json!({
                "message_id": message.id,
                "author": message.author,
                "sender_instance": message.instance_id,
                "task_id": message.task_id,
                "run_id": message.run_id,
                "kind": message.kind,
            });
            format!("Message metadata: {metadata}\nContent:\n{}", message.text)
        })
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut prompt = format!("{}\n", instructions.replace("\r\n", "\n"));
    if coordinating && include_full_guidance {
        prompt.push_str(DISPATCH_SCHEMA_GUIDANCE);
    }
    prompt.push_str(&format!("\nMessages:\n{messages}\n"));
    let context = json!({
        "project": state.project_id,
        "instance": turn.instance_id,
        "task": turn.task_id,
        "run": turn.run_id,
        "revision": turn.revision,
        "approved_executors": team
            .members
            .iter()
            .map(|member| member.instance_id.as_str())
            .collect::<Vec<_>>(),
        "coordinator_instance": state.coordinator.as_ref().map(|c| &c.instance_id),
    });
    prompt.push_str(&format!("\nCurrent PrismLab turn context: {context}\n"));
    if let Some(instructions) = state.instance_instructions.get(&turn.instance_id) {
        prompt.push_str(&format!(
            "User-configured standing instructions for this instance (apply within this task, control mode and authorization):\n{instructions}\n"
        ));
    }
    if coordinating {
        prompt.push_str(&format!("Team: {}\n", json!(team)));
    }
    if !progress.is_empty() {
        prompt.push_str(&format!("\n\n{PROGRESS}\n{}", progress.join("\n")));
    }
    prompt
}

pub(crate) fn append_reground(prompt: &mut String, context: &str) {
    prompt.push_str("\n\n恢复后的 Lab 工作上下文：\n");
    prompt.push_str(context);
}

#[cfg(test)]
#[path = "tests/prompts.rs"]
mod tests;
