//! The reason of a failed native turn, in order of preference: the error text
//! of the native terminal event, else error lines that the process wrote to
//! stderr during that turn, else only a stable code naming the failure path.
//!
//! Text leaves this module with the launch environment values replaced
//! (literal, JSON-escaped and URL-encoded forms), terminal control sequences
//! and control characters removed, embedded JSON error bodies unwrapped and a
//! safety bound applied. Line redaction and the display bound belong to the
//! owning actor. Raw frames and raw stderr are never retained beyond the turn.

use std::time::{Duration, Instant};

use serde_json::Value;

use super::SessionChannel;
use crate::{
    ChannelEvent, ChannelLaunch, ChannelRuntime, ChannelTurnOutcome, NativeRetryPhase,
    NativeRetryProgress, NativeTurnError, TurnErrorCategory, TurnErrorSource,
};

/// Raw stderr bytes kept for the active turn; older bytes are dropped first.
const STDERR_WINDOW: usize = 16 * 1024;
/// Error lines taken from the end of that window.
const STDERR_LINES: usize = 8;
/// Bound before the actor's redaction and display bound. Text is cut at a
/// line boundary so that a partial line is never judged on its own.
pub(super) const MESSAGE_MAX: usize = 16 * 1024;
/// Launch environment values shorter than this are not treated as secrets:
/// replacing them would destroy ordinary words of the reason.
const SECRET_MIN: usize = 8;
/// The same marker the actor's redaction exit uses for hidden credentials.
pub(super) const HIDDEN: &str = "[环境变量或凭据已隐藏]";
const UNVERIFIED: &str = "[过长的错误行已隐藏]";
/// Nested JSON strings (`{"error":{"message":"{\"error\":…}"}}`) unwrapped.
const JSON_DEPTH: usize = 3;

/// A later candidate replaces an earlier one only at the same or a higher
/// rank; a terminal report always outranks a notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Rank {
    /// Error-looking assistant text, not a native retry announcement.
    Text,
    /// A transient error the native side said it would retry.
    Retrying,
    /// A non-retried error notification within the turn.
    Notified,
    /// The terminal event (result frame, failed status, error response).
    Terminal,
}

pub(super) struct Draft {
    pub(super) code: &'static str,
    pub(super) message: Option<String>,
    pub(super) hint: Option<TurnErrorCategory>,
    pub(super) rank: Rank,
}

impl Draft {
    pub(super) fn new(code: &'static str, rank: Rank) -> Self {
        Self {
            code,
            message: None,
            hint: None,
            rank,
        }
    }

    pub(super) fn message(mut self, text: Option<String>) -> Self {
        self.message = text.filter(|text| !text.trim().is_empty());
        self
    }

    pub(super) fn hint(mut self, hint: Option<TurnErrorCategory>) -> Self {
        self.hint = hint;
        self
    }
}

/// Failure evidence of the single active turn.
#[derive(Default)]
pub(super) struct TurnFailure {
    turn: Option<String>,
    draft: Option<Draft>,
    stderr: Vec<u8>,
    /// When the native side last said, in this turn, that it would retry.
    retried: Option<Instant>,
    retry: Option<(NativeRetryProgress, Option<Instant>)>,
}

impl TurnFailure {
    /// A new input opens a fresh window; nothing carries over between turns.
    pub(super) fn begin(&mut self, turn: &str) {
        *self = Self {
            turn: Some(turn.to_owned()),
            ..Self::default()
        };
    }

    pub(super) fn stderr(&mut self, bytes: &[u8]) {
        if self.turn.is_none() {
            return;
        }
        self.stderr.extend_from_slice(bytes);
        if self.stderr.len() > STDERR_WINDOW {
            let mut cut = self.stderr.len() - STDERR_WINDOW;
            // Never start the window inside a line.
            if let Some(line) = self.stderr[cut..].iter().position(|byte| *byte == b'\n') {
                cut += line + 1;
            }
            self.stderr.drain(..cut);
        }
    }

    /// Keeps the better-ranked candidate. A candidate without text keeps the
    /// text of the one it replaces; one without a category hint keeps the
    /// replaced hint unless that came from an error the native side retried.
    /// Evidence for any other turn than the open window is ignored.
    pub(super) fn note(&mut self, turn: &str, mut draft: Draft) {
        if self.turn.as_deref() != Some(turn) {
            return;
        }
        if draft.rank == Rank::Retrying {
            self.retried = Some(Instant::now());
            self.retry = Some((
                NativeRetryProgress {
                    attempt: None,
                    max_attempts: None,
                    phase: NativeRetryPhase::Retrying,
                    reason: draft
                        .hint
                        .or_else(|| draft.message.as_deref().map(classify))
                        .unwrap_or(TurnErrorCategory::Other),
                    wait_ms: None,
                },
                None,
            ));
        }
        match self.draft.take() {
            Some(previous) if previous.rank > draft.rank => self.draft = Some(previous),
            Some(previous) => {
                if previous.rank > Rank::Retrying || draft.rank == Rank::Retrying {
                    draft.hint = draft.hint.or(previous.hint);
                }
                if draft.message.is_none() {
                    draft.message = previous.message;
                }
                self.draft = Some(draft);
            }
            None => self.draft = Some(draft),
        }
    }

    /// The error for a failed turn; `fallback` names the path when no driver
    /// reported one. Evidence of another turn is not used. Clears the window.
    #[cfg(test)]
    pub(super) fn finish(
        &mut self,
        turn: &str,
        fallback: &'static str,
        secrets: &[String],
    ) -> NativeTurnError {
        self.finish_with_forms(turn, fallback, &secret_forms(secrets), false)
    }

    pub(super) fn finish_with_forms(
        &mut self,
        turn: &str,
        fallback: &'static str,
        forms: &[String],
        withhold_details: bool,
    ) -> NativeTurnError {
        let state = std::mem::take(self);
        let (draft, stderr) = if state.turn.as_deref() == Some(turn) {
            (state.draft, state.stderr)
        } else {
            (None, Vec::new())
        };
        let (code, message, hint) = match draft {
            Some(draft) => (draft.code, draft.message, draft.hint),
            None => (fallback, None, None),
        };
        build_with_forms(code, message, hint, &stderr, forms, withhold_details)
    }

    pub(super) fn clear(&mut self, turn: &str) {
        if self.turn.as_deref() == Some(turn) {
            *self = Self::default();
        }
    }

    /// When the native side last announced a retry in the open turn.
    pub(super) fn retried(&self) -> Option<Instant> {
        self.retried
    }

    pub(super) fn retry_details(
        &mut self,
        attempt: Option<u32>,
        max_attempts: Option<u32>,
        wait_ms: Option<u64>,
    ) {
        let Some((progress, deadline)) = &mut self.retry else {
            return;
        };
        progress.attempt = attempt;
        progress.max_attempts = max_attempts;
        progress.wait_ms = wait_ms;
        progress.phase = if wait_ms.is_some_and(|wait| wait > 0) {
            NativeRetryPhase::Waiting
        } else {
            NativeRetryPhase::Retrying
        };
        *deadline =
            wait_ms.and_then(|wait| Instant::now().checked_add(Duration::from_millis(wait)));
    }

    pub(super) fn retry_progress(&self) -> Option<NativeRetryProgress> {
        let (mut progress, deadline) = self.retry?;
        if let Some(deadline) = deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            progress.wait_ms = Some(remaining.as_millis().try_into().unwrap_or(u64::MAX));
            if remaining.is_zero() {
                progress.phase = NativeRetryPhase::Retrying;
            }
        }
        Some(progress)
    }

    pub(super) fn retry_finished(&mut self) {
        self.retry = None;
    }
}

impl SessionChannel {
    /// The first handshake failure belongs to this session/attempt, not to a
    /// guessed turn. Keep its original code through later faults/closure and
    /// use the same safe projection as a turn's terminal native error.
    pub(super) fn startup_failure(
        &mut self,
        code: &'static str,
        message: Option<String>,
        hint: Option<TurnErrorCategory>,
    ) {
        self.startup_failure_from(code, message, hint, None);
    }

    /// Fixed transport/codec explanations retain their local origin even
    /// though they share the native channel's bounded error DTO.
    pub(super) fn startup_diagnostic(&mut self, code: &'static str, message: Option<String>) {
        self.startup_failure_from(
            code,
            message,
            Some(TurnErrorCategory::Other),
            Some(TurnErrorSource::Local),
        );
    }

    fn startup_failure_from(
        &mut self,
        code: &'static str,
        message: Option<String>,
        hint: Option<TurnErrorCategory>,
        source: Option<TurnErrorSource>,
    ) {
        if self.startup_failure_reported {
            return;
        }
        self.startup_failure_reported = true;
        let error = if message.is_some() || hint.is_some() || !self.startup_stderr.is_empty() {
            let withhold = self
                .header_observation
                .as_ref()
                .is_some_and(crate::NativeHeaderObservation::incomplete)
                && !matches!(source, Some(TurnErrorSource::Local));
            let mut error =
                build_with_forms(
                    code,
                    message,
                    hint,
                    &self.startup_stderr,
                    &self.secret_forms,
                    withhold,
                );
            if let Some(source) = source {
                error.source = source;
            }
            Some(error)
        } else {
            None
        };
        self.output
            .push_back(ChannelEvent::StartupFailed { code, error });
    }

    /// Failure evidence for `turn`; only the open turn's window keeps it.
    pub(super) fn note_failure(&mut self, turn: &str, draft: Draft) {
        let actionable = draft.rank >= Rank::Retrying
            && matches!(
                draft
                    .hint
                    .or_else(|| draft.message.as_deref().map(classify)),
                Some(
                    TurnErrorCategory::AuthRequired
                        | TurnErrorCategory::QuotaExceeded
                        | TurnErrorCategory::ModelUnavailable
                )
            );
        let terminal = draft.rank == Rank::Terminal;
        self.failure.note(turn, draft);
        // A terminal frame already ends the turn. A definite auth/quota/model
        // error within it cannot improve by waiting through the Agent's own
        // retry loop: stop this owned process and keep the original error.
        if actionable
            && !terminal
            && self.active_turn_key() == Some(turn)
            && self.action_failure.is_none()
            && self.exit.is_none()
        {
            self.action_failure = Some(turn.to_owned());
            self.ready = false;
            self.diagnostic("native_action_required");
            if self.process.terminate().is_err() {
                self.fault("native_action_failure_termination_failed");
            }
        }
    }

    /// The `TurnError` that precedes a failed `TurnEnded`. Other outcomes only
    /// close the evidence window.
    pub(super) fn failure_event(
        &mut self,
        turn: &str,
        outcome: ChannelTurnOutcome,
    ) -> Option<ChannelEvent> {
        if outcome != ChannelTurnOutcome::Failed {
            self.failure.clear(turn);
            return None;
        }
        let fallback = match &self.plan.runtime {
            ChannelRuntime::Codex => "codex_turn_failed",
            ChannelRuntime::Claude { .. } => "claude_turn_failed",
            ChannelRuntime::Acp(_) => "acp_turn_failed",
            ChannelRuntime::PiRpc(_) => "pi_turn_failed",
        };
        Some(ChannelEvent::TurnError {
            turn_key: turn.to_owned(),
            error: self.failure.finish_with_forms(
                turn,
                fallback,
                &self.secret_forms,
                self.header_observation
                    .as_ref()
                    .is_some_and(crate::NativeHeaderObservation::incomplete),
            ),
        })
    }
}

/// Values the launch handed to the Agent or its Lab bridge: the process
/// environment and ACP session MCP environments. A credential embedded in a
/// URL value (`scheme://user:password@host`) is also replaced on its own.
pub(super) fn launch_secrets(plan: &ChannelLaunch) -> Vec<String> {
    let mut values = plan
        .environment
        .iter()
        .map(|(_, value)| value.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    if let ChannelRuntime::Acp(launch) = &plan.runtime {
        for server in &launch.mcp_servers {
            values.extend(server.env.iter().map(|(_, value)| value.clone()));
        }
    }
    let passwords = values
        .iter()
        .filter_map(|value| url_password(value))
        .collect::<Vec<_>>();
    values.extend(passwords);
    values
}

fn url_password(value: &str) -> Option<String> {
    let (_, rest) = value.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let (user, _) = authority.rsplit_once('@')?;
    let (_, password) = user.split_once(':')?;
    (!password.is_empty()).then(|| password.to_owned())
}

fn build_with_forms(
    code: &'static str,
    message: Option<String>,
    hint: Option<TurnErrorCategory>,
    stderr: &[u8],
    forms: &[String],
    withhold_details: bool,
) -> NativeTurnError {
    if withhold_details {
        // Classification does not retain or expose the source text. Unknown
        // header material must not leave this module in an error detail.
        let category = hint
            .or_else(|| message.as_deref().map(classify))
            .or_else(|| {
                error_lines(&String::from_utf8_lossy(stderr))
                    .as_deref()
                    .map(classify)
            })
            .unwrap_or(TurnErrorCategory::Other);
        return NativeTurnError {
            code,
            category,
            source: TurnErrorSource::None,
            message: None,
            truncated: false,
        };
    }
    let native = message
        .map(|text| prepare_with_forms(&text, forms))
        .filter(|text| !text.is_empty());
    let (source, text) = match native {
        Some(text) => (TurnErrorSource::Native, Some(text)),
        None => match stderr_lines_with_forms(stderr, forms) {
            Some(text) => (TurnErrorSource::Stderr, Some(text)),
            None => (TurnErrorSource::None, None),
        },
    };
    let category = hint
        .or_else(|| text.as_deref().map(classify))
        .unwrap_or(TurnErrorCategory::Other);
    let (message, truncated) = match text {
        Some(text) => {
            let (text, truncated) = bound(&text, MESSAGE_MAX);
            (Some(text), truncated)
        }
        None => (None, false),
    };
    NativeTurnError {
        code,
        category,
        source,
        message,
        truncated,
    }
}

/// Normalized, secret-free, JSON-unwrapped text.
#[cfg(test)]
pub(super) fn prepare(text: &str, secrets: &[String]) -> String {
    prepare_with_forms(text, &secret_forms(secrets))
}

fn prepare_with_forms(text: &str, forms: &[String]) -> String {
    let text = scrub_forms(&clean(text), forms);
    let text = unwrap_json(&text, JSON_DEPTH);
    // Unwrapping decodes JSON escapes; a decoded value is checked again, and
    // a decoded control character is removed like any other.
    let text = scrub_forms(&clean(&text), forms);
    let mut lines = vec![];
    let mut blank = 0;
    for line in text.lines().map(str::trim_end) {
        if line.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        lines.push(line);
    }
    lines.join("\n").trim().to_owned()
}

/// Line endings become `\n`; ANSI CSI/OSC sequences and every other control
/// character except tab and newline are removed.
pub(super) fn clean(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut result = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\u{1b}' {
            match chars.peek() {
                Some('[') => {
                    chars.next();
                    // Parameters and intermediates end at a final byte @..~.
                    for next in chars.by_ref() {
                        if ('@'..='~').contains(&next) {
                            break;
                        }
                    }
                }
                Some(']') => {
                    chars.next();
                    while let Some(next) = chars.next() {
                        if next == '\u{7}' {
                            break;
                        }
                        if next == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        if ch == '\n' || ch == '\t' || !ch.is_control() {
            result.push(ch);
        }
    }
    result
}

/// Replaces each launch environment value in its literal, JSON-escaped and
/// URL-encoded spellings. Longer forms are replaced first so that a short
/// value cannot split the marker of a longer one.
#[cfg(test)]
pub(super) fn scrub(text: &str, secrets: &[String]) -> String {
    scrub_forms(text, &secret_forms(secrets))
}

pub(super) fn secret_forms(secrets: &[String]) -> Vec<String> {
    forms_with_minimum(secrets, SECRET_MIN)
}

pub(super) fn extend_explicit_secret_forms(forms: &mut Vec<String>, secrets: &[String]) {
    forms.extend(forms_with_minimum(secrets, 1));
    forms.sort_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
    forms.dedup();
}

fn forms_with_minimum(secrets: &[String], minimum: usize) -> Vec<String> {
    let mut forms = secrets
        .iter()
        .filter(|secret| secret.len() >= minimum)
        .flat_map(|secret| {
            let json = serde_json::to_string(secret)
                .map(|quoted| quoted[1..quoted.len() - 1].to_owned())
                .unwrap_or_default();
            [
                secret.clone(),
                json.clone(),
                json.replace('/', "\\/"),
                percent_encode(secret, false),
                percent_encode(secret, true),
            ]
        })
        .filter(|form| form.len() >= minimum)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect::<Vec<_>>();
    forms.sort_by_key(|form| std::cmp::Reverse(form.len()));
    forms
}

pub(super) fn scrub_forms(text: &str, forms: &[String]) -> String {
    // Match only the original text. Explicit one-character header values can
    // occur inside HIDDEN; never redact an already-inserted marker again.
    let mut result = String::with_capacity(text.len());
    let mut cursor = 0;
    let mut start = 0;
    while cursor < text.len() {
        // JSON normalization and the final channel exit both scrub again.
        // A marker already inserted by this path is not native source text.
        if text[cursor..].starts_with(HIDDEN) {
            cursor += HIDDEN.len();
            continue;
        }
        if let Some(form) = forms
            .iter()
            .find(|form| !form.is_empty() && text[cursor..].starts_with(form.as_str()))
        {
            result.push_str(&text[start..cursor]);
            result.push_str(HIDDEN);
            cursor += form.len();
            start = cursor;
        } else {
            cursor += text[cursor..]
                .chars()
                .next()
                .map(char::len_utf8)
                .unwrap_or(1);
        }
    }
    result.push_str(&text[start..]);
    result
}

pub(super) fn scrub_value(value: &mut Value, forms: &[String]) {
    match value {
        Value::String(text) => *text = scrub_forms(text, forms),
        Value::Array(items) => items.iter_mut().for_each(|item| scrub_value(item, forms)),
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|item| scrub_value(item, forms)),
        _ => {}
    }
}

fn percent_encode(text: &str, lower: bool) -> String {
    let mut result = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            result.push(byte as char);
        } else if lower {
            result.push_str(&format!("%{byte:02x}"));
        } else {
            result.push_str(&format!("%{byte:02X}"));
        }
    }
    result
}

/// A JSON error body (`{"error":{"message":…,"type":…}}`, optionally after a
/// prefix such as `API Error: 400 `) becomes `message (type)`. Anything else
/// is returned unchanged.
pub(super) fn unwrap_json(text: &str, depth: usize) -> String {
    if depth == 0 {
        return text.to_owned();
    }
    let Some(start) = text.find(['{', '[']) else {
        return text.to_owned();
    };
    let (prefix, body) = text.split_at(start);
    let Ok(value) = serde_json::from_str::<Value>(body.trim_end()) else {
        return text.to_owned();
    };
    match render_json(&value, depth) {
        Some(rendered) => format!("{prefix}{rendered}"),
        None => text.to_owned(),
    }
}

fn render_json(value: &Value, depth: usize) -> Option<String> {
    if let Some(items) = value.as_array() {
        let lines = items
            .iter()
            .filter_map(|item| match item {
                Value::String(text) => Some(unwrap_json(text, depth - 1)),
                item => render_json(item, depth),
            })
            .collect::<Vec<_>>();
        return (!lines.is_empty()).then(|| lines.join("\n"));
    }
    let object = value.as_object()?;
    let error = match object.get("error") {
        Some(Value::String(text)) => return Some(unwrap_json(text, depth - 1)),
        Some(error @ Value::Object(_)) => error,
        _ => value,
    };
    let message = ["message", "detail", "details", "error_description"]
        .iter()
        .find_map(|key| error.get(*key).and_then(Value::as_str))
        .map(|text| unwrap_json(text, depth - 1))?;
    let kind = ["type", "code", "status"]
        .iter()
        .find_map(|key| match error.get(*key) {
            Some(Value::String(text)) if !text.is_empty() && text != "error" => Some(text.clone()),
            Some(Value::Number(number)) => Some(number.to_string()),
            _ => None,
        });
    Some(match kind {
        Some(kind) if !message.contains(&kind) => format!("{message} ({kind})"),
        _ => message,
    })
}

/// The last error-looking lines written to stderr during the turn. Progress,
/// banners and debug output without an error keyword are not a reason.
fn stderr_lines_with_forms(stderr: &[u8], forms: &[String]) -> Option<String> {
    if stderr.is_empty() {
        return None;
    }
    let tail = error_lines(&clean(&String::from_utf8_lossy(stderr)))?;
    Some(prepare_with_forms(&tail, forms)).filter(|text| !text.is_empty())
}

/// At most the last eight lines of `text` that carry an error keyword.
pub(super) fn error_lines(text: &str) -> Option<String> {
    let lines = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && error_line(line))
        .collect::<Vec<_>>();
    (!lines.is_empty()).then(|| lines[lines.len().saturating_sub(STDERR_LINES)..].join("\n"))
}

/// Readable lines of a structured native error: a JSON-RPC `error`, or an
/// agent's error object such as OpenCode's `{name, data:{message,
/// statusCode, isRetryable, responseBody}}`. Only `name`, the message fields,
/// an HTTP status and a textual `responseBody` (its JSON error unwrapped) are
/// read, through nested `data`/`error`/`cause` objects; headers, URLs,
/// request bodies and any other field are never copied.
pub(super) fn error_text(value: &Value) -> Option<String> {
    let mut lines: Vec<String> = vec![];
    error_detail(value, JSON_DEPTH, None, &mut lines);
    let mut unique: Vec<String> = vec![];
    for line in lines {
        let line = line.trim().to_owned();
        if !line.is_empty() && !unique.iter().any(|seen| seen.contains(line.as_str())) {
            unique.push(line);
        }
    }
    (!unique.is_empty()).then(|| unique.join("\n"))
}

/// `name` of an object without its own message prefixes the first nested
/// message instead (`APIError: model … (HTTP 403)`).
fn error_detail(value: &Value, depth: usize, prefix: Option<&str>, lines: &mut Vec<String>) {
    let labelled = |text: &str| match prefix {
        Some(prefix) => format!("{prefix}: {text}"),
        None => text.to_owned(),
    };
    match value {
        Value::String(text) => lines.push(labelled(text)),
        Value::Object(fields) => {
            let name = fields
                .get("name")
                .and_then(Value::as_str)
                .filter(|name| !name.is_empty() && *name != "Error")
                .or(prefix);
            let message = ["message", "detail", "details", "error_description"]
                .iter()
                .find_map(|key| fields.get(*key).and_then(Value::as_str))
                .filter(|message| !message.trim().is_empty());
            let status = ["statusCode", "status"]
                .iter()
                .find_map(|key| fields.get(*key).and_then(Value::as_u64));
            let nested = ["data", "error", "cause"]
                .iter()
                .filter_map(|key| fields.get(*key))
                .filter(|nested| nested.is_object() || nested.is_string())
                .collect::<Vec<_>>();
            // A bare name waits for the nested message it names.
            let carried =
                (message.is_none() && status.is_none() && depth > 0 && !nested.is_empty())
                    .then_some(name)
                    .flatten();
            if carried.is_none() {
                let mut line = match (name, message) {
                    (Some(name), Some(message)) => format!("{name}: {message}"),
                    (None, Some(message)) => message.to_owned(),
                    (Some(name), None) => name.to_owned(),
                    (None, None) => String::new(),
                };
                if let Some(status) = status {
                    line = format!("{line} (HTTP {status})").trim_start().to_owned();
                }
                lines.push(line);
            }
            if let Some(body) = fields.get("responseBody").and_then(Value::as_str) {
                lines.push(unwrap_json(body, JSON_DEPTH));
            }
            if depth > 0 {
                for nested in nested {
                    error_detail(nested, depth - 1, carried, lines);
                }
            }
        }
        _ => {}
    }
}

/// An agent marked this error as one it retries itself.
pub(super) fn retryable(value: &Value) -> bool {
    value["isRetryable"] == true || value["data"]["isRetryable"] == true
}

fn error_line(line: &str) -> bool {
    let lower = line.to_lowercase();
    [
        "error",
        "fail",
        "fatal",
        "exception",
        "panic",
        "denied",
        "invalid",
        "unauthorized",
        "forbidden",
        "refused",
        "timeout",
        "timed out",
        "错误",
        "失败",
        "异常",
        "无效",
        "非法",
    ]
    .iter()
    .any(|word| lower.contains(word))
}

/// Keeps complete lines within `limit` bytes. A single line longer than the
/// bound is withheld entirely rather than cut, so that redaction never sees a
/// fragment of a credential.
pub(super) fn bound(text: &str, limit: usize) -> (String, bool) {
    if text.len() <= limit {
        return (text.to_owned(), false);
    }
    let mut result = String::new();
    for line in text.split('\n') {
        let extra = line.len() + usize::from(!result.is_empty());
        if result.len() + extra > limit {
            break;
        }
        if !result.is_empty() {
            result.push('\n');
        }
        result.push_str(line);
    }
    if result.is_empty() {
        result.push_str(UNVERIFIED);
    }
    (result, true)
}

/// Codex `codexErrorInfo` is a camelCase string or a single-key object with
/// an optional `httpStatusCode`. Unknown values give no hint.
pub(super) fn codex_hint(info: &Value) -> Option<TurnErrorCategory> {
    let (name, status) = match info {
        Value::String(name) => (name.as_str(), None),
        Value::Object(fields) if fields.len() == 1 => {
            let (name, detail) = fields.iter().next().expect("one field");
            (name.as_str(), detail["httpStatusCode"].as_u64())
        }
        _ => return None,
    };
    let name = name.to_ascii_lowercase();
    if name.contains("unauthorized") || status == Some(401) {
        return Some(TurnErrorCategory::AuthRequired);
    }
    if name.contains("usagelimit")
        || name.contains("budgetexceeded")
        || name.contains("quota")
        || status == Some(402)
    {
        return Some(TurnErrorCategory::QuotaExceeded);
    }
    if status == Some(429) || name.contains("ratelimit") {
        return Some(TurnErrorCategory::RateLimited);
    }
    if name.contains("overloaded")
        || name.contains("internalserver")
        || status.is_some_and(|status| status >= 500)
        || ((name.contains("connectionfailed")
            || name.contains("disconnected")
            || name.contains("toomanyfailed"))
            && status.is_none())
    {
        return Some(TurnErrorCategory::UpstreamTransient);
    }
    None
}

/// Claude Code's assistant `error` field (`authentication_failed`,
/// `billing_error`, `rate_limit`, `server_error`, …). Others give no hint.
pub(super) fn claude_hint(kind: &str) -> Option<TurnErrorCategory> {
    match kind {
        "authentication_failed" => Some(TurnErrorCategory::AuthRequired),
        "billing_error" => Some(TurnErrorCategory::QuotaExceeded),
        "rate_limit" => Some(TurnErrorCategory::RateLimited),
        "server_error" => Some(TurnErrorCategory::UpstreamTransient),
        _ => None,
    }
}

/// Claude Code reports an exhausted usage window (`You've hit your 5-hour
/// limit · resets 5:40pm`) under the same `rate_limit` kind as a short
/// throttle. The window is an allowance that returns at a stated time, so it
/// is grouped with quota: retrying within the minute cannot help.
pub(super) fn claude_category(kind: &str, text: &str) -> Option<TurnErrorCategory> {
    let hint = claude_hint(kind)?;
    let lower = text.to_lowercase();
    if hint == TurnErrorCategory::RateLimited
        && (lower.contains("limit · resets")
            || lower.contains("usage limit")
            || lower.contains("hit your") && lower.contains("limit"))
    {
        return Some(TurnErrorCategory::QuotaExceeded);
    }
    Some(hint)
}

/// Keyword grouping of an already prepared reason. Order matters: an
/// authentication or quota failure often also mentions a status code that
/// would otherwise read as transient.
pub(super) fn classify(text: &str) -> TurnErrorCategory {
    let lower = text.to_lowercase();
    let any = |words: &[&str]| words.iter().any(|word| lower.contains(word));
    // A model the key or account may not use (e.g. OpenCode's 403
    // `permission_error`: "is set not to be served by any account or key")
    // is about that model, not about logging in again.
    if lower.contains("model")
        && (status(&lower, &[403])
            || any(&[
                "not to be served",
                "not served",
                "permission_error",
                "forbidden",
                "permission denied",
                "无权",
            ]))
    {
        return TurnErrorCategory::ModelUnavailable;
    }
    // Some gateways answer an exhausted allowance with 403 (`403 Forbidden:
    // user quota is not enough`). That is about the account's balance, not
    // about logging in again.
    if any(&[
        "quota is not enough",
        "insufficient_quota",
        "insufficient quota",
        "insufficient balance",
        "insufficient credit",
        "out of credits",
        "余额不足",
        "额度不足",
        "配额不足",
    ]) {
        return TurnErrorCategory::QuotaExceeded;
    }
    if status(&lower, &[401, 403])
        || any(&[
            "unauthorized",
            "unauthenticated",
            "authentication",
            "not logged in",
            "please log in",
            "please run /login",
            "login required",
            "invalid api key",
            "invalid x-api-key",
            "invalid_api_key",
            "incorrect api key",
            "api key is invalid",
            "invalid bearer",
            "permission_error",
            "forbidden",
            "token expired",
            "token has expired",
            "expired token",
            "未登录",
            "请登录",
            "认证失败",
            "鉴权",
        ])
    {
        return TurnErrorCategory::AuthRequired;
    }
    if status(&lower, &[402])
        || any(&[
            "insufficient_quota",
            "quota",
            "billing",
            "insufficient balance",
            "insufficient credit",
            "credit balance",
            "out of credits",
            "usage limit",
            "spending limit",
            "hour limit reached",
            "weekly limit reached",
            "session limit",
            "out of extra usage",
            "payment required",
            "余额",
            "额度",
            "配额",
            "欠费",
        ])
    {
        return TurnErrorCategory::QuotaExceeded;
    }
    if status(&lower, &[429])
        || any(&[
            "rate limit",
            "rate_limit",
            "ratelimit",
            "rate-limit",
            "too many requests",
            "throttl",
            "限流",
            "请求过于频繁",
            "请求频率",
        ])
    {
        return TurnErrorCategory::RateLimited;
    }
    if any(&[
        "model_not_found",
        "unknown model",
        "invalid model",
        "unsupported model",
        "no such model",
        "非法模型",
        "模型不存在",
        "模型不可用",
        "不支持的模型",
        "不支持该模型",
        "模型无效",
        "无效的模型",
        "无效模型",
    ]) || lower.contains("model")
        && any(&[
            "not found",
            "does not exist",
            "not exist",
            "invalid",
            "unknown",
            "not supported",
            "unsupported",
            "unavailable",
            "not available",
            "no access",
            "not allowed",
        ])
    {
        return TurnErrorCategory::ModelUnavailable;
    }
    if status(&lower, &[500, 502, 503, 504, 529])
        || any(&[
            "overloaded",
            "internal server error",
            "internal_server_error",
            "server_error",
            "service unavailable",
            "service_unavailable",
            "bad gateway",
            "gateway timeout",
            "timed out",
            "timeout",
            "connection reset",
            "connection refused",
            "connection closed",
            "connection error",
            "econnreset",
            "econnrefused",
            "etimedout",
            "stream disconnected",
            "temporarily unavailable",
            "try again later",
            "network error",
            "服务繁忙",
            "系统繁忙",
            "超时",
            "网络错误",
            "暂时不可用",
        ])
    {
        return TurnErrorCategory::UpstreamTransient;
    }
    TurnErrorCategory::Other
}

/// A standalone HTTP status number, not a digit run inside another number.
fn status(lower: &str, codes: &[u16]) -> bool {
    let bytes = lower.as_bytes();
    codes.iter().any(|code| {
        let code = code.to_string();
        lower.match_indices(&code).any(|(start, _)| {
            let end = start + code.len();
            (start == 0 || !bytes[start - 1].is_ascii_digit())
                && (end == bytes.len() || !bytes[end].is_ascii_digit())
        })
    })
}

#[cfg(test)]
#[path = "../tests/turn_error.rs"]
mod tests;
