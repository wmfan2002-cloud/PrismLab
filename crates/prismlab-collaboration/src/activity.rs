//! Structured, redacted projections of native tool facts. Raw frames,
//! environment objects and unknown tool shapes never become stored records.
//! This module is the single redaction path for tool input, output, paths and
//! diffs: every string is redacted here, before storage.

mod diff;
mod output;

use prismlab_host::{ChannelPlanStep, ChannelPlanStepStatus};
use serde_json::{Map, Value, json};

use crate::{
    ActivityDetailKind, ActivityDetailRef, ActivityDetailText, ActivityField, ActivityFile,
    ActivityKind, ActivityRecord, ActivityStatus, ChatTurn, FileChangeKind, PlanStep,
    PlanStepStatus,
};
use output::OutputBuffer;

const MAX_OUTPUT: usize = 64 * 1024;
const MAX_DETAIL: usize = 16 * 1024;
pub(crate) const HIDDEN: &str = "[环境变量或凭据已隐藏]";
const FIELD_MAX: usize = 4 * 1024;
const VISIBLE_FIELDS: usize = 12;
const LISTED_HIDDEN_FIELDS: usize = 32;
const SUMMARY_CHARS: usize = 200;
const PATH_MAX: usize = 1024;
const NAME_MAX: usize = 256;
const FILES_MAX: usize = 64;
const PLAN_MAX: usize = 64;
const PLAN_TEXT_MAX: usize = 512;
pub(crate) const FILE_DIFF_MAX: usize = 64 * 1024;
pub(crate) const CALL_DIFF_MAX: usize = 256 * 1024;
pub(crate) const REASONING_MAX: usize = 32 * 1024;
pub(crate) const REASONING_OMISSION: &str = "\n[中间内容已省略]\n";
/// Input keys naming a file across Claude, Codex and ACP agents.
const PATH_KEYS: &[&str] = &[
    "file_path",
    "path",
    "notebook_path",
    "absolute_path",
    "filePath",
];
/// Reviewed ACP `rawInput` whitelists for ToolKinds without a native name.
const ACP_READ: &[&str] = &[
    "file_path",
    "path",
    "absolute_path",
    "filePath",
    "offset",
    "limit",
    "pages",
];
const ACP_SEARCH: &[&str] = &[
    "pattern",
    "query",
    "path",
    "glob",
    "type",
    "output_mode",
    "head_limit",
    "multiline",
    "-i",
    "-n",
];
const ACP_FETCH: &[&str] = &["url", "query", "allowed_domains", "blocked_domains"];
/// Reviewed argument whitelists of Pi's built-in tools, from their schemas in
/// `repo/pi@1402973a` `packages/coding-agent/src/core/tools/*.ts`. `write`
/// and `edit` reuse the Claude `Write`/`MultiEdit` projection instead.
const PI_SHELL: &[&str] = &["command", "timeout"];
const PI_READ: &[&str] = &["path", "offset", "limit"];
const PI_LS: &[&str] = &["path", "limit"];
const PI_GREP: &[&str] = &[
    "pattern",
    "path",
    "glob",
    "ignoreCase",
    "literal",
    "context",
    "limit",
];
const PI_FIND: &[&str] = &["pattern", "path", "limit"];

/// In-memory working state of one non-terminal native item. The stored
/// record is authoritative after a restart; only the unfinished output line,
/// which is never persisted, is lost and then withheld. Storage also owns the
/// lifecycle: final records stay final and items of a turn whose observation
/// stopped stay `unresolved` until a final snapshot.
pub(crate) struct ActivityEntry {
    pub(crate) record: ActivityRecord,
    output: OutputBuffer,
    details: Option<Vec<ActivityDetailText>>,
    observed: bool,
    final_reasoning_snapshot: bool,
    native_error_result: bool,
}

impl ActivityEntry {
    pub(crate) fn new(id: String, turn: &ChatTurn) -> Self {
        Self {
            record: ActivityRecord {
                id,
                rev: 0,
                order: 0,
                turn_id: turn.id.clone(),
                parent_activity_id: None,
                instance_id: turn.instance_id.clone(),
                role: turn.role,
                task_id: turn.task_id.clone(),
                run_id: turn.run_id.clone(),
                revision: turn.revision,
                kind: ActivityKind::Other,
                tool_name: String::new(),
                summary: String::new(),
                status: ActivityStatus::Pending,
                input: vec![],
                output: None,
                exit_code: None,
                cwd: None,
                native_duration_ms: None,
                started_at_ms: None,
                ended_at_ms: None,
                files: vec![],
                plan: None,
                approval_id: None,
                flags: Default::default(),
                details: vec![],
            },
            output: OutputBuffer::default(),
            details: None,
            observed: false,
            final_reasoning_snapshot: false,
            native_error_result: false,
        }
    }

    pub(crate) fn restore(record: ActivityRecord) -> Self {
        let mut output = OutputBuffer::restore(record.output.clone());
        if record.kind == ActivityKind::Reasoning {
            output.restore_truncation(record.details.iter().any(|detail| detail.truncated));
        }
        Self {
            output,
            record,
            details: None,
            observed: true,
            final_reasoning_snapshot: false,
            native_error_result: false,
        }
    }

    pub(crate) fn is_terminal(&self) -> bool {
        self.record.status.is_terminal()
    }

    pub(crate) fn context_compacted(&mut self, now: Option<u64>) -> bool {
        if self.is_terminal() {
            return false;
        }
        self.observed = true;
        self.record.kind = ActivityKind::Other;
        self.record.tool_name = "context_compaction".into();
        self.record.summary = "上下文已压缩".into();
        self.record.status = ActivityStatus::Completed;
        self.record.started_at_ms = now;
        self.record.ended_at_ms = now;
        true
    }

    /// Applies one native start or completion snapshot with its native
    /// duration, if reported. Returns whether the record changed; snapshots
    /// after a final state are dropped.
    pub(crate) fn observe(
        &mut self,
        name: &str,
        completed: bool,
        payload: &Value,
        duration_ms: Option<u64>,
        now: Option<u64>,
    ) -> bool {
        if self.is_terminal() {
            return false;
        }
        self.observed = true;
        // A child may be observed before its parent. Keep the exact same-turn
        // identity without creating a parent record or changing tool status.
        if self.record.parent_activity_id.is_none()
            && let Some(parent) = payload["parent_tool_use_id"].as_str()
        {
            let id = format!("act:{}:{parent}", self.record.turn_id);
            if id != self.record.id && crate::valid_id(&id).is_ok() {
                self.record.parent_activity_id = Some(id);
            }
        }
        self.native_error_result =
            completed && payload["type"] == "tool_result" && payload["is_error"] == true;
        let (kind, tool_name) = match self.acp_lab_tool(payload) {
            Some(tool) => (ActivityKind::LabTool, format!("mcp__prismlab__{tool}")),
            None => classify(name, payload),
        };
        self.record.kind = kind;
        self.record.tool_name = tool_name;
        let mut failed = payload["is_error"] == true
            || payload["success"] == false
            || payload["status"] == "failed";
        let declined = payload["status"] == "declined";
        match payload["type"].as_str() {
            Some("tool_result") => self.content(&payload["content"]),
            Some("commandExecution") => failed |= self.command(payload),
            Some("fileChange") => self.codex_files(payload),
            Some("mcpToolCall" | "dynamicToolCall") => failed |= self.tool_call(payload),
            Some("webSearch") => self.web_search(payload),
            Some("tool_use") => self.tool_use(name, &payload["input"]),
            Some("acp_tool_call") => self.acp_tool(payload),
            Some("acp_plan") => self.plan(payload.get("entries")),
            Some("pi_tool_call") => self.pi_tool(name, &payload["args"]),
            _ => self.record.flags.unsupported_shape = true,
        }
        if completed {
            self.output.finish();
            self.record.status = if declined {
                ActivityStatus::Declined
            } else if failed {
                ActivityStatus::Failed
            } else {
                ActivityStatus::Completed
            };
            self.record.ended_at_ms = now;
            self.record.native_duration_ms = duration_ms;
        } else {
            if matches!(
                self.record.status,
                ActivityStatus::Pending | ActivityStatus::OutputOnly
            ) {
                self.record.status = ActivityStatus::Started;
            }
            if self.record.started_at_ms.is_none() {
                self.record.started_at_ms = now;
            }
        }
        true
    }

    /// Native output is never a completion or success fact. Deltas after a
    /// final state and empty deltas carry no new observable activity.
    pub(crate) fn output(&mut self, name: &str, text: &str, delta: bool) -> bool {
        if self.is_terminal() || (delta && text.is_empty()) {
            return false;
        }
        if self.record.status == ActivityStatus::Pending {
            self.record.status = ActivityStatus::OutputOnly;
        }
        if !self.observed {
            self.observed = true;
            let (kind, tool_name) = classify(name, &Value::Null);
            self.record.kind = kind;
            self.record.tool_name = tool_name;
        }
        if self.record.flags.private_file {
            // Output of a tool touching a private file is withheld entirely.
            self.output.replace(HIDDEN);
        } else if delta {
            self.output.append(text);
        } else {
            self.output.replace(text);
        }
        true
    }

    /// Native reasoning is display data, subject to the same line redactor
    /// as tool output. A completed native block releases its last line now;
    /// a later completed authoritative snapshot may refine the same block.
    pub(crate) fn reasoning(
        &mut self,
        text: &str,
        delta: bool,
        completed: bool,
        now: Option<u64>,
    ) -> bool {
        let final_snapshot = self.record.status == ActivityStatus::Completed
            && completed
            && !delta
            && !text.trim().is_empty();
        if (self.is_terminal() && !final_snapshot)
            || self.record.status == ActivityStatus::Unresolved
        {
            return false;
        }
        if !self.observed && text.trim().is_empty() {
            return false;
        }
        self.final_reasoning_snapshot = final_snapshot;
        self.record.kind = ActivityKind::Reasoning;
        self.record.tool_name = "reasoning".into();
        if !self.is_terminal() {
            self.record.status = ActivityStatus::Started;
        }
        self.record.started_at_ms = self.record.started_at_ms.or(now);
        self.observed = true;
        if delta {
            self.output.append(text);
        } else if !text.trim().is_empty() {
            self.output.replace_stream(text);
        }
        if completed {
            self.output.finish();
            self.record.status = ActivityStatus::Completed;
            self.record.ended_at_ms = self.record.ended_at_ms.or(now);
        }
        true
    }

    pub(crate) fn replaces_final_reasoning(&self) -> bool {
        self.final_reasoning_snapshot
    }

    pub(crate) fn is_native_error_result(&self) -> bool {
        self.native_error_result
    }

    /// One native plan stream per turn; a complete replacement does not
    /// imply that its pending steps have been performed.
    pub(crate) fn update_plan(&mut self, steps: &[ChannelPlanStep], now: Option<u64>) -> bool {
        if self.is_terminal() || self.record.status == ActivityStatus::Unresolved {
            return false;
        }
        self.record.kind = ActivityKind::Plan;
        self.record.tool_name = "plan".into();
        self.record.status = ActivityStatus::Started;
        self.record.started_at_ms = self.record.started_at_ms.or(now);
        self.record.flags.unsupported_shape = steps.len() > PLAN_MAX;
        self.record.plan = Some(
            steps
                .iter()
                .take(PLAN_MAX)
                .map(|step| PlanStep {
                    text: safe_text(&step.text, PLAN_TEXT_MAX),
                    status: match step.status {
                        ChannelPlanStepStatus::Pending => PlanStepStatus::Pending,
                        ChannelPlanStepStatus::InProgress => PlanStepStatus::InProgress,
                        ChannelPlanStepStatus::Completed => PlanStepStatus::Completed,
                    },
                })
                .collect(),
        );
        self.observed = true;
        true
    }

    /// Finalizes a display-only stream, not a tool invocation or plan steps.
    pub(crate) fn finish_stream(&mut self, now: Option<u64>) -> bool {
        if self.is_terminal() {
            return false;
        }
        self.output.finish();
        self.record.status = ActivityStatus::Completed;
        self.record.ended_at_ms = now;
        true
    }

    pub(crate) fn anchor_approval(&mut self, id: &str, name: &str) -> bool {
        if self.is_terminal() {
            return false;
        }
        if !self.observed {
            let (kind, tool_name) = classify(name, &Value::Null);
            self.record.kind = kind;
            self.record.tool_name = tool_name;
        }
        self.record.approval_id = Some(id.into());
        true
    }

    /// Approval decisions are written outside the native delta buffer. Adopt
    /// only this metadata so the live unfinished output line is not lost.
    pub(crate) fn approval_state(&mut self, record: &ActivityRecord) {
        self.record.approval_id = record.approval_id.clone();
        self.record.status = record.status;
        self.record.ended_at_ms = record.ended_at_ms;
    }

    /// The record to persist and a replacement detail set, if one changed.
    pub(crate) fn snapshot(&mut self) -> (ActivityRecord, Option<Vec<ActivityDetailText>>) {
        if self.record.kind == ActivityKind::Reasoning {
            self.record.output = self
                .output
                .snapshot_bounded(REASONING_MAX, REASONING_OMISSION.len());
            let (text, truncated) = self.record.output.as_ref().map_or_else(
                || (String::new(), false),
                |output| {
                    (
                        if output.omitted_bytes > 0 {
                            format!("{}{REASONING_OMISSION}{}", output.head, output.tail)
                        } else {
                            format!("{}{}", output.head, output.tail)
                        },
                        output.truncated(),
                    )
                },
            );
            self.set_details(vec![ActivityDetailText {
                id: "reasoning".into(),
                kind: ActivityDetailKind::Reasoning,
                file_path: None,
                text,
                truncated: truncated || self.output.length_truncated(),
            }]);
            return (self.record.clone(), self.details.clone());
        }
        let mut record = self.record.clone();
        record.output = self.output.snapshot();
        (record, self.details.clone())
    }

    /// Adopts the stored record, whose lifecycle may differ from memory.
    pub(crate) fn saved(&mut self, record: ActivityRecord) {
        self.record = record;
        self.details = None;
        self.final_reasoning_snapshot = false;
        self.native_error_result = false;
    }

    fn command(&mut self, payload: &Value) -> bool {
        let mut failed = false;
        match payload.get("command") {
            Some(Value::String(command)) => {
                let field = field("命令", command_text(command));
                self.record.summary = summarize(field.value.as_deref());
                self.record.flags.hidden_fields = u32::from(field.hidden);
                self.record.input = vec![field];
            }
            _ => self.record.flags.unsupported_shape = true,
        }
        match payload.get("cwd") {
            Some(Value::String(cwd)) => self.record.cwd = safe_path(cwd),
            None | Some(Value::Null) => {}
            Some(_) => self.record.flags.unsupported_shape = true,
        }
        if let Some(code) = payload["exitCode"].as_i64() {
            self.record.exit_code = Some(code);
            failed |= code != 0;
        }
        if let Some(output) = payload["aggregatedOutput"].as_str() {
            self.output.replace(output);
        }
        failed
    }

    fn codex_files(&mut self, payload: &Value) {
        let Some(changes) = payload["changes"].as_array() else {
            self.record.flags.unsupported_shape = true;
            return;
        };
        let mut files = vec![];
        let mut details = vec![];
        let mut budget = CALL_DIFF_MAX;
        for change in changes.iter().take(FILES_MAX) {
            let Some(path) = change["path"].as_str() else {
                self.record.flags.unsupported_shape = true;
                continue;
            };
            let kind = change["kind"]["type"]
                .as_str()
                .or_else(|| change["kind"].as_str());
            let moved = change["kind"]["move_path"].is_string();
            let change_kind = match kind {
                Some("add") => FileChangeKind::Added,
                Some("delete") => FileChangeKind::Deleted,
                Some("update") if moved => FileChangeKind::Renamed,
                Some("update") => FileChangeKind::Modified,
                _ => FileChangeKind::Unknown,
            };
            let display = safe_path(path);
            if private_path(path) {
                self.record.flags.private_file = true;
                files.push(hidden_file(display, change_kind));
                continue;
            }
            let Some(native) = change["diff"].as_str() else {
                files.push(ActivityFile {
                    path: display,
                    hidden: false,
                    change: change_kind,
                    additions: None,
                    deletions: None,
                    detail_id: None,
                });
                continue;
            };
            let (body, additions, deletions) = match change_kind {
                FileChangeKind::Added => {
                    let diff = diff::line_diff("", native);
                    (diff.hunks, diff.additions, diff.deletions)
                }
                FileChangeKind::Deleted => {
                    let diff = diff::line_diff(native, "");
                    (diff.hunks, diff.additions, diff.deletions)
                }
                _ => {
                    let (added, removed) = diff::count_unified(native);
                    (native.to_owned(), added, removed)
                }
            };
            let id = format!("d{}", details.len() + 1);
            details.push(diff_detail(&id, display.as_deref(), &body, &mut budget));
            files.push(ActivityFile {
                path: display,
                hidden: false,
                change: change_kind,
                additions: Some(additions),
                deletions: Some(deletions),
                detail_id: Some(id),
            });
        }
        self.record.summary = if changes.len() == 1 {
            files
                .first()
                .and_then(|file| file.path.clone())
                .map(|path| summarize(Some(&path)))
                .unwrap_or_default()
        } else {
            format!("{} 个文件", changes.len())
        };
        self.record.files = files;
        self.set_details(details);
    }

    fn tool_call(&mut self, payload: &Value) -> bool {
        let mcp = payload["type"] == "mcpToolCall";
        let server = payload["server"].as_str();
        let tool = payload["tool"].as_str().unwrap_or("");
        let lab = server == Some("prismlab") && lab_tool(tool);
        match payload.get("arguments") {
            // Only the Lab's own server gets the reviewed Lab whitelist.
            Some(Value::Object(arguments)) if !mcp || lab => self.fields(tool, arguments),
            Some(Value::Object(arguments)) => self.third_party(arguments),
            None | Some(Value::Null) => {}
            Some(_) => self.record.flags.unsupported_shape = true,
        }
        if mcp && server.is_none() {
            self.record.flags.unsupported_shape = true;
        }
        if let Some(server) = server.filter(|_| mcp && !lab) {
            self.record.summary = format!(
                "{} · {}",
                summarize(Some(&safe_text(server, NAME_MAX))),
                summarize(Some(&safe_text(tool, NAME_MAX)))
            );
        }
        let mut failed = false;
        if let Some(result) = payload.get("result").filter(|value| !value.is_null()) {
            self.content(&result["content"]);
            failed |= result["isError"] == true;
        }
        if let Some(message) = payload["error"]["message"].as_str() {
            self.output.replace(message);
            failed = true;
        }
        if let Some(items) = payload.get("contentItems").filter(|value| !value.is_null()) {
            self.content(items);
        }
        failed
    }

    fn web_search(&mut self, payload: &Value) {
        if let Some(query) = payload["query"].as_str() {
            let field = field("查询", safe_text(query, FIELD_MAX));
            self.record.summary = summarize(field.value.as_deref());
            self.record.flags.hidden_fields = u32::from(field.hidden);
            self.record.input = vec![field];
        } else {
            self.record.flags.unsupported_shape = true;
        }
    }

    fn tool_use(&mut self, name: &str, input: &Value) {
        let Some(object) = input.as_object() else {
            self.record.flags.unsupported_shape = true;
            return;
        };
        self.record.flags.private_file |= ["file_path", "path", "notebook_path"]
            .iter()
            .filter_map(|key| object.get(*key).and_then(Value::as_str))
            .any(private_path);
        if let Some(rest) = name.strip_prefix("mcp__")
            && !name.starts_with("mcp__prismlab__")
        {
            let (server, tool) = rest.split_once("__").unwrap_or((rest, ""));
            self.third_party(object);
            self.record.summary = format!(
                "{} · {}",
                summarize(Some(&safe_text(server, NAME_MAX))),
                summarize(Some(&safe_text(tool, NAME_MAX)))
            );
            return;
        }
        let tool = name.strip_prefix("mcp__prismlab__").unwrap_or(name);
        match tool {
            "TodoWrite" => self.plan(object.get("todos")),
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => self.file_tool(tool, object),
            _ => {}
        }
        self.fields(tool, object);
    }

    /// The reviewed Lab tool an ACP tool snapshot is. OpenCode titles a
    /// server tool `<server>_<tool>` (R4, OpenCode 1.19.3:
    /// `prismlab_lab_task_status`); the Claude/Codex/Pi spelling is
    /// `mcp__prismlab__<tool>`. A later snapshot keeps an earlier match,
    /// since a finished call may carry the tool's result title instead (an
    /// empty one for MCP tools). ToolKinds with their own projection never
    /// qualify; the title is agent-supplied, so only the Lab whitelist, never
    /// more, applies to such a match.
    fn acp_lab_tool(&self, payload: &Value) -> Option<String> {
        if payload["type"] != "acp_tool_call"
            || matches!(
                payload["kind"].as_str(),
                Some("execute" | "edit" | "delete" | "move" | "read" | "search" | "fetch")
            )
        {
            return None;
        }
        let titled = payload["title"].as_str().and_then(|title| {
            title
                .strip_prefix("mcp__prismlab__")
                .or_else(|| title.strip_prefix("prismlab_"))
                .filter(|tool| lab_tool(tool))
        });
        let earlier = (self.record.kind == ActivityKind::LabTool)
            .then(|| self.record.tool_name.strip_prefix("mcp__prismlab__"))
            .flatten();
        titled.or(earlier).map(str::to_owned)
    }

    /// ACP tool snapshot: the ToolKind selects the projection and the tool's
    /// own `rawInput` is judged like a native input. `rawOutput` is never
    /// shown; text `content` is output, `diff` content becomes file diffs.
    fn acp_tool(&mut self, payload: &Value) {
        let kind = payload["kind"].as_str().unwrap_or("other");
        let input = match payload.get("rawInput") {
            Some(Value::Object(input)) => Some(input),
            None | Some(Value::Null) => None,
            Some(_) => {
                self.record.flags.unsupported_shape = true;
                None
            }
        };
        let locations = payload["locations"]
            .as_array()
            .map(|locations| {
                locations
                    .iter()
                    .filter_map(|location| location["path"].as_str())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        self.record.flags.private_file |= locations.iter().any(|path| private_path(path))
            || input.is_some_and(|input| {
                PATH_KEYS
                    .iter()
                    .filter_map(|key| input.get(*key).and_then(Value::as_str))
                    .any(private_path)
            });
        // Classified by `observe` from this or an earlier snapshot.
        let lab = (self.record.kind == ActivityKind::LabTool)
            .then(|| self.record.tool_name.strip_prefix("mcp__prismlab__"))
            .flatten()
            .map(str::to_owned);
        match (kind, input, lab) {
            // The Lab bridge's own tools get the reviewed Lab whitelist,
            // like Claude/Codex `mcp__prismlab__…` calls.
            (_, Some(input), Some(tool)) => self.fields(&tool, input),
            ("execute", Some(input), _) => {
                self.fields("Bash", input);
                if let Some(cwd) = input.get("cwd").and_then(Value::as_str) {
                    self.record.cwd = safe_path(cwd);
                }
            }
            ("edit" | "delete" | "move", _, _) => self.acp_files(kind, payload, &locations),
            ("read", Some(input), _) => self.fields_with("Read", Some(ACP_READ), input),
            ("search", Some(input), _) => self.fields_with("Grep", Some(ACP_SEARCH), input),
            ("fetch", Some(input), _) => self.fields_with("WebFetch", Some(ACP_FETCH), input),
            // Unknown, `think` and `other` tools (third-party MCP among
            // them) may carry keys or personal data: names only.
            (_, Some(input), _) => self.third_party(input),
            (_, None, _) => {}
        }
        if self.record.summary.is_empty()
            && let Some(title) = payload["title"].as_str()
        {
            self.record.summary = summarize(Some(&safe_text(title, FIELD_MAX)));
        }
        if let Some(text) = acp_output(&payload["content"]) {
            if self.record.flags.private_file {
                self.output.replace(HIDDEN);
            } else {
                self.output.replace(&text);
            }
        }
    }

    /// ACP `diff` content (`path`, `oldText`, `newText`) through the same
    /// bounded line diff as Claude edits; without content, the locations.
    fn acp_files(&mut self, kind: &str, payload: &Value, locations: &[&str]) {
        let diffs = payload["content"]
            .as_array()
            .map(|content| {
                content
                    .iter()
                    .filter(|item| item["type"] == "diff")
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let listed = |change| match kind {
            "delete" => FileChangeKind::Deleted,
            "move" => FileChangeKind::Renamed,
            _ => change,
        };
        let mut files = vec![];
        let mut details = vec![];
        let mut budget = CALL_DIFF_MAX;
        for item in diffs.iter().take(FILES_MAX) {
            let (Some(path), Some(new)) = (item["path"].as_str(), item["newText"].as_str()) else {
                self.record.flags.unsupported_shape = true;
                continue;
            };
            let old = item["oldText"].as_str();
            let change = listed(if old.is_some() {
                FileChangeKind::Modified
            } else {
                FileChangeKind::Added
            });
            let display = safe_path(path);
            if private_path(path) {
                self.record.flags.private_file = true;
                files.push(hidden_file(display, change));
                continue;
            }
            let diff = diff::line_diff(old.unwrap_or(""), new);
            let id = format!("d{}", details.len() + 1);
            details.push(diff_detail(
                &id,
                display.as_deref(),
                &diff.hunks,
                &mut budget,
            ));
            files.push(ActivityFile {
                path: display,
                hidden: false,
                change,
                additions: Some(diff.additions),
                deletions: Some(diff.deletions),
                detail_id: Some(id),
            });
        }
        let count = if diffs.is_empty() {
            for path in locations.iter().take(FILES_MAX) {
                let display = safe_path(path);
                let change = listed(FileChangeKind::Unknown);
                files.push(if private_path(path) {
                    hidden_file(display, change)
                } else {
                    ActivityFile {
                        path: display,
                        hidden: false,
                        change,
                        additions: None,
                        deletions: None,
                        detail_id: None,
                    }
                });
            }
            locations.len()
        } else {
            diffs.len()
        };
        // A start snapshot may not carry the change yet: keep earlier files.
        if files.is_empty() {
            return;
        }
        self.record.summary = if count == 1 {
            files[0]
                .path
                .as_deref()
                .map(|path| summarize(Some(path)))
                .unwrap_or_default()
        } else {
            format!("{count} 个文件")
        };
        self.record.files = files;
        self.set_details(details);
    }

    /// Pi tool snapshot: the native tool name and its `args`. Built-in tools
    /// use their reviewed whitelists, `write`/`edit` the Claude file-change
    /// projection, `mcp__<server>__<tool>` the MCP rules (Lab bridge tools
    /// the Lab whitelist); extension tools show argument names only.
    fn pi_tool(&mut self, name: &str, args: &Value) {
        let Some(object) = args.as_object() else {
            if !args.is_null() {
                self.record.flags.unsupported_shape = true;
            }
            return;
        };
        if let Some(path) = object.get("path").and_then(Value::as_str) {
            self.record.flags.private_file |= private_path(path);
        }
        let file = |content: Option<(&str, Value)>| {
            let mut input = Map::new();
            if let Some(path) = object.get("path") {
                input.insert("file_path".into(), path.clone());
            }
            if let Some((key, value)) = content {
                input.insert(key.into(), value);
            }
            Value::Object(input)
        };
        match name {
            "bash" | "powershell" => self.fields_with("Bash", Some(PI_SHELL), object),
            "read" => self.fields_with("Read", Some(PI_READ), object),
            "ls" => self.fields_with("ls", Some(PI_LS), object),
            "grep" => self.fields_with("Grep", Some(PI_GREP), object),
            "find" => self.fields_with("Glob", Some(PI_FIND), object),
            "write" => self.tool_use(
                "Write",
                &file(object.get("content").map(|text| ("content", text.clone()))),
            ),
            "edit" => {
                // Current `edits[]`, or the legacy single `oldText`/`newText`.
                let edits = match object.get("edits") {
                    Some(Value::Array(edits)) => edits.clone(),
                    _ => vec![args.clone()],
                };
                let edits = edits
                    .iter()
                    .map(|edit| json!({"old_string": edit["oldText"], "new_string": edit["newText"]}))
                    .collect();
                self.tool_use("MultiEdit", &file(Some(("edits", Value::Array(edits)))));
            }
            name if name.starts_with("mcp__") => self.tool_use(name, args),
            _ => self.third_party(object),
        }
    }

    /// Reviewed argument whitelist. Every other key is listed as hidden.
    fn fields(&mut self, tool: &str, object: &Map<String, Value>) {
        self.fields_with(tool, argument_fields(tool), object);
    }

    fn fields_with(
        &mut self,
        tool: &str,
        whitelist: Option<&'static [&'static str]>,
        object: &Map<String, Value>,
    ) {
        if whitelist.is_none() {
            self.record.flags.unsupported_shape = true;
        }
        let whitelist = whitelist.unwrap_or(&[]);
        // Content-bearing arguments are shown as file diffs or plan items.
        let represented: &[&str] = match tool {
            "Write" => &["content"],
            "Edit" => &["old_string", "new_string"],
            "MultiEdit" => &["edits"],
            "TodoWrite" => &["todos"],
            _ => &[],
        };
        let mut input = vec![];
        let mut hidden = 0u32;
        let mut push = |field: ActivityField, input: &mut Vec<ActivityField>| {
            let visible = input.iter().filter(|field| !field.hidden).count();
            if field.hidden || visible >= VISIBLE_FIELDS {
                hidden = hidden.saturating_add(1);
                if input.len() - visible < LISTED_HIDDEN_FIELDS {
                    input.push(ActivityField {
                        value: None,
                        hidden: true,
                        ..field
                    });
                }
            } else {
                input.push(field);
            }
        };
        for key in whitelist {
            let Some(value) = object.get(*key) else {
                continue;
            };
            if represented.contains(key) {
                continue;
            }
            if *key == "requirements"
                && let Some(requirements) = value.as_object()
            {
                for (part, label) in [
                    ("goal", "目标"),
                    ("work_scope", "范围"),
                    ("deliverables", "交付"),
                    ("acceptance_criteria", "验收"),
                ] {
                    if let Some(value) = requirements.get(part) {
                        push(
                            field(label, clip(&safe_value(value, 0), FIELD_MAX)),
                            &mut input,
                        );
                    }
                }
                continue;
            }
            let stripped = tool.strip_prefix("mcp__prismlab__").unwrap_or(tool);
            let text = match value {
                Value::String(text) if matches!(*key, "command" | "cmd") => command_text(text),
                Value::Array(items) if stripped == "lab_question" && *key == "options" => {
                    let formatted = items
                        .iter()
                        .take(32)
                        .filter_map(|item| {
                            let label = item.get("label").and_then(Value::as_str)?;
                            let label = safe_text(label, FIELD_MAX);
                            match item
                                .get("description")
                                .and_then(Value::as_str)
                                .filter(|desc| !desc.trim().is_empty())
                            {
                                Some(desc) => {
                                    Some(format!("{label}（{}）", safe_text(desc, FIELD_MAX)))
                                }
                                None => Some(label),
                            }
                        })
                        .collect::<Vec<_>>();
                    if formatted.len() == items.len() && !formatted.is_empty() {
                        clip(&formatted.join("；"), FIELD_MAX)
                    } else {
                        clip(&safe_value(value, 0), FIELD_MAX)
                    }
                }
                Value::Bool(flag) if stripped == "lab_question" && *key == "allow_custom" => {
                    if *flag {
                        "是".into()
                    } else {
                        "否".into()
                    }
                }
                _ => clip(&safe_value(value, 0), FIELD_MAX),
            };
            push(field(&label(tool, key), text), &mut input);
        }
        for key in object.keys() {
            if !whitelist.contains(&key.as_str()) {
                push(hidden_field(key), &mut input);
            }
        }
        if let Some(summary) = summary_value(tool, object) {
            self.record.summary = summarize(Some(&summary));
        }
        self.record.input = input;
        self.record.flags.hidden_fields = hidden;
    }

    /// Third-party tool parameters may hold keys or personal data: names only.
    fn third_party(&mut self, object: &Map<String, Value>) {
        let mut input = vec![];
        for key in object.keys().take(LISTED_HIDDEN_FIELDS) {
            input.push(hidden_field(key));
        }
        self.record.flags.hidden_fields = u32::try_from(object.len()).unwrap_or(u32::MAX);
        self.record.input = input;
    }

    fn file_tool(&mut self, tool: &str, object: &Map<String, Value>) {
        let key = if tool == "NotebookEdit" {
            "notebook_path"
        } else {
            "file_path"
        };
        let Some(path) = object.get(key).and_then(Value::as_str) else {
            self.record.flags.unsupported_shape = true;
            return;
        };
        let display = safe_path(path);
        let change = if tool == "Write" {
            FileChangeKind::Unknown
        } else {
            FileChangeKind::Modified
        };
        if private_path(path) {
            self.record.files = vec![hidden_file(display, change)];
            self.set_details(vec![]);
            return;
        }
        let text = |key: &str| object.get(key).and_then(Value::as_str);
        let diff = match tool {
            "Edit" => match (text("old_string"), text("new_string")) {
                (Some(old), Some(new)) => Some(diff::line_diff(old, new)),
                _ => None,
            },
            "MultiEdit" => object
                .get("edits")
                .and_then(Value::as_array)
                .and_then(|edits| {
                    let mut combined = diff::LineDiff {
                        hunks: String::new(),
                        additions: 0,
                        deletions: 0,
                    };
                    for edit in edits {
                        let (Some(old), Some(new)) =
                            (edit["old_string"].as_str(), edit["new_string"].as_str())
                        else {
                            return None;
                        };
                        let part = diff::line_diff(old, new);
                        combined.hunks.push_str(&part.hunks);
                        combined.additions = combined.additions.saturating_add(part.additions);
                        combined.deletions = combined.deletions.saturating_add(part.deletions);
                    }
                    Some(combined)
                }),
            "Write" => text("content").map(|content| diff::line_diff("", content)),
            _ => {
                self.record.files = vec![ActivityFile {
                    path: display,
                    hidden: false,
                    change,
                    additions: None,
                    deletions: None,
                    detail_id: None,
                }];
                self.set_details(vec![]);
                return;
            }
        };
        let Some(diff) = diff else {
            self.record.flags.unsupported_shape = true;
            return;
        };
        let mut budget = CALL_DIFF_MAX;
        let detail = diff_detail("d1", display.as_deref(), &diff.hunks, &mut budget);
        self.record.files = vec![ActivityFile {
            path: display,
            hidden: false,
            change,
            additions: Some(diff.additions),
            // Write may replace an existing file whose old content is unknown.
            deletions: (tool != "Write").then_some(diff.deletions),
            detail_id: Some("d1".into()),
        }];
        self.set_details(vec![detail]);
    }

    fn plan(&mut self, todos: Option<&Value>) {
        let Some(items) = todos.and_then(Value::as_array) else {
            self.record.flags.unsupported_shape = true;
            return;
        };
        let mut steps = vec![];
        for item in items.iter().take(PLAN_MAX) {
            let Some(text) = item["content"].as_str() else {
                self.record.flags.unsupported_shape = true;
                continue;
            };
            let status = match item["status"].as_str() {
                Some("pending") => PlanStepStatus::Pending,
                Some("in_progress") => PlanStepStatus::InProgress,
                Some("completed") => PlanStepStatus::Completed,
                _ => {
                    self.record.flags.unsupported_shape = true;
                    PlanStepStatus::Pending
                }
            };
            steps.push(PlanStep {
                text: safe_text(text, PLAN_TEXT_MAX),
                status,
            });
        }
        self.record.plan = Some(steps);
    }

    fn content(&mut self, content: &Value) {
        if self.record.flags.private_file && !content.is_null() {
            self.output.replace(HIDDEN);
            return;
        }
        if let Some(text) = content.as_str() {
            self.output.replace(text);
        } else if let Some(blocks) = content.as_array() {
            let mut parts = vec![];
            for block in blocks.iter().take(128) {
                let rendered = match block["type"].as_str() {
                    Some("text" | "inputText") => {
                        block["text"].as_str().map(|text| clip(text, MAX_OUTPUT))
                    }
                    Some("tool_reference") => Some(render_tool_reference(block)),
                    Some("image") => Some(render_image_reference(block)),
                    Some("resource" | "resource_link") => Some(render_resource_reference(block)),
                    _ => None,
                };
                parts.push(rendered.unwrap_or_else(|| "[此类返回内容尚未支持展示]".into()));
            }
            if blocks.len() > 128 {
                parts.push(format!("[其余 {} 项返回内容未展开]", blocks.len() - 128));
            }
            self.output.replace(&parts.join("\n"));
        } else if !content.is_null() {
            self.record.flags.unsupported_shape = true;
        }
    }

    fn set_details(&mut self, details: Vec<ActivityDetailText>) {
        self.record.details = details
            .iter()
            .map(|detail| ActivityDetailRef {
                id: detail.id.clone(),
                kind: detail.kind,
                file_path: detail.file_path.clone(),
                bytes: detail.text.len() as u64,
                truncated: detail.truncated,
            })
            .collect();
        self.details = Some(details);
    }
}

fn render_tool_reference(block: &Value) -> String {
    let name = block
        .get("tool_name")
        .and_then(Value::as_str)
        .or_else(|| block.get("name").and_then(Value::as_str))
        .map(|name| safe_text(name, NAME_MAX))
        .filter(|name| !name.is_empty() && name != HIDDEN)
        .unwrap_or_else(|| "[工具引用]".into());
    if name == "[工具引用]" {
        name
    } else {
        format!("已加载工具：{name}")
    }
}

fn render_image_reference(block: &Value) -> String {
    let media_type = block
        .get("source")
        .and_then(|source| source.get("media_type"))
        .or_else(|| block.get("media_type"))
        .or_else(|| block.get("mimeType"))
        .and_then(Value::as_str)
        .map(|media_type| safe_text(media_type, NAME_MAX))
        .filter(|media_type| !media_type.is_empty() && media_type != HIDDEN);
    media_type.map_or_else(
        || "[图片]".into(),
        |media_type| format!("[图片：{media_type}]"),
    )
}

fn render_resource_reference(block: &Value) -> String {
    let resource = block.get("resource").unwrap_or(block);
    let detail = [
        resource.get("uri"),
        block.get("uri"),
        resource.get("name"),
        block.get("name"),
        resource.get("text"),
        block.get("text"),
    ]
    .into_iter()
    .flatten()
    .find_map(|value| value.as_str().filter(|text| !text.is_empty()))
    .map(|detail| safe_text(detail, FIELD_MAX))
    .filter(|detail| !detail.is_empty() && detail != HIDDEN);
    detail.map_or_else(
        || "[资源]".into(),
        |detail| format!("[资源] {}", clip(&detail, FIELD_MAX)),
    )
}

fn classify(name: &str, payload: &Value) -> (ActivityKind, String) {
    let item = match payload["type"].as_str() {
        Some("tool_use" | "tool_result") | None => name,
        Some(item) => item,
    };
    match item {
        "commandExecution" => (ActivityKind::Command, item.into()),
        "fileChange" => (ActivityKind::FileChange, item.into()),
        "webSearch" => (ActivityKind::Web, item.into()),
        "mcpToolCall" => match (payload["server"].as_str(), payload["tool"].as_str()) {
            (Some(server), Some(tool)) => (
                if server == "prismlab" && lab_tool(tool) {
                    ActivityKind::LabTool
                } else {
                    ActivityKind::Mcp
                },
                safe_text(&format!("mcp__{server}__{tool}"), NAME_MAX),
            ),
            _ => (ActivityKind::Mcp, item.into()),
        },
        "dynamicToolCall" => match payload["tool"].as_str() {
            Some(tool) => (tool_kind(tool), safe_text(tool, NAME_MAX)),
            None => (ActivityKind::Other, item.into()),
        },
        "acp_tool_call" => {
            let kind = payload["kind"].as_str().unwrap_or("other");
            let display = match kind {
                "execute" => ActivityKind::Command,
                "edit" | "delete" | "move" => ActivityKind::FileChange,
                "read" => ActivityKind::Read,
                "search" => ActivityKind::Search,
                "fetch" => ActivityKind::Web,
                _ => ActivityKind::Other,
            };
            (display, safe_text(kind, NAME_MAX))
        }
        "acp_plan" => (ActivityKind::Plan, "plan".into()),
        "pi_tool_call" => (pi_kind(name), safe_text(name, NAME_MAX)),
        _ => (tool_kind(item), safe_text(item, NAME_MAX)),
    }
}

/// Pi's built-in tools (`repo/pi@1402973a`
/// `packages/coding-agent/src/core/tools/`) and its MCP tool names
/// `mcp__<server>__<tool>`; any other name is an extension tool.
fn pi_kind(name: &str) -> ActivityKind {
    match name {
        "bash" | "powershell" => ActivityKind::Command,
        "read" | "ls" => ActivityKind::Read,
        "write" | "edit" => ActivityKind::FileChange,
        "grep" | "find" => ActivityKind::Search,
        name if name.starts_with("mcp__") => tool_kind(name),
        _ => ActivityKind::Other,
    }
}

/// Text of ACP tool `content`. Diffs are file details, not output; other
/// block types are marked instead of dumped.
fn acp_output(content: &Value) -> Option<String> {
    let items = content.as_array()?;
    let mut parts = vec![];
    for item in items.iter().take(128) {
        match (item["type"].as_str(), item["content"]["type"].as_str()) {
            (Some("diff"), _) => {}
            (Some("content"), Some("text")) => parts.push(clip(
                item["content"]["text"].as_str().unwrap_or(""),
                MAX_OUTPUT,
            )),
            _ => parts.push("[此类返回内容尚未支持展示]".into()),
        }
    }
    if items.len() > 128 {
        parts.push(format!("[其余 {} 项返回内容未展开]", items.len() - 128));
    }
    (!parts.is_empty()).then(|| parts.join("\n"))
}

fn tool_kind(name: &str) -> ActivityKind {
    if let Some(tool) = name.strip_prefix("mcp__prismlab__") {
        return if lab_tool(tool) {
            ActivityKind::LabTool
        } else {
            ActivityKind::Mcp
        };
    }
    match name.to_ascii_lowercase().as_str() {
        "toolsearch" | "listmcpresourcestool" => return ActivityKind::Search,
        "ls" | "notebookread" | "taskoutput" | "readmcpresourcetool" => {
            return ActivityKind::Read;
        }
        "askuserquestion" | "skill" | "enterplanmode" | "exitplanmode" | "taskstop" => {
            return ActivityKind::Other;
        }
        _ => {}
    }
    match name {
        "Bash" | "bash" | "exec_command" => ActivityKind::Command,
        "Read" | "read_file" => ActivityKind::Read,
        "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => ActivityKind::FileChange,
        "Glob" | "Grep" => ActivityKind::Search,
        "WebSearch" | "WebFetch" => ActivityKind::Web,
        "TodoWrite" => ActivityKind::Plan,
        "Task" | "Agent" => ActivityKind::SubAgent,
        name if name.starts_with("mcp__") => ActivityKind::Mcp,
        name if lab_tool(name) => ActivityKind::LabTool,
        _ => ActivityKind::Other,
    }
}

fn lab_tool(tool: &str) -> bool {
    tool.starts_with("lab_") && argument_fields(tool).is_some()
}

fn label(tool: &str, key: &str) -> String {
    let search = matches!(tool, "Glob" | "Grep");
    match key {
        // Pi's `grep`/`find`/`ls` limit the number of results.
        "limit"
            if search
                || tool == "ls"
                || matches!(
                    tool,
                    "lab_material_list"
                        | "lab_task_materials"
                        | "lab_project_materials"
                        | "lab_experiment_ledger_read"
                        | "lab_diagram_list"
                        | "lab_browser_console"
                ) =>
        {
            "结果上限"
        }
        "ignoreCase" => "忽略大小写",
        "literal" => "按字面匹配",
        "context" => "上下文行数",
        "command" | "cmd" => "命令",
        "description" => "说明",
        "timeout" => "超时",
        "yield_time_ms" => "等待",
        "cwd" => "工作目录",
        "path" if search => "范围",
        "file_path" | "path" | "notebook_path" | "absolute_path" | "filePath" => "路径",
        "offset" => "起始行",
        "limit" => "行数",
        "page" if matches!(tool, "lab_diagram_read" | "lab_diagram_write") => "页面",
        "page" | "pages" => "页码",
        "range" => "原文行段",
        "cursor" => "续读游标",
        "replace_all" => "全部替换",
        "pattern" => "模式",
        "glob" => "文件匹配",
        "type" => "文件类型",
        "output_mode" => "输出方式",
        "head_limit" => "结果上限",
        "multiline" => "多行",
        "-i" => "忽略大小写",
        "-n" => "显示行号",
        "-A" => "后文行数",
        "-B" => "前文行数",
        "-C" => "上下文行数",
        "query" => "查询",
        "max_results" => "结果上限",
        "allowed_domains" => "限定域名",
        "blocked_domains" => "排除域名",
        "url" => "网址",
        "cell_id" => "单元",
        "edit_mode" => "编辑方式",
        "subagent_type" => "子代理类型",
        "instance_id" => "执行者",
        "task_id" | "task_ids" => "任务",
        "items" => "批量项",
        "plan_id" => "计划",
        "definition" => "计划内容",
        "role_bindings" => "角色分工",
        "material_id" => "资料",
        "expected_adopted_version" => "预期已采用版本",
        "base_version" => "起始台账版本",
        "entry_id" => "实验条目",
        "values" => "实验数据",
        "environment_summary" => "环境摘要",
        "sources" => "准确资料来源",
        "proposal_id" => "实验提案",
        "revises_proposal_id" => "前提案",
        "review_id" => "独立审查",
        "reviewer_instance_id" => "审查者",
        "expected_setting_version" => "预期审查设置版本",
        "enabled" => "启用",
        "recommendation" => "建议",
        "findings" => "审查发现",
        "publication_id" => "发布版本",
        "rule_ref" => "分工规则",
        "rule_refs" => "步骤分工规则",
        "side_effect_check_id" | "check_id" => "副作用核对",
        "expected_selection" => "预期执行者选择",
        "observed_terminal_state" => "观察到的结束状态",
        "conclusion" => "核对结论",
        "evidence" => "证据",
        "authorization_id" => "执行授权",
        "version" => "资料版本",
        "title" => "标题",
        "category" => "类别",
        "tags" => "标签",
        "content" => "内容",
        "change_note" => "修订说明",
        "origin" => "产出来源",
        "inputs" => "输入资料",
        "after" => "分页游标",
        "input_before" => "输入修订游标",
        "input_limit" => "输入组上限",
        "outputs_after" => "成果游标",
        "outputs_limit" => "成果上限",
        "expected_task_version" => "预期任务版本",
        "expected_revision" => "预期要求修订",
        "destination" => "重新打开到",
        "expected_version" => "预期版本",
        "revision" => "修订",
        "reason" => "原因",
        "expected_configuration" => "预期配置",
        "run_id" => "运行",
        "adopted_revision" => "采用修订",
        "summary" => "摘要",
        "artifacts" => "产物",
        "checks" => "检查",
        "remaining_work" => "未完成项",
        "question" => "问题",
        "dependent_work" => "依赖工作",
        "recipient" => "接收者",
        "resources" => "按需资源",
        "resource_selection" => "资源策略",
        "resource_reasons" => "逐项选择理由",
        "origin_key" => "工作来源",
        "plan_step" => "计划步骤",
        "scope_paths" => "改动路径",
        "model" => "本次模型",
        "thinking" => "本次思考档",
        "kind" => "类型",
        "file" => "文件",
        "server" => "工具服务",
        "tool" => "工具",
        "arguments" => "参数",
        "text" => "内容",
        "id" => "标识",
        "submission_id" => "提交",
        "outcome" => "结论",
        "rationale" => "理由",
        "assessments" => "评估",
        "prefix" => "前缀",
        "include_xml" => "包含原始 XML",
        "expected_etag" => "期望 ETag",
        "create_if_missing" => "不存在时创建",
        "ops" => "图表操作",
        "raw_xml" => "原始 XML",
        "tab_id" => "标签页",
        "new_tab" => "新建标签页",
        "viewport" => "视口",
        "max_elements" => "元素上限",
        "include_text" => "包含正文",
        "ref" => "元素引用",
        "selector" => "选择器",
        "button" | "key" => "按键",
        "double_click" => "双击",
        "clear" => "清空",
        "submit" => "提交",
        "dx" => "水平滚动",
        "dy" => "垂直滚动",
        "url_contains" => "网址包含",
        "timeout_ms" => "超时毫秒",
        "script" | "expression" => "脚本",
        "full_page" => "整页截图",
        "label" => "标签",
        "action" => "操作",
        "accept" => "确认弹窗",
        "prompt_text" => "弹窗输入",
        "level" => "级别",
        "thread_id" => "评论线程",
        "anchor" => "锚点",
        "evidence_id" => "证据标识",
        "suggest_resolve" => "建议解决",
        "status" => "状态",
        "note" => "备注",
        "options" => "选项",
        "allow_custom" => "允许自定义输入",
        "view" => "视图",
        "stage" => "阶段",
        "turn_id" => "轮次",
        "message_id" => "消息",
        "activity_id" => "活动",
        "detail_id" => "详情",
        "x" => "横坐标",
        "y" => "纵坐标",
        other => return safe_text(other, NAME_MAX),
    }
    .into()
}

fn summary_value(tool: &str, object: &Map<String, Value>) -> Option<String> {
    let builtin_key = match tool.to_ascii_lowercase().as_str() {
        "toolsearch" => Some("query"),
        "askuserquestion" => Some("question"),
        "skill" => Some("skill"),
        "ls" => Some("path"),
        "notebookread" => Some("notebook_path"),
        "taskoutput" | "taskstop" => Some("task_id"),
        "listmcpresourcestool" => Some("server"),
        "readmcpresourcetool" => Some("uri"),
        _ => None,
    };
    if let Some(key) = builtin_key {
        let value = object.get(key)?;
        return if matches!(key, "path" | "notebook_path") {
            value.as_str().and_then(safe_path)
        } else {
            Some(clip(&safe_value(value, 0), FIELD_MAX))
        };
    }
    let key = match tool {
        "Bash" | "bash" | "exec_command" => {
            let command = object.get("command").or_else(|| object.get("cmd"))?;
            return command.as_str().map(command_text);
        }
        "lab_dispatch" | "lab_dispatch_rule_task" => {
            return object
                .get("requirements")
                .and_then(|requirements| requirements["goal"].as_str())
                .map(|goal| safe_text(goal, FIELD_MAX));
        }
        "lab_dispatch_batch"
        | "lab_continue_batch"
        | "lab_review_batch"
        | "lab_dispatch_rule_batch" => {
            return object
                .get("items")
                .and_then(Value::as_array)
                .map(|items| format!("共 {} 项", items.len()));
        }
        "lab_save_plan" => {
            return object
                .get("definition")
                .and_then(|value| value["name"].as_str())
                .map(|name| safe_text(name, FIELD_MAX));
        }
        "lab_plan_status" | "lab_create_plan_tasks" => "plan_id",
        "Read" | "read_file" => {
            let path = object.get("file_path").or_else(|| object.get("path"))?;
            return path.as_str().and_then(safe_path);
        }
        "Edit" | "Write" | "MultiEdit" => "file_path",
        "NotebookEdit" => "notebook_path",
        "ls" => "path",
        "Glob" | "Grep" => "pattern",
        "WebSearch" => "query",
        "WebFetch" => "url",
        "Task" | "Agent" => "description",
        "lab_question" => "question",
        "lab_submit" | "lab_independent_review_report" => "summary",
        "lab_send_message" => "recipient",
        "lab_resources" => "query",
        "lab_skill" => "id",
        "lab_mcp_tools" => "server",
        "lab_mcp_call" => "tool",
        "lab_stop_run" => "reason",
        "lab_review" => "outcome",
        "lab_answer" => "id",
        "lab_adopt_revision" => "revision",
        "lab_material_read"
        | "lab_material_comments"
        | "lab_experiment_ledger_read"
        | "lab_material_excerpt"
        | "lab_material_pdf_excerpt"
        | "lab_publish_material"
        | "lab_adopt_project_convention"
        | "lab_clear_project_convention" => "material_id",
        "lab_import_material" => "publication_id",
        "lab_material_write" => "title",
        "lab_create_experiment_ledger" => "title",
        "lab_propose_experiment_ledger" => {
            return object
                .get("values")
                .and_then(|values| values["experiment"].as_str())
                .map(|experiment| safe_text(experiment, FIELD_MAX));
        }
        "lab_accept_experiment_ledger_proposal" | "lab_decline_experiment_ledger_proposal" => {
            "proposal_id"
        }
        "lab_material_comment"
        | "lab_reply_material_comment"
        | "lab_set_material_comment_status" => "thread_id",
        "lab_comment_material" => "text",
        "lab_diagram_list" => "prefix",
        "lab_diagram_read" | "lab_diagram_write" => "path",
        "lab_browser_open" => "url",
        "lab_browser_snapshot" => "tab_id",
        "lab_browser_click" | "lab_browser_type" => {
            return object
                .get("ref")
                .or_else(|| object.get("selector"))
                .and_then(Value::as_str)
                .map(|value| safe_text(value, FIELD_MAX));
        }
        "lab_browser_press" => "key",
        "lab_browser_scroll" => {
            return object
                .get("ref")
                .or_else(|| object.get("selector"))
                .and_then(Value::as_str)
                .map(|value| safe_text(value, FIELD_MAX))
                .or_else(|| {
                    Some(format!(
                        "({}, {})",
                        object.get("dx").and_then(Value::as_f64).unwrap_or(0.0),
                        object.get("dy").and_then(Value::as_f64).unwrap_or(0.0)
                    ))
                });
        }
        "lab_browser_wait" => {
            return object
                .get("selector")
                .or_else(|| object.get("text"))
                .or_else(|| object.get("url_contains"))
                .and_then(Value::as_str)
                .map(|value| safe_text(value, FIELD_MAX));
        }
        "lab_browser_eval" => {
            return object
                .get("script")
                .or_else(|| object.get("expression"))
                .and_then(Value::as_str)
                .map(|value| clip(&safe_text(value, MAX_DETAIL), FIELD_MAX));
        }
        "lab_browser_screenshot" => {
            return object
                .get("label")
                .or_else(|| object.get("selector"))
                .or_else(|| object.get("ref"))
                .and_then(Value::as_str)
                .map(|value| safe_text(value, FIELD_MAX));
        }
        "lab_browser_console" => "kind",
        "lab_browser_tabs" => "action",
        "lab_browser_dialog" => {
            return object.get("accept").and_then(Value::as_bool).map(|accept| {
                if accept {
                    "确认弹窗".into()
                } else {
                    "取消弹窗".into()
                }
            });
        }
        tool if lab_tool(tool) => "task_id",
        _ => return None,
    };
    let value = object.get(key)?;
    if matches!(key, "file_path" | "notebook_path" | "path") {
        return value.as_str().and_then(safe_path);
    }
    Some(clip(&safe_value(value, 0), FIELD_MAX))
}

fn field(label: &str, text: String) -> ActivityField {
    if text == HIDDEN {
        ActivityField {
            label: label.into(),
            value: None,
            hidden: true,
        }
    } else {
        ActivityField {
            label: label.into(),
            value: Some(text),
            hidden: false,
        }
    }
}

fn hidden_field(key: &str) -> ActivityField {
    let label = safe_text(key, NAME_MAX);
    ActivityField {
        label: if label == HIDDEN {
            "[字段已隐藏]".into()
        } else {
            label
        },
        value: None,
        hidden: true,
    }
}

fn hidden_file(path: Option<String>, change: FileChangeKind) -> ActivityFile {
    ActivityFile {
        path,
        hidden: true,
        change,
        additions: None,
        deletions: None,
        detail_id: None,
    }
}

fn command_text(command: &str) -> String {
    clip(&safe_text(command, MAX_DETAIL), FIELD_MAX)
}

/// A path is shown unless the path text itself matches a credential rule.
fn safe_path(path: &str) -> Option<String> {
    let text = safe_text(path, PATH_MAX);
    (!text.contains(HIDDEN)).then_some(text)
}

/// One display line of at most 200 characters; empty for a hidden value.
fn summarize(text: Option<&str>) -> String {
    let Some(text) = text else {
        return String::new();
    };
    let mut lines = text.lines();
    let first = lines.next().unwrap_or("").trim();
    if first == HIDDEN {
        return String::new();
    }
    let more = lines.any(|line| !line.trim().is_empty());
    if first.chars().count() <= SUMMARY_CHARS && !more {
        return first.into();
    }
    let mut summary = first.chars().take(SUMMARY_CHARS - 1).collect::<String>();
    summary.push('…');
    summary
}

fn diff_detail(id: &str, path: Option<&str>, body: &str, budget: &mut usize) -> ActivityDetailText {
    let mut text = String::new();
    if let Some(path) = path
        && !body.starts_with("--- ")
    {
        text.push_str(&format!("--- a/{path}\n+++ b/{path}\n"));
    }
    text.push_str(body);
    let (text, truncated) = safe_diff(&text, FILE_DIFF_MAX.min(*budget));
    *budget = budget.saturating_sub(text.len());
    ActivityDetailText {
        id: id.into(),
        kind: ActivityDetailKind::Diff,
        file_path: path.map(str::to_owned),
        text,
        truncated,
    }
}

fn argument_fields(tool: &str) -> Option<&'static [&'static str]> {
    let stripped = tool.strip_prefix("mcp__prismlab__").unwrap_or(tool);
    if let Some(fields) = crate::diagrams::diagram_argument_fields(stripped) {
        return Some(fields);
    }
    match stripped.to_ascii_lowercase().as_str() {
        "toolsearch" => return Some(&["query", "max_results"]),
        "askuserquestion" => return Some(&["question", "questions"]),
        "skill" => return Some(&["skill", "args"]),
        "ls" => return Some(&["path", "ignore"]),
        "notebookread" => return Some(&["notebook_path", "cell_id"]),
        "enterplanmode" | "exitplanmode" => return Some(&["plan"]),
        "taskoutput" => return Some(&["task_id", "block", "timeout"]),
        "taskstop" => return Some(&["task_id"]),
        "listmcpresourcestool" => return Some(&["server"]),
        "readmcpresourcetool" => return Some(&["server", "uri"]),
        _ => {}
    }
    Some(match stripped {
        "Bash" | "bash" | "exec_command" => &[
            "command",
            "cmd",
            "cwd",
            "description",
            "timeout",
            "yield_time_ms",
        ],
        "Read" | "read_file" => &["file_path", "path", "offset", "limit", "pages"],
        "Write" => &["file_path", "content"],
        "Edit" => &["file_path", "old_string", "new_string", "replace_all"],
        "MultiEdit" => &["file_path", "edits"],
        "NotebookEdit" => &["notebook_path", "cell_id", "edit_mode"],
        "Glob" => &["pattern", "path"],
        "Grep" => &[
            "pattern",
            "path",
            "glob",
            "type",
            "output_mode",
            "head_limit",
            "offset",
            "multiline",
            "-i",
            "-n",
            "-A",
            "-B",
            "-C",
        ],
        "WebSearch" => &["query", "allowed_domains", "blocked_domains"],
        "WebFetch" => &["url"],
        "TodoWrite" => &["todos"],
        "Task" | "Agent" => &["description", "subagent_type"],
        "lab_dispatch" => &[
            "instance_id",
            "requirements",
            "inputs",
            "resources",
            "resource_selection",
            "resource_reasons",
            "origin_key",
            "plan_step",
            "scope_paths",
            "model",
            "thinking",
        ],
        "lab_team" => &[],
        "lab_resources" => &["query", "kind"],
        "lab_skill" => &["id", "file", "offset"],
        "lab_mcp_tools" => &["server", "tool"],
        "lab_mcp_call" => &["server", "tool", "arguments"],
        "lab_stop_run" => &["task_id", "run_id", "reason"],
        "lab_plan_status" => &["plan_id"],
        "lab_save_plan" => &["plan_id", "expected_version", "definition", "role_bindings"],
        "lab_create_plan_tasks" => &["plan_id", "expected_version", "rule_refs"],
        "lab_reopen_task" => &["task_id", "expected_version", "destination", "reason"],
        "lab_revise_task" => &[
            "task_id",
            "expected_version",
            "expected_revision",
            "requirements",
            "reason",
        ],
        "lab_continue_task" => &[
            "task_id",
            "expected_version",
            "revision",
            "instance_id",
            "reason",
            "expected_configuration",
            "inputs",
            "resources",
            "resource_selection",
            "resource_reasons",
            "model",
            "thinking",
        ],
        "lab_deliver_revision" => &[
            "task_id",
            "expected_version",
            "revision",
            "run_id",
            "reason",
        ],
        "lab_adopt_revision" => &["revision"],
        "lab_material_list" => &["after", "limit"],
        "lab_material_read" => &["material_id", "version"],
        "lab_material_excerpt" => &["material_id", "version", "range", "cursor"],
        "lab_material_pdf_excerpt" => &["material_id", "version", "page", "cursor"],
        "lab_material_write" => &[
            "material_id",
            "expected_version",
            "title",
            "category",
            "tags",
            "content",
            "change_note",
            "origin",
            "inputs",
        ],
        "lab_task_materials" => &[
            "task_id",
            "run_id",
            "after",
            "limit",
            "input_before",
            "input_limit",
            "outputs_after",
            "outputs_limit",
            "inputs",
            "expected_task_version",
            "expected_version",
        ],
        "lab_material_adopt" => &["inputs"],
        "lab_project_conventions" => &[],
        "lab_adopt_project_convention" => &[
            "material_id",
            "version",
            "expected_adopted_version",
            "change_note",
        ],
        "lab_clear_project_convention" => {
            &["material_id", "expected_adopted_version", "change_note"]
        }
        "lab_experiment_ledger_list" => &[],
        "lab_experiment_ledger_read" => &["material_id", "version", "after", "limit"],
        "lab_create_experiment_ledger" => &["material_id", "title"],
        "lab_propose_experiment_ledger" => &[
            "material_id",
            "base_version",
            "entry_id",
            "values",
            "change_note",
            "origin",
            "sources",
            "revises_proposal_id",
        ],
        "lab_accept_experiment_ledger_proposal" => {
            &["proposal_id", "expected_version", "change_note"]
        }
        "lab_decline_experiment_ledger_proposal" => &["proposal_id", "change_note"],
        "lab_independent_reviews" => &["task_id", "after"],
        "lab_set_independent_review" => &[
            "task_id",
            "expected_task_version",
            "expected_setting_version",
            "enabled",
            "reviewer_instance_id",
            "change_note",
        ],
        "lab_request_independent_review" => &[
            "task_id",
            "expected_task_version",
            "expected_setting_version",
            "revision",
            "submission_id",
        ],
        "lab_independent_review_report" => &["review_id", "recommendation", "summary", "findings"],
        "lab_material_comments" => &["material_id", "version", "after", "limit"],
        "lab_material_comment" => &["thread_id"],
        "lab_comment_material" => &["anchor", "text", "evidence_id"],
        "lab_reply_material_comment" => {
            &["thread_id", "expected_version", "text", "suggest_resolve"]
        }
        "lab_set_material_comment_status" => &["thread_id", "expected_version", "status", "note"],
        "lab_project_materials" => &["after", "limit"],
        "lab_publish_material" => &["material_id", "version"],
        "lab_import_material" => &["publication_id", "material_id"],
        "lab_dispatch_rules" => &[],
        "lab_execution_policy" => &["task_id"],
        "lab_dispatch_rule_task" => &[
            "rule_ref",
            "requirements",
            "inputs",
            "resources",
            "resource_selection",
            "resource_reasons",
            "origin_key",
            "plan_step",
            "scope_paths",
        ],
        "lab_dispatch_preview" => &["task_id", "revision", "instance_id"],
        "lab_dispatch_by_rule" => &[
            "task_id",
            "revision",
            "expected_version",
            "reason",
            "instance_id",
            "side_effect_check_id",
            "expected_selection",
            "resources",
            "resource_selection",
            "resource_reasons",
        ],
        "lab_record_side_effect_check" => &[
            "task_id",
            "expected_version",
            "check_id",
            "run_id",
            "observed_terminal_state",
            "conclusion",
            "evidence",
        ],
        "lab_revoke_execution_authorization" => {
            &["task_id", "expected_version", "authorization_id", "reason"]
        }
        "lab_submit" => &[
            "adopted_revision",
            "summary",
            "artifacts",
            "checks",
            "remaining_work",
            "outcome",
        ],
        "lab_question" => &["question", "dependent_work", "options", "allow_custom"],
        "lab_send_message" => &["recipient", "text", "task_id"],
        "lab_task_status" => &[
            "task_id",
            "instance_id",
            "task_ids",
            "view",
            "submission_id",
            "stage",
            "offset",
            "run_id",
            "turn_id",
            "message_id",
            "activity_id",
            "detail_id",
            "cursor",
            "limit",
        ],
        "lab_dispatch_batch"
        | "lab_continue_batch"
        | "lab_review_batch"
        | "lab_dispatch_rule_batch" => &["items"],
        "lab_answer" => &["id", "text"],
        "lab_review" => &[
            "task_id",
            "expected_version",
            "revision",
            "submission_id",
            "outcome",
            "rationale",
            "assessments",
        ],
        "lab_browser_open" => &["url", "tab_id", "new_tab", "viewport"],
        "lab_browser_snapshot" => &["tab_id", "max_elements", "include_text"],
        "lab_browser_click" => &[
            "tab_id",
            "ref",
            "selector",
            "x",
            "y",
            "button",
            "double_click",
        ],
        "lab_browser_type" => &["tab_id", "text", "ref", "selector", "clear", "submit"],
        "lab_browser_press" => &["tab_id", "key", "ref", "selector"],
        "lab_browser_scroll" => &["tab_id", "dx", "dy", "ref", "selector"],
        "lab_browser_wait" => &["tab_id", "url_contains", "text", "selector", "timeout_ms"],
        "lab_browser_eval" => &["tab_id", "script"],
        "lab_browser_screenshot" => &["tab_id", "full_page", "ref", "selector", "label"],
        "lab_browser_console" => &["tab_id", "kind", "clear", "limit"],
        "lab_browser_tabs" => &["action", "tab_id", "url"],
        "lab_browser_dialog" => &["tab_id", "accept", "prompt_text"],
        _ => return None,
    })
}

fn private_path(path: &str) -> bool {
    let lower = path.replace('\\', "/").to_ascii_lowercase();
    lower.split('/').any(|name| {
        name == ".env"
            || name.starts_with(".env.")
            || matches!(
                name,
                "auth.json"
                    | "credentials.json"
                    | ".credentials.json"
                    | ".npmrc"
                    | "id_rsa"
                    | "id_ed25519"
            )
    })
}

pub(crate) fn sensitive(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    [
        "token",
        "secret",
        concat!("pass", "word"),
        "credential",
        "authorization",
        "api_key",
        "api-key",
        "apikey",
        "bearer ",
        "-----begin",
        "$env:",
    ]
    .iter()
    .any(|key| lower.contains(key))
        || lower
            .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '-' && ch != '_')
            .any(|word| {
                word.len() > 12
                    && ["sk-", "ghp_", "github_pat_", "xoxb-"]
                        .iter()
                        .any(|prefix| word.starts_with(prefix))
            })
        || lower.split("://").skip(1).any(|url| {
            let url = url.split_whitespace().next().unwrap_or("");
            url.split(['/', '?', '#'])
                .next()
                .is_some_and(|authority| authority.contains('@'))
                || url
                    .split_once('?')
                    .is_some_and(|(_, query)| query.contains('='))
        })
}

fn assignment(line: &str) -> bool {
    let trimmed = line
        .trim()
        .trim_start_matches("export ")
        .trim_start_matches("set ");
    trimmed.split_once('=').is_some_and(|(key, _)| {
        !key.is_empty()
            && !key.starts_with(|ch: char| ch.is_ascii_digit())
            && key
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
    })
}

/// Line-by-line redaction state. A private-key block hides every line from
/// its header to its footer, not only the header.
#[derive(Default)]
pub(crate) struct Redactor {
    pub(crate) secret_block: bool,
}

impl Redactor {
    pub(crate) fn line(&mut self, line: &str) -> String {
        let lower = line.to_ascii_lowercase();
        if self.secret_block {
            self.secret_block = !lower.contains("-----end");
            return HIDDEN.into();
        }
        if lower.contains("-----begin") {
            self.secret_block = !lower.contains("-----end");
            return HIDDEN.into();
        }
        if sensitive(line) || assignment(line) {
            HIDDEN.into()
        } else {
            line.chars()
                .filter(|ch| !ch.is_control() || *ch == '\t')
                .collect()
        }
    }
}

fn safe_text(text: &str, limit: usize) -> String {
    let mut redactor = Redactor::default();
    let result = text
        .lines()
        .map(|line| redactor.line(line))
        .collect::<Vec<_>>()
        .join("\n");
    clip(&result, limit)
}

/// Unified diff redaction: the `+`/`-`/` ` marker is kept and the line content
/// is judged as an ordinary line, so `+KEY=value` is hidden like `KEY=value`.
fn safe_diff(text: &str, limit: usize) -> (String, bool) {
    let mut redactor = Redactor::default();
    let mut result = String::new();
    for line in text.lines() {
        let header = line.starts_with("+++ ")
            || line.starts_with("--- ")
            || line.starts_with("@@")
            || line.starts_with('\\');
        let rendered = match line.as_bytes().first() {
            Some(b'+' | b'-' | b' ') if !header => {
                let (marker, content) = line.split_at(1);
                format!("{marker}{}", redactor.line(content))
            }
            _ => redactor.line(line),
        };
        if result.len() + rendered.len() + 1 > limit {
            return (result, true);
        }
        result.push_str(&rendered);
        result.push('\n');
    }
    (result, false)
}

fn safe_value(value: &Value, depth: usize) -> String {
    if depth > 6 {
        return "[嵌套内容未展开]".into();
    }
    match value {
        Value::String(text) => safe_text(text, MAX_DETAIL),
        Value::Array(values) => {
            let mut parts = values
                .iter()
                .take(64)
                .map(|v| safe_value(v, depth + 1))
                .collect::<Vec<_>>();
            if values.len() > 64 {
                parts.push(format!("[其余 {} 项未展开]", values.len() - 64));
            }
            format!("[{}]", parts.join(", "))
        }
        Value::Object(fields) => {
            let mut parts = fields
                .iter()
                .take(64)
                .map(|(key, value)| {
                    let lower = key.to_ascii_lowercase();
                    if sensitive(key) || matches!(lower.as_str(), "env" | "environment") {
                        format!("[字段已隐藏]：{HIDDEN}")
                    } else {
                        format!("{}：{}", safe_text(key, 256), safe_value(value, depth + 1))
                    }
                })
                .collect::<Vec<_>>();
            if fields.len() > 64 {
                parts.push(format!("[其余 {} 个字段未展开]", fields.len() - 64));
            }
            format!("{{{}}}", parts.join(", "))
        }
        _ => value.to_string(),
    }
}

pub(crate) fn boundary(text: &str, limit: usize) -> usize {
    let mut end = limit.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    end
}

fn clip(text: &str, limit: usize) -> String {
    let end = boundary(text, limit);
    if end == text.len() {
        text.into()
    } else {
        format!("{}\n[内容已截断]", &text[..end])
    }
}

#[cfg(test)]
#[path = "tests/activity.rs"]
mod tests;

#[cfg(test)]
mod builtin_rendering_tests {
    use super::*;
    use crate::{MessageAuthor, TurnState};

    fn entry() -> ActivityEntry {
        ActivityEntry::new(
            "act:turn-1:item".into(),
            &ChatTurn {
                id: "turn-1".into(),
                instance_id: "main".into(),
                session_id: "session".into(),
                attempt_id: "attempt".into(),
                role: MessageAuthor::Coordinator,
                task_id: None,
                run_id: None,
                revision: None,
                messages: vec![],
                redelivered: vec![],
                continuation_of: None,
                auto_continued_by: None,
                state: TurnState::Running,
                native_turn_id: None,
                summary_only: false,
                last_activity_at_ms: None,
                context: None,
            },
        )
    }

    #[test]
    fn tool_search_displays_query_and_result_limit() {
        let mut entry = entry();
        entry.observe(
            "ToolSearch",
            false,
            &json!({
                "type": "tool_use",
                "input": { "query": "drawio editing", "max_results": 12 }
            }),
            None,
            Some(1),
        );

        let record = entry.snapshot().0;
        assert_eq!(record.kind, ActivityKind::Search);
        assert_eq!(record.summary, "drawio editing");
        assert_eq!(
            record.input,
            vec![
                ActivityField {
                    label: "查询".into(),
                    value: Some("drawio editing".into()),
                    hidden: false,
                },
                ActivityField {
                    label: "结果上限".into(),
                    value: Some("12".into()),
                    hidden: false,
                },
            ]
        );
        assert!(!record.flags.unsupported_shape);
    }

    #[test]
    fn tool_reference_and_other_content_blocks_render_without_binary_data() {
        let mut entry = entry();
        entry.observe(
            "Read",
            true,
            &json!({
                "type": "tool_result",
                "content": [
                    { "type": "tool_reference", "tool_name": "SearchDocs" },
                    {
                        "type": "image",
                        "source": { "media_type": "image/png", "data": "BASE64_IMAGE" }
                    },
                    { "type": "resource_link", "uri": "prism://docs/guide", "blob": "BINARY_RESOURCE" }
                ]
            }),
            None,
            Some(2),
        );

        let record = entry.snapshot().0;
        let output = record.output.unwrap().head;
        assert_eq!(
            output,
            "已加载工具：SearchDocs\n[图片：image/png]\n[资源] prism://docs/guide"
        );
        assert!(!output.contains("BASE64_IMAGE"));
        assert!(!output.contains("BINARY_RESOURCE"));
        assert!(!record.flags.unsupported_shape);
    }
}
