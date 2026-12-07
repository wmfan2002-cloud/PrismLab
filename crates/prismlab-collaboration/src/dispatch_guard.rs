//! Checks made before a coordinator creates a task. A repeated origin (an
//! `origin_key`, a plan step, or with neither an identical brief) returns the
//! existing task instead of a copy; declared paths are compared with active
//! tasks. Overlap never blocks a dispatch (AGENTS.md 2.6: no file locks or
//! task isolation in a Project's shared workspace).

use prismlab_application::{FineToolRules, PlanState, Requirements, TaskView};
use prismlab_domain::{TaskId, TaskStatus};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{CollaborationError as E, *};

/// Optional identity and scope a coordinator gives a new task.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DispatchOrigin {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) origin_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) plan_step: Option<PlanStepRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) scope_paths: Vec<String>,
}

impl DispatchOrigin {
    fn named(&self) -> bool {
        self.origin_key.is_some() || self.plan_step.is_some()
    }
}

/// The guard's decision for one dispatch call, frozen on its first execution.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct GuardOutcome {
    /// The full `already_dispatched` answer when the work already has a task.
    #[serde(default)]
    pub(crate) repeat: Option<Value>,
    /// The new task's effective paths.
    #[serde(default)]
    pub(crate) paths: Vec<String>,
    #[serde(default)]
    pub(crate) overlaps: Vec<ScopeOverlap>,
    /// Active tasks without declared paths, which could not be compared.
    #[serde(default)]
    pub(crate) unscoped_active: usize,
    /// Whether any task was active (live Run or pending dispatch approval).
    #[serde(default)]
    pub(crate) active: usize,
}

const ORIGIN_KEY_MAX: usize = 200;
const SCOPE_PATHS_MAX: usize = 20;
const OVERLAPS_MAX: usize = 5;
const EXISTING_TASKS_MAX: usize = 8;
const TITLE_CHARS: usize = 80;
const WORK_SCOPE_CHARS: usize = 160;

const OVERLAP_NOTE: &str = "Advisory: these tasks are working on or about to work on the same paths. Lab did not block this dispatch. Settle it by narrowing one scope with lab_revise_task, stopping one Run, or telling both executors with lab_send_message which files each owns.";
const SCOPE_NOT_CHECKED: &str =
    "not_checked: name scope_paths so Lab can compare them with running tasks";

impl ProjectController {
    /// Current advisory write-scope overlaps among this conversation's active
    /// tasks. A task is active while it has a live Run or an unresolved dispatch
    /// approval. This read-only inspection does not reserve or lock any path.
    pub fn active_write_scope_warnings(&self) -> Result<Vec<crate::WriteScopeWarning>, E> {
        let state = self.state()?;
        let mut claims = Vec::new();

        for view in self.all_tasks()? {
            let task_id = view.task.id().as_str();
            let live_run = view.task.runs().iter().rev().find(|run| run.is_live());
            let pending_instance = pending_dispatch_instance(&state, task_id);
            if live_run.is_none() && pending_instance.is_none() {
                continue;
            }

            claims.push(crate::WriteScopeClaim {
                task_id: task_id.to_owned(),
                run_id: live_run.map(|run| run.id.as_str().to_owned()),
                instance_id: live_run
                    .map(|run| run.instance_id.as_str().to_owned())
                    .or(pending_instance),
                label: Some(write_scope_label(
                    view.task.current_revision().requirements.goal(),
                    TITLE_CHARS,
                )),
                scopes: self.effective_task_paths(&state, &view),
            });
        }

        Ok(crate::detect_write_scope_warnings(&claims, true))
    }

    /// Only the approval created by this task's original dispatch carries
    /// its dispatch-time overlap facts. A continuation is a new call on an
    /// existing task, so those old paths are not presented as current risk.
    pub fn approval_dispatch_guard(&self, approval: &Approval) -> Result<Option<DispatchGuard>, E> {
        if approval.kind != "dispatch" {
            return Ok(None);
        }
        let Some(task) = &approval.task_id else {
            return Ok(None);
        };
        let call = approval.payload["call"].as_str().unwrap_or(&approval.id);
        if task != &format!("task-{call}") {
            return Ok(None);
        }
        Ok(self.state()?.dispatch_guards.get(task).cloned())
    }

    /// Rejects malformed origin arguments before anything is recorded.
    pub(crate) fn validate_origin(&self, origin: &DispatchOrigin) -> Result<(), E> {
        if let Some(key) = &origin.origin_key {
            valid_id(key)?;
            if key.len() > ORIGIN_KEY_MAX {
                return Err(E::InvalidInput);
            }
        }
        if let Some(step) = &origin.plan_step {
            valid_id(&step.plan_id)?;
            valid_id(&step.step_id)?;
            let plan = self.application.plan(&step.plan_id).map_err(app_error)?;
            if plan.state == PlanState::Draft {
                return Err(E::InvalidTransition);
            }
            if !plan
                .definition
                .steps
                .iter()
                .any(|s| s.step_id == step.step_id)
            {
                return Err(E::InvalidInput);
            }
        }
        if origin.scope_paths.len() > SCOPE_PATHS_MAX
            || origin.scope_paths.iter().any(|path| {
                let path = scope_path(path);
                path == "." || !prismlab_application::relative_scope(&path)
            })
        {
            return Err(E::InvalidInput);
        }
        Ok(())
    }

    /// Whether `task`'s work already has a task, and which active tasks its
    /// paths overlap. Fixed on the call's first execution, so a replay of a
    /// half-finished dispatch never matches the task it created itself.
    pub(crate) fn dispatch_guard(
        &mut self,
        id: &str,
        coordinator: &str,
        task: &TaskId,
        origin: &DispatchOrigin,
        requirements: &Requirements,
    ) -> Result<GuardOutcome, E> {
        let key = format!("{id}-dispatch-guard");
        if let Some(saved) = self.conversation.begin_tool(&key, &(coordinator, origin))? {
            return serde_json::from_value(saved).map_err(|_| E::CorruptStore);
        }
        let outcome = match self.application.task(task) {
            // An older interrupted call already created its task.
            Ok(_) => GuardOutcome::default(),
            Err(prismlab_application::ApplicationError::NotFound) => {
                self.compute_guard(coordinator, task, origin, requirements)?
            }
            Err(error) => return Err(app_error(error)),
        };
        self.conversation.finish_tool(&key, &json!(outcome))?;
        Ok(outcome)
    }

    fn compute_guard(
        &self,
        coordinator: &str,
        task: &TaskId,
        origin: &DispatchOrigin,
        requirements: &Requirements,
    ) -> Result<GuardOutcome, E> {
        let state = self.state()?;
        let owned = |view: &TaskView| {
            view.task
                .coordinator()
                .is_some_and(|c| c.as_str() == coordinator)
        };
        let existing = |id: &str| -> Result<Option<TaskView>, E> {
            let Ok(task_id) = TaskId::new(id) else {
                return Ok(None);
            };
            match self.application.task(&task_id) {
                Ok(view) => Ok(Some(view)),
                Err(prismlab_application::ApplicationError::NotFound) => Ok(None),
                Err(error) => Err(app_error(error)),
            }
        };
        let others = state
            .dispatch_guards
            .iter()
            .filter(|(other, _)| other.as_str() != task.as_str());
        let mut matched: Option<(TaskView, &str)> = None;
        if let Some(step) = &origin.plan_step {
            let plan = self.application.plan(&step.plan_id).map_err(app_error)?;
            if let Some(planned) = plan.tasks.iter().find(|t| t.step_id == step.step_id)
                && let Some(view) = existing(&planned.task_id)?
            {
                matched = Some((view, "plan_step"));
            }
            if matched.is_none() {
                for (other, guard) in others.clone() {
                    if guard.plan_step.as_ref() == Some(step)
                        && let Some(view) = existing(other)?.filter(|view| owned(view))
                    {
                        matched = Some((view, "plan_step"));
                        break;
                    }
                }
            }
        }
        if matched.is_none()
            && let Some(origin_key) = &origin.origin_key
        {
            for (other, guard) in others.clone() {
                if guard.origin_key.as_ref() == Some(origin_key)
                    && let Some(view) = existing(other)?.filter(|view| owned(view))
                {
                    matched = Some((view, "origin_key"));
                    break;
                }
            }
        }
        let tasks = self.all_tasks()?;
        if matched.is_none() && !origin.named() {
            let goal = squash(&requirements.goal);
            let scope = squash(&requirements.work_scope);
            matched = tasks
                .iter()
                .filter(|view| owned(view) && view.task.id() != task && open(view))
                .find(|view| {
                    let current = &view.task.current_revision().requirements;
                    squash(current.goal()) == goal && squash(current.work_scope()) == scope
                })
                .map(|view| (view.clone(), "same_brief"));
        }
        if let Some((view, matched_by)) = matched {
            let pending = pending_dispatch(&state, view.task.id().as_str());
            let guard = state.dispatch_guards.get(view.task.id().as_str());
            return Ok(GuardOutcome {
                repeat: Some(already_dispatched(&view, guard, pending, matched_by)),
                ..GuardOutcome::default()
            });
        }
        // Overlap: the new task's declared paths against every active task of
        // this conversation (a live Run, or a dispatch awaiting approval).
        let paths = if origin.scope_paths.is_empty() {
            edit_roots(requirements.fine_rules.as_ref())
        } else {
            let mut paths = Vec::new();
            for path in origin.scope_paths.iter().map(|path| scope_path(path)) {
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
            paths
        };
        let mut outcome = GuardOutcome {
            paths,
            ..GuardOutcome::default()
        };
        for view in &tasks {
            let id = view.task.id().as_str();
            let live = view.task.runs().iter().any(|run| run.is_live());
            let pending = pending_dispatch(&state, id);
            if id == task.as_str() || !(live || pending) {
                continue;
            }
            outcome.active += 1;
            let theirs = self.effective_task_paths(&state, view);
            if theirs.is_empty() {
                outcome.unscoped_active += 1;
                continue;
            }
            let overlapping = theirs
                .into_iter()
                .filter(|path| outcome.paths.iter().any(|ours| paths_overlap(ours, path)))
                .collect::<Vec<_>>();
            if !overlapping.is_empty() && outcome.overlaps.len() < OVERLAPS_MAX {
                outcome.overlaps.push(ScopeOverlap {
                    task_id: id.to_owned(),
                    title: shorten(
                        view.task.current_revision().requirements.goal(),
                        TITLE_CHARS,
                    ),
                    executor_id: view
                        .task
                        .runs()
                        .iter()
                        .rev()
                        .find(|run| run.is_live())
                        .map(|run| run.instance_id.as_str().to_owned())
                        .or_else(|| pending_dispatch_instance(&state, id)),
                    paths: overlapping,
                    pending_approval: pending && !live,
                });
            }
        }
        Ok(outcome)
    }

    /// Declared task paths use the dispatch snapshot when present, otherwise
    /// the task's current Fine edit roots. Keep this source selection shared by
    /// dispatch-time warnings and live conversation inspection.
    fn effective_task_paths(&self, state: &LabState, view: &TaskView) -> Vec<String> {
        let id = view.task.id().as_str();
        let revision = view.task.current_revision().number.get();
        if revision > 1
            && let Ok(rules) = self.application.task_fine_rules(view.task.id(), revision)
            && matches!(&rules, FineToolRules::TaskApproved { .. })
        {
            let current_paths = edit_roots(Some(&rules));
            let initial_paths = state
                .dispatch_guards
                .get(id)
                .map(|guard| guard.scope_paths.clone())
                .filter(|paths| !paths.is_empty())
                .unwrap_or_else(|| {
                    self.application
                        .task_fine_rules(view.task.id(), 1)
                        .map(|rules| edit_roots(Some(&rules)))
                        .unwrap_or_default()
                });
            if !same_scope_paths(&current_paths, &initial_paths) {
                return current_paths;
            }
        }
        let declared = state
            .dispatch_guards
            .get(id)
            .map(|guard| guard.scope_paths.clone())
            .filter(|paths| !paths.is_empty());
        match declared {
            Some(paths) => paths,
            None => self
                .application
                .task_fine_rules(view.task.id(), revision)
                .map(|rules| edit_roots(Some(&rules)))
                .unwrap_or_default(),
        }
    }

    /// Saves the new task's origin and paths after its Create succeeded, so a
    /// later dispatch of the same work finds it.
    pub(crate) fn record_dispatch_guard(
        &mut self,
        id: &str,
        task: &str,
        origin: &DispatchOrigin,
        outcome: &GuardOutcome,
    ) -> Result<(), E> {
        if !origin.named() && outcome.paths.is_empty() && outcome.overlaps.is_empty() {
            return Ok(());
        }
        let guard = DispatchGuard {
            origin_key: origin.origin_key.clone(),
            plan_step: origin.plan_step.clone(),
            scope_paths: outcome.paths.clone(),
            overlaps: outcome.overlaps.clone(),
        };
        self.conversation.decide(
            &format!("{id}-dispatch-guard-record"),
            None,
            &(task, origin, &outcome.paths, &outcome.overlaps),
            |state| {
                state.dispatch_guards.insert(task.into(), guard);
                Ok(())
            },
        )?;
        Ok(())
    }

    /// One Lab status line in the chat when the new task's paths overlap an
    /// active task's. Already processed: the coordinator has the warning in
    /// its tool result and is not woken for it again.
    pub(crate) fn note_scope_overlap(
        &mut self,
        id: &str,
        task: &str,
        executor: Option<&str>,
        outcome: &GuardOutcome,
    ) -> Result<(), E> {
        if outcome.overlaps.is_empty() {
            return Ok(());
        }
        let note = format!("{id}-overlap-note");
        if !matches!(self.conversation.message(&note), Err(E::NotFound)) {
            return Ok(());
        }
        let items = outcome
            .overlaps
            .iter()
            .map(|overlap| {
                format!(
                    "{}（{}{}）的 {}",
                    overlap.title,
                    overlap.task_id,
                    if overlap.pending_approval {
                        "，待批准"
                    } else {
                        ""
                    },
                    overlap.paths.join("、")
                )
            })
            .collect::<Vec<_>>()
            .join("；");
        self.conversation.append(ChatMessage {
            id: note,
            sequence: 0,
            author: MessageAuthor::Lab,
            instance_id: executor.map(str::to_owned),
            task_id: Some(task.to_owned()),
            run_id: None,
            kind: MessageKind::Status,
            text: format!(
                "可能与进行中的任务改动同一位置：{items}。Lab 未阻止派发，同一项目内各助手共享工作目录，请留意两边的修改。"
            ),
            delivery: MessageDelivery::Processed,
            turn_id: None,
            recipient: None,
            source_outbox: None,
            target_run: None,
        })?;
        Ok(())
    }

    /// An `already_dispatched` answer with the coordinator's other open tasks.
    pub(crate) fn repeat_answer(&self, repeat: Value, coordinator: &str) -> Value {
        let task = repeat["task_id"].as_str().unwrap_or_default().to_owned();
        self.with_open_tasks(repeat, coordinator, &[&task])
    }

    /// Adds the guard's warnings and the coordinator's other open tasks to a
    /// dispatch result. `exclude` are the tasks the result itself names.
    pub(crate) fn with_guard_facts(
        &self,
        mut result: Value,
        coordinator: &str,
        exclude: &[&str],
        outcome: &GuardOutcome,
    ) -> Value {
        if !outcome.overlaps.is_empty() {
            result["overlaps"] = json!(outcome.overlaps);
            result["overlap_note"] = json!(OVERLAP_NOTE);
        }
        if outcome.paths.is_empty() && outcome.active > 0 {
            result["scope_check"] = json!(SCOPE_NOT_CHECKED);
        }
        if outcome.unscoped_active > 0 {
            result["unscoped_active"] = json!(outcome.unscoped_active);
        }
        self.with_open_tasks(result, coordinator, exclude)
    }

    /// Adds up to [`EXISTING_TASKS_MAX`] of the coordinator's other open
    /// tasks (`existing_tasks`) and their number (`existing_total`). The
    /// dispatch is already recorded: a failed read leaves the list out
    /// instead of failing it.
    pub(crate) fn with_open_tasks(
        &self,
        mut result: Value,
        coordinator: &str,
        exclude: &[&str],
    ) -> Value {
        if let Ok((tasks, total)) = self.open_task_digest(coordinator, exclude)
            && total > 0
        {
            result["existing_tasks"] = json!(tasks);
            result["existing_total"] = json!(total);
        }
        result
    }

    /// This coordinator's tasks that are neither completed nor cancelled,
    /// without `exclude`, in page order: at most [`EXISTING_TASKS_MAX`]
    /// entries, and the number of all of them.
    pub(crate) fn open_task_digest(
        &self,
        coordinator: &str,
        exclude: &[&str],
    ) -> Result<(Vec<Value>, usize), E> {
        let state = self.state()?;
        let open = self
            .all_tasks()?
            .into_iter()
            .filter(|view| {
                view.task
                    .coordinator()
                    .is_some_and(|c| c.as_str() == coordinator)
                    && open(view)
                    && !exclude.contains(&view.task.id().as_str())
            })
            .collect::<Vec<_>>();
        let digest = open
            .iter()
            .take(EXISTING_TASKS_MAX)
            .map(|view| {
                let id = view.task.id().as_str();
                let mut entry = json!({
                    "task_id": id,
                    "title": shorten(view.task.current_revision().requirements.goal(), TITLE_CHARS),
                    "status": format!("{:?}", view.task.status()),
                    "executor_id": view.task.runs().last().map(|run| run.instance_id.as_str()),
                });
                if let Some(key) = state
                    .dispatch_guards
                    .get(id)
                    .and_then(|guard| guard.origin_key.as_ref())
                {
                    entry["origin_key"] = json!(key);
                }
                entry
            })
            .collect();
        Ok((digest, open.len()))
    }

    /// Every task of this conversation, in page order.
    fn all_tasks(&self) -> Result<Vec<TaskView>, E> {
        let mut tasks = vec![];
        let mut after = None;
        loop {
            let page = self
                .application
                .task_page(after.as_deref(), 256)
                .map_err(app_error)?;
            tasks.extend(page.items);
            after = page.next_after;
            if after.is_none() {
                return Ok(tasks);
            }
        }
    }
}

/// Adds `origin_key`, `plan_step` and `scope_paths` to a dispatch tool's
/// schema and says in its description what a repeat returns.
pub(crate) fn add_origin_schema(tool: &mut Value) {
    let properties = &mut tool["inputSchema"]["properties"];
    properties["origin_key"] = json!({"type":"string","maxLength":ORIGIN_KEY_MAX,"description":"Your short stable name for the result this task produces, unique in this conversation, without spaces (for example results-table or fig-3). If a task with this key already exists, Lab returns it with already_dispatched instead of creating another."});
    properties["plan_step"] = json!({"type":"object","properties":{"plan_id":{"type":"string"},"step_id":{"type":"string"}},"required":["plan_id","step_id"],"additionalProperties":false,"description":"The step of a saved plan this task carries out. If that step already has a task, Lab returns it instead of creating another."});
    properties["scope_paths"] = json!({"type":"array","maxItems":SCOPE_PATHS_MAX,"items":{"type":"string"},"description":"Workspace-relative files or directories this task will change, without '.' or '..'. Lab compares them with tasks that are running or awaiting approval and warns about overlaps; it never blocks."});
    let description = tool["description"].as_str().unwrap_or("").to_owned();
    tool["description"] = json!(format!(
        "{description} A repeated origin_key, plan_step or identical brief returns the existing task (already_dispatched) and creates nothing. Each answer lists your other open tasks."
    ));
}

/// The guard facts a `lab_task_status` list entry shows: the task's work
/// scope, and the origin key and paths it was dispatched with.
pub(crate) fn guard_summary(summary: &mut Value, view: &TaskView, guard: Option<&DispatchGuard>) {
    summary["work_scope"] = json!(shorten(
        view.task.current_revision().requirements.work_scope(),
        WORK_SCOPE_CHARS
    ));
    if let Some(guard) = guard {
        if let Some(key) = &guard.origin_key {
            summary["origin_key"] = json!(key);
        }
        if let Some(step) = &guard.plan_step {
            summary["plan_step"] = json!(step);
        }
        if !guard.scope_paths.is_empty() {
            summary["scope_paths"] = json!(guard.scope_paths);
        }
    }
}

/// The answer to a dispatch whose work already has a task: nothing was
/// created, and `next` names the tool that continues it.
fn already_dispatched(
    view: &TaskView,
    guard: Option<&DispatchGuard>,
    pending_approval: bool,
    matched_by: &str,
) -> Value {
    let task = &view.task;
    let status = task.status();
    let run = task.runs().last();
    let next = if pending_approval {
        "It awaits the user's approval; nothing to do until the answer arrives."
    } else {
        match status {
            TaskStatus::Completed => {
                "Already accepted. If more work is needed on it, reopen it with lab_reopen_task."
            }
            TaskStatus::Cancelled => {
                "The user cancelled it. Create new work for the same purpose only if the user asks, with a different origin_key."
            }
            TaskStatus::AwaitingReview => {
                "Its submission awaits your review: read it with lab_task_status and decide with lab_review."
            }
            TaskStatus::Paused => "The user paused it; it continues when they resume.",
            _ if task.runs().iter().any(|run| run.is_live()) => {
                "It is under way. Send information with lab_send_message; change its requirements with lab_revise_task."
            }
            _ => {
                "No Run is working on it. Read lab_task_status, then start a new Run with lab_continue_task (revise it first with lab_revise_task if the requirements must change)."
            }
        }
    };
    let mut answer = json!({
        "task_id": task.id().as_str(),
        "state": "already_dispatched",
        "already_dispatched": true,
        "matched_by": matched_by,
        "status": format!("{status:?}"),
        "version": view.version.to_string(),
        "revision": task.current_revision().number.get(),
        "executor_id": run.map(|run| run.instance_id.as_str()),
        "run_id": run.map(|run| run.id.as_str()),
        "next": next,
    });
    if let Some(key) = guard.and_then(|guard| guard.origin_key.as_ref()) {
        answer["origin_key"] = json!(key);
    }
    answer
}

/// A dispatch approval of `task` that still waits for the user.
fn pending_dispatch(state: &LabState, task: &str) -> bool {
    pending_dispatch_instance(state, task).is_some()
}

fn pending_dispatch_instance(state: &LabState, task: &str) -> Option<String> {
    state
        .approvals
        .values()
        .find(|approval| {
            approval.kind == "dispatch"
                && approval.task_id.as_deref() == Some(task)
                && approval.decision.is_none()
                && approval.payload["resolved"] != true
                && approval.payload["invalidated"] != true
        })
        .map(|approval| approval.instance_id.clone())
}

fn open(view: &TaskView) -> bool {
    !matches!(
        view.task.status(),
        TaskStatus::Completed | TaskStatus::Cancelled
    )
}

/// Task-approved edit roots other than the whole workspace (`.`); none under
/// AllAsk or the default selection.
fn edit_roots(rules: Option<&FineToolRules>) -> Vec<String> {
    match rules {
        Some(FineToolRules::TaskApproved { edit_roots, .. }) => edit_roots
            .iter()
            .map(|root| scope_path(root))
            .filter(|root| root != "." && !root.is_empty())
            .collect(),
        _ => vec![],
    }
}

fn same_scope_paths(left: &[String], right: &[String]) -> bool {
    let normalize = |paths: &[String]| {
        paths
            .iter()
            .filter_map(|path| crate::normalize_write_scope(path))
            .map(|path| path.to_lowercase())
            .collect::<std::collections::BTreeSet<_>>()
    };
    normalize(left) == normalize(right)
}

/// A declared path in one spelling: forward slashes, no leading `./`, no
/// trailing `/`.
fn scope_path(path: &str) -> String {
    let path = path.trim().replace('\\', "/");
    let mut path = path.as_str();
    while let Some(rest) = path.strip_prefix("./") {
        path = rest;
    }
    let path = path.trim_end_matches('/');
    if path.is_empty() {
        ".".into()
    } else {
        path.into()
    }
}

/// Whether two workspace paths name the same place or one contains the other.
/// Case is ignored to match advisory live-scope comparison on every platform.
fn paths_overlap(a: &str, b: &str) -> bool {
    let Some(a) = crate::normalize_write_scope(a) else {
        return false;
    };
    let Some(b) = crate::normalize_write_scope(b) else {
        return false;
    };
    // Keep path overlap case-insensitive on every platform, matching live
    // write-scope warnings rather than only Windows comparisons.
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    a == "." || b == "." || a == b || is_parent_scope(&a, &b) || is_parent_scope(&b, &a)
}

fn is_parent_scope(parent: &str, child: &str) -> bool {
    child
        .strip_prefix(parent)
        .is_some_and(|remainder| remainder.starts_with('/'))
}

fn write_scope_label(text: &str, chars: usize) -> String {
    let mut characters = text.chars();
    let mut label = characters.by_ref().take(chars).collect::<String>();
    if characters.next().is_some() {
        label.push('…');
    }
    label
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn shorten(text: &str, chars: usize) -> String {
    let mut short = text.chars().take(chars).collect::<String>();
    if short.len() < text.len() {
        short.push('…');
    }
    short
}

#[cfg(test)]
mod tests {
    use super::*;
    use prismlab_application::{
        Command, CommandRequest, Exit, FactKind, FineToolRules, Requirements, Target,
    };
    use prismlab_host::WorkspaceLease;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);

    struct TestController {
        owner: ProjectController,
        _root: TestRoot,
    }

    struct TestRoot(std::path::PathBuf);

    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[derive(Debug)]
    struct NoChannels;

    impl ChannelFactory for NoChannels {
        fn availability(&self, _: &AgentInstance) -> Availability {
            Availability {
                availability: "available",
                detail: None,
            }
        }

        fn start(&mut self, _: &crate::ChannelContext) -> Result<Box<dyn NativeChannel>, E> {
            Err(E::Unsupported)
        }
    }

    fn controller() -> TestController {
        let root = std::env::temp_dir().join(format!(
            "prismlab-dispatch-guard-unit-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join("work")).unwrap();
        std::fs::create_dir_all(root.join("private")).unwrap();
        let owner = ProjectController::open(
            WorkspaceLease::acquire(
                &root.join("work"),
                &root.join("private"),
                prismlab_domain::ProjectId::new("project").unwrap(),
            )
            .unwrap(),
            "Test".into(),
            "user-token".into(),
            Box::new(NoChannels),
            "http://127.0.0.1:1/api/bridge/v1".into(),
        )
        .unwrap();
        TestController {
            owner,
            _root: TestRoot(root),
        }
    }

    fn create_task(owner: &mut ProjectController, id: &str, edit_roots: &[&str]) {
        let task_id = TaskId::new(id).unwrap();
        owner
            .application
            .execute(
                "user-token",
                CommandRequest {
                    id: format!("create-{id}"),
                    task_id,
                    expected_version: Some(0),
                    command: Command::Create {
                        coordinator: None,
                        requirements: Requirements {
                            goal: format!("Write {id}"),
                            work_scope: "Shared workspace".into(),
                            deliverables: vec!["result".into()],
                            acceptance_criteria: vec!["complete".into()],
                            fine_rules: Some(FineToolRules::TaskApproved {
                                edit_roots: edit_roots.iter().map(|root| (*root).into()).collect(),
                                test_commands: vec![],
                            }),
                        },
                    },
                },
            )
            .unwrap();
    }

    fn revise_task(owner: &mut ProjectController, id: &str, edit_roots: &[&str]) {
        let task_id = TaskId::new(id).unwrap();
        let version = owner.application.task(&task_id).unwrap().version;
        owner
            .application
            .execute(
                "user-token",
                CommandRequest {
                    id: format!("revise-{id}"),
                    task_id,
                    expected_version: Some(version),
                    command: Command::Revise {
                        revision: 1,
                        requirements: Requirements {
                            goal: format!("Write {id}"),
                            work_scope: "Shared workspace".into(),
                            deliverables: vec!["result".into()],
                            acceptance_criteria: vec!["complete".into()],
                            fine_rules: Some(FineToolRules::TaskApproved {
                                edit_roots: edit_roots.iter().map(|root| (*root).into()).collect(),
                                test_commands: vec![],
                            }),
                        },
                        reason: "Narrow the declared write scope".into(),
                    },
                },
            )
            .unwrap();
    }

    fn record_scope_paths(owner: &mut ProjectController, task: &str, paths: &[&str]) {
        let guard = DispatchGuard {
            scope_paths: paths.iter().map(|path| (*path).into()).collect(),
            ..DispatchGuard::default()
        };
        let request = (task, guard.clone());
        owner
            .conversation
            .decide(&format!("test-{task}-scope"), None, &request, |state| {
                state.dispatch_guards.insert(task.into(), guard);
                Ok(())
            })
            .unwrap();
    }

    fn make_live_run(owner: &mut ProjectController, task: &str, instance: &str) -> String {
        let task_id = TaskId::new(task).unwrap();
        let authorization = format!("auth-{task}");
        let run_id = format!("run-{task}");
        let version = owner.application.task(&task_id).unwrap().version;
        owner
            .application
            .execute(
                "user-token",
                CommandRequest {
                    id: format!("authorize-{task}"),
                    task_id: task_id.clone(),
                    expected_version: Some(version),
                    command: Command::Authorize {
                        authorization: authorization.clone(),
                        revision: 1,
                        instance: instance.into(),
                        target: Target::NewRun,
                    },
                },
            )
            .unwrap();
        let version = owner.application.task(&task_id).unwrap().version;
        owner
            .application
            .execute(
                "user-token",
                CommandRequest {
                    id: format!("dispatch-{task}"),
                    task_id,
                    expected_version: Some(version),
                    command: Command::Dispatch {
                        run: run_id.clone(),
                        authorization,
                        retry: None,
                    },
                },
            )
            .unwrap();
        run_id
    }

    fn make_settled_run(owner: &mut ProjectController, task: &str, instance: &str) {
        let run_id = make_live_run(owner, task, instance);
        owner
            .record_worker_fact(
                &WorkerAssignment {
                    task_id: task.into(),
                    run_id,
                    instance_id: instance.into(),
                    revision: 1,
                    authorization_id: format!("auth-{task}"),
                    session_id: None,
                },
                &format!("exit-{task}"),
                FactKind::Exited(Exit::Succeeded),
            )
            .unwrap();
    }

    fn add_pending_dispatch(owner: &mut ProjectController, task: &str, instance: &str) {
        owner
            .conversation
            .decide(
                &format!("test-{task}-approval"),
                None,
                &(task, instance),
                |state| {
                    state.approvals.insert(
                        format!("approval-{task}"),
                        Approval {
                            id: format!("approval-{task}"),
                            task_id: Some(task.into()),
                            instance_id: instance.into(),
                            kind: "dispatch".into(),
                            summary: "Pending dispatch".into(),
                            payload: json!({}),
                            decision: None,
                        },
                    );
                    Ok(())
                },
            )
            .unwrap();
    }

    #[test]
    fn active_write_scope_warnings_ignores_non_overlapping_and_settled_tasks() {
        let mut controller = controller();
        create_task(&mut controller.owner, "live", &["src/live.rs"]);
        record_scope_paths(&mut controller.owner, "live", &["src/live.rs"]);
        make_live_run(&mut controller.owner, "live", "worker-a");

        create_task(&mut controller.owner, "pending", &["docs/pending.md"]);
        add_pending_dispatch(&mut controller.owner, "pending", "worker-b");

        // This ended Run has an old declaration overlapping the live Run.
        create_task(&mut controller.owner, "settled", &["src/live.rs"]);
        record_scope_paths(&mut controller.owner, "settled", &["src/live.rs"]);
        make_settled_run(&mut controller.owner, "settled", "worker-c");

        let before = controller.owner.state().unwrap();
        assert!(
            controller
                .owner
                .active_write_scope_warnings()
                .unwrap()
                .is_empty()
        );
        assert_eq!(controller.owner.state().unwrap(), before);
    }

    #[test]
    fn active_write_scope_warnings_groups_exact_and_parent_overlaps_without_settled_tasks() {
        let mut controller = controller();
        create_task(&mut controller.owner, "live", &["src/shared.rs"]);
        record_scope_paths(&mut controller.owner, "live", &["src/shared.rs"]);
        let live_run = make_live_run(&mut controller.owner, "live", "worker-a");

        create_task(&mut controller.owner, "exact", &["src/shared.rs"]);
        record_scope_paths(&mut controller.owner, "exact", &["src/shared.rs"]);
        add_pending_dispatch(&mut controller.owner, "exact", "worker-b");

        // No dispatch snapshot: the same TaskApproved roots used by the
        // dispatch guard are the inspection fallback.
        create_task(&mut controller.owner, "parent", &["src"]);
        add_pending_dispatch(&mut controller.owner, "parent", "worker-c");

        create_task(&mut controller.owner, "settled", &["src/shared.rs"]);
        record_scope_paths(&mut controller.owner, "settled", &["src/shared.rs"]);
        make_settled_run(&mut controller.owner, "settled", "worker-d");

        let warnings = controller.owner.active_write_scope_warnings().unwrap();
        assert_eq!(warnings.len(), 2);

        let parent = warnings
            .iter()
            .find(|warning| warning.overlap_kind == crate::WriteScopeOverlapKind::ParentDirectory)
            .unwrap();
        assert_eq!(parent.normalized_scope, "src");
        assert_eq!(
            parent
                .participants
                .iter()
                .map(|participant| participant.task_id.as_str())
                .collect::<Vec<_>>(),
            vec!["exact", "live", "parent"]
        );

        let exact = warnings
            .iter()
            .find(|warning| warning.overlap_kind == crate::WriteScopeOverlapKind::ExactFile)
            .unwrap();
        assert_eq!(exact.normalized_scope, "src/shared.rs");
        assert_eq!(
            exact
                .participants
                .iter()
                .map(|participant| participant.task_id.as_str())
                .collect::<Vec<_>>(),
            vec!["exact", "live"]
        );
        let live = exact
            .participants
            .iter()
            .find(|participant| participant.task_id == "live")
            .unwrap();
        assert_eq!(live.run_id.as_deref(), Some(live_run.as_str()));
        assert_eq!(live.instance_id.as_deref(), Some("worker-a"));
        assert!(!warnings.iter().any(|warning| {
            warning
                .participants
                .iter()
                .any(|participant| participant.task_id == "settled")
        }));
    }

    #[test]
    fn active_write_scope_warnings_never_compares_one_task_with_itself() {
        let mut controller = controller();
        create_task(
            &mut controller.owner,
            "nested",
            &["src", "src/module.rs", "src/module.rs/child"],
        );
        record_scope_paths(
            &mut controller.owner,
            "nested",
            &["src", "src/module.rs", "src/module.rs/child"],
        );
        make_live_run(&mut controller.owner, "nested", "worker-a");

        assert!(
            controller
                .owner
                .active_write_scope_warnings()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn revised_task_approved_roots_replace_stale_dispatch_paths() {
        let mut controller = controller();
        create_task(&mut controller.owner, "revised", &["old"]);
        record_scope_paths(&mut controller.owner, "revised", &["old"]);
        revise_task(&mut controller.owner, "revised", &["new"]);
        add_pending_dispatch(&mut controller.owner, "revised", "worker-a");

        create_task(&mut controller.owner, "neighbor", &["new/file.rs"]);
        record_scope_paths(&mut controller.owner, "neighbor", &["new/file.rs"]);
        add_pending_dispatch(&mut controller.owner, "neighbor", "worker-b");

        let warnings = controller.owner.active_write_scope_warnings().unwrap();
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].normalized_scope, "new");
        assert_eq!(
            warnings[0].overlap_kind,
            crate::WriteScopeOverlapKind::ParentDirectory
        );
        assert!(paths_overlap("new", &warnings[0].normalized_scope));
        assert!(!paths_overlap("old", &warnings[0].normalized_scope));
    }

    #[test]
    fn current_revision_edit_roots_replace_a_different_dispatch_origin_scope() {
        let mut controller = controller();
        create_task(&mut controller.owner, "revised", &["edit"]);
        record_scope_paths(&mut controller.owner, "revised", &["origin"]);
        revise_task(&mut controller.owner, "revised", &["edit"]);
        add_pending_dispatch(&mut controller.owner, "revised", "worker-a");

        create_task(&mut controller.owner, "neighbor", &["edit/file.rs"]);
        record_scope_paths(&mut controller.owner, "neighbor", &["edit/file.rs"]);
        add_pending_dispatch(&mut controller.owner, "neighbor", "worker-b");

        let warnings = controller.owner.active_write_scope_warnings().unwrap();
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].normalized_scope, "edit");
    }

    #[test]
    fn active_write_scope_warnings_are_case_insensitive_on_every_platform() {
        let mut controller = controller();
        create_task(&mut controller.owner, "parent", &["Docs"]);
        record_scope_paths(&mut controller.owner, "parent", &["Docs"]);
        add_pending_dispatch(&mut controller.owner, "parent", "worker-a");

        create_task(&mut controller.owner, "child", &["docs/guide.md"]);
        record_scope_paths(&mut controller.owner, "child", &["docs/guide.md"]);
        add_pending_dispatch(&mut controller.owner, "child", "worker-b");

        let warnings = controller.owner.active_write_scope_warnings().unwrap();
        assert_eq!(warnings.len(), 1);
        assert_eq!(warnings[0].normalized_scope, "docs");
    }

    #[test]
    fn dispatch_path_overlap_matches_write_scope_boundaries_and_windows_case_rules() {
        assert!(paths_overlap("src", "src/module.rs"));
        assert!(!paths_overlap("src", "src-extra/module.rs"));
        assert!(paths_overlap(".", "src/module.rs"));
        assert!(paths_overlap("Web/SRC/App.rs", "web/src/app.rs"));
    }
}
