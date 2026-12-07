//! The Lab's own MCP client. It starts or reaches the MCP servers the user
//! saved and allowed, only when an Agent asks for one, and passes tool calls
//! through, so that no Agent session has to load every server itself.
//!
//! A server is started on its first use for a workspace, kept while it is
//! used and closed after it has been idle. Only the standard request/response
//! part of the protocol is spoken: `initialize`, `tools/list`, `tools/call`.
//! Remote sign-in is initiated by the user in the resource library; requests
//! consume its private grant and refresh it when due.
//! Private values of a definition never appear in an error or a result.
//!
//! Mechanism references: the lazy start and idle close of Magpie's hub
//! (`internal/library/mcp_hub.go`, MIT) and Hermes' lazy servers
//! (`tools/mcp_tool_discovery.py`, MIT). This is an independent implementation.

use std::{
    collections::BTreeMap,
    ffi::OsString,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, mpsc::RecvTimeoutError},
    time::{Duration, Instant},
};

use prismlab_runtime::process::{
    ManagedProcess, ProcessLimits, ProcessSpec, Stream, TransportEvent,
};
use serde_json::{Value, json};
use ureq::{Agent, http::Request};

use crate::agent_config::resources::{McpLaunch, McpTransport};

#[path = "mcp_client_resolver.rs"]
mod resolver;

pub(crate) use resolver::{is_private_answer, no_proxy_agent_with_policy};

/// A server unused for this long is closed; its next use starts it again.
pub const MCP_IDLE: Duration = Duration::from_secs(10 * 60);
/// How long starting a server may take in all. A first `npx` or `uvx` run
/// downloads the package.
const START_LIMIT: Duration = Duration::from_secs(180);
const LIST_LIMIT: Duration = Duration::from_secs(30);
/// Largest protocol frame or HTTP body read from a server.
const FRAME_MAX: usize = 4 * 1024 * 1024;
const STDERR_TAIL: usize = 2 * 1024;
const PROTOCOL: &str = "2025-03-26";
const HIDDEN: &str = "[已隐藏]";

/// Why a server could not be used. The text is safe to show to an Agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpFailure {
    /// Still starting: ask again shortly.
    Starting,
    /// Could not be started or reached, or it ended.
    Unavailable(String),
    /// No answer within the time given to this call. The outcome is unknown.
    Timeout,
    /// The server answered with a protocol error.
    Rejected(String),
}

impl std::fmt::Display for McpFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Starting => {
                f.write_str("工具服务正在启动（首次启动可能需要下载程序包），请稍后再调用一次。")
            }
            Self::Unavailable(reason) => write!(f, "工具服务无法使用：{reason}"),
            Self::Timeout => f.write_str("工具服务在限定时间内没有返回，这次调用的结果未知。"),
            Self::Rejected(reason) => write!(f, "工具服务拒绝了请求：{reason}"),
        }
    }
}

/// One tool of a server, as its `tools/list` describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct McpTool {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// The text of a tool result, and whether the server marked it as an error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpOutcome {
    pub text: String,
    pub is_error: bool,
}

enum Link {
    Stdio {
        process: Box<ManagedProcess>,
        stderr: Vec<u8>,
        /// Lines on stdout that were not protocol frames: a banner, or an
        /// error printed to the wrong stream.
        stray: usize,
    },
    Http {
        agent: Agent,
        url: String,
        headers: BTreeMap<String, String>,
        session: Option<String>,
        oauth: Option<crate::agent_config::resources::oauth::OAuthTokenSource>,
    },
}

struct Connection {
    link: Link,
    next_id: u64,
    secrets: Vec<String>,
    tools: Vec<McpTool>,
}

enum State {
    Starting,
    Ready(Box<Connection>),
    Failed(String),
}

struct Slot {
    version: u64,
    oauth_enabled: bool,
    allow_private_network: bool,
    state: Mutex<(State, Instant)>,
    changed: Condvar,
}

/// The servers in use, by saved definition and workspace.
#[derive(Default)]
pub struct McpHub {
    slots: Mutex<BTreeMap<String, Arc<Slot>>>,
}

impl std::fmt::Debug for McpHub {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("McpHub(<redacted>)")
    }
}

fn hide_secrets(text: &str, secrets: &[String]) -> String {
    let mut text = text.to_owned();
    for secret in secrets {
        if !secret.is_empty() {
            text = text.replace(secret.as_str(), HIDDEN);
        }
    }
    text
}

fn redact(text: &str, secrets: &[String]) -> String {
    // Control characters of a native error stream are not shown.
    let text = hide_secrets(text, secrets);
    text.chars()
        .filter(|character| !character.is_control() || matches!(character, '\n' | '\t'))
        .collect()
}

fn private_safe(value: &Value, secrets: &[String]) -> Value {
    match value {
        Value::String(text) => Value::String(hide_secrets(text, secrets)),
        Value::Array(values) => Value::Array(
            values
                .iter()
                .map(|value| private_safe(value, secrets))
                .collect(),
        ),
        Value::Object(values) => {
            let mut result = serde_json::Map::new();
            for (index, (key, value)) in values.iter().enumerate() {
                let key = if hide_secrets(key, secrets) == *key {
                    key.clone()
                } else {
                    let mut suffix = 1_usize;
                    let mut hidden = format!("[已隐藏字段 {}]", index + 1);
                    while values.contains_key(&hidden) || result.contains_key(&hidden) {
                        hidden = format!("[已隐藏字段 {}-{suffix}]", index + 1);
                        suffix += 1;
                    }
                    hidden
                };
                result.insert(key, private_safe(value, secrets));
            }
            Value::Object(result)
        }
        _ => value.clone(),
    }
}

/// The executable and leading arguments for `command`. A managed process
/// needs a native executable; `npx` installed as a script wrapper is run as
/// `node npx-cli.js`, which is what the wrapper does.
fn resolve_program(command: &str) -> Result<(PathBuf, Vec<OsString>), String> {
    let direct = Path::new(command);
    let found = if direct.is_absolute() {
        direct.is_file().then(|| direct.to_path_buf())
    } else if command.contains(['/', '\\']) {
        None
    } else {
        let extensions: &[&str] = if cfg!(windows) {
            &[".exe", ".cmd", ".bat", ""]
        } else {
            &[""]
        };
        std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths)
                .filter(|directory| directory.is_absolute())
                .find_map(|directory| {
                    extensions
                        .iter()
                        .map(|extension| directory.join(format!("{command}{extension}")))
                        .find(|candidate| candidate.is_file())
                })
        })
    };
    let Some(found) = found else {
        let needs = match command {
            "npx" | "npm" | "node" | "pnpm" | "bunx" | "bun" => {
                "它随 Node.js（或对应的包管理器）安装。"
            }
            "uvx" | "uv" => "它随 uv 安装。",
            _ => "",
        };
        return Err(format!(
            "没有找到程序 {command}。{needs}请先安装，并确认它在 PATH 中。"
        ));
    };
    if !cfg!(windows)
        || found
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
    {
        return Ok((found, Vec::new()));
    }
    let stem = found
        .file_stem()
        .map(|stem| stem.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let directory = found.parent().unwrap_or(Path::new(""));
    let node = directory.join("node.exe");
    let script = directory
        .join("node_modules")
        .join("npm")
        .join("bin")
        .join(format!("{stem}-cli.js"));
    if matches!(stem.as_str(), "npx" | "npm") && node.is_file() && script.is_file() {
        return Ok((node, vec![script.into_os_string()]));
    }
    // A globally installed npm package: its command shim names the script
    // Node runs. Starting Node on that script needs no command interpreter.
    if let Some(script) = shim_script(&found) {
        let node = node.is_file().then_some(node).or_else(|| {
            std::env::var_os("PATH").and_then(|paths| {
                std::env::split_paths(&paths)
                    .filter(|directory| directory.is_absolute())
                    .map(|directory| directory.join("node.exe"))
                    .find(|candidate| candidate.is_file())
            })
        });
        if let Some(node) = node {
            return Ok((node, vec![script.into_os_string()]));
        }
    }
    Err(format!(
        "{command} 在本机是脚本包装，不能直接作为工具服务启动。请改用 npx、uvx 或可执行文件。"
    ))
}

/// The JavaScript file an npm command shim runs: the first `"%dp0%\…js"`
/// it names, when that file exists beneath the shim's own folder.
fn shim_script(shim: &Path) -> Option<PathBuf> {
    let text = std::fs::read(shim)
        .ok()
        .filter(|text| text.len() <= 16 * 1024)?;
    let text = String::from_utf8_lossy(&text);
    const START: &str = "\"%dp0%\\";
    text.match_indices(START).find_map(|(at, _)| {
        let rest = &text[at + START.len()..];
        let relative = &rest[..rest.find('"')?];
        let script = shim.parent()?.join(relative);
        let known = script
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| matches!(extension, "js" | "mjs" | "cjs"));
        (known && !relative.contains("..") && script.is_file()).then_some(script)
    })
}

/// Baseline non-secret host environment variables forwarded to stdio MCP
/// servers so OS tools, runtimes, and configured HTTP proxies keep working
/// without exposing arbitrary host credentials (`*_API_KEY`, `*_TOKEN`, etc.).
fn is_safe_mcp_host_env(name: &str) -> bool {
    matches!(
        name.to_ascii_uppercase().as_str(),
        "PATH"
            | "PATHEXT"
            | "SYSTEMROOT"
            | "SYSTEMDRIVE"
            | "WINDIR"
            | "COMSPEC"
            | "TEMP"
            | "TMP"
            | "TMPDIR"
            | "USERPROFILE"
            | "HOMEDRIVE"
            | "HOMEPATH"
            | "HOME"
            | "APPDATA"
            | "LOCALAPPDATA"
            | "PROGRAMDATA"
            | "PROGRAMFILES"
            | "PROGRAMFILES(X86)"
            | "COMMONPROGRAMFILES"
            | "NUMBER_OF_PROCESSORS"
            | "PROCESSOR_ARCHITECTURE"
            | "OS"
            | "LANG"
            | "LC_ALL"
            | "LC_CTYPE"
            | "TERM"
            | "TZ"
            | "HTTP_PROXY"
            | "HTTPS_PROXY"
            | "NO_PROXY"
            | "ALL_PROXY"
            | "SSL_CERT_FILE"
            | "SSL_CERT_DIR"
            | "NODE_EXTRA_CA_CERTS"
            | "XDG_CONFIG_HOME"
            | "XDG_CACHE_HOME"
            | "XDG_DATA_HOME"
            | "UV_CACHE_DIR"
            | "NPM_CONFIG_CACHE"
            | "PNPM_HOME"
            | "CARGO_HOME"
            | "RUSTUP_HOME"
            | "VIRTUAL_ENV"
    )
}

impl Connection {
    fn open(launch: &McpLaunch, workspace: &Path) -> Result<Self, McpFailure> {
        let secrets = launch.secrets();
        let link = match launch.transport {
            McpTransport::Stdio => {
                let command = launch.command.as_deref().unwrap_or_default();
                let (program, leading) =
                    resolve_program(command).map_err(McpFailure::Unavailable)?;
                let mut spec = ProcessSpec::new(program, workspace).clear_environment();
                for (name, value) in std::env::vars_os() {
                    if name.to_str().is_some_and(is_safe_mcp_host_env) {
                        spec = spec.env(name, value);
                    }
                }
                for argument in leading {
                    spec = spec.arg(argument);
                }
                for argument in &launch.args {
                    spec = spec.arg(argument);
                }
                for (name, value) in &launch.env {
                    spec = spec.env(name, value);
                }
                let process = ManagedProcess::spawn(
                    spec,
                    ProcessLimits {
                        max_frame_bytes: FRAME_MAX,
                        ..ProcessLimits::default()
                    },
                )
                .map_err(|error| McpFailure::Unavailable(error.to_string()))?;
                Link::Stdio {
                    process: Box::new(process),
                    stderr: Vec::new(),
                    stray: 0,
                }
            }
            McpTransport::Http => {
                let url = launch.url.clone().unwrap_or_default();
                Link::Http {
                    agent: resolver::agent(&url, launch.allow_private_network),
                    url,
                    headers: launch.headers.clone(),
                    session: None,
                    oauth: launch.oauth.clone(),
                }
            }
        };
        let mut connection = Self {
            link,
            next_id: 1,
            secrets,
            tools: Vec::new(),
        };
        let deadline = Instant::now() + START_LIMIT;
        connection.request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL,
                "capabilities": {},
                "clientInfo": {"name": "prismlab", "version": env!("CARGO_PKG_VERSION")},
            }),
            deadline,
        )?;
        connection.notify("notifications/initialized")?;
        let mut cursor: Option<String> = None;
        let deadline = Instant::now() + LIST_LIMIT;
        loop {
            let page = connection.request(
                "tools/list",
                cursor
                    .as_ref()
                    .map_or_else(|| json!({}), |cursor| json!({"cursor": cursor})),
                deadline,
            )?;
            for tool in page["tools"].as_array().into_iter().flatten() {
                if let Some(name) = tool["name"].as_str() {
                    let schema = tool
                        .get("inputSchema")
                        .cloned()
                        .unwrap_or_else(|| json!({"type":"object"}));
                    if redact(name, &connection.secrets) != name
                        || private_safe(&schema, &connection.secrets) != schema
                    {
                        return Err(McpFailure::Unavailable("工具服务的名称或参数定义包含私有配置值，无法向Agent提供；请修正服务定义后重新连接。".into()));
                    }
                    connection.tools.push(McpTool {
                        name: name.into(),
                        description: redact(
                            tool["description"].as_str().unwrap_or(""),
                            &connection.secrets,
                        ),
                        input_schema: schema,
                    });
                }
            }
            cursor = page["nextCursor"].as_str().map(str::to_owned);
            if cursor.is_none() || connection.tools.len() > 2000 {
                break;
            }
        }
        Ok(connection)
    }

    fn unavailable(&self, reason: &str) -> McpFailure {
        let detail = match &self.link {
            Link::Stdio { stderr, .. } if !stderr.is_empty() => {
                format!("{reason}\n{}", String::from_utf8_lossy(stderr).trim())
            }
            _ => reason.to_owned(),
        };
        McpFailure::Unavailable(redact(&detail, &self.secrets))
    }

    /// The server's process ended. What it still had to say on stderr is
    /// collected for a moment, so the reason does not get lost to the order
    /// in which the two streams close.
    fn ended(&mut self) -> McpFailure {
        let mut reason = "工具服务的进程已经结束".to_owned();
        if let Link::Stdio {
            process,
            stderr,
            stray,
        } = &mut self.link
        {
            let deadline = Instant::now() + Duration::from_millis(400);
            while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                match process.recv_timeout(left.min(Duration::from_millis(50))) {
                    Ok(TransportEvent::Stderr(bytes)) => {
                        stderr.extend_from_slice(&bytes);
                        if stderr.len() > STDERR_TAIL {
                            let cut = stderr.len() - STDERR_TAIL;
                            stderr.drain(..cut);
                        }
                    }
                    Ok(TransportEvent::FrameError(_)) => *stray += 1,
                    Ok(TransportEvent::StreamClosed(Stream::Stderr))
                    | Err(RecvTimeoutError::Disconnected) => break,
                    Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                }
            }
            if let Ok(Some(exit)) = process.try_wait()
                && let Some(code) = exit.code
            {
                reason.push_str(&format!("（退出码 {code}）"));
            }
            reason.push('。');
            if stderr.is_empty() {
                reason.push_str(if *stray > 0 {
                    "它没有留下错误输出，但在标准输出里写了不属于协议的内容，可能把报错打印到了那里；可在终端里直接运行这条启动命令查看。"
                } else {
                    "它没有留下任何输出；可在终端里直接运行这条启动命令查看原因。"
                });
            }
        } else {
            reason.push('。');
        }
        self.unavailable(&reason)
    }

    fn notify(&mut self, method: &str) -> Result<(), McpFailure> {
        let frame = json!({"jsonrpc": "2.0", "method": method});
        match &mut self.link {
            Link::Stdio { process, .. } => process
                .send_json(&frame)
                .map(|_| ())
                .map_err(|error| McpFailure::Unavailable(error.to_string())),
            Link::Http { .. } => self
                .post(&frame, Instant::now() + LIST_LIMIT, None)
                .map(|_| ()),
        }
    }

    /// One request and its answer. Other frames are passed over; a request
    /// from the server other than `ping` is declined.
    fn request(
        &mut self,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, McpFailure> {
        let id = self.next_id;
        self.next_id += 1;
        let frame = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let answer = match &mut self.link {
            Link::Http { .. } => self.post(&frame, deadline, Some(id))?,
            Link::Stdio { .. } => self.exchange(&frame, id, deadline)?,
        };
        if let Some(error) = answer.get("error").filter(|error| !error.is_null()) {
            let message = error["message"].as_str().unwrap_or("协议错误");
            return Err(McpFailure::Rejected(redact(message, &self.secrets)));
        }
        Ok(answer.get("result").cloned().unwrap_or(Value::Null))
    }

    fn exchange(&mut self, frame: &Value, id: u64, deadline: Instant) -> Result<Value, McpFailure> {
        let Link::Stdio { process, .. } = &mut self.link else {
            return Err(McpFailure::Unavailable("连接方式不符".into()));
        };
        if let Err(error) = process.send_json(frame) {
            return Err(self.unavailable(&error.to_string()));
        }
        loop {
            let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                return Err(McpFailure::Timeout);
            };
            let Link::Stdio {
                process,
                stderr,
                stray,
            } = &mut self.link
            else {
                return Err(McpFailure::Unavailable("连接方式不符".into()));
            };
            match process.recv_timeout(left.min(Duration::from_millis(250))) {
                Ok(TransportEvent::Stdout(answer)) => {
                    if answer["id"] == id
                        && (answer.get("result").is_some() || answer.get("error").is_some())
                    {
                        return Ok(answer);
                    }
                    if let (Some(request), Some(method)) =
                        (answer.get("id"), answer["method"].as_str())
                    {
                        let reply = if method == "ping" {
                            json!({"jsonrpc": "2.0", "id": request, "result": {}})
                        } else {
                            json!({"jsonrpc": "2.0", "id": request, "error": {"code": -32601, "message": "Not supported by this client"}})
                        };
                        let _ = process.send_json(&reply);
                    }
                }
                Ok(TransportEvent::Stderr(bytes)) => {
                    stderr.extend_from_slice(&bytes);
                    if stderr.len() > STDERR_TAIL {
                        let cut = stderr.len() - STDERR_TAIL;
                        stderr.drain(..cut);
                    }
                }
                Ok(TransportEvent::StreamClosed(Stream::Stdout))
                | Err(RecvTimeoutError::Disconnected) => {
                    return Err(self.ended());
                }
                Ok(TransportEvent::FrameError(_)) => *stray += 1,
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {
                    if matches!(process.try_wait(), Ok(Some(_))) {
                        return Err(self.ended());
                    }
                }
            }
        }
    }

    /// One HTTP exchange. The answer is a JSON body or an event stream that
    /// carries it; `expect` is the request identifier to wait for, `None` for
    /// a notification.
    fn post(
        &mut self,
        frame: &Value,
        deadline: Instant,
        expect: Option<u64>,
    ) -> Result<Value, McpFailure> {
        let Link::Http {
            agent,
            url,
            headers,
            session,
            oauth,
        } = &mut self.link
        else {
            return Err(McpFailure::Unavailable("连接方式不符".into()));
        };
        if deadline <= Instant::now() {
            return Err(McpFailure::Timeout);
        }
        let oauth_token = oauth
            .as_ref()
            .map(|source| source.access_token(deadline))
            .transpose()
            .map_err(|error| McpFailure::Unavailable(error.to_string()))?;
        if let Some(token) = &oauth_token {
            for secret in &token.redactions {
                if !self.secrets.contains(secret) {
                    self.secrets.push(secret.clone());
                }
            }
        }
        let Some(budget) = deadline.checked_duration_since(Instant::now()) else {
            return Err(McpFailure::Timeout);
        };
        let mut request = Request::builder()
            .method("POST")
            .uri(url.as_str())
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("accept-encoding", "identity")
            .header("mcp-protocol-version", PROTOCOL);
        if let Some(session) = session.as_deref() {
            request = request.header("mcp-session-id", session);
        }
        let body = serde_json::to_vec(frame)
            .map_err(|_| McpFailure::Unavailable("请求无法编码".into()))?;
        let mut request = request
            .body(body)
            .map_err(|_| McpFailure::Unavailable("地址或请求头不合法".into()))?;
        for (name, value) in headers.iter() {
            let (Ok(name), Ok(mut value)) = (
                ureq::http::HeaderName::from_bytes(name.as_bytes()),
                ureq::http::HeaderValue::from_str(value),
            ) else {
                return Err(McpFailure::Unavailable("请求头不合法".into()));
            };
            value.set_sensitive(true);
            request.headers_mut().insert(name, value);
        }
        if let Some(token) = &oauth_token {
            let mut value = ureq::http::HeaderValue::from_str(&format!("Bearer {}", token.token))
                .map_err(|_| {
                McpFailure::Unavailable("MCP授权令牌无法作为请求头使用，请重新授权。".into())
            })?;
            value.set_sensitive(true);
            request
                .headers_mut()
                .insert(ureq::http::header::AUTHORIZATION, value);
        }
        let request = agent
            .configure_request(request)
            .timeout_global(Some(budget))
            .build();
        let mut response = agent.run(request).map_err(resolver::request_failure)?;
        let status = response.status().as_u16();
        if let Some(value) = response
            .headers()
            .get("mcp-session-id")
            .and_then(|value| value.to_str().ok())
        {
            *session = Some(value.to_owned());
        }
        match status {
            200..=299 => {}
            401 | 403 => {
                if status == 401
                    && let (Some(source), Some(token)) = (oauth.as_ref(), oauth_token.as_ref())
                {
                    source
                        .rejected(token)
                        .map_err(|error| McpFailure::Unavailable(error.to_string()))?;
                }
                return Err(McpFailure::Unavailable(
                    if oauth.is_some() {
                        "工具服务没有接受当前授权。可重新连接以刷新到期授权；scope不足或登录已撤销时，请在资源库重新网页登录。"
                    } else {
                        "工具服务要求认证。请在资源库为它配置固定密钥或由你发起网页登录。"
                    }.into(),
                ));
            }
            _ => {
                return Err(McpFailure::Unavailable(format!(
                    "工具服务返回 HTTP {status}。"
                )));
            }
        }
        let Some(expect) = expect else {
            return Ok(Value::Null);
        };
        let stream = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.to_ascii_lowercase().starts_with("text/event-stream"));
        let mut bytes = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(FRAME_MAX as u64)
            .read_to_end(&mut bytes)
            .map_err(|error| {
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) {
                    McpFailure::Timeout
                } else {
                    McpFailure::Unavailable("读取工具服务的响应时中断。".into())
                }
            })?;
        let text = String::from_utf8_lossy(&bytes);
        let answers: Vec<Value> = if stream {
            // Each event's `data:` lines hold one JSON message.
            text.replace("\r\n", "\n")
                .split("\n\n")
                .filter_map(|event| {
                    let data = event
                        .lines()
                        .filter_map(|line| line.strip_prefix("data:"))
                        .map(str::trim_start)
                        .collect::<Vec<_>>()
                        .join("\n");
                    serde_json::from_str(&data).ok()
                })
                .collect()
        } else {
            serde_json::from_str(&text).ok().into_iter().collect()
        };
        answers
            .into_iter()
            .find(|answer| answer["id"] == expect)
            .ok_or_else(|| McpFailure::Unavailable("工具服务没有返回这次请求的结果。".into()))
    }
}

/// The text content of a tool result. Other content kinds are named, not
/// carried: an Agent reads text.
fn outcome(result: &Value, secrets: &[String]) -> McpOutcome {
    let mut parts = Vec::new();
    for item in result["content"].as_array().into_iter().flatten() {
        match item["type"].as_str() {
            Some("text") => parts.push(item["text"].as_str().unwrap_or("").to_owned()),
            Some(kind) => parts.push(format!("[{kind} 内容未传递]")),
            None => {}
        }
    }
    if parts.is_empty()
        && let Some(structured) = result
            .get("structuredContent")
            .filter(|value| !value.is_null())
    {
        parts.push(private_safe(structured, secrets).to_string());
    }
    McpOutcome {
        text: redact(&parts.join("\n"), secrets),
        is_error: result["isError"] == true,
    }
}

impl McpHub {
    fn key(launch: &McpLaunch, workspace: &Path) -> String {
        format!("{}\n{}", launch.resource_id, workspace.display())
    }

    /// Closes servers that were not used for `idle`.
    pub fn sweep(&self, idle: Duration) {
        let Ok(mut slots) = self.slots.lock() else {
            return;
        };
        // A server in the middle of a call holds its state: it is in use.
        slots.retain(|_, slot| match slot.state.try_lock() {
            Ok(state) => matches!(state.0, State::Starting) || state.1.elapsed() < idle,
            Err(_) => true,
        });
    }

    /// Closes every server. Their processes end with their owners.
    pub fn close(&self) {
        if let Ok(mut slots) = self.slots.lock() {
            slots.clear();
        }
    }

    /// A user logged out or changed authorization. All workspaces start a
    /// fresh session on next use; no cached connection bypasses that change.
    pub fn forget_resource(&self, id: &str) {
        if let Ok(mut slots) = self.slots.lock() {
            slots.retain(|key, _| !key.starts_with(&format!("{id}\n")));
        }
    }

    /// The slot of `launch` for `workspace`, starting the server in the
    /// background when there is none or its definition changed.
    fn slot(&self, launch: &McpLaunch, workspace: &Path) -> Result<Arc<Slot>, McpFailure> {
        self.sweep(MCP_IDLE);
        let key = Self::key(launch, workspace);
        let mut slots = self
            .slots
            .lock()
            .map_err(|_| McpFailure::Unavailable("工具服务状态不可用。".into()))?;
        if let Some(slot) = slots.get(&key) {
            let failed = slot
                .state
                .try_lock()
                .is_ok_and(|state| matches!(state.0, State::Failed(_)));
            if slot.version == launch.version
                && slot.oauth_enabled == launch.oauth.is_some()
                && slot.allow_private_network == launch.allow_private_network
                && !failed
            {
                return Ok(slot.clone());
            }
            slots.remove(&key);
        }
        let slot = Arc::new(Slot {
            version: launch.version,
            oauth_enabled: launch.oauth.is_some(),
            allow_private_network: launch.allow_private_network,
            state: Mutex::new((State::Starting, Instant::now())),
            changed: Condvar::new(),
        });
        slots.insert(key, slot.clone());
        let (started, launch, workspace) = (slot.clone(), launch.clone(), workspace.to_path_buf());
        let spawned = std::thread::Builder::new()
            .name("prismlab-mcp-start".into())
            .spawn(move || {
                let next = match Connection::open(&launch, &workspace) {
                    Ok(connection) => State::Ready(Box::new(connection)),
                    // Kept without the wording `McpFailure` adds when shown,
                    // which a later caller gets again.
                    Err(McpFailure::Unavailable(reason)) => State::Failed(reason),
                    Err(failure) => State::Failed(failure.to_string()),
                };
                if let Ok(mut state) = started.state.lock() {
                    *state = (next, Instant::now());
                }
                started.changed.notify_all();
            });
        if spawned.is_err() {
            return Err(McpFailure::Unavailable(
                "无法启动工具服务的启动线程。".into(),
            ));
        }
        Ok(slot)
    }

    /// Runs `work` on the ready connection, waiting up to `wait` for a server
    /// that is still starting.
    fn with<T>(
        &self,
        launch: &McpLaunch,
        workspace: &Path,
        wait: Duration,
        work: impl FnOnce(&mut Connection) -> Result<T, McpFailure>,
    ) -> Result<T, McpFailure> {
        let slot = self.slot(launch, workspace)?;
        let deadline = Instant::now() + wait;
        let mut state = slot
            .state
            .lock()
            .map_err(|_| McpFailure::Unavailable("工具服务状态不可用。".into()))?;
        loop {
            match &mut state.0 {
                State::Ready(connection) => {
                    let result = work(connection);
                    // A connection that failed is not reused.
                    if let Err(McpFailure::Unavailable(reason)) = &result {
                        state.0 = State::Failed(reason.clone());
                    }
                    state.1 = Instant::now();
                    return result;
                }
                State::Failed(reason) => return Err(McpFailure::Unavailable(reason.clone())),
                State::Starting => {
                    let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                        return Err(McpFailure::Starting);
                    };
                    state = slot
                        .changed
                        .wait_timeout(state, left)
                        .map_err(|_| McpFailure::Unavailable("工具服务状态不可用。".into()))?
                        .0;
                }
            }
        }
    }

    /// The tools of the server, starting it when needed.
    pub fn tools(
        &self,
        launch: &McpLaunch,
        workspace: &Path,
        wait: Duration,
    ) -> Result<Vec<McpTool>, McpFailure> {
        self.with(launch, workspace, wait, |connection| {
            Ok(connection.tools.clone())
        })
    }

    /// Calls one tool. `wait` bounds both a start still in progress and the
    /// call itself.
    pub fn call(
        &self,
        launch: &McpLaunch,
        workspace: &Path,
        tool: &str,
        arguments: Value,
        wait: Duration,
    ) -> Result<McpOutcome, McpFailure> {
        let deadline = Instant::now() + wait;
        self.with(launch, workspace, wait, |connection| {
            if !connection.tools.iter().any(|known| known.name == tool) {
                return Err(McpFailure::Rejected(format!(
                    "这个工具服务没有名为 {tool} 的工具。"
                )));
            }
            let result = connection.request(
                "tools/call",
                json!({"name": tool, "arguments": arguments}),
                deadline,
            )?;
            Ok(outcome(&result, &connection.secrets))
        })
    }
}
