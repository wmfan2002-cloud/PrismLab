//! Antigravity ACP protocol specifics (modeled after `repo/t3code`'s
//! `AntigravityAcpSupport.ts` and `AntigravityProtocol.ts`): version-gated
//! `clientInfo` / `disabledTools`, auth error classification, native
//! `interaction_*` multiple-choice questions, and tool payload normalization.

use std::{collections::BTreeSet, ffi::OsString};

use serde_json::{Map, Value};

use super::{MAX_OPTIONS, tool_text, valid_identifier};

const QUESTION_TEXT_MAX: usize = 16 * 1024;
const OPTION_LABEL_MAX: usize = 1024;
const DATA_IMAGE_MAX_BYTES: usize = 2048;
const REQUEST_CANCELLED: i64 = -32800;
const INTERNAL_ERROR: i64 = -32603;

pub(super) struct PendingQuestion {
    pub id: Value,
    pub turn: String,
    pub option_ids: Vec<String>,
    pub answered: bool,
}

/// Extracts the first `major.minor.patch` numeric triple from version strings
/// such as `"1.5.14"`, `"v1.4.5-rc.1"`, or `"agy 1.5.14"`.
pub(super) fn parse_semver(raw: &str) -> Option<(u64, u64, u64)> {
    for token in raw.split(|ch: char| ch.is_whitespace() || matches!(ch, '/' | '(' | ')' | ',')) {
        let candidate = token.trim_start_matches(['v', 'V']);
        let core = candidate
            .split(['-', '+'])
            .next()
            .unwrap_or_default();
        let mut parts = core.split('.');
        let (Some(major), Some(minor), Some(patch), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if let (Ok(major), Ok(minor), Ok(patch)) = (
            major.parse::<u64>(),
            minor.parse::<u64>(),
            patch.parse::<u64>(),
        ) {
            return Some((major, minor, patch));
        }
    }
    None
}

/// Antigravity ACP < 1.5.1 gates non-Gemini models on `clientInfo.name == "zed"`.
/// Newer versions (>= 1.5.1) unlock models for any client name, so PrismLab
/// identifies itself normally there.
pub(super) fn needs_zed_client_info(runtime_version: &str) -> bool {
    parse_semver(runtime_version).is_some_and(|version| version < (1, 5, 1))
}

/// Antigravity ACP 1.4.2..=1.4.5 can overwrite workspace `skills/system/run-workflow/SKILL.md`
/// unless `run_workflow` is disabled in session `_meta.antigravity.disabledTools`.
pub(super) fn disables_run_workflow(agent_version: Option<&str>) -> bool {
    agent_version
        .and_then(parse_semver)
        .is_some_and(|version| version >= (1, 4, 2) && version <= (1, 4, 5))
}

/// Antigravity 1.5.x returns `-32800` ("Sign-in was cancelled.") or `-32603`
/// ("No browser is available here ... Run agy acp --login ...") in addition to
/// standard `-32000` when no saved Google OAuth credential is available.
pub(super) fn is_auth_error(rpc: i64, error: &Value) -> bool {
    if rpc == super::AUTH_REQUIRED || rpc == REQUEST_CANCELLED {
        return true;
    }
    if rpc != INTERNAL_ERROR {
        return false;
    }
    let message = error["message"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let data_text = error["data"]
        .as_str()
        .or_else(|| error["data"]["message"].as_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let combined = format!("{message}\n{data_text}");
    combined.contains("no browser is available")
        || combined.contains("authentication required")
        || combined.contains("agy acp --login")
        || combined.contains("not authenticated")
        || combined.contains("sign-in was cancelled")
}

/// Only an explicit launch override selects `gemini-api-key`, so an ambient
/// process `GEMINI_API_KEY` never hijacks a user's native Google OAuth session.
pub(super) fn explicit_gemini_api_key(environment: &[(OsString, OsString)]) -> bool {
    environment.iter().any(|(name, value)| {
        super::super::environment::environment_name_eq(name, "GEMINI_API_KEY")
            && !value.is_empty()
    })
}

/// Normalizes Antigravity tool `rawInput` fields (`CommandLine` -> `command`,
/// `Cwd`/`WorkingDirectory` -> `cwd`) and trims oversized inline `data:image/` blobs.
pub(super) fn normalize_raw_input(value: &Value) -> Value {
    let mut cleaned = strip_oversized_data_images(value, 0);
    if let Value::Object(map) = &mut cleaned {
        copy_alias(
            map,
            "command",
            &["CommandLine", "command_line", "commandLine"],
        );
        copy_alias(
            map,
            "cwd",
            &["Cwd", "WorkingDirectory", "working_dir", "workingDir"],
        );
    }
    cleaned
}

/// Normalizes Antigravity tool `rawOutput` fields (`combinedOutput` -> `output`,
/// `exitCode`/`exit_code` -> `exitCode`), drops redundant `formatted_output`
/// when `output` is present, and trims oversized inline `data:image/` blobs.
pub(super) fn normalize_raw_output(value: &Value) -> Value {
    let mut cleaned = strip_oversized_data_images(value, 0);
    if let Value::Object(map) = &mut cleaned {
        copy_alias(map, "output", &["combinedOutput", "combined_output"]);
        copy_alias(map, "exitCode", &["exit_code"]);
        if map.contains_key("output") {
            map.remove("formatted_output");
        }
    }
    cleaned
}

/// When Antigravity omits or generalizes `kind` on a shell execution tool call,
/// infer `"execute"` from a normalized non-empty `rawInput.command`.
pub(super) fn inferred_tool_kind(snapshot: &Map<String, Value>) -> Option<&'static str> {
    snapshot
        .get("rawInput")
        .and_then(|input| input.get("command"))
        .and_then(Value::as_str)
        .filter(|command| !command.trim().is_empty())
        .map(|_| "execute")
}

/// Antigravity sends native multiple-choice user questions over
/// `session/request_permission` with a `toolCallId` prefixed `"interaction_"`.
pub(super) fn is_interaction_request(params: &Value) -> bool {
    params["toolCall"]["toolCallId"]
        .as_str()
        .is_some_and(|id| id.starts_with("interaction_"))
}

pub(super) fn parse_interaction_question(params: &Value) -> Option<(String, Vec<String>, Vec<String>)> {
    if !is_interaction_request(params) {
        return None;
    }
    let title = params["toolCall"]["title"]
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let body = tool_text(&params["toolCall"]["content"]);
    let body = body.trim();
    let question = match (title, body.is_empty()) {
        (Some(title), true) => title.to_owned(),
        (Some(title), false) if body != title => format!("{title}\n{body}"),
        (Some(title), false) => title.to_owned(),
        (None, false) => body.to_owned(),
        (None, true) => "请选择一项以继续".to_owned(),
    };
    if !valid_text(&question, QUESTION_TEXT_MAX) {
        return None;
    }
    let options = params["options"]
        .as_array()
        .filter(|options| !options.is_empty() && options.len() <= MAX_OPTIONS)?;
    let mut ids = BTreeSet::new();
    let mut labels = Vec::with_capacity(options.len());
    let mut option_ids = Vec::with_capacity(options.len());
    let mut total_bytes = question.len();
    for option in options {
        let option_id = option["optionId"]
            .as_str()
            .filter(|id| valid_identifier(id))?;
        if !ids.insert(option_id) {
            return None;
        }
        let label = option["name"]
            .as_str()
            .map(str::trim)
            .filter(|label| !label.is_empty())
            .unwrap_or(option_id);
        if !valid_text(label, OPTION_LABEL_MAX) {
            return None;
        }
        total_bytes = total_bytes.saturating_add(label.len());
        if total_bytes > QUESTION_TEXT_MAX {
            return None;
        }
        labels.push(label.to_owned());
        option_ids.push(option_id.to_owned());
    }
    Some((question, labels, option_ids))
}

fn valid_text(text: &str, limit: usize) -> bool {
    !text.is_empty()
        && text.len() <= limit
        && !text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
}

fn copy_alias(map: &mut Map<String, Value>, canonical: &str, aliases: &[&str]) {
    if map.get(canonical).is_some_and(|v| !v.is_null()) {
        return;
    }
    for alias in aliases {
        if let Some(value) = map.get(*alias).filter(|v| !v.is_null()).cloned() {
            map.insert(canonical.to_owned(), value);
            return;
        }
    }
}

fn strip_oversized_data_images(value: &Value, depth: usize) -> Value {
    if depth >= 16 {
        return value.clone();
    }
    match value {
        Value::String(text)
            if text.len() > DATA_IMAGE_MAX_BYTES && text.starts_with("data:image/") =>
        {
            Value::String("[image omitted]".to_owned())
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| strip_oversized_data_images(item, depth + 1))
                .collect(),
        ),
        Value::Object(entries) => Value::Object(
            entries
                .iter()
                .map(|(k, v)| (k.clone(), strip_oversized_data_images(v, depth + 1)))
                .collect(),
        ),
        other => other.clone(),
    }
}
