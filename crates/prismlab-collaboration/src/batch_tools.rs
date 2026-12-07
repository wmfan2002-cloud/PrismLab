//! Batched coordinator actions: several single-tool calls in one bridge call.
//! Each item runs through the same function as its single tool, under its own
//! durable key `{call}-i{index}`, and reports its own result or refusal. A
//! refused item never stops the others and is never given to someone else.

use crate::store::encode;
use crate::{CollaborationError as E, *};
use prismlab_domain::TaskId;
use rusqlite::params;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Items one batch call (and one `lab_task_status` `task_ids` read) may carry.
pub(crate) const BATCH_ITEMS: usize = 20;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchArguments {
    /// Each single tool validates its own raw item independently.
    items: Vec<Value>,
}

/// (batch tool, single tool it repeats, description).
const BATCH_TOOLS: [(&str, &str, &str); 4] = [
    (
        "lab_dispatch_batch",
        "lab_dispatch",
        "Dispatch 1-20 independent lab_dispatch items with the same schema/checks, in order; selection counts earlier items. Results use zero-based index. refused.effect: none=fix/resend; task_created=follow next; run_created=read status. not_attempted=resend; already_dispatched=follow next; awaiting_rule_exception=await user, no task yet. existing_tasks lists open work once. No substitution or cross-item failure. Duplicate goals refused. Max ~100 KB; Fine: 16 KB, one approval/item.",
    ),
    (
        "lab_continue_batch",
        "lab_continue_task",
        "Continue 1-20 tasks with lab_continue_task schema/checks; copy configured expected_configuration from status. Per-item authorization, retries/effects checks and Fine approval. Duplicate task IDs refused; results as lab_dispatch_batch.",
    ),
    (
        "lab_review_batch",
        "lab_review",
        "Review 1-20 submissions with lab_review schema/checks. Assess every criterion using actual evidence. Stale/user_required/duplicate tasks refuse only that item; indexed results include refusal code/reason.",
    ),
    (
        "lab_dispatch_rule_batch",
        "lab_dispatch_rule_task",
        "Dispatch 1-20 lab_dispatch_rule_task items using each rule's preferred/fallback; no automatic retries, Fine approval/item. Use for rule-covered work. Results as lab_dispatch_batch; task_created uses lab_dispatch_preview then lab_dispatch_by_rule, not lab_continue_task.",
    ),
];

const DUPLICATE_REASON: &str = "本次调用中已有针对同一任务（或目标相同）的项，本项未处理。";
const NEXT_NONE: &str =
    "Nothing was recorded for this item. Fix the cause and send it again in a new call.";

/// The batch tools, each item schema copied from the final schema of its
/// single tool in `tools` (fine_rules, inputs and resources included).
pub(crate) fn batch_tool_descriptions(tools: &[Value]) -> Vec<Value> {
    BATCH_TOOLS
        .iter()
        .filter_map(|(batch, single, description)| {
            let schema = tools.iter().find(|tool| tool["name"] == *single)?["inputSchema"].clone();
            Some(json!({
                "name": batch,
                "description": description,
                "inputSchema": {
                    "type": "object",
                    "properties": {"items": {"type": "array", "minItems": 1, "maxItems": BATCH_ITEMS, "items": schema}},
                    "required": ["items"],
                    "additionalProperties": false
                }
            }))
        })
        .collect()
}

/// A short stable code for an item the Lab refused, for the coordinator to
/// branch on; the Display text gives the reason.
pub(crate) fn refusal_code(error: E) -> &'static str {
    match error {
        E::InvalidInput => "invalid_input",
        E::NotFound => "not_found",
        E::Forbidden => "forbidden",
        E::AuthorizationRequired => "authorization_required",
        E::VersionConflict => "version_conflict",
        E::IdempotencyConflict => "idempotency_conflict",
        E::InvalidTransition => "invalid_transition",
        E::BudgetExhausted | E::ReportedBudgetExhausted => "budget_exhausted",
        E::BudgetUsageUnknown => "budget_usage_unknown",
        E::DependencyUnsatisfied => "dependency_unsatisfied",
        E::HumanReviewRequired => "human_review_required",
        E::ExecutionPolicyRequired => "execution_policy_required",
        E::NoExecutorAvailable => "no_executor_available",
        E::ExecutorUnavailable => "executor_unavailable",
        E::MemberAssignmentRequired => "member_assignment_required",
        E::TaskRuleRequired => "task_rule_required",
        E::MemberAssignmentSourcePending => "member_source_pending",
        E::MentionedExecutorUnavailable => "mentioned_executor_unavailable",
        E::ModelChoiceRefused => "model_not_allowed",
        E::RetryLimitExhausted => "retry_limit_exhausted",
        E::SideEffectCheckRequired => "side_effect_check_required",
        E::ConfigurationConfirmationRequired => "configuration_confirmation_required",
        E::ConfigurationChanged => "configuration_changed",
        E::UnsupportedConfiguration => "unsupported_configuration",
        E::Storage | E::Busy | E::CorruptStore => "lab_storage",
        _ => "refused",
    }
}

fn single_tool(batch: &str) -> Option<&'static str> {
    BATCH_TOOLS
        .iter()
        .find(|(name, ..)| *name == batch)
        .map(|(_, single, _)| *single)
}

/// Two items of one call that would act on the same task, or create tasks
/// with the same goal.
fn same_work_key(single: &str, item: &Value) -> Option<String> {
    match single {
        "lab_continue_task" | "lab_review" => {
            item["task_id"].as_str().map(|task| format!("task:{task}"))
        }
        "lab_dispatch" | "lab_dispatch_rule_task" => item["requirements"]["goal"]
            .as_str()
            .map(str::trim)
            .filter(|goal| !goal.is_empty())
            .map(|goal| format!("goal:{goal}")),
        _ => None,
    }
}

impl ProjectController {
    /// `lab_dispatch_batch`, `lab_continue_batch`, `lab_review_batch` and
    /// `lab_dispatch_rule_batch`. Items run in order inside this one bridge
    /// call. A replay of the same call returns the saved per-item results; an
    /// interrupted call resumes each item under its own key.
    pub(crate) fn batch_tool(
        &mut self,
        id: &str,
        name: &str,
        args: Value,
        coordinator: &str,
    ) -> Result<Value, E> {
        let single = single_tool(name).ok_or(E::InvalidInput)?;
        let batch: BatchArguments =
            serde_json::from_value(args.clone()).map_err(|_| E::InvalidInput)?;
        if batch.items.is_empty() || batch.items.len() > BATCH_ITEMS {
            return Err(E::InvalidInput);
        }
        let source = self.batch_native_source(id, name, &args, coordinator)?;
        let mut seen = BTreeSet::new();
        let mut results = Vec::with_capacity(batch.items.len());
        let mut stopped: Option<String> = None;
        for (index, raw_item) in batch.items.into_iter().enumerate() {
            if stopped.is_some() {
                results.push(json!({"index":index,"state":"not_attempted"}));
                continue;
            }
            let mut item = raw_item.clone();
            if single == "lab_dispatch"
                && let Err(field) = crate::tools::merge_flat_requirements(&mut item)
            {
                let reason = crate::tools::invalid_batch_item_input_detail(
                    single,
                    &raw_item,
                    MessageAuthor::Coordinator,
                    index,
                )
                .unwrap_or_else(|| format!("字段 `{field}`：平铺字段无法合并，请使用工具说明中的正确 JSON 示例。"));
                results.push(json!({"index":index,"state":"refused","code":"invalid_input","reason":reason,"effect":"none","next":NEXT_NONE}));
                continue;
            }
            if let Some(key) = same_work_key(single, &item)
                && !seen.insert(key)
            {
                results.push(json!({"index":index,"state":"refused","code":"duplicate_in_batch","reason":DUPLICATE_REASON,"effect":"none","next":NEXT_NONE}));
                continue;
            }
            let item_id = format!("{id}-i{index}");
            self.conversation.inherit_member_call_source(&item_id, id)?;
            self.last_tool_error_detail = None;
            let result = if single == "lab_dispatch" && item != raw_item {
                self.batch_item(&item_id, single, &item, coordinator, &source)
            } else {
                self.batch_item(&item_id, single, &raw_item, coordinator, &source)
            };
            match result {
                Ok((mut value, unsaved)) => {
                    // One load and one open-task list for the whole call,
                    // below, instead of one per item.
                    if let Some(fields) = value.as_object_mut() {
                        fields.remove("team_load");
                        fields.remove("existing_tasks");
                        fields.remove("existing_total");
                    }
                    value["index"] = json!(index);
                    results.push(value);
                    if let Some(error) = unsaved {
                        stopped = Some(stop_note(error));
                    }
                }
                Err(error) => {
                    let domain_detail = self.last_tool_error_detail.take();
                    if matches!(error, E::Storage | E::Busy | E::CorruptStore) {
                        stopped = Some(stop_note(error));
                    }
                    let mut refused = self.refused_item(index, single, &item_id, &item, error);
                    if error == E::InvalidInput
                        && let Some(detail) = crate::tools::invalid_batch_item_input_detail(
                            single,
                            &raw_item,
                            MessageAuthor::Coordinator,
                            index,
                        )
                    {
                        refused["reason"] = json!(detail);
                    } else if let Some(detail) = domain_detail {
                        refused["reason"] = json!(detail);
                    }
                    results.push(refused);
                }
            }
        }
        let mut counts = BTreeMap::<String, usize>::new();
        let buckets: &[&str] = if single == "lab_review" {
            &["reviewed", "refused", "not_attempted"]
        } else {
            &["queued", "awaiting_approval", "refused", "not_attempted"]
        };
        for bucket in buckets {
            counts.insert((*bucket).into(), 0);
        }
        for item in &results {
            let state = match item["state"].as_str() {
                Some(state) => state,
                None if item["reviewed"] == true => "reviewed",
                None => "other",
            };
            *counts.entry(state.into()).or_insert(0) += 1;
        }
        let named = results
            .iter()
            .filter_map(|item| item["task_id"].as_str().map(str::to_owned))
            .collect::<Vec<_>>();
        let mut result = json!({"items":results,"counts":counts,"stopped":stopped});
        if single == "lab_dispatch"
            && let Ok(load) = self.worker_load()
        {
            result["team_load"] = json!(load);
        }
        if matches!(single, "lab_dispatch" | "lab_dispatch_rule_task") {
            let named = named.iter().map(String::as_str).collect::<Vec<_>>();
            result = self.with_open_tasks(result, coordinator, &named);
        }
        Ok(result)
    }

    /// Internal item journals retain the batch's original authenticated turn,
    /// including after the native turn ends and a user approves a saved item.
    fn batch_native_source(
        &self,
        id: &str,
        name: &str,
        args: &Value,
        coordinator: &str,
    ) -> Result<(String, String), E> {
        let (session, turn, saved_name, saved_args) = self
            .conversation
            .tool_request::<(String, String, String, Value)>(id)?
            .ok_or(E::CorruptStore)?;
        if saved_name != name || saved_args != *args {
            return Err(E::IdempotencyConflict);
        }
        let source = self.conversation.turn(&turn)?;
        if source.session_id != session
            || source.instance_id != coordinator
            || source.role != MessageAuthor::Coordinator
            || source.summary_only
        {
            return Err(E::Forbidden);
        }
        Ok((session, turn))
    }

    /// Upgrade only the old exact `(single, item)` encoding. A single-row CAS
    /// changes its provenance encoding while leaving its result untouched.
    /// These records are internal operations, not new native tool observations.
    fn begin_batch_item_call(
        &mut self,
        item_id: &str,
        single: &str,
        item: &Value,
        source: &(String, String),
    ) -> Result<Option<Value>, E> {
        let request = (&source.0, &source.1, single, item);
        match self.conversation.begin_tool(item_id, &request) {
            Err(E::IdempotencyConflict) => {
                let legacy = (single, item);
                if self.conversation.tool_request::<Value>(item_id)? != Some(json!(legacy)) {
                    return Err(E::IdempotencyConflict);
                }
                self.conversation.connection.execute(
                    "UPDATE tool_calls SET request=?1 WHERE id=?2 AND request=?3",
                    params![encode(&request)?, item_id, encode(&legacy)?],
                )?;
                self.conversation.begin_tool(item_id, &request)
            }
            result => result,
        }
    }

    /// A saved rule approval can outlive its completed batch RPC. Repair its
    /// existing item journal directly from that batch's fixed item and turn.
    /// Ordinary single calls have no batch parent and keep their original path.
    pub(crate) fn repair_batch_dispatch_call(&mut self, call: &str) -> Result<(), E> {
        let Some((parent, suffix)) = call.rsplit_once("-i") else {
            return Ok(());
        };
        let Ok(index) = suffix.parse::<usize>() else {
            return Ok(());
        };
        if index >= BATCH_ITEMS || index.to_string() != suffix {
            return Ok(());
        }
        let Some(saved) = self.conversation.tool_request::<Value>(parent)? else {
            return Ok(());
        };
        let Some(name) = saved.get(2).and_then(Value::as_str) else {
            return Ok(());
        };
        let Some(single) = single_tool(name) else {
            return Ok(());
        };
        let (session, turn, name, args): (String, String, String, Value) =
            serde_json::from_value(saved).map_err(|_| E::CorruptStore)?;
        let batch: BatchArguments =
            serde_json::from_value(args.clone()).map_err(|_| E::CorruptStore)?;
        if batch.items.is_empty() || batch.items.len() > BATCH_ITEMS {
            return Err(E::CorruptStore);
        }
        let mut item = batch.items.get(index).cloned().ok_or(E::CorruptStore)?;
        if single == "lab_dispatch" {
            crate::tools::merge_flat_requirements(&mut item).map_err(|_| E::CorruptStore)?;
        }
        if self.conversation.tool_request::<Value>(call)?.is_none() {
            return Err(E::CorruptStore);
        }
        let coordinator = self.conversation.turn(&turn)?.instance_id;
        let source = self.batch_native_source(parent, &name, &args, &coordinator)?;
        if source != (session, turn) {
            return Err(E::CorruptStore);
        }
        self.conversation.inherit_member_call_source(call, parent)?;
        let _ = self.begin_batch_item_call(call, single, &item, &source)?;
        Ok(())
    }

    /// One item through its single tool's own function. The second value is
    /// a failure to save an item that did take effect: it is still reported
    /// as it happened, and the rest of the call stops.
    fn batch_item(
        &mut self,
        item_id: &str,
        single: &str,
        item: &Value,
        coordinator: &str,
        source: &(String, String),
    ) -> Result<(Value, Option<E>), E> {
        if let Some(saved) = self.begin_batch_item_call(item_id, single, item, source)? {
            return Ok((saved, None));
        }
        let args = item.clone();
        let value = match single {
            "lab_dispatch" => self.dispatch_tool(item_id, args, coordinator)?,
            "lab_continue_task" => self.continue_tool(item_id, args, coordinator)?,
            "lab_review" => self.review_tool(item_id, args, coordinator)?,
            "lab_dispatch_rule_task" => self.dispatch_rule_task_tool(item_id, args, coordinator)?,
            _ => return Err(E::InvalidInput),
        };
        let unsaved = self.conversation.finish_tool(item_id, &value).err();
        Ok((value, unsaved))
    }

    /// A refused item with what it nevertheless left behind, so a later call
    /// continues that work instead of creating it twice.
    fn refused_item(
        &self,
        index: usize,
        single: &str,
        item_id: &str,
        item: &Value,
        error: E,
    ) -> Value {
        let mut value = json!({"index":index,"state":"refused","code":refusal_code(error),"reason":error.to_string()});
        if error == E::InvalidInput
            && let Some(detail) = crate::tools::invalid_tool_input_detail(
                single,
                item,
                MessageAuthor::Coordinator,
            )
        {
            value["reason"] = json!(detail);
        }
        let (effect, next) = match self.item_effect(single, item_id, item) {
            Ok(Effect::None) if error == E::HumanReviewRequired => (
                "none",
                "This review belongs to the user: summarize the evidence and your recommendation for them; do not send it again.".to_owned(),
            ),
            Ok(Effect::None) => ("none", NEXT_NONE.to_owned()),
            Ok(Effect::TaskCreated(task)) => {
                let next = if single == "lab_dispatch_rule_task" {
                    format!("Task {task} exists under its rule but did not start. Read lab_dispatch_preview for it, then start it with lab_dispatch_by_rule; do not dispatch or continue it otherwise.")
                } else {
                    format!("Task {task} exists but did not start. Continue it with lab_continue_task or lab_continue_batch; do not dispatch it again.")
                };
                value["task_id"] = json!(task);
                ("task_created", next)
            }
            Ok(Effect::RunCreated(task, run)) => {
                let next = format!(
                    "Run {run} was created for this item. Read lab_task_status for this task before acting; do not start it again."
                );
                value["task_id"] = json!(task);
                value["run_id"] = json!(run);
                ("run_created", next)
            }
            Err(_) => {
                if let Some(task) = item_task(single, item_id, item) {
                    value["task_id"] = json!(task);
                }
                (
                    "unknown",
                    "Lab could not read what this item recorded. Read lab_task_status before acting, and do not send this item again until you know.".to_owned(),
                )
            }
        };
        value["effect"] = json!(effect);
        value["next"] = json!(next);
        value
    }

    /// What a refused item's durable steps left: a dispatch item creates
    /// `task-{item}` and then `run-{item}`, a continue item `run-{item}` on
    /// its task; a review is one command and leaves nothing when refused.
    fn item_effect(&self, single: &str, item_id: &str, item: &Value) -> Result<Effect, E> {
        let Some(task) = item_task(single, item_id, item) else {
            return Ok(Effect::None);
        };
        let Ok(task_id) = TaskId::new(task.clone()) else {
            return Ok(Effect::None);
        };
        let view = match self.application.task(&task_id) {
            Ok(view) => view,
            Err(prismlab_application::ApplicationError::NotFound) => return Ok(Effect::None),
            Err(error) => return Err(app_error(error)),
        };
        let run = format!("run-{item_id}");
        if view.task.runs().iter().any(|r| r.id.as_str() == run) {
            return Ok(Effect::RunCreated(task, run));
        }
        Ok(if single == "lab_continue_task" {
            Effect::None
        } else {
            Effect::TaskCreated(task)
        })
    }
}

enum Effect {
    None,
    TaskCreated(String),
    RunCreated(String, String),
}

/// The task an item creates (`task-{item}`) or names; none for a review.
fn item_task(single: &str, item_id: &str, item: &Value) -> Option<String> {
    match single {
        "lab_dispatch" | "lab_dispatch_rule_task" => Some(format!("task-{item_id}")),
        "lab_continue_task" => item["task_id"].as_str().map(str::to_owned),
        _ => None,
    }
}

fn stop_note(error: E) -> String {
    format!("{error}其后各项未处理，可在新调用中重新发送。")
}
