//! Process-local Antigravity code-login flow using the CLI's `agy acp --login`
//! protocol. Only the validated authorization link is returned to the UI;
//! callback input is validated and written directly to the child stdin.

use std::{
    io::{self, BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio},
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

const FLOW_TTL: Duration = Duration::from_secs(5 * 60);
const START_RESPONSE_WAIT: Duration = Duration::from_millis(1500);
const PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(50);
const MAX_URL_LENGTH: usize = 16_384;
const MAX_CALLBACK_CODE_LENGTH: usize = 2048;
const GOOGLE_CALLBACK_URI: &str = "https://antigravity.google/oauth-callback";
const WAITING_MESSAGE: &str = "请打开登录链接完成 Google 授权，然后将页面显示的回调代码粘贴到下方";

static NEXT_FLOW_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OAuthPhase {
    Idle,
    Starting,
    WaitingForCode,
    Verifying,
    Succeeded,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AntigravityOAuthView {
    pub flow_id: Option<String>,
    pub phase: OAuthPhase,
    pub authorization_url: Option<String>,
    pub error_code: Option<String>,
    pub message: Option<String>,
}

impl AntigravityOAuthView {
    pub fn idle() -> Self {
        Self {
            flow_id: None,
            phase: OAuthPhase::Idle,
            authorization_url: None,
            error_code: None,
            message: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OAuthSubmitError {
    FlowNotFound,
    NotWaitingForCode,
    InvalidInput,
    ProcessUnavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OAuthOpenError {
    FlowNotFound,
    UrlUnavailable,
    LaunchFailed,
}

struct OAuthFlow {
    view: AntigravityOAuthView,
    started_at: Instant,
    expected_state: Option<String>,
    child: Option<Child>,
    stdin: Option<ChildStdin>,
}

impl OAuthFlow {
    fn is_active(&self) -> bool {
        matches!(
            self.view.phase,
            OAuthPhase::Starting | OAuthPhase::WaitingForCode | OAuthPhase::Verifying
        )
    }
}

#[derive(Default)]
struct OAuthState {
    current: Option<OAuthFlow>,
}

/// A single process-local login flow. The child is owned by this manager,
/// polled without holding the mutex while waiting, and reaped on cancellation.
pub struct AntigravityOAuthManager {
    inner: Arc<Mutex<OAuthState>>,
}

impl std::fmt::Debug for AntigravityOAuthManager {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("AntigravityOAuthManager")
            .finish_non_exhaustive()
    }
}

impl Default for AntigravityOAuthManager {
    fn default() -> Self {
        Self::new()
    }
}

impl AntigravityOAuthManager {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(OAuthState::default())),
        }
    }

    pub fn status(&self) -> AntigravityOAuthView {
        let mut state = lock_state(&self.inner);
        if let Some(flow) = state.current.as_mut() {
            refresh_flow(flow);
            return flow.view.clone();
        }
        AntigravityOAuthView::idle()
    }

    pub fn start(&self, executable: &Path) -> AntigravityOAuthView {
        let flow_id = fresh_flow_id();
        let mut command = Command::new(executable);
        command
            .arg("acp")
            .arg("--login")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }

        let started_at = Instant::now();
        let mut state = lock_state(&self.inner);
        if let Some(previous) = state.current.as_mut()
            && previous.is_active()
        {
            stop_child(previous);
            previous.view.phase = OAuthPhase::Cancelled;
            previous.view.message = Some("已由新的 Antigravity 登录流程取代。".to_owned());
        }

        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(_) => {
                let view = failed_view(
                    flow_id,
                    "process_start_failed",
                    "无法启动 Antigravity 登录，请检查 CLI 安装后重试。",
                );
                state.current = Some(flow_from_view(view.clone(), started_at));
                return view;
            }
        };

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let stdin = child.stdin.take();
        let (Some(stdout), Some(stderr), Some(stdin)) = (stdout, stderr, stdin) else {
            let _ = child.kill();
            let _ = child.wait();
            let view = failed_view(
                flow_id,
                "process_start_failed",
                "无法启动 Antigravity 登录，请检查 CLI 安装后重试。",
            );
            state.current = Some(flow_from_view(view.clone(), started_at));
            return view;
        };

        let view = AntigravityOAuthView {
            flow_id: Some(flow_id.clone()),
            phase: OAuthPhase::Starting,
            authorization_url: None,
            error_code: None,
            message: Some("正在启动 Antigravity 登录…".to_owned()),
        };
        state.current = Some(OAuthFlow {
            view,
            started_at,
            expected_state: None,
            child: Some(child),
            stdin: Some(stdin),
        });
        drop(state);

        let weak = Arc::downgrade(&self.inner);
        let stdout_weak = weak.clone();
        let stdout_id = flow_id.clone();
        let stdout_started = thread::Builder::new()
            .name("antigravity-oauth-stdout".to_owned())
            .spawn(move || read_authorization_output(stdout, stdout_weak, stdout_id))
            .is_ok();

        let stderr_started = thread::Builder::new()
            .name("antigravity-oauth-stderr".to_owned())
            .spawn(move || drain_stderr(stderr))
            .is_ok();

        let monitor_weak = weak;
        let monitor_id = flow_id.clone();
        let monitor_started = thread::Builder::new()
            .name("antigravity-oauth-monitor".to_owned())
            .spawn(move || monitor_process(monitor_weak, monitor_id))
            .is_ok();

        if !(stdout_started && stderr_started && monitor_started) {
            let mut state = lock_state(&self.inner);
            if let Some(flow) = state
                .current
                .as_mut()
                .filter(|flow| flow.view.flow_id.as_deref() == Some(flow_id.as_str()))
            {
                fail_flow(
                    flow,
                    "process_monitor_unavailable",
                    "无法持续监测 Antigravity 登录，请重新开始登录。",
                );
            }
        }

        let deadline = Instant::now() + START_RESPONSE_WAIT;
        loop {
            let view = self.status();
            if view.phase != OAuthPhase::Starting || Instant::now() >= deadline {
                return view;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn submit_code(
        &self,
        flow_id: &str,
        raw_input: &str,
    ) -> Result<AntigravityOAuthView, OAuthSubmitError> {
        let current = self.status();
        if current.flow_id.as_deref() != Some(flow_id) {
            return Err(OAuthSubmitError::FlowNotFound);
        }
        if current.phase != OAuthPhase::WaitingForCode {
            return Err(OAuthSubmitError::NotWaitingForCode);
        }

        let expected_state = {
            let state = lock_state(&self.inner);
            state
                .current
                .as_ref()
                .filter(|flow| flow.view.flow_id.as_deref() == Some(flow_id))
                .and_then(|flow| flow.expected_state.clone())
        };
        let validated = validate_callback_input(raw_input, expected_state.as_deref())
            .ok_or(OAuthSubmitError::InvalidInput)?;

        let mut state = lock_state(&self.inner);
        let flow = state
            .current
            .as_mut()
            .filter(|flow| flow.view.flow_id.as_deref() == Some(flow_id))
            .ok_or(OAuthSubmitError::FlowNotFound)?;
        refresh_flow(flow);
        if flow.view.phase != OAuthPhase::WaitingForCode {
            return Err(OAuthSubmitError::NotWaitingForCode);
        }

        let Some(mut stdin) = flow.stdin.take() else {
            fail_flow(
                flow,
                "process_unavailable",
                "Antigravity 登录进程已停止，请重新开始登录。",
            );
            return Err(OAuthSubmitError::ProcessUnavailable);
        };
        if stdin
            .write_all(validated.as_bytes())
            .and_then(|()| stdin.write_all(b"\n"))
            .and_then(|()| stdin.flush())
            .is_err()
        {
            drop(stdin);
            fail_flow(
                flow,
                "process_unavailable",
                "Antigravity 登录进程已停止，请重新开始登录。",
            );
            return Err(OAuthSubmitError::ProcessUnavailable);
        }
        drop(stdin);
        flow.view.phase = OAuthPhase::Verifying;
        flow.view.message = Some("正在验证授权代码…".to_owned());
        drop(state);

        let deadline = Instant::now() + START_RESPONSE_WAIT;
        loop {
            let view = self.status();
            if view.flow_id.as_deref() != Some(flow_id)
                || view.phase != OAuthPhase::Verifying
                || Instant::now() >= deadline
            {
                return Ok(view);
            }
            thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn cancel(&self, flow_id: Option<&str>) -> AntigravityOAuthView {
        let mut state = lock_state(&self.inner);
        let Some(flow) = state.current.as_mut() else {
            return AntigravityOAuthView::idle();
        };
        refresh_flow(flow);
        if flow_id.is_some_and(|requested| flow.view.flow_id.as_deref() != Some(requested)) {
            return flow.view.clone();
        }
        if flow.is_active() {
            stop_child(flow);
            flow.view.phase = OAuthPhase::Cancelled;
            flow.view.error_code = None;
            flow.view.message = Some("已取消 Antigravity 登录。".to_owned());
        }
        flow.view.clone()
    }

    pub fn open_authorization_url(&self, flow_id: &str) -> Result<(), OAuthOpenError> {
        let authorization_url = {
            let mut state = lock_state(&self.inner);
            let flow = state
                .current
                .as_mut()
                .filter(|flow| flow.view.flow_id.as_deref() == Some(flow_id))
                .ok_or(OAuthOpenError::FlowNotFound)?;
            refresh_flow(flow);
            if flow.view.phase != OAuthPhase::WaitingForCode {
                return Err(OAuthOpenError::UrlUnavailable);
            }
            let url = flow
                .view
                .authorization_url
                .as_deref()
                .ok_or(OAuthOpenError::UrlUnavailable)?;
            let parsed = validate_authorization_url(url).ok_or(OAuthOpenError::UrlUnavailable)?;
            if flow.expected_state.as_deref() != Some(parsed.expected_state.as_str()) {
                return Err(OAuthOpenError::UrlUnavailable);
            }
            url.to_owned()
        };

        launch_url(&authorization_url).map_err(|_| OAuthOpenError::LaunchFailed)
    }
}

impl Drop for AntigravityOAuthManager {
    fn drop(&mut self) {
        let mut state = lock_state(&self.inner);
        if let Some(flow) = state.current.as_mut() {
            stop_child(flow);
            if flow.is_active() {
                flow.view.phase = OAuthPhase::Cancelled;
                flow.view.message = Some("已结束 Antigravity 登录流程。".to_owned());
            }
        }
    }
}

struct ValidatedAuthorizationUrl {
    authorization_url: String,
    expected_state: String,
}

fn validate_authorization_url(value: &str) -> Option<ValidatedAuthorizationUrl> {
    let value = value.trim();
    if value.len() > MAX_URL_LENGTH || contains_whitespace_or_control(value) {
        return None;
    }
    let parsed = parse_https_url(value)?;
    if !parsed.host.eq_ignore_ascii_case("accounts.google.com")
        || !matches!(parsed.path, "/o/oauth2/auth" | "/o/oauth2/v2/auth")
    {
        return None;
    }
    let parameters = parse_query(parsed.query?)?;
    let response_type = unique_query_value(&parameters, "response_type")?;
    let state = unique_query_value(&parameters, "state")?;
    let redirect_uri = unique_query_value(&parameters, "redirect_uri")?;
    if response_type != "code"
        || state.is_empty()
        || state.len() > 512
        || contains_whitespace_or_control(state)
        || redirect_uri != GOOGLE_CALLBACK_URI
    {
        return None;
    }
    Some(ValidatedAuthorizationUrl {
        authorization_url: value.to_owned(),
        expected_state: state.to_owned(),
    })
}

fn validate_callback_input(raw_input: &str, expected_state: Option<&str>) -> Option<String> {
    let value = raw_input.trim();
    if value.is_empty() || value.len() > MAX_URL_LENGTH || contains_control(value) {
        return None;
    }

    if is_callback_code(value) {
        return Some(value.to_owned());
    }

    let parsed = parse_https_url(value)?;
    if !parsed.host.eq_ignore_ascii_case("antigravity.google") || parsed.path != "/oauth-callback" {
        return None;
    }
    let parameters = parse_query(parsed.query?)?;
    let state = unique_query_value(&parameters, "state")?;
    let code = unique_query_value(&parameters, "code")?;
    if state.is_empty()
        || code.is_empty()
        || expected_state.is_some_and(|expected| state != expected)
    {
        return None;
    }
    Some(value.to_owned())
}

struct ParsedHttpsUrl<'a> {
    host: &'a str,
    path: &'a str,
    query: Option<&'a str>,
}

/// Strictly parses the authority and path shape needed by the two OAuth URLs.
/// It intentionally does not normalize or re-encode the input string.
fn parse_https_url(value: &str) -> Option<ParsedHttpsUrl<'_>> {
    let rest = value.strip_prefix("https://")?;
    let authority_end = rest
        .find(|character| matches!(character, '/' | '?' | '#'))
        .unwrap_or(rest.len());
    let host = &rest[..authority_end];
    if host.is_empty()
        || host
            .chars()
            .any(|character| matches!(character, '@' | ':' | '\\'))
    {
        return None;
    }
    let suffix = &rest[authority_end..];
    if !suffix.starts_with('/') || suffix.contains('#') {
        return None;
    }
    let (path, query) = match suffix.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (suffix, None),
    };
    if path.is_empty() || path.contains('\\') {
        return None;
    }
    Some(ParsedHttpsUrl { host, path, query })
}

fn parse_query(query: &str) -> Option<Vec<(String, String)>> {
    if query.is_empty() {
        return Some(Vec::new());
    }
    query
        .split('&')
        .map(|part| {
            let (key, value) = part.split_once('=').unwrap_or((part, ""));
            Some((decode_form_component(key)?, decode_form_component(value)?))
        })
        .collect()
}

fn decode_form_component(value: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(value.len());
    let mut input = value.bytes();
    while let Some(byte) = input.next() {
        match byte {
            b'+' => bytes.push(b' '),
            b'%' => {
                let high = hex_value(input.next()?)?;
                let low = hex_value(input.next()?)?;
                bytes.push((high << 4) | low);
            }
            other => bytes.push(other),
        }
    }
    String::from_utf8(bytes).ok()
}

fn hex_value(value: u8) -> Option<u8> {
    match value {
        b'0'..=b'9' => Some(value - b'0'),
        b'a'..=b'f' => Some(value - b'a' + 10),
        b'A'..=b'F' => Some(value - b'A' + 10),
        _ => None,
    }
}

fn unique_query_value<'a>(parameters: &'a [(String, String)], key: &str) -> Option<&'a str> {
    let mut matches = parameters
        .iter()
        .filter(|(name, _)| name == key)
        .map(|(_, value)| value.as_str());
    let value = matches.next()?;
    matches.next().is_none().then_some(value)
}

fn is_callback_code(value: &str) -> bool {
    value.len() <= MAX_CALLBACK_CODE_LENGTH
        && !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._/~+-".contains(&byte))
}

fn contains_control(value: &str) -> bool {
    value.chars().any(char::is_control)
}

fn contains_whitespace_or_control(value: &str) -> bool {
    value
        .chars()
        .any(|character| character.is_whitespace() || character.is_control())
}

fn read_authorization_output(stdout: ChildStdout, state: Weak<Mutex<OAuthState>>, flow_id: String) {
    let mut reader = BufReader::new(stdout);
    loop {
        let line = match read_bounded_line(&mut reader, MAX_URL_LENGTH) {
            Ok(Some(line)) => line,
            Ok(None) | Err(_) => return,
        };
        let Ok(line) = String::from_utf8(line) else {
            continue;
        };
        let Some(parsed) = validate_authorization_url(line.trim()) else {
            continue;
        };
        let Some(state) = state.upgrade() else {
            return;
        };
        let mut state = lock_state(&state);
        let Some(flow) = state
            .current
            .as_mut()
            .filter(|flow| flow.view.flow_id.as_deref() == Some(flow_id.as_str()))
        else {
            return;
        };
        if flow.view.phase == OAuthPhase::Starting {
            flow.view.authorization_url = Some(parsed.authorization_url);
            flow.expected_state = Some(parsed.expected_state);
            flow.view.phase = OAuthPhase::WaitingForCode;
            flow.view.message = Some(WAITING_MESSAGE.to_owned());
        }
    }
}

/// Reads one bounded line. Oversized lines are discarded through their
/// newline, so untrusted process output cannot grow this buffer without limit.
fn read_bounded_line<R: BufRead>(reader: &mut R, maximum: usize) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let mut oversized = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return if line.is_empty() && !oversized {
                Ok(None)
            } else {
                Ok(Some(line))
            };
        }
        let newline = available.iter().position(|byte| *byte == b'\n');
        let consumed = newline.map_or(available.len(), |index| index + 1);
        let content_length = newline.map_or(consumed, |length| length);
        if !oversized {
            if line.len().saturating_add(content_length) <= maximum {
                line.extend_from_slice(&available[..content_length]);
            } else {
                oversized = true;
                line.clear();
            }
        }
        reader.consume(consumed);
        if newline.is_some() {
            return Ok(Some(line));
        }
    }
}

fn drain_stderr(mut stderr: ChildStderr) {
    let _ = io::copy(&mut stderr, &mut io::sink());
}

fn monitor_process(state: Weak<Mutex<OAuthState>>, flow_id: String) {
    loop {
        thread::sleep(PROCESS_POLL_INTERVAL);
        let Some(shared) = state.upgrade() else {
            return;
        };
        let mut state = lock_state(&shared);
        let Some(flow) = state
            .current
            .as_mut()
            .filter(|flow| flow.view.flow_id.as_deref() == Some(flow_id.as_str()))
        else {
            return;
        };
        refresh_flow(flow);
        if !flow.is_active() {
            return;
        }
    }
}

fn refresh_flow(flow: &mut OAuthFlow) {
    if !flow.is_active() {
        return;
    }
    if flow.started_at.elapsed() >= FLOW_TTL {
        fail_flow(
            flow,
            "timeout",
            "登录等待超时，请重新开始 Antigravity 登录。",
        );
        return;
    }
    let exit = flow.child.as_mut().map(Child::try_wait);
    match exit {
        Some(Ok(Some(status))) => finish_flow(flow, status),
        Some(Err(_)) => fail_flow(
            flow,
            "process_unavailable",
            "Antigravity 登录进程已停止，请重新开始登录。",
        ),
        _ => {}
    }
}

fn finish_flow(flow: &mut OAuthFlow, status: ExitStatus) {
    flow.child.take();
    flow.stdin.take();
    if status.success() {
        flow.view.phase = OAuthPhase::Succeeded;
        flow.view.error_code = None;
        flow.view.message = Some("已完成 Antigravity 官方账号登录".to_owned());
    } else {
        flow.view.phase = OAuthPhase::Failed;
        flow.view.error_code = Some("login_failed".to_owned());
        flow.view.message = Some("Antigravity 登录未完成，请重新开始登录。".to_owned());
    }
}

fn fail_flow(flow: &mut OAuthFlow, error_code: &str, message: &str) {
    stop_child(flow);
    flow.view.phase = OAuthPhase::Failed;
    flow.view.error_code = Some(error_code.to_owned());
    flow.view.message = Some(message.to_owned());
}

fn stop_child(flow: &mut OAuthFlow) {
    flow.stdin.take();
    if let Some(mut child) = flow.child.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn failed_view(flow_id: String, error_code: &str, message: &str) -> AntigravityOAuthView {
    AntigravityOAuthView {
        flow_id: Some(flow_id),
        phase: OAuthPhase::Failed,
        authorization_url: None,
        error_code: Some(error_code.to_owned()),
        message: Some(message.to_owned()),
    }
}

fn flow_from_view(view: AntigravityOAuthView, started_at: Instant) -> OAuthFlow {
    OAuthFlow {
        view,
        started_at,
        expected_state: None,
        child: None,
        stdin: None,
    }
}

fn fresh_flow_id() -> String {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let counter = NEXT_FLOW_ID.fetch_add(1, Ordering::Relaxed);
    format!("antigravity-{timestamp}-{counter}")
}

fn launch_url(url: &str) -> io::Result<()> {
    #[cfg(windows)]
    let mut command = {
        let windows = std::env::var_os("WINDIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("C:\\Windows"));
        let mut command = Command::new(windows.join("System32").join("rundll32.exe"));
        command.arg("url.dll,FileProtocolHandler").arg(url);
        command
    };
    #[cfg(target_os = "macos")]
    let mut command = Command::new("open");
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let mut command = Command::new("xdg-open");

    #[cfg(not(windows))]
    command.arg(url);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let _ = thread::Builder::new()
        .name("antigravity-oauth-browser-reaper".to_owned())
        .spawn(move || {
            let _ = child.wait();
        });
    Ok(())
}

fn lock_state(state: &Mutex<OAuthState>) -> std::sync::MutexGuard<'_, OAuthState> {
    state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::{validate_authorization_url, validate_callback_input};

    const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/auth?client_id=example&redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&response_type=code&state=state-123";

    #[test]
    fn accepts_google_authorization_url_and_captures_state() {
        let parsed = validate_authorization_url(AUTH_URL).expect("valid authorization URL");
        assert_eq!(parsed.expected_state, "state-123");
        assert_eq!(parsed.authorization_url, AUTH_URL);
    }

    #[test]
    fn rejects_non_google_or_incomplete_authorization_urls() {
        assert!(validate_authorization_url(
            "http://accounts.google.com/o/oauth2/auth?redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&response_type=code&state=x"
        )
        .is_none());
        assert!(validate_authorization_url(
            "https://evil.example/o/oauth2/auth?redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&response_type=code&state=x"
        )
        .is_none());
        assert!(validate_authorization_url(
            "https://accounts.google.com/o/oauth2/auth?redirect_uri=https%3A%2F%2Fantigravity.google%2Foauth-callback&response_type=token&state=x"
        )
        .is_none());
    }

    #[test]
    fn accepts_raw_callback_code_with_google_code_characters() {
        assert_eq!(
            validate_callback_input("  4/0Aabc_def-ghi+xyz~  ", Some("state-123")),
            Some("4/0Aabc_def-ghi+xyz~".to_owned())
        );
    }

    #[test]
    fn accepts_full_callback_url_and_preserves_the_trimmed_url() {
        let callback =
            "https://antigravity.google/oauth-callback?state=state-123&code=4%2F0Aabc_def";
        assert_eq!(
            validate_callback_input(callback, Some("state-123")),
            Some(callback.to_owned())
        );
    }

    #[test]
    fn rejects_callback_state_mismatch() {
        assert!(
            validate_callback_input(
                "https://antigravity.google/oauth-callback?state=wrong&code=abc",
                Some("state-123")
            )
            .is_none()
        );
    }

    #[test]
    fn rejects_control_character_in_callback_input() {
        assert!(validate_callback_input("code\n-injected", Some("state-123")).is_none());
        assert!(validate_callback_input("code\u{0000}", Some("state-123")).is_none());
    }
}
