//! Multi-conversation shared Human/Agent Chromium session manager (`BrowserHub`).
//!
//! Each `(project_id, conversation_id)` owns at most one isolated headless
//! Chromium process and exposes a unified operation surface shared by both the
//! authenticated PrismLab Web UI routes and all 12 `lab_browser_*` agent tools.

use std::{
    collections::{HashMap, VecDeque},
    fmt, fs,
    io::Write as _,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::http::StatusCode;
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    sync::{Mutex as AsyncMutex, RwLock, broadcast, watch},
    task::JoinHandle,
    time::{sleep, timeout},
};

use super::{
    action_ledger::{BrowserActionLedgerEntry, BrowserActionLedgerStore},
    ax::{AxElement, AxRefError, AxRefTarget, DEFAULT_MAX_ELEMENTS, prune_ax_tree, resolve_ref},
    cdp::{CdpClient, CdpError, CdpEvent, DEFAULT_CDP_TIMEOUT},
    discovery::{BrowserExecutable, detect_browsers, resolve_browser},
    network::NetworkBroker,
    policy::{
        NetworkPolicy, PolicyError, redact_text_for_activity, redact_url_for_log, truncate_chars,
        validate_navigation_url,
    },
    process::{ManagedBrowser, ProcessError},
};

const MAX_CONSOLE_ENTRIES: usize = 200;
const MAX_NETWORK_ENTRIES: usize = 200;
const MAX_EVAL_OUTPUT_BYTES: usize = 32 * 1024;
const EVAL_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_WAIT_TIMEOUT_MS: u64 = 10_000;
const MAX_WAIT_TIMEOUT_MS: u64 = 30_000;
const WAIT_POLL_INTERVAL: Duration = Duration::from_millis(200);
const NAVIGATION_SETTLE_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_FULL_PAGE_HEIGHT: f64 = 16_384.0;
const SCREENCAST_QUALITY: u8 = 72;
const UI_EVENT_BROADCAST_CAPACITY: usize = 128;

#[derive(Debug, Clone)]
pub(crate) enum BrowserError {
    InvalidRequest(String),
    PolicyDenied(String),
    HumanHasControl,
    NoBrowserInstalled,
    NotRunning,
    TabNotFound(String),
    StaleRef(String),
    ElementNotFound(String),
    Timeout(String),
    Cdp(String),
    Process(String),
    Storage(String),
}

impl BrowserError {
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::InvalidRequest(_) => "invalid_request",
            Self::PolicyDenied(_) => "browser_policy_denied",
            Self::HumanHasControl => "human_has_control",
            Self::NoBrowserInstalled => "browser_not_found",
            Self::NotRunning => "browser_not_running",
            Self::TabNotFound(_) => "tab_not_found",
            Self::StaleRef(_) => "stale_ref",
            Self::ElementNotFound(_) => "element_not_found",
            Self::Timeout(_) => "browser_timeout",
            Self::Cdp(_) => "cdp_error",
            Self::Process(_) => "browser_launch_failed",
            Self::Storage(_) => "storage_error",
        }
    }

    pub(crate) fn status_code(&self) -> StatusCode {
        match self {
            Self::InvalidRequest(_) => StatusCode::BAD_REQUEST,
            Self::PolicyDenied(_) => StatusCode::FORBIDDEN,
            Self::HumanHasControl | Self::NotRunning | Self::StaleRef(_) => StatusCode::CONFLICT,
            Self::NoBrowserInstalled | Self::Process(_) => StatusCode::SERVICE_UNAVAILABLE,
            Self::TabNotFound(_) | Self::ElementNotFound(_) => StatusCode::NOT_FOUND,
            Self::Timeout(_) => StatusCode::GATEWAY_TIMEOUT,
            Self::Cdp(_) => StatusCode::BAD_GATEWAY,
            Self::Storage(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl fmt::Display for BrowserError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRequest(msg)
            | Self::PolicyDenied(msg)
            | Self::TabNotFound(msg)
            | Self::StaleRef(msg)
            | Self::ElementNotFound(msg)
            | Self::Timeout(msg)
            | Self::Cdp(msg)
            | Self::Process(msg)
            | Self::Storage(msg) => f.write_str(msg),
            Self::HumanHasControl => f.write_str(
                "Human user currently holds browser takeover control (human_has_control). Wait until the user switches back to shared mode before mutating the page.",
            ),
            Self::NoBrowserInstalled => f.write_str(
                "No supported local Chromium/Edge/Brave browser installation was found.",
            ),
            Self::NotRunning => {
                f.write_str("Browser session is not running. Open a URL first to start it.")
            }
        }
    }
}

impl std::error::Error for BrowserError {}

impl From<PolicyError> for BrowserError {
    fn from(value: PolicyError) -> Self {
        Self::PolicyDenied(value.to_string())
    }
}

impl From<ProcessError> for BrowserError {
    fn from(value: ProcessError) -> Self {
        Self::Process(value.to_string())
    }
}

impl From<CdpError> for BrowserError {
    fn from(value: CdpError) -> Self {
        match value {
            CdpError::Timeout { method, timeout_ms } => Self::Timeout(format!(
                "Browser command '{method}' timed out after {timeout_ms}ms."
            )),
            other => Self::Cdp(other.to_string()),
        }
    }
}

impl From<AxRefError> for BrowserError {
    fn from(value: AxRefError) -> Self {
        match value {
            AxRefError::StaleGeneration { .. } => Self::StaleRef(value.to_string()),
            AxRefError::NotFound(_) => Self::StaleRef(value.to_string()),
            AxRefError::InvalidFormat(_) => Self::InvalidRequest(value.to_string()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ControlMode {
    #[default]
    Shared,
    HumanTakeover,
}

#[derive(Debug, Clone)]
pub(crate) enum Actor {
    Human,
    Agent(String),
}

impl Actor {
    fn is_agent(&self) -> bool {
        matches!(self, Self::Agent(_))
    }

    fn label(&self) -> Option<&str> {
        match self {
            Self::Human => None,
            Self::Agent(name) => Some(name.as_str()),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct SessionContext {
    pub project_id: String,
    pub conversation_id: String,
    pub private_state_dir: PathBuf,
    pub actor: Actor,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Viewport {
    pub width: u32,
    pub height: u32,
    pub preset: String,
    pub dpr: f64,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            width: 1280,
            height: 800,
            preset: "desktop".to_owned(),
            dpr: 1.0,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
pub(crate) struct ViewportRequest {
    pub preset: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub dpr: Option<f64>,
}

impl ViewportRequest {
    fn resolve(self, current: &Viewport) -> Viewport {
        let preset_raw = self.preset.as_deref().map(str::trim).unwrap_or("");
        let (base_w, base_h, base_dpr, preset_name) = match preset_raw.to_ascii_lowercase().as_str()
        {
            "desktop" => (1280, 800, 1.0, "desktop".to_owned()),
            "laptop" => (1440, 900, 1.0, "laptop".to_owned()),
            "tablet" => (768, 1024, 2.0, "tablet".to_owned()),
            "mobile" => (390, 844, 2.0, "mobile".to_owned()),
            "custom" => (
                current.width,
                current.height,
                current.dpr,
                "custom".to_owned(),
            ),
            "" => {
                if self.width.is_some() || self.height.is_some() {
                    (
                        current.width,
                        current.height,
                        current.dpr,
                        "custom".to_owned(),
                    )
                } else {
                    (
                        current.width,
                        current.height,
                        current.dpr,
                        current.preset.clone(),
                    )
                }
            }
            _ => (
                current.width,
                current.height,
                current.dpr,
                "custom".to_owned(),
            ),
        };
        let width = self.width.unwrap_or(base_w).clamp(240, 3840);
        let height = self.height.unwrap_or(base_h).clamp(240, 2160);
        let dpr = self.dpr.unwrap_or(base_dpr).clamp(0.5, 3.0);
        Viewport {
            width,
            height,
            preset: preset_name,
            dpr,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct PendingDialog {
    pub dialog_type: String,
    pub message: String,
    pub url: String,
    pub default_prompt: String,
    pub has_browser_handler: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ConsoleEntry {
    pub seq: u64,
    pub level: String,
    pub text: String,
    pub source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct NetworkEntry {
    pub request_id: String,
    pub method: String,
    pub url: String,
    pub resource_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    pub failed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_text: Option<String>,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct AgentActionSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_id: Option<u64>,
    pub actor: String,
    pub tool: String,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tab_id: Option<String>,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<[f64; 4]>,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct TabSummary {
    pub tab_id: String,
    pub url: String,
    pub title: String,
    pub loading: bool,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub viewport: Viewport,
    pub ax_generation: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_dialog: Option<PendingDialog>,
    pub console_count: usize,
    pub network_count: usize,
    pub error_count: usize,
    pub console_seq: u64,
    pub network_seq: u64,
    pub agent_active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_label: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct BrowserStatusSnapshot {
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub executable: Option<BrowserExecutable>,
    pub available_browsers: Vec<BrowserExecutable>,
    pub control_mode: ControlMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_tab_id: Option<String>,
    pub tabs: Vec<TabSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_agent_action: Option<AgentActionSummary>,
    pub viewer_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ScreencastFrame {
    pub seq: u64,
    pub tab_id: String,
    pub data_base64: String,
    pub width: u32,
    pub height: u32,
    pub timestamp_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub(crate) enum BrowserUiEvent {
    Status(BrowserStatusSnapshot),
    Dialog {
        tab_id: String,
        dialog: Option<PendingDialog>,
    },
    AgentAction(AgentActionSummary),
    ControlMode {
        control_mode: ControlMode,
    },
    Diagnostic {
        tab_id: String,
        kind: String,
    },
    Closed {
        reason: String,
    },
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct OpenRequest {
    pub url: String,
    #[serde(default)]
    pub tab_id: Option<String>,
    #[serde(default)]
    pub new_tab: bool,
    #[serde(default)]
    pub viewport: Option<ViewportRequest>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct NavigationResult {
    pub tab: TabSummary,
    pub is_private_or_loopback: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum HistoryAction {
    Back,
    Forward,
    Reload,
    HardReload,
    Stop,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct InputEventRequest {
    #[serde(default)]
    pub tab_id: Option<String>,
    pub kind: String,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(default)]
    pub button: Option<String>,
    #[serde(default)]
    pub delta_x: Option<f64>,
    #[serde(default)]
    pub delta_y: Option<f64>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub modifiers: Option<u8>,
    #[serde(default)]
    pub click_count: Option<u8>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub(crate) struct SnapshotRequest {
    #[serde(default)]
    pub tab_id: Option<String>,
    #[serde(default)]
    pub max_elements: Option<usize>,
    #[serde(default = "default_true")]
    pub include_text: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SnapshotResult {
    pub tab_id: String,
    pub url: String,
    pub title: String,
    pub generation: u64,
    pub total_nodes: usize,
    pub elements: Vec<AxElement>,
    pub compact_tree: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_excerpt: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub(crate) struct ClickRequest {
    #[serde(default)]
    pub tab_id: Option<String>,
    #[serde(default)]
    pub r#ref: Option<String>,
    #[serde(default)]
    pub selector: Option<String>,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(default)]
    pub button: Option<String>,
    #[serde(default)]
    pub double_click: bool,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ClickResult {
    pub tab_id: String,
    pub x: f64,
    pub y: f64,
    pub url: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rect: Option<[f64; 4]>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct TypeRequest {
    #[serde(default)]
    pub tab_id: Option<String>,
    pub text: String,
    #[serde(default)]
    pub r#ref: Option<String>,
    #[serde(default)]
    pub selector: Option<String>,
    #[serde(default)]
    pub clear: bool,
    #[serde(default)]
    pub submit: bool,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct TypeResult {
    pub tab_id: String,
    pub typed_chars: usize,
    pub redacted: bool,
    pub submitted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rect: Option<[f64; 4]>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct PressKeyRequest {
    #[serde(default)]
    pub tab_id: Option<String>,
    pub key: String,
    #[serde(default)]
    pub r#ref: Option<String>,
    #[serde(default)]
    pub selector: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PressKeyResult {
    pub tab_id: String,
    pub key: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub(crate) struct ScrollRequest {
    #[serde(default)]
    pub tab_id: Option<String>,
    #[serde(default)]
    pub dx: f64,
    #[serde(default)]
    pub dy: f64,
    #[serde(default)]
    pub r#ref: Option<String>,
    #[serde(default)]
    pub selector: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ScrollResult {
    pub tab_id: String,
    pub dx: f64,
    pub dy: f64,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub(crate) struct WaitRequest {
    #[serde(default)]
    pub tab_id: Option<String>,
    #[serde(default)]
    pub url_contains: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub selector: Option<String>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct WaitResult {
    pub tab_id: String,
    pub matched: bool,
    pub elapsed_ms: u64,
    pub url: String,
    pub title: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct EvalRequest {
    #[serde(default)]
    pub tab_id: Option<String>,
    #[serde(alias = "expression")]
    pub script: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct EvalResult {
    pub tab_id: String,
    pub value: Value,
    pub text: String,
    pub truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exception: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub(crate) struct ScreenshotRequest {
    #[serde(default)]
    pub tab_id: Option<String>,
    #[serde(default)]
    pub full_page: bool,
    #[serde(default)]
    pub r#ref: Option<String>,
    #[serde(default)]
    pub selector: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct ScreenshotBytes {
    pub tab_id: String,
    pub png_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub url: String,
    pub title: String,
    pub full_page: bool,
    pub rect: Option<[f64; 4]>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct PickElementRequest {
    #[serde(default)]
    pub tab_id: Option<String>,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ElementRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone)]
pub(crate) struct PickedElement {
    pub tab_id: String,
    pub selector: String,
    pub tag: String,
    pub id: String,
    pub classes: Vec<String>,
    pub role: String,
    pub text: String,
    pub outer_html: String,
    pub rect: ElementRect,
    pub computed_styles: Value,
    pub png_bytes: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DiagnosticsKind {
    #[default]
    All,
    Console,
    Network,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct DiagnosticsResult {
    pub tab_id: String,
    pub console: Vec<ConsoleEntry>,
    pub network: Vec<NetworkEntry>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct DialogRequest {
    #[serde(default)]
    pub tab_id: Option<String>,
    pub accept: bool,
    #[serde(default)]
    pub prompt_text: Option<String>,
}

struct TabState {
    tab_id: String,
    target_id: String,
    session_id: String,
    url: String,
    title: String,
    loading: bool,
    can_go_back: bool,
    can_go_forward: bool,
    viewport: Viewport,
    ax_generation: u64,
    ax_refs: HashMap<String, AxRefTarget>,
    console_logs: VecDeque<ConsoleEntry>,
    network_logs: VecDeque<NetworkEntry>,
    console_seq: u64,
    network_seq: u64,
    pending_dialog: Option<PendingDialog>,
    agent_active: bool,
    agent_label: Option<String>,
}

impl TabState {
    fn summary(&self) -> TabSummary {
        let console_errors = self
            .console_logs
            .iter()
            .filter(|e| matches!(e.level.as_str(), "error" | "assert"))
            .count();
        let network_errors = self
            .network_logs
            .iter()
            .filter(|e| e.failed || e.status.is_some_and(|code| code >= 400))
            .count();
        TabSummary {
            tab_id: self.tab_id.clone(),
            url: self.url.clone(),
            title: self.title.clone(),
            loading: self.loading,
            can_go_back: self.can_go_back,
            can_go_forward: self.can_go_forward,
            viewport: self.viewport.clone(),
            ax_generation: self.ax_generation,
            pending_dialog: self.pending_dialog.clone(),
            console_count: self.console_logs.len(),
            network_count: self.network_logs.len(),
            error_count: console_errors + network_errors,
            console_seq: self.console_seq,
            network_seq: self.network_seq,
            agent_active: self.agent_active,
            agent_label: self.agent_label.clone(),
        }
    }

    fn push_console(&mut self, entry: ConsoleEntry) {
        if self.console_logs.len() >= MAX_CONSOLE_ENTRIES {
            self.console_logs.pop_front();
        }
        self.console_logs.push_back(entry);
        self.console_seq = self.console_seq.saturating_add(1);
    }

    fn upsert_network_request(&mut self, entry: NetworkEntry) {
        self.network_seq = self.network_seq.saturating_add(1);
        if let Some(existing) = self
            .network_logs
            .iter_mut()
            .rev()
            .find(|e| e.request_id == entry.request_id)
        {
            *existing = entry;
            return;
        }
        if self.network_logs.len() >= MAX_NETWORK_ENTRIES {
            self.network_logs.pop_front();
        }
        self.network_logs.push_back(entry);
    }
}

struct SessionState {
    control_mode: ControlMode,
    active_tab_id: Option<String>,
    tab_order: Vec<String>,
    tabs: HashMap<String, TabState>,
    session_to_tab: HashMap<String, String>,
    target_to_tab: HashMap<String, String>,
    next_tab_num: u64,
    console_seq: u64,
    last_agent_action: Option<AgentActionSummary>,
    non_headless_ua: Option<String>,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            control_mode: ControlMode::Shared,
            active_tab_id: None,
            tab_order: Vec::new(),
            tabs: HashMap::new(),
            session_to_tab: HashMap::new(),
            target_to_tab: HashMap::new(),
            next_tab_num: 1,
            console_seq: 1,
            last_agent_action: None,
            non_headless_ua: None,
        }
    }
}

struct RunningProcess {
    process: ManagedBrowser,
    client: Arc<CdpClient>,
    event_task: JoinHandle<()>,
    _network: NetworkBroker,
}

impl RunningProcess {
    async fn shutdown(mut self) {
        self.event_task.abort();
        if self.client.is_connected() {
            let _ = self
                .client
                .call(None, "Browser.close", json!({}), Duration::from_millis(400))
                .await;
        }
        self.client.close().await;
        self.process
            .shutdown_graceful(Duration::from_millis(400))
            .await;
    }
}

struct ScreencastActive {
    session_id: String,
    width: u32,
    height: u32,
}

/// Keeps an SSE viewer subscribed to a conversation's latest screencast frame
/// and UI events; dropping the last viewer stops `Page.startScreencast`.
pub(crate) struct ViewerSession {
    pub frame_rx: watch::Receiver<Option<Arc<ScreencastFrame>>>,
    pub events_rx: broadcast::Receiver<BrowserUiEvent>,
    _guard: ViewerGuard,
}

impl fmt::Debug for ViewerSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ViewerSession").finish_non_exhaustive()
    }
}

struct ViewerGuard {
    session: Arc<ConversationBrowser>,
}

impl Drop for ViewerGuard {
    fn drop(&mut self) {
        let prev = self.session.viewer_count.fetch_sub(1, Ordering::AcqRel);
        if prev == 1 {
            let session = self.session.clone();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    session.stop_screencast_if_no_viewers().await;
                });
            }
        }
    }
}

pub(crate) struct ConversationBrowser {
    profile_dir: PathBuf,
    network_policy: Arc<NetworkPolicy>,
    state: Arc<RwLock<SessionState>>,
    runtime: Arc<AsyncMutex<Option<RunningProcess>>>,
    op_lock: Arc<AsyncMutex<()>>,
    screencast_lock: Arc<AsyncMutex<Option<ScreencastActive>>>,
    viewer_count: Arc<AtomicUsize>,
    frame_seq: Arc<AtomicU64>,
    last_diag_status_ms: AtomicU64,
    frame_tx: watch::Sender<Option<Arc<ScreencastFrame>>>,
    events_tx: broadcast::Sender<BrowserUiEvent>,
}

impl fmt::Debug for ConversationBrowser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConversationBrowser")
            .field("profile_dir", &self.profile_dir)
            .field("viewer_count", &self.viewer_count.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}

impl ConversationBrowser {
    fn new(profile_dir: PathBuf, network_policy: Arc<NetworkPolicy>) -> Arc<Self> {
        let (frame_tx, _) = watch::channel(None);
        let (events_tx, _) = broadcast::channel(UI_EVENT_BROADCAST_CAPACITY);
        Arc::new(Self {
            profile_dir,
            network_policy,
            state: Arc::new(RwLock::new(SessionState::default())),
            runtime: Arc::new(AsyncMutex::new(None)),
            op_lock: Arc::new(AsyncMutex::new(())),
            screencast_lock: Arc::new(AsyncMutex::new(None)),
            viewer_count: Arc::new(AtomicUsize::new(0)),
            frame_seq: Arc::new(AtomicU64::new(1)),
            last_diag_status_ms: AtomicU64::new(0),
            frame_tx,
            events_tx,
        })
    }

    async fn status_snapshot(&self) -> BrowserStatusSnapshot {
        let mut dead_proc = None;
        let (running, pid, executable) = {
            let mut rt = self.runtime.lock().await;
            if let Some(proc_state) = rt.as_mut() {
                let alive = proc_state.client.is_connected() && proc_state.process.is_alive();
                if alive {
                    (
                        true,
                        Some(proc_state.process.pid()),
                        Some(proc_state.process.executable().clone()),
                    )
                } else {
                    dead_proc = rt.take();
                    (false, None, None)
                }
            } else {
                (false, None, None)
            }
        };
        if let Some(dead) = dead_proc {
            dead.shutdown().await;
            self.clear_runtime_tabs().await;
        }

        let st = self.state.read().await;
        let tabs = st
            .tab_order
            .iter()
            .filter_map(|id| st.tabs.get(id).map(TabState::summary))
            .collect();
        BrowserStatusSnapshot {
            running,
            pid,
            executable,
            available_browsers: detect_browsers(),
            control_mode: st.control_mode,
            active_tab_id: st.active_tab_id.clone(),
            tabs,
            last_agent_action: st.last_agent_action.clone(),
            viewer_count: self.viewer_count.load(Ordering::Acquire),
        }
    }

    async fn clear_runtime_tabs(&self) {
        let mut sc = self.screencast_lock.lock().await;
        *sc = None;
        let mut st = self.state.write().await;
        st.active_tab_id = None;
        st.tab_order.clear();
        st.tabs.clear();
        st.session_to_tab.clear();
        st.target_to_tab.clear();
        let _ = self.frame_tx.send_replace(None);
    }

    async fn emit_status(&self) {
        let snap = self.status_snapshot().await;
        let _ = self.events_tx.send(BrowserUiEvent::Status(snap));
    }

    async fn emit_diagnostic(&self, tab_id: String, kind: &str, emit_event: bool) {
        if emit_event {
            let _ = self.events_tx.send(BrowserUiEvent::Diagnostic {
                tab_id,
                kind: kind.to_owned(),
            });
        }
        let now = now_ms();
        let prev = self.last_diag_status_ms.load(Ordering::Relaxed);
        if now.saturating_sub(prev) >= 300
            && self
                .last_diag_status_ms
                .compare_exchange(prev, now, Ordering::AcqRel, Ordering::Relaxed)
                .is_ok()
        {
            self.emit_status().await;
        }
    }

    async fn ensure_agent_allowed(&self, actor: &Actor) -> Result<(), BrowserError> {
        if actor.is_agent() {
            let st = self.state.read().await;
            if st.control_mode == ControlMode::HumanTakeover {
                return Err(BrowserError::HumanHasControl);
            }
        }
        Ok(())
    }

    async fn ensure_running(
        self: &Arc<Self>,
        preferred_browser: Option<&str>,
    ) -> Result<Arc<CdpClient>, BrowserError> {
        let mut rt = loop {
            let mut rt = self.runtime.lock().await;
            if let Some(existing) = rt.as_mut() {
                if existing.client.is_connected() && existing.process.is_alive() {
                    return Ok(existing.client.clone());
                }
                let dead = rt.take();
                drop(rt);
                if let Some(dead) = dead {
                    dead.shutdown().await;
                }
                self.clear_runtime_tabs().await;
                continue;
            }
            break rt;
        };

        let executable =
            resolve_browser(preferred_browser).ok_or(BrowserError::NoBrowserInstalled)?;
        let network = NetworkBroker::start(self.network_policy.clone())
            .await
            .map_err(|error| BrowserError::PolicyDenied(error.to_string()))?;
        let process = ManagedBrowser::launch(executable, &self.profile_dir, network.port()).await?;
        let port = process.port();
        let ws_path = process.ws_path().to_owned();

        let client = match CdpClient::connect(port, &ws_path).await {
            Ok(c) => Arc::new(c),
            Err(err) => {
                let mut process = process;
                process.shutdown();
                return Err(err.into());
            }
        };

        // Compute non-headless User-Agent from Browser.getVersion.
        if let Ok(ver) = client
            .call_default(None, "Browser.getVersion", json!({}))
            .await
            && let Some(ua) = ver.get("userAgent").and_then(Value::as_str)
        {
            let clean_ua = ua
                .replace("HeadlessChrome/", "Chrome/")
                .replace("HeadlessEdg/", "Edg/");
            let mut st = self.state.write().await;
            st.non_headless_ua = Some(clean_ua);
        }

        // Deny downloads by default for sandbox hygiene.
        let _ = client
            .call_default(
                None,
                "Browser.setDownloadBehavior",
                json!({ "behavior": "deny", "eventsEnabled": false }),
            )
            .await;

        let _ = client
            .call_default(
                None,
                "Target.setDiscoverTargets",
                json!({ "discover": true }),
            )
            .await;

        let event_rx = client.subscribe_events();
        let session_weak = Arc::downgrade(self);
        let client_for_events = client.clone();
        let event_task = tokio::spawn(run_cdp_event_pump(
            session_weak,
            client_for_events,
            event_rx,
        ));

        *rt = Some(RunningProcess {
            _network: network,
            process,
            client: client.clone(),
            event_task,
        });
        Ok(client)
    }

    async fn existing_client(&self) -> Result<Arc<CdpClient>, BrowserError> {
        let dead_proc = {
            let mut rt = self.runtime.lock().await;
            if let Some(existing) = rt.as_mut() {
                if existing.client.is_connected() && existing.process.is_alive() {
                    return Ok(existing.client.clone());
                }
                rt.take()
            } else {
                None
            }
        };
        if let Some(dead) = dead_proc {
            dead.shutdown().await;
            self.clear_runtime_tabs().await;
        }
        Err(BrowserError::NotRunning)
    }

    async fn resolve_tab_session(
        &self,
        tab_id: Option<&str>,
    ) -> Result<(String, String, Viewport), BrowserError> {
        let st = self.state.read().await;
        let id = match tab_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(explicit) => explicit.to_owned(),
            None => st
                .active_tab_id
                .clone()
                .ok_or_else(|| BrowserError::TabNotFound("No active browser tab.".to_owned()))?,
        };
        let tab = st
            .tabs
            .get(&id)
            .ok_or_else(|| BrowserError::TabNotFound(format!("Tab '{id}' was not found.")))?;
        Ok((
            tab.tab_id.clone(),
            tab.session_id.clone(),
            tab.viewport.clone(),
        ))
    }

    async fn create_tab(
        &self,
        client: &Arc<CdpClient>,
        viewport: Viewport,
    ) -> Result<(String, String), BrowserError> {
        let created = client
            .call_default(
                None,
                "Target.createTarget",
                json!({
                    "url": "about:blank",
                }),
            )
            .await?;
        let target_id = created
            .get("targetId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                BrowserError::Cdp("Target.createTarget returned no targetId".to_owned())
            })?
            .to_owned();

        let attached = client
            .call_default(
                None,
                "Target.attachToTarget",
                json!({ "targetId": target_id, "flatten": true }),
            )
            .await?;
        let session_id = attached
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                BrowserError::Cdp("Target.attachToTarget returned no sessionId".to_owned())
            })?
            .to_owned();

        client
            .call_default(
                Some(&session_id),
                "Fetch.enable",
                json!({"patterns":[{"urlPattern":"*","requestStage":"Request"}]}),
            )
            .await?;

        for method in [
            "Page.enable",
            "Runtime.enable",
            "Network.enable",
            "DOM.enable",
            "Accessibility.enable",
            "Log.enable",
        ] {
            let _ = client
                .call_default(Some(&session_id), method, json!({}))
                .await;
        }

        let ua = { self.state.read().await.non_headless_ua.clone() };
        if let Some(user_agent) = ua {
            let _ = client
                .call_default(
                    Some(&session_id),
                    "Emulation.setUserAgentOverride",
                    json!({ "userAgent": user_agent }),
                )
                .await;
        }

        let _ = apply_viewport_cdp(client, &session_id, &viewport).await;

        let tab_id = {
            let mut st = self.state.write().await;
            let num = st.next_tab_num;
            st.next_tab_num += 1;
            let tab_id = format!("tab-{num}");
            st.tab_order.push(tab_id.clone());
            st.session_to_tab.insert(session_id.clone(), tab_id.clone());
            st.target_to_tab.insert(target_id.clone(), tab_id.clone());
            st.tabs.insert(
                tab_id.clone(),
                TabState {
                    tab_id: tab_id.clone(),
                    target_id,
                    session_id: session_id.clone(),
                    url: "about:blank".to_owned(),
                    title: String::new(),
                    loading: false,
                    can_go_back: false,
                    can_go_forward: false,
                    viewport,
                    ax_generation: 0,
                    ax_refs: HashMap::new(),
                    console_logs: VecDeque::new(),
                    network_logs: VecDeque::new(),
                    console_seq: 0,
                    network_seq: 0,
                    pending_dialog: None,
                    agent_active: false,
                    agent_label: None,
                },
            );
            st.active_tab_id = Some(tab_id.clone());
            tab_id
        };

        Ok((tab_id, session_id))
    }

    async fn attach_viewer(self: &Arc<Self>) -> ViewerSession {
        let prev = self.viewer_count.fetch_add(1, Ordering::AcqRel);
        let frame_rx = self.frame_tx.subscribe();
        let events_rx = self.events_tx.subscribe();
        let guard = ViewerGuard {
            session: self.clone(),
        };
        if prev == 0 {
            let session = self.clone();
            tokio::spawn(async move {
                session.sync_screencast().await;
            });
        }
        ViewerSession {
            frame_rx,
            events_rx,
            _guard: guard,
        }
    }

    async fn sync_screencast(&self) {
        let mut active = self.screencast_lock.lock().await;
        let viewers = self.viewer_count.load(Ordering::Acquire);
        let client = {
            let mut rt = self.runtime.lock().await;
            if let Some(existing) = rt.as_mut()
                && existing.client.is_connected()
                && existing.process.is_alive()
            {
                Some(existing.client.clone())
            } else {
                None
            }
        };
        let Some(client) = client else {
            *active = None;
            return;
        };

        let target = if viewers == 0 {
            None
        } else {
            let st = self.state.read().await;
            st.active_tab_id
                .as_ref()
                .and_then(|id| st.tabs.get(id))
                .map(|tab| {
                    (
                        tab.session_id.clone(),
                        tab.viewport.width,
                        tab.viewport.height,
                    )
                })
        };

        match (active.as_ref(), target) {
            (Some(curr), Some((sid, w, h)))
                if curr.session_id == sid && curr.width == w && curr.height == h =>
            {
                // Already streaming this exact tab and viewport.
            }
            (old, Some((sid, w, h))) => {
                if let Some(prev) = old {
                    let _ = client
                        .call(
                            Some(&prev.session_id),
                            "Page.stopScreencast",
                            json!({}),
                            Duration::from_secs(3),
                        )
                        .await;
                }
                let start_res = client
                    .call(
                        Some(&sid),
                        "Page.startScreencast",
                        json!({
                            "format": "jpeg",
                            "quality": SCREENCAST_QUALITY,
                            "maxWidth": w,
                            "maxHeight": h,
                            "everyNthFrame": 1,
                        }),
                        Duration::from_secs(5),
                    )
                    .await;
                if start_res.is_ok() {
                    *active = Some(ScreencastActive {
                        session_id: sid,
                        width: w,
                        height: h,
                    });
                } else {
                    *active = None;
                }
            }
            (Some(prev), None) => {
                let _ = client
                    .call(
                        Some(&prev.session_id),
                        "Page.stopScreencast",
                        json!({}),
                        Duration::from_secs(3),
                    )
                    .await;
                *active = None;
            }
            (None, None) => {}
        }
    }

    async fn stop_screencast_if_no_viewers(&self) {
        if self.viewer_count.load(Ordering::Acquire) > 0 {
            return;
        }
        self.sync_screencast().await;
    }

    async fn refresh_tab_navigation_state(
        &self,
        client: &Arc<CdpClient>,
        tab_id: &str,
        session_id: &str,
    ) {
        let history = client
            .call(
                Some(session_id),
                "Page.getNavigationHistory",
                json!({}),
                Duration::from_secs(4),
            )
            .await
            .ok();

        if let Some(hist) = history {
            let current_idx = hist
                .get("currentIndex")
                .and_then(Value::as_i64)
                .unwrap_or(0);
            let entries = hist
                .get("entries")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let can_go_back = current_idx > 0;
            let can_go_forward = current_idx >= 0 && ((current_idx as usize) + 1) < entries.len();
            let current_entry = if current_idx >= 0 {
                entries.get(current_idx as usize)
            } else {
                None
            };
            let url = current_entry
                .and_then(|e| e.get("url"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let title = current_entry
                .and_then(|e| e.get("title"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);

            let mut st = self.state.write().await;
            if let Some(tab) = st.tabs.get_mut(tab_id) {
                tab.can_go_back = can_go_back;
                tab.can_go_forward = can_go_forward;
                if let Some(u) = url {
                    tab.url = u;
                }
                if let Some(t) = title {
                    tab.title = t;
                }
            }
        }
    }

    async fn shutdown(&self) {
        let running = { self.runtime.lock().await.take() };
        if let Some(proc_state) = running {
            proc_state.shutdown().await;
        }
        self.clear_runtime_tabs().await;
        let _ = self.events_tx.send(BrowserUiEvent::Closed {
            reason: "browser_shutdown".to_owned(),
        });
    }
}

async fn run_cdp_event_pump(
    session_weak: std::sync::Weak<ConversationBrowser>,
    client: Arc<CdpClient>,
    mut rx: broadcast::Receiver<CdpEvent>,
) {
    loop {
        let event = match rx.recv().await {
            Ok(ev) => ev,
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => break,
        };
        let Some(session) = session_weak.upgrade() else {
            break;
        };
        handle_cdp_event(&session, &client, event).await;
    }
}

async fn handle_cdp_event(session: &ConversationBrowser, client: &Arc<CdpClient>, event: CdpEvent) {
    match event.method.as_str() {
        "Fetch.requestPaused" => {
            let Some(id) = event.params["requestId"].as_str() else {
                return;
            };
            let url = event.params["request"]["url"].as_str().unwrap_or_default();
            let allowed = validate_navigation_url(url).ok().is_some_and(|url| {
                url.origin
                    .as_ref()
                    .is_none_or(|origin| session.network_policy.check_origin(origin).is_ok())
            });
            let (method, params) = if allowed {
                ("Fetch.continueRequest", json!({"requestId":id}))
            } else {
                (
                    "Fetch.failRequest",
                    json!({"requestId":id,"errorReason":"AccessDenied"}),
                )
            };
            let _ = client
                .call_default(event.session_id.as_deref(), method, params)
                .await;
        }
        "Page.screencastFrame" => {
            let Some(sid) = event.session_id.as_deref() else {
                return;
            };
            if let Some(ack_id) = event.params.get("sessionId").and_then(Value::as_i64) {
                client.send_fire_and_forget(
                    Some(sid),
                    "Page.screencastFrameAck",
                    json!({ "sessionId": ack_id }),
                );
            }
            if session.viewer_count.load(Ordering::Acquire) == 0 {
                return;
            }
            let Some(data_base64) = event
                .params
                .get("data")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
            else {
                return;
            };
            let meta = event.params.get("metadata");
            let width = meta
                .and_then(|m| m.get("deviceWidth"))
                .and_then(Value::as_f64)
                .map(|v| v.round().max(1.0) as u32)
                .unwrap_or(1280);
            let height = meta
                .and_then(|m| m.get("deviceHeight"))
                .and_then(Value::as_f64)
                .map(|v| v.round().max(1.0) as u32)
                .unwrap_or(800);
            let tab_id = {
                let st = session.state.read().await;
                st.session_to_tab.get(sid).cloned()
            };
            if let Some(tab_id) = tab_id {
                let seq = session.frame_seq.fetch_add(1, Ordering::Relaxed);
                let frame = Arc::new(ScreencastFrame {
                    seq,
                    tab_id,
                    data_base64,
                    width,
                    height,
                    timestamp_ms: now_ms(),
                });
                let _ = session.frame_tx.send_replace(Some(frame));
            }
        }
        "Page.frameStartedLoading" => {
            let Some(sid) = event.session_id.as_deref() else {
                return;
            };
            let mut changed = false;
            {
                let mut st = session.state.write().await;
                if let Some(tab_id) = st.session_to_tab.get(sid).cloned()
                    && let Some(tab) = st.tabs.get_mut(&tab_id)
                {
                    tab.loading = true;
                    changed = true;
                }
            }
            if changed {
                session.emit_status().await;
            }
        }
        "Page.frameStoppedLoading" | "Page.loadEventFired" => {
            let Some(sid) = event.session_id.as_deref() else {
                return;
            };
            let tab_id = {
                let mut st = session.state.write().await;
                if let Some(tab_id) = st.session_to_tab.get(sid).cloned() {
                    if let Some(tab) = st.tabs.get_mut(&tab_id) {
                        tab.loading = false;
                    }
                    Some(tab_id)
                } else {
                    None
                }
            };
            if let Some(tab_id) = tab_id {
                session
                    .refresh_tab_navigation_state(client, &tab_id, sid)
                    .await;
                session.emit_status().await;
            }
        }
        "Page.frameNavigated" => {
            let Some(sid) = event.session_id.as_deref() else {
                return;
            };
            let frame = event.params.get("frame");
            let is_top_frame = frame
                .and_then(|f| f.get("parentId"))
                .is_none_or(Value::is_null);
            if !is_top_frame {
                return;
            }
            let url = frame
                .and_then(|f| f.get("url"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let tab_id = {
                let mut st = session.state.write().await;
                if let Some(tab_id) = st.session_to_tab.get(sid).cloned() {
                    if let Some(tab) = st.tabs.get_mut(&tab_id) {
                        if let Some(u) = url {
                            tab.url = u;
                        }
                        // Top-level navigation invalidates prior AX refs.
                        tab.ax_generation = tab.ax_generation.saturating_add(1);
                        tab.ax_refs.clear();
                    }
                    Some(tab_id)
                } else {
                    None
                }
            };
            if let Some(tab_id) = tab_id {
                session
                    .refresh_tab_navigation_state(client, &tab_id, sid)
                    .await;
                session.emit_status().await;
            }
        }
        "Page.navigatedWithinDocument" => {
            let Some(sid) = event.session_id.as_deref() else {
                return;
            };
            let url = event
                .params
                .get("url")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            let tab_id = {
                let mut st = session.state.write().await;
                if let Some(tab_id) = st.session_to_tab.get(sid).cloned() {
                    if let Some(tab) = st.tabs.get_mut(&tab_id)
                        && let Some(u) = url
                    {
                        tab.url = u;
                    }
                    Some(tab_id)
                } else {
                    None
                }
            };
            if let Some(tab_id) = tab_id {
                session
                    .refresh_tab_navigation_state(client, &tab_id, sid)
                    .await;
                session.emit_status().await;
            }
        }
        "Page.javascriptDialogOpening" => {
            let Some(sid) = event.session_id.as_deref() else {
                return;
            };
            let dialog = PendingDialog {
                dialog_type: event
                    .params
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("alert")
                    .to_owned(),
                message: truncate_chars(
                    event
                        .params
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or(""),
                    1000,
                ),
                url: redact_url_for_log(
                    event
                        .params
                        .get("url")
                        .and_then(Value::as_str)
                        .unwrap_or(""),
                ),
                default_prompt: truncate_chars(
                    event
                        .params
                        .get("defaultPrompt")
                        .and_then(Value::as_str)
                        .unwrap_or(""),
                    400,
                ),
                has_browser_handler: event
                    .params
                    .get("hasBrowserHandler")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            };
            let tab_id = {
                let mut st = session.state.write().await;
                if let Some(tab_id) = st.session_to_tab.get(sid).cloned() {
                    if let Some(tab) = st.tabs.get_mut(&tab_id) {
                        tab.pending_dialog = Some(dialog.clone());
                    }
                    Some(tab_id)
                } else {
                    None
                }
            };
            if let Some(tab_id) = tab_id {
                let _ = session.events_tx.send(BrowserUiEvent::Dialog {
                    tab_id,
                    dialog: Some(dialog),
                });
                session.emit_status().await;
            }
        }
        "Page.javascriptDialogClosed" => {
            let Some(sid) = event.session_id.as_deref() else {
                return;
            };
            let tab_id = {
                let mut st = session.state.write().await;
                if let Some(tab_id) = st.session_to_tab.get(sid).cloned() {
                    if let Some(tab) = st.tabs.get_mut(&tab_id) {
                        tab.pending_dialog = None;
                    }
                    Some(tab_id)
                } else {
                    None
                }
            };
            if let Some(tab_id) = tab_id {
                let _ = session.events_tx.send(BrowserUiEvent::Dialog {
                    tab_id,
                    dialog: None,
                });
                session.emit_status().await;
            }
        }
        "Runtime.consoleAPICalled" => {
            let Some(sid) = event.session_id.as_deref() else {
                return;
            };
            let level = event
                .params
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("log")
                .to_owned();
            let is_notable = matches!(level.as_str(), "error" | "warning" | "warn" | "assert");
            let text = format_console_args(event.params.get("args"));
            let tab_id = {
                let mut st = session.state.write().await;
                if let Some(tab_id) = st.session_to_tab.get(sid).cloned() {
                    let seq = st.console_seq;
                    st.console_seq += 1;
                    if let Some(tab) = st.tabs.get_mut(&tab_id) {
                        tab.push_console(ConsoleEntry {
                            seq,
                            level,
                            text: truncate_chars(&text, 1000),
                            source: "console".to_owned(),
                            url: None,
                            timestamp_ms: now_ms(),
                        });
                    }
                    Some(tab_id)
                } else {
                    None
                }
            };
            if let Some(tab_id) = tab_id {
                session.emit_diagnostic(tab_id, "console", is_notable).await;
            }
        }
        "Runtime.exceptionThrown" => {
            let Some(sid) = event.session_id.as_deref() else {
                return;
            };
            let details = event.params.get("exceptionDetails");
            let text = extract_exception_text(details);
            let url = details
                .and_then(|d| d.get("url"))
                .and_then(Value::as_str)
                .map(redact_url_for_log);
            let tab_id = {
                let mut st = session.state.write().await;
                if let Some(tab_id) = st.session_to_tab.get(sid).cloned() {
                    let seq = st.console_seq;
                    st.console_seq += 1;
                    if let Some(tab) = st.tabs.get_mut(&tab_id) {
                        tab.push_console(ConsoleEntry {
                            seq,
                            level: "error".to_owned(),
                            text: truncate_chars(&text, 1000),
                            source: "exception".to_owned(),
                            url,
                            timestamp_ms: now_ms(),
                        });
                    }
                    Some(tab_id)
                } else {
                    None
                }
            };
            if let Some(tab_id) = tab_id {
                session.emit_diagnostic(tab_id, "exception", true).await;
            }
        }
        "Log.entryAdded" => {
            let Some(sid) = event.session_id.as_deref() else {
                return;
            };
            let Some(entry) = event.params.get("entry") else {
                return;
            };
            let level = entry
                .get("level")
                .and_then(Value::as_str)
                .unwrap_or("info")
                .to_owned();
            let is_notable = matches!(level.as_str(), "error" | "warning" | "warn");
            let text = entry
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            let source = entry
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or("browser")
                .to_owned();
            let url = entry
                .get("url")
                .and_then(Value::as_str)
                .map(redact_url_for_log);
            let tab_id = {
                let mut st = session.state.write().await;
                if let Some(tab_id) = st.session_to_tab.get(sid).cloned() {
                    let seq = st.console_seq;
                    st.console_seq += 1;
                    if let Some(tab) = st.tabs.get_mut(&tab_id) {
                        tab.push_console(ConsoleEntry {
                            seq,
                            level,
                            text: truncate_chars(&text, 1000),
                            source,
                            url,
                            timestamp_ms: now_ms(),
                        });
                    }
                    Some(tab_id)
                } else {
                    None
                }
            };
            if let Some(tab_id) = tab_id {
                session.emit_diagnostic(tab_id, "console", is_notable).await;
            }
        }
        "Network.requestWillBeSent" => {
            let Some(sid) = event.session_id.as_deref() else {
                return;
            };
            let Some(request_id) = event
                .params
                .get("requestId")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
            else {
                return;
            };
            let req = event.params.get("request");
            let method = req
                .and_then(|r| r.get("method"))
                .and_then(Value::as_str)
                .unwrap_or("GET")
                .to_owned();
            let url = redact_url_for_log(
                req.and_then(|r| r.get("url"))
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            );
            let resource_type = event
                .params
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("Other")
                .to_owned();
            let tab_id = {
                let mut st = session.state.write().await;
                if let Some(tab_id) = st.session_to_tab.get(sid).cloned()
                    && let Some(tab) = st.tabs.get_mut(&tab_id)
                {
                    tab.upsert_network_request(NetworkEntry {
                        request_id,
                        method,
                        url,
                        resource_type,
                        status: None,
                        status_text: None,
                        mime_type: None,
                        failed: false,
                        error_text: None,
                        timestamp_ms: now_ms(),
                    });
                    Some(tab_id)
                } else {
                    None
                }
            };
            if let Some(tab_id) = tab_id {
                session.emit_diagnostic(tab_id, "network", false).await;
            }
        }
        "Network.responseReceived" => {
            let Some(sid) = event.session_id.as_deref() else {
                return;
            };
            let Some(request_id) = event.params.get("requestId").and_then(Value::as_str) else {
                return;
            };
            let resp = event.params.get("response");
            let status = resp
                .and_then(|r| r.get("status"))
                .and_then(Value::as_u64)
                .and_then(|v| u16::try_from(v).ok());
            let is_http_error = status.is_some_and(|code| code >= 400);
            let status_text = resp
                .and_then(|r| r.get("statusText"))
                .and_then(Value::as_str)
                .map(|s| truncate_chars(s, 120));
            let mime_type = resp
                .and_then(|r| r.get("mimeType"))
                .and_then(Value::as_str)
                .map(|s| truncate_chars(s, 120));
            let url = resp
                .and_then(|r| r.get("url"))
                .and_then(Value::as_str)
                .map(redact_url_for_log);
            let tab_id = {
                let mut st = session.state.write().await;
                if let Some(tab_id) = st.session_to_tab.get(sid).cloned()
                    && let Some(tab) = st.tabs.get_mut(&tab_id)
                {
                    if let Some(entry) = tab
                        .network_logs
                        .iter_mut()
                        .rev()
                        .find(|e| e.request_id == request_id)
                    {
                        entry.status = status;
                        entry.status_text = status_text;
                        entry.mime_type = mime_type;
                        if let Some(u) = url {
                            entry.url = u;
                        }
                        tab.network_seq = tab.network_seq.saturating_add(1);
                    } else if let Some(u) = url {
                        tab.upsert_network_request(NetworkEntry {
                            request_id: request_id.to_owned(),
                            method: "GET".to_owned(),
                            url: u,
                            resource_type: event
                                .params
                                .get("type")
                                .and_then(Value::as_str)
                                .unwrap_or("Other")
                                .to_owned(),
                            status,
                            status_text,
                            mime_type,
                            failed: false,
                            error_text: None,
                            timestamp_ms: now_ms(),
                        });
                    }
                    Some(tab_id)
                } else {
                    None
                }
            };
            if is_http_error && let Some(tab_id) = tab_id {
                session.emit_diagnostic(tab_id, "network", true).await;
            }
        }
        "Network.loadingFailed" => {
            let Some(sid) = event.session_id.as_deref() else {
                return;
            };
            let Some(request_id) = event.params.get("requestId").and_then(Value::as_str) else {
                return;
            };
            let error_text = event
                .params
                .get("errorText")
                .and_then(Value::as_str)
                .map(|s| truncate_chars(s, 200));
            let tab_id = {
                let mut st = session.state.write().await;
                if let Some(tab_id) = st.session_to_tab.get(sid).cloned()
                    && let Some(tab) = st.tabs.get_mut(&tab_id)
                {
                    if let Some(entry) = tab
                        .network_logs
                        .iter_mut()
                        .rev()
                        .find(|e| e.request_id == request_id)
                    {
                        entry.failed = true;
                        entry.error_text = error_text;
                        tab.network_seq = tab.network_seq.saturating_add(1);
                    }
                    Some(tab_id)
                } else {
                    None
                }
            };
            if let Some(tab_id) = tab_id {
                session.emit_diagnostic(tab_id, "network", true).await;
            }
        }
        "Target.targetDestroyed" => {
            let Some(target_id) = event.params.get("targetId").and_then(Value::as_str) else {
                return;
            };
            let removed = {
                let mut st = session.state.write().await;
                if let Some(tab_id) = st.target_to_tab.remove(target_id) {
                    if let Some(tab) = st.tabs.remove(&tab_id) {
                        st.session_to_tab.remove(&tab.session_id);
                    }
                    st.tab_order.retain(|id| id != &tab_id);
                    if st.active_tab_id.as_deref() == Some(tab_id.as_str()) {
                        st.active_tab_id = st.tab_order.last().cloned();
                    }
                    true
                } else {
                    false
                }
            };
            if removed {
                session.sync_screencast().await;
                session.emit_status().await;
            }
        }
        _ => {}
    }
}

/// Multi-conversation hub managing isolated Chromium sessions for PrismLab.
pub(crate) struct BrowserHub {
    network_policy: Arc<NetworkPolicy>,
    sessions: RwLock<HashMap<(String, String), Arc<ConversationBrowser>>>,
    preferred_browser: Mutex<Option<String>>,
    action_ledgers: Mutex<BrowserActionLedgerStore>,
    action_invocation_seq: AtomicU64,
    shutting_down: AtomicBool,
}

impl fmt::Debug for BrowserHub {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BrowserHub")
            .field("shutting_down", &self.shutting_down.load(Ordering::Acquire))
            .finish_non_exhaustive()
    }
}

impl Default for BrowserHub {
    fn default() -> Self {
        Self::new()
    }
}

impl BrowserHub {
    pub(crate) fn new() -> Self {
        let network_policy = Arc::new(NetworkPolicy::default());
        if let Ok(origins) = std::env::var("PRISMLAB_BROWSER_ALLOWED_ORIGINS") {
            let values = origins
                .split(',')
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>();
            let _ = network_policy.set_private_origins(&values);
        }
        Self {
            network_policy,
            sessions: RwLock::new(HashMap::new()),
            preferred_browser: Mutex::new(None),
            action_ledgers: Mutex::new(BrowserActionLedgerStore::default()),
            action_invocation_seq: AtomicU64::new(1),
            shutting_down: AtomicBool::new(false),
        }
    }

    pub(crate) fn set_service_port(&self, port: u16) {
        self.network_policy.set_service_port(port);
    }

    pub(crate) fn record_agent_action(
        &self,
        project_id: &str,
        action: &AgentActionSummary,
        started_action: Option<&AgentActionSummary>,
    ) {
        let mut ledgers = self
            .action_ledgers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ledgers.upsert(project_id, action, started_action);
    }

    pub(crate) fn agent_actions(
        &self,
        project_id: &str,
        tab_id: Option<&str>,
    ) -> Vec<BrowserActionLedgerEntry> {
        let ledgers = self
            .action_ledgers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ledgers.list(project_id, tab_id)
    }

    pub(crate) fn clear_agent_actions(&self, project_id: &str, tab_id: Option<&str>) -> usize {
        let mut ledgers = self
            .action_ledgers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ledgers.clear(project_id, tab_id)
    }

    #[allow(dead_code)]
    pub(crate) fn remove_project_agent_actions(&self, project_id: &str) -> bool {
        let mut ledgers = self
            .action_ledgers
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        ledgers.remove_project(project_id)
    }

    fn next_agent_action_id(&self) -> Result<u64, String> {
        self.action_invocation_seq
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
                current.checked_add(1)
            })
            .map_err(|_| "browser action invocation ID capacity exhausted".to_owned())
    }

    #[allow(dead_code)]
    pub(crate) fn set_preferred_browser(&self, browser_id_or_path: Option<String>) {
        if let Ok(mut guard) = self.preferred_browser.lock() {
            *guard = browser_id_or_path.filter(|s| !s.trim().is_empty());
        }
    }

    fn preferred_browser(&self) -> Option<String> {
        self.preferred_browser
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }

    async fn get_or_create_session(
        &self,
        project_id: &str,
        conversation_id: &str,
        private_state_dir: &Path,
    ) -> Result<Arc<ConversationBrowser>, BrowserError> {
        if self.shutting_down.load(Ordering::Acquire) {
            return Err(BrowserError::NotRunning);
        }
        let key = (project_id.to_owned(), conversation_id.to_owned());
        {
            let map = self.sessions.read().await;
            if let Some(existing) = map.get(&key) {
                return Ok(existing.clone());
            }
        }
        let mut map = self.sessions.write().await;
        let entry = map.entry(key).or_insert_with(|| {
            let profile_dir = private_state_dir
                .join("browser-profiles")
                .join(sanitize_profile_segment(conversation_id));
            ConversationBrowser::new(profile_dir, self.network_policy.clone())
        });
        Ok(entry.clone())
    }

    async fn get_session(
        &self,
        project_id: &str,
        conversation_id: &str,
    ) -> Option<Arc<ConversationBrowser>> {
        let map = self.sessions.read().await;
        map.get(&(project_id.to_owned(), conversation_id.to_owned()))
            .cloned()
    }

    /// Attaches an SSE viewer to the conversation's live screencast & event stream.
    pub(crate) async fn attach_viewer(
        &self,
        project_id: &str,
        conversation_id: &str,
        private_state_dir: &Path,
    ) -> Result<(BrowserStatusSnapshot, ViewerSession), BrowserError> {
        let session = self
            .get_or_create_session(project_id, conversation_id, private_state_dir)
            .await?;
        let viewer = session.attach_viewer().await;
        let snapshot = session.status_snapshot().await;
        Ok((snapshot, viewer))
    }

    pub(crate) async fn status(
        &self,
        project_id: &str,
        conversation_id: &str,
    ) -> BrowserStatusSnapshot {
        if let Some(session) = self.get_session(project_id, conversation_id).await {
            return session.status_snapshot().await;
        }
        BrowserStatusSnapshot {
            running: false,
            pid: None,
            executable: None,
            available_browsers: detect_browsers(),
            control_mode: ControlMode::Shared,
            active_tab_id: None,
            tabs: Vec::new(),
            last_agent_action: None,
            viewer_count: 0,
        }
    }

    pub(crate) async fn open_or_navigate(
        &self,
        ctx: &SessionContext,
        req: OpenRequest,
    ) -> Result<NavigationResult, BrowserError> {
        let validated = validate_navigation_url(&req.url)?;
        if let Some(origin) = &validated.origin {
            self.network_policy
                .check_resolved_origin(origin)
                .await
                .map_err(BrowserError::PolicyDenied)?;
        }
        let session = self
            .get_or_create_session(
                &ctx.project_id,
                &ctx.conversation_id,
                &ctx.private_state_dir,
            )
            .await?;
        let _op = session.op_lock.lock().await;
        session.ensure_agent_allowed(&ctx.actor).await?;

        let preferred = self.preferred_browser();
        let client = session.ensure_running(preferred.as_deref()).await?;

        let (tab_id, session_id) = {
            let need_new = req.new_tab
                || (req.tab_id.is_none() && session.state.read().await.active_tab_id.is_none());
            if need_new {
                let default_vp = Viewport::default();
                let vp = req
                    .viewport
                    .map(|v| v.resolve(&default_vp))
                    .unwrap_or(default_vp);
                session.create_tab(&client, vp).await?
            } else {
                let (tid, sid, cur_vp) = session.resolve_tab_session(req.tab_id.as_deref()).await?;
                if let Some(vp_req) = req.viewport {
                    let next_vp = vp_req.resolve(&cur_vp);
                    apply_viewport_cdp(&client, &sid, &next_vp).await?;
                    let mut st = session.state.write().await;
                    if let Some(tab) = st.tabs.get_mut(&tid) {
                        tab.viewport = next_vp;
                    }
                }
                {
                    let mut st = session.state.write().await;
                    st.active_tab_id = Some(tid.clone());
                }
                (tid, sid)
            }
        };

        let mut events = client.subscribe_events();
        {
            let mut st = session.state.write().await;
            if let Some(tab) = st.tabs.get_mut(&tab_id) {
                tab.loading = true;
            }
        }

        let nav_result = client
            .call(
                Some(&session_id),
                "Page.navigate",
                json!({ "url": validated.raw }),
                Duration::from_secs(15),
            )
            .await?;

        if let Some(err_text) = nav_result
            .get("errorText")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            let mut st = session.state.write().await;
            if let Some(tab) = st.tabs.get_mut(&tab_id) {
                tab.loading = false;
            }
            drop(st);
            session.emit_status().await;
            return Err(BrowserError::Cdp(format!("Navigation failed: {err_text}")));
        }

        // Wait briefly for initial load event without failing slow SPAs.
        if !validated.is_about_blank {
            let _ = timeout(NAVIGATION_SETTLE_TIMEOUT, async {
                loop {
                    match events.recv().await {
                        Ok(ev)
                            if ev.session_id.as_deref() == Some(session_id.as_str())
                                && matches!(
                                    ev.method.as_str(),
                                    "Page.loadEventFired" | "Page.frameStoppedLoading"
                                ) =>
                        {
                            break;
                        }
                        Ok(_) => continue,
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            })
            .await;
        }

        {
            let mut st = session.state.write().await;
            if let Some(tab) = st.tabs.get_mut(&tab_id) {
                tab.loading = false;
                tab.url = validated.raw.clone();
                tab.ax_generation = tab.ax_generation.saturating_add(1);
                tab.ax_refs.clear();
            }
        }
        session
            .refresh_tab_navigation_state(&client, &tab_id, &session_id)
            .await;
        session.sync_screencast().await;
        session.emit_status().await;

        let summary = {
            let st = session.state.read().await;
            st.tabs
                .get(&tab_id)
                .map(TabState::summary)
                .ok_or_else(|| BrowserError::TabNotFound(format!("Tab '{tab_id}' closed.")))?
        };
        Ok(NavigationResult {
            tab: summary,
            is_private_or_loopback: validated.is_private_or_loopback,
        })
    }

    pub(crate) async fn select_tab(
        &self,
        ctx: &SessionContext,
        tab_id: &str,
    ) -> Result<TabSummary, BrowserError> {
        let session = self
            .get_session(&ctx.project_id, &ctx.conversation_id)
            .await
            .ok_or(BrowserError::NotRunning)?;
        let _op = session.op_lock.lock().await;
        session.ensure_agent_allowed(&ctx.actor).await?;
        let client = session.existing_client().await?;

        let (target_id, summary) = {
            let mut st = session.state.write().await;
            let tab = st.tabs.get(tab_id).ok_or_else(|| {
                BrowserError::TabNotFound(format!("Tab '{tab_id}' was not found."))
            })?;
            let target_id = tab.target_id.clone();
            let summary = tab.summary();
            st.active_tab_id = Some(tab_id.to_owned());
            (target_id, summary)
        };

        let _ = client
            .call_default(
                None,
                "Target.activateTarget",
                json!({ "targetId": target_id }),
            )
            .await;
        session.sync_screencast().await;
        session.emit_status().await;
        Ok(summary)
    }

    pub(crate) async fn close_tab(
        &self,
        ctx: &SessionContext,
        tab_id: &str,
    ) -> Result<BrowserStatusSnapshot, BrowserError> {
        let session = self
            .get_session(&ctx.project_id, &ctx.conversation_id)
            .await
            .ok_or(BrowserError::NotRunning)?;
        let _op = session.op_lock.lock().await;
        session.ensure_agent_allowed(&ctx.actor).await?;
        let client = session.existing_client().await?;

        let target_id = {
            let mut st = session.state.write().await;
            let tab = st.tabs.remove(tab_id).ok_or_else(|| {
                BrowserError::TabNotFound(format!("Tab '{tab_id}' was not found."))
            })?;
            st.session_to_tab.remove(&tab.session_id);
            st.target_to_tab.remove(&tab.target_id);
            st.tab_order.retain(|id| id != tab_id);
            if st.active_tab_id.as_deref() == Some(tab_id) {
                st.active_tab_id = st.tab_order.last().cloned();
            }
            tab.target_id
        };

        let _ = client
            .call_default(None, "Target.closeTarget", json!({ "targetId": target_id }))
            .await;
        session.sync_screencast().await;
        let snap = session.status_snapshot().await;
        let _ = session.events_tx.send(BrowserUiEvent::Status(snap.clone()));
        Ok(snap)
    }

    pub(crate) async fn history(
        &self,
        ctx: &SessionContext,
        tab_id: Option<&str>,
        action: HistoryAction,
    ) -> Result<TabSummary, BrowserError> {
        let session = self
            .get_session(&ctx.project_id, &ctx.conversation_id)
            .await
            .ok_or(BrowserError::NotRunning)?;
        let _op = session.op_lock.lock().await;
        session.ensure_agent_allowed(&ctx.actor).await?;
        let client = session.existing_client().await?;
        let (tid, sid, _) = session.resolve_tab_session(tab_id).await?;

        match action {
            HistoryAction::Back | HistoryAction::Forward => {
                let hist = client
                    .call_default(Some(&sid), "Page.getNavigationHistory", json!({}))
                    .await?;
                let current_idx = hist
                    .get("currentIndex")
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                let entries = hist
                    .get("entries")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let next_idx = if action == HistoryAction::Back {
                    current_idx - 1
                } else {
                    current_idx + 1
                };
                if next_idx >= 0
                    && (next_idx as usize) < entries.len()
                    && let Some(entry_id) =
                        entries[next_idx as usize].get("id").and_then(Value::as_i64)
                {
                    client
                        .call_default(
                            Some(&sid),
                            "Page.navigateToHistoryEntry",
                            json!({ "entryId": entry_id }),
                        )
                        .await?;
                }
            }
            HistoryAction::Reload => {
                client
                    .call_default(Some(&sid), "Page.reload", json!({ "ignoreCache": false }))
                    .await?;
            }
            HistoryAction::HardReload => {
                client
                    .call_default(Some(&sid), "Page.reload", json!({ "ignoreCache": true }))
                    .await?;
            }
            HistoryAction::Stop => {
                client
                    .call_default(Some(&sid), "Page.stopLoading", json!({}))
                    .await?;
                let mut st = session.state.write().await;
                if let Some(tab) = st.tabs.get_mut(&tid) {
                    tab.loading = false;
                }
            }
        }

        session
            .refresh_tab_navigation_state(&client, &tid, &sid)
            .await;
        session.emit_status().await;

        let st = session.state.read().await;
        st.tabs
            .get(&tid)
            .map(TabState::summary)
            .ok_or_else(|| BrowserError::TabNotFound(format!("Tab '{tid}' closed.")))
    }

    pub(crate) async fn set_viewport(
        &self,
        ctx: &SessionContext,
        tab_id: Option<&str>,
        viewport_req: ViewportRequest,
    ) -> Result<TabSummary, BrowserError> {
        let session = self
            .get_session(&ctx.project_id, &ctx.conversation_id)
            .await
            .ok_or(BrowserError::NotRunning)?;
        let _op = session.op_lock.lock().await;
        session.ensure_agent_allowed(&ctx.actor).await?;
        let client = session.existing_client().await?;
        let (tid, sid, cur_vp) = session.resolve_tab_session(tab_id).await?;
        let next_vp = viewport_req.resolve(&cur_vp);
        apply_viewport_cdp(&client, &sid, &next_vp).await?;

        let summary = {
            let mut st = session.state.write().await;
            let tab = st
                .tabs
                .get_mut(&tid)
                .ok_or_else(|| BrowserError::TabNotFound(format!("Tab '{tid}' closed.")))?;
            tab.viewport = next_vp;
            tab.summary()
        };
        session.sync_screencast().await;
        session.emit_status().await;
        Ok(summary)
    }

    pub(crate) async fn dispatch_input(
        &self,
        ctx: &SessionContext,
        req: InputEventRequest,
    ) -> Result<(), BrowserError> {
        let session = self
            .get_session(&ctx.project_id, &ctx.conversation_id)
            .await
            .ok_or(BrowserError::NotRunning)?;
        session.ensure_agent_allowed(&ctx.actor).await?;
        let client = session.existing_client().await?;
        let (_, sid, vp) = session.resolve_tab_session(req.tab_id.as_deref()).await?;
        let x = req
            .x
            .unwrap_or(f64::from(vp.width) / 2.0)
            .clamp(0.0, f64::from(vp.width));
        let y = req
            .y
            .unwrap_or(f64::from(vp.height) / 2.0)
            .clamp(0.0, f64::from(vp.height));
        let button = normalize_mouse_button(req.button.as_deref());
        let modifiers = req.modifiers.unwrap_or(0);
        let click_count = req.click_count.unwrap_or(1).clamp(1, 3);

        match req.kind.to_ascii_lowercase().as_str() {
            "click" => {
                dispatch_mouse_click(&client, &sid, x, y, button, 1, modifiers).await?;
            }
            "dblclick" => {
                dispatch_mouse_click(&client, &sid, x, y, button, 2, modifiers).await?;
            }
            "move" => {
                client
                    .call_default(
                        Some(&sid),
                        "Input.dispatchMouseEvent",
                        json!({
                            "type": "mouseMoved",
                            "x": x,
                            "y": y,
                            "modifiers": modifiers,
                        }),
                    )
                    .await?;
            }
            "down" => {
                client
                    .call_default(
                        Some(&sid),
                        "Input.dispatchMouseEvent",
                        json!({
                            "type": "mousePressed",
                            "x": x,
                            "y": y,
                            "button": button,
                            "clickCount": click_count,
                            "modifiers": modifiers,
                        }),
                    )
                    .await?;
            }
            "up" => {
                client
                    .call_default(
                        Some(&sid),
                        "Input.dispatchMouseEvent",
                        json!({
                            "type": "mouseReleased",
                            "x": x,
                            "y": y,
                            "button": button,
                            "clickCount": click_count,
                            "modifiers": modifiers,
                        }),
                    )
                    .await?;
            }
            "wheel" => {
                client
                    .call_default(
                        Some(&sid),
                        "Input.dispatchMouseEvent",
                        json!({
                            "type": "mouseWheel",
                            "x": x,
                            "y": y,
                            "deltaX": req.delta_x.unwrap_or(0.0),
                            "deltaY": req.delta_y.unwrap_or(0.0),
                            "modifiers": modifiers,
                        }),
                    )
                    .await?;
            }
            "key" => {
                let key_name = req
                    .key
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| BrowserError::InvalidRequest("key is required".to_owned()))?;
                let mut desc = parse_key_chord(key_name);
                desc.modifiers |= modifiers;
                if (desc.modifiers & (1 | 2 | 4)) != 0 {
                    desc.text = None;
                }
                if let Some(code) = req.code.filter(|s| !s.is_empty()) {
                    desc.code = code;
                }
                dispatch_key_descriptor(&client, &sid, &desc).await?;
            }
            "text" => {
                let text = req.text.unwrap_or_default();
                if !text.is_empty() {
                    client
                        .call_default(Some(&sid), "Input.insertText", json!({ "text": text }))
                        .await?;
                }
            }
            other => {
                return Err(BrowserError::InvalidRequest(format!(
                    "Unsupported input event kind '{other}'."
                )));
            }
        }
        Ok(())
    }

    pub(crate) async fn snapshot(
        &self,
        ctx: &SessionContext,
        req: SnapshotRequest,
    ) -> Result<SnapshotResult, BrowserError> {
        let session = self
            .get_session(&ctx.project_id, &ctx.conversation_id)
            .await
            .ok_or(BrowserError::NotRunning)?;
        let client = session.existing_client().await?;
        let (tid, sid, _) = session.resolve_tab_session(req.tab_id.as_deref()).await?;

        let raw_tree = client
            .call_default(Some(&sid), "Accessibility.getFullAXTree", json!({}))
            .await?;

        let max_elements = req.max_elements.unwrap_or(DEFAULT_MAX_ELEMENTS);
        let next_gen = {
            let mut st = session.state.write().await;
            let tab = st
                .tabs
                .get_mut(&tid)
                .ok_or_else(|| BrowserError::TabNotFound(format!("Tab '{tid}' closed.")))?;
            tab.ax_generation = tab.ax_generation.saturating_add(1);
            tab.ax_generation
        };

        let pruned = prune_ax_tree(&raw_tree, next_gen, max_elements, req.include_text);

        let text_excerpt = if req.include_text {
            eval_string_capped(
                &client,
                &sid,
                "document.body ? (document.body.innerText || '').slice(0, 8192) : ''",
                8192,
            )
            .await
            .ok()
            .filter(|s| !s.trim().is_empty())
        } else {
            None
        };

        session
            .refresh_tab_navigation_state(&client, &tid, &sid)
            .await;

        let (url, title) = {
            let mut st = session.state.write().await;
            let tab = st
                .tabs
                .get_mut(&tid)
                .ok_or_else(|| BrowserError::TabNotFound(format!("Tab '{tid}' closed.")))?;
            tab.ax_refs = pruned.refs;
            (tab.url.clone(), tab.title.clone())
        };

        Ok(SnapshotResult {
            tab_id: tid,
            url,
            title,
            generation: pruned.generation,
            total_nodes: pruned.total_nodes,
            elements: pruned.elements,
            compact_tree: pruned.compact_tree,
            text_excerpt,
        })
    }

    pub(crate) async fn click_target(
        &self,
        ctx: &SessionContext,
        req: ClickRequest,
    ) -> Result<ClickResult, BrowserError> {
        let session = self
            .get_session(&ctx.project_id, &ctx.conversation_id)
            .await
            .ok_or(BrowserError::NotRunning)?;
        let _op = session.op_lock.lock().await;
        session.ensure_agent_allowed(&ctx.actor).await?;
        let client = session.existing_client().await?;
        let (tid, sid, _) = session.resolve_tab_session(req.tab_id.as_deref()).await?;

        let ((x, y), rect) = resolve_click_point(
            &session,
            &client,
            &tid,
            &sid,
            req.r#ref.as_deref(),
            req.selector.as_deref(),
            req.x,
            req.y,
        )
        .await?;

        let button = normalize_mouse_button(req.button.as_deref());
        let clicks = if req.double_click { 2 } else { 1 };
        dispatch_mouse_click(&client, &sid, x, y, button, clicks, 0).await?;

        sleep(Duration::from_millis(120)).await;
        session
            .refresh_tab_navigation_state(&client, &tid, &sid)
            .await;
        session.emit_status().await;

        let (url, title) = {
            let st = session.state.read().await;
            st.tabs
                .get(&tid)
                .map(|t| (t.url.clone(), t.title.clone()))
                .unwrap_or_default()
        };

        Ok(ClickResult {
            tab_id: tid,
            x,
            y,
            url,
            title,
            rect,
        })
    }

    pub(crate) async fn type_target(
        &self,
        ctx: &SessionContext,
        req: TypeRequest,
    ) -> Result<TypeResult, BrowserError> {
        let session = self
            .get_session(&ctx.project_id, &ctx.conversation_id)
            .await
            .ok_or(BrowserError::NotRunning)?;
        let _op = session.op_lock.lock().await;
        session.ensure_agent_allowed(&ctx.actor).await?;
        let client = session.existing_client().await?;
        let (tid, sid, _) = session.resolve_tab_session(req.tab_id.as_deref()).await?;

        let mut is_password = false;
        let mut rect = None;
        if req.r#ref.is_some() || req.selector.is_some() {
            let (resolved_pw, resolved_rect) = focus_target(
                &session,
                &client,
                &tid,
                &sid,
                req.r#ref.as_deref(),
                req.selector.as_deref(),
            )
            .await?;
            is_password = resolved_pw;
            rect = resolved_rect;
        }

        if !is_password || rect.is_none() {
            let (active_pw, active_rect) = active_element_info(&client, &sid).await;
            if !is_password {
                is_password = active_pw;
            }
            if rect.is_none() {
                rect = active_rect;
            }
        }

        if req.clear {
            // Select all & backspace via native keyboard events so controlled frameworks update.
            let select_all = parse_key_chord("Control+a");
            let _ = dispatch_key_descriptor(&client, &sid, &select_all).await;
            let backspace = parse_key_chord("Backspace");
            let _ = dispatch_key_descriptor(&client, &sid, &backspace).await;
        }

        if !req.text.is_empty() {
            client
                .call_default(Some(&sid), "Input.insertText", json!({ "text": req.text }))
                .await?;
        }

        if req.submit {
            let enter = parse_key_chord("Enter");
            dispatch_key_descriptor(&client, &sid, &enter).await?;
        }

        Ok(TypeResult {
            tab_id: tid,
            typed_chars: req.text.chars().count(),
            redacted: is_password,
            submitted: req.submit,
            rect,
        })
    }

    pub(crate) async fn press_key(
        &self,
        ctx: &SessionContext,
        req: PressKeyRequest,
    ) -> Result<PressKeyResult, BrowserError> {
        let session = self
            .get_session(&ctx.project_id, &ctx.conversation_id)
            .await
            .ok_or(BrowserError::NotRunning)?;
        let _op = session.op_lock.lock().await;
        session.ensure_agent_allowed(&ctx.actor).await?;
        let client = session.existing_client().await?;
        let (tid, sid, _) = session.resolve_tab_session(req.tab_id.as_deref()).await?;

        if req.r#ref.is_some() || req.selector.is_some() {
            let _ = focus_target(
                &session,
                &client,
                &tid,
                &sid,
                req.r#ref.as_deref(),
                req.selector.as_deref(),
            )
            .await?;
        }

        let trimmed = req.key.trim();
        if trimmed.is_empty() {
            return Err(BrowserError::InvalidRequest(
                "key must not be empty".to_owned(),
            ));
        }
        let desc = parse_key_chord(trimmed);
        dispatch_key_descriptor(&client, &sid, &desc).await?;

        Ok(PressKeyResult {
            tab_id: tid,
            key: trimmed.to_owned(),
        })
    }

    pub(crate) async fn scroll(
        &self,
        ctx: &SessionContext,
        req: ScrollRequest,
    ) -> Result<ScrollResult, BrowserError> {
        let session = self
            .get_session(&ctx.project_id, &ctx.conversation_id)
            .await
            .ok_or(BrowserError::NotRunning)?;
        let _op = session.op_lock.lock().await;
        session.ensure_agent_allowed(&ctx.actor).await?;
        let client = session.existing_client().await?;
        let (tid, sid, vp) = session.resolve_tab_session(req.tab_id.as_deref()).await?;

        let (x, y) = if req.r#ref.is_some() || req.selector.is_some() {
            resolve_click_point(
                &session,
                &client,
                &tid,
                &sid,
                req.r#ref.as_deref(),
                req.selector.as_deref(),
                None,
                None,
            )
            .await?
            .0
        } else {
            (f64::from(vp.width) / 2.0, f64::from(vp.height) / 2.0)
        };

        client
            .call_default(
                Some(&sid),
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mouseWheel",
                    "x": x,
                    "y": y,
                    "deltaX": req.dx,
                    "deltaY": req.dy,
                }),
            )
            .await?;

        Ok(ScrollResult {
            tab_id: tid,
            dx: req.dx,
            dy: req.dy,
        })
    }

    pub(crate) async fn wait_for(
        &self,
        ctx: &SessionContext,
        req: WaitRequest,
    ) -> Result<WaitResult, BrowserError> {
        if req.url_contains.is_none() && req.text.is_none() && req.selector.is_none() {
            return Err(BrowserError::InvalidRequest(
                "At least one of url_contains, text, or selector must be provided.".to_owned(),
            ));
        }

        let session = self
            .get_session(&ctx.project_id, &ctx.conversation_id)
            .await
            .ok_or(BrowserError::NotRunning)?;
        let client = session.existing_client().await?;
        let (tid, sid, _) = session.resolve_tab_session(req.tab_id.as_deref()).await?;

        let timeout_ms = req
            .timeout_ms
            .unwrap_or(DEFAULT_WAIT_TIMEOUT_MS)
            .clamp(200, MAX_WAIT_TIMEOUT_MS);
        let started = Instant::now();
        let deadline = started + Duration::from_millis(timeout_ms);

        let url_json = serde_json::to_string(&req.url_contains).unwrap_or_else(|_| "null".into());
        let text_json = serde_json::to_string(&req.text).unwrap_or_else(|_| "null".into());
        let sel_json = serde_json::to_string(&req.selector).unwrap_or_else(|_| "null".into());
        let probe_script = format!(
            "(() => {{\
                const u = {url_json};\
                const t = {text_json};\
                const s = {sel_json};\
                const url = String(location.href || '');\
                const title = String(document.title || '');\
                const okU = !u || url.includes(u);\
                const okT = !t || ((document.body && document.body.innerText) || '').includes(t);\
                const okS = !s || Boolean(document.querySelector(s));\
                return {{ matched: okU && okT && okS, url, title }};\
            }})()"
        );

        loop {
            if let Ok(res) = client
                .call(
                    Some(&sid),
                    "Runtime.evaluate",
                    json!({ "expression": probe_script, "returnByValue": true }),
                    Duration::from_secs(3),
                )
                .await
                && let Some(val) = res.get("result").and_then(|r| r.get("value"))
                && val.get("matched").and_then(Value::as_bool) == Some(true)
            {
                let url = val
                    .get("url")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let title = val
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                return Ok(WaitResult {
                    tab_id: tid,
                    matched: true,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    url,
                    title,
                });
            }

            if Instant::now() >= deadline {
                return Err(BrowserError::Timeout(format!(
                    "Timed out after {timeout_ms}ms waiting for page condition."
                )));
            }
            sleep(WAIT_POLL_INTERVAL).await;
        }
    }

    pub(crate) async fn eval_js(
        &self,
        ctx: &SessionContext,
        req: EvalRequest,
    ) -> Result<EvalResult, BrowserError> {
        if req.script.trim().is_empty() {
            return Err(BrowserError::InvalidRequest(
                "script must not be empty".to_owned(),
            ));
        }
        let session = self
            .get_session(&ctx.project_id, &ctx.conversation_id)
            .await
            .ok_or(BrowserError::NotRunning)?;
        let _op = session.op_lock.lock().await;
        session.ensure_agent_allowed(&ctx.actor).await?;
        let client = session.existing_client().await?;
        let (tid, sid, _) = session.resolve_tab_session(req.tab_id.as_deref()).await?;

        let raw = client
            .call(
                Some(&sid),
                "Runtime.evaluate",
                json!({
                    "expression": req.script,
                    "awaitPromise": true,
                    "returnByValue": true,
                    "timeout": EVAL_TIMEOUT.as_millis() as u64,
                }),
                EVAL_TIMEOUT,
            )
            .await?;

        if let Some(exc) = raw.get("exceptionDetails") {
            let msg = extract_exception_text(Some(exc));
            return Ok(EvalResult {
                tab_id: tid,
                value: Value::Null,
                text: String::new(),
                truncated: false,
                exception: Some(truncate_bytes_utf8(&msg, MAX_EVAL_OUTPUT_BYTES).0),
            });
        }

        let result_obj = raw.get("result");
        let raw_val = result_obj
            .and_then(|r| r.get("value"))
            .cloned()
            .unwrap_or_else(|| {
                result_obj
                    .and_then(|r| r.get("description"))
                    .cloned()
                    .unwrap_or(Value::Null)
            });

        let serialized = match &raw_val {
            Value::String(s) => s.clone(),
            other => serde_json::to_string(other).unwrap_or_default(),
        };
        let (capped_text, truncated) = truncate_bytes_utf8(&serialized, MAX_EVAL_OUTPUT_BYTES);
        let capped_value = if truncated {
            Value::String(capped_text.clone())
        } else {
            raw_val
        };

        Ok(EvalResult {
            tab_id: tid,
            value: capped_value,
            text: capped_text,
            truncated,
            exception: None,
        })
    }

    pub(crate) async fn screenshot(
        &self,
        ctx: &SessionContext,
        req: ScreenshotRequest,
    ) -> Result<ScreenshotBytes, BrowserError> {
        let session = self
            .get_session(&ctx.project_id, &ctx.conversation_id)
            .await
            .ok_or(BrowserError::NotRunning)?;
        let client = session.existing_client().await?;
        let (tid, sid, vp) = session.resolve_tab_session(req.tab_id.as_deref()).await?;

        let mut params = json!({ "format": "png" });
        let mut out_w = vp.width;
        let mut out_h = vp.height;
        let mut shot_rect = None;

        if req.r#ref.is_some() || req.selector.is_some() {
            let rect = resolve_element_rect(
                &session,
                &client,
                &tid,
                &sid,
                req.r#ref.as_deref(),
                req.selector.as_deref(),
            )
            .await?;
            let (scroll_x, scroll_y) = page_scroll_offset(&client, &sid).await;
            shot_rect = Some([rect.x, rect.y, rect.width, rect.height]);
            let clip_x = (rect.x + scroll_x).max(0.0);
            let clip_y = (rect.y + scroll_y).max(0.0);
            let clip_w = rect.width.clamp(1.0, 3840.0);
            let clip_h = rect.height.clamp(1.0, MAX_FULL_PAGE_HEIGHT);
            params["captureBeyondViewport"] = json!(true);
            params["clip"] = json!({
                "x": clip_x,
                "y": clip_y,
                "width": clip_w,
                "height": clip_h,
                "scale": 1.0,
            });
            out_w = clip_w.round() as u32;
            out_h = clip_h.round() as u32;
        } else if req.full_page {
            if let Ok(metrics) = client
                .call_default(Some(&sid), "Page.getLayoutMetrics", json!({}))
                .await
                && let Some(content) = metrics
                    .get("cssContentSize")
                    .or_else(|| metrics.get("contentSize"))
            {
                let cw = content
                    .get("width")
                    .and_then(Value::as_f64)
                    .unwrap_or(f64::from(vp.width))
                    .clamp(1.0, 3840.0);
                let ch = content
                    .get("height")
                    .and_then(Value::as_f64)
                    .unwrap_or(f64::from(vp.height))
                    .clamp(1.0, MAX_FULL_PAGE_HEIGHT);
                params["captureBeyondViewport"] = json!(true);
                params["clip"] = json!({
                    "x": 0.0,
                    "y": 0.0,
                    "width": cw,
                    "height": ch,
                    "scale": 1.0,
                });
                out_w = cw.round() as u32;
                out_h = ch.round() as u32;
            } else {
                params["captureBeyondViewport"] = json!(true);
            }
        }

        let res = client
            .call(
                Some(&sid),
                "Page.captureScreenshot",
                params,
                Duration::from_secs(15),
            )
            .await?;
        let b64 = res.get("data").and_then(Value::as_str).ok_or_else(|| {
            BrowserError::Cdp("Page.captureScreenshot returned no data".to_owned())
        })?;
        let png_bytes = BASE64
            .decode(b64)
            .map_err(|_| BrowserError::Cdp("invalid base64 PNG from CDP".to_owned()))?;

        let (url, title) = {
            let st = session.state.read().await;
            st.tabs
                .get(&tid)
                .map(|t| (t.url.clone(), t.title.clone()))
                .unwrap_or_default()
        };

        Ok(ScreenshotBytes {
            tab_id: tid,
            png_bytes,
            width: out_w,
            height: out_h,
            url,
            title,
            full_page: req.full_page,
            rect: shot_rect,
        })
    }

    pub(crate) async fn pick_element(
        &self,
        ctx: &SessionContext,
        req: PickElementRequest,
    ) -> Result<PickedElement, BrowserError> {
        let session = self
            .get_session(&ctx.project_id, &ctx.conversation_id)
            .await
            .ok_or(BrowserError::NotRunning)?;
        let client = session.existing_client().await?;
        let (tid, sid, vp) = session.resolve_tab_session(req.tab_id.as_deref()).await?;

        let x = req.x.clamp(0.0, f64::from(vp.width));
        let y = req.y.clamp(0.0, f64::from(vp.height));

        let script = format!(
            "(() => {{\
                const el = document.elementFromPoint({x}, {y});\
                if (!el) return null;\
                const cssEscape = (s) => (window.CSS && CSS.escape) ? CSS.escape(s) : String(s).replace(/[^a-zA-Z0-9_-]/g, '\\\\$&');\
                const buildSelector = (node) => {{\
                    if (node.id) return '#' + cssEscape(node.id);\
                    const parts = [];\
                    let cur = node;\
                    while (cur && cur.nodeType === 1 && parts.length < 6) {{\
                        let part = cur.tagName.toLowerCase();\
                        if (cur.id) {{ parts.unshift('#' + cssEscape(cur.id)); break; }}\
                        const parent = cur.parentElement;\
                        if (parent) {{\
                            const same = Array.from(parent.children).filter(c => c.tagName === cur.tagName);\
                            if (same.length > 1) part += ':nth-of-type(' + (same.indexOf(cur) + 1) + ')';\
                        }}\
                        parts.unshift(part);\
                        cur = parent;\
                    }}\
                    return parts.join(' > ');\
                }};\
                const r = el.getBoundingClientRect();\
                const cs = window.getComputedStyle(el);\
                const styles = {{\
                    display: cs.display,\
                    position: cs.position,\
                    color: cs.color,\
                    backgroundColor: cs.backgroundColor,\
                    fontSize: cs.fontSize,\
                    fontFamily: cs.fontFamily,\
                    fontWeight: cs.fontWeight,\
                    padding: cs.padding,\
                    margin: cs.margin,\
                    border: cs.border,\
                    borderRadius: cs.borderRadius,\
                    zIndex: cs.zIndex,\
                    opacity: cs.opacity\
                }};\
                return {{\
                    selector: buildSelector(el),\
                    tag: el.tagName.toLowerCase(),\
                    id: String(el.id || ''),\
                    classes: Array.from(el.classList || []).slice(0, 20),\
                    role: String(el.getAttribute('role') || ''),\
                    text: String(el.innerText || el.textContent || '').trim().slice(0, 500),\
                    outer_html: String(el.outerHTML || '').slice(0, 2048),\
                    rect: {{ x: r.left, y: r.top, width: r.width, height: r.height }},\
                    scroll_x: window.scrollX || window.pageXOffset || 0,\
                    scroll_y: window.scrollY || window.pageYOffset || 0,\
                    computed_styles: styles\
                }};\
            }})()"
        );

        let eval = client
            .call_default(
                Some(&sid),
                "Runtime.evaluate",
                json!({ "expression": script, "returnByValue": true }),
            )
            .await?;
        let val = eval
            .get("result")
            .and_then(|r| r.get("value"))
            .filter(|v| v.is_object())
            .ok_or_else(|| {
                BrowserError::ElementNotFound(format!("No element found at ({x:.0}, {y:.0})."))
            })?;

        let rect = ElementRect {
            x: val["rect"]["x"].as_f64().unwrap_or(x),
            y: val["rect"]["y"].as_f64().unwrap_or(y),
            width: val["rect"]["width"].as_f64().unwrap_or(64.0).max(1.0),
            height: val["rect"]["height"].as_f64().unwrap_or(32.0).max(1.0),
        };
        let scroll_x = val["scroll_x"].as_f64().unwrap_or(0.0).max(0.0);
        let scroll_y = val["scroll_y"].as_f64().unwrap_or(0.0).max(0.0);

        // Capture a cropped PNG screenshot around the element in document coordinates
        // (8px margin, accounting for page scroll offset via captureBeyondViewport).
        let pad = 8.0;
        let clip_x = (rect.x + scroll_x - pad).max(0.0);
        let clip_y = (rect.y + scroll_y - pad).max(0.0);
        let clip_w = ((rect.x + scroll_x + rect.width + pad) - clip_x).clamp(1.0, 3840.0);
        let clip_h =
            ((rect.y + scroll_y + rect.height + pad) - clip_y).clamp(1.0, MAX_FULL_PAGE_HEIGHT);

        let shot = client
            .call_default(
                Some(&sid),
                "Page.captureScreenshot",
                json!({
                    "format": "png",
                    "captureBeyondViewport": true,
                    "clip": {
                        "x": clip_x,
                        "y": clip_y,
                        "width": clip_w,
                        "height": clip_h,
                        "scale": 1.0,
                    }
                }),
            )
            .await?;
        let b64 = shot
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| BrowserError::Cdp("Failed to capture element crop PNG".to_owned()))?;
        let png_bytes = BASE64
            .decode(b64)
            .map_err(|_| BrowserError::Cdp("Invalid base64 crop PNG from CDP".to_owned()))?;

        let classes = val["classes"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default();

        Ok(PickedElement {
            tab_id: tid,
            selector: val["selector"].as_str().unwrap_or("").to_owned(),
            tag: val["tag"].as_str().unwrap_or("").to_owned(),
            id: val["id"].as_str().unwrap_or("").to_owned(),
            classes,
            role: val["role"].as_str().unwrap_or("").to_owned(),
            text: val["text"].as_str().unwrap_or("").to_owned(),
            outer_html: val["outer_html"].as_str().unwrap_or("").to_owned(),
            rect,
            computed_styles: val["computed_styles"].clone(),
            png_bytes,
        })
    }

    pub(crate) async fn diagnostics(
        &self,
        ctx: &SessionContext,
        tab_id: Option<&str>,
        kind: DiagnosticsKind,
        clear: bool,
        limit: Option<usize>,
    ) -> Result<DiagnosticsResult, BrowserError> {
        let session = self
            .get_session(&ctx.project_id, &ctx.conversation_id)
            .await
            .ok_or(BrowserError::NotRunning)?;
        let (tid, _, _) = session.resolve_tab_session(tab_id).await?;
        let max_items = limit.unwrap_or(200).clamp(1, 200);

        let result = {
            let mut st = session.state.write().await;
            let tab = st
                .tabs
                .get_mut(&tid)
                .ok_or_else(|| BrowserError::TabNotFound(format!("Tab '{tid}' was not found.")))?;

            let console = match kind {
                DiagnosticsKind::All | DiagnosticsKind::Console => {
                    let len = tab.console_logs.len();
                    let start = len.saturating_sub(max_items);
                    let items: Vec<_> = tab.console_logs.iter().skip(start).cloned().collect();
                    if clear {
                        tab.console_logs.clear();
                        tab.console_seq = tab.console_seq.saturating_add(1);
                    }
                    items
                }
                DiagnosticsKind::Network => Vec::new(),
            };

            let network = match kind {
                DiagnosticsKind::All | DiagnosticsKind::Network => {
                    let len = tab.network_logs.len();
                    let start = len.saturating_sub(max_items);
                    let items: Vec<_> = tab.network_logs.iter().skip(start).cloned().collect();
                    if clear {
                        tab.network_logs.clear();
                        tab.network_seq = tab.network_seq.saturating_add(1);
                    }
                    items
                }
                DiagnosticsKind::Console => Vec::new(),
            };

            DiagnosticsResult {
                tab_id: tid,
                console,
                network,
            }
        };

        if clear {
            session.emit_status().await;
        }

        Ok(result)
    }

    pub(crate) async fn handle_dialog(
        &self,
        ctx: &SessionContext,
        req: DialogRequest,
    ) -> Result<(), BrowserError> {
        let session = self
            .get_session(&ctx.project_id, &ctx.conversation_id)
            .await
            .ok_or(BrowserError::NotRunning)?;
        session.ensure_agent_allowed(&ctx.actor).await?;
        let client = session.existing_client().await?;
        let (tid, sid, _) = session.resolve_tab_session(req.tab_id.as_deref()).await?;

        let mut params = json!({ "accept": req.accept });
        if let Some(prompt) = req.prompt_text {
            params["promptText"] = json!(prompt);
        }
        client
            .call_default(Some(&sid), "Page.handleJavaScriptDialog", params)
            .await?;

        {
            let mut st = session.state.write().await;
            if let Some(tab) = st.tabs.get_mut(&tid) {
                tab.pending_dialog = None;
            }
        }
        let _ = session.events_tx.send(BrowserUiEvent::Dialog {
            tab_id: tid,
            dialog: None,
        });
        session.emit_status().await;
        Ok(())
    }

    pub(crate) async fn set_control_mode(
        &self,
        ctx: &SessionContext,
        mode: ControlMode,
    ) -> Result<BrowserStatusSnapshot, BrowserError> {
        let session = self
            .get_or_create_session(
                &ctx.project_id,
                &ctx.conversation_id,
                &ctx.private_state_dir,
            )
            .await?;
        {
            let mut st = session.state.write().await;
            st.control_mode = mode;
        }
        let _ = session
            .events_tx
            .send(BrowserUiEvent::ControlMode { control_mode: mode });
        let snap = session.status_snapshot().await;
        let _ = session.events_tx.send(BrowserUiEvent::Status(snap.clone()));
        Ok(snap)
    }

    pub(crate) async fn shutdown_session(&self, project_id: &str, conversation_id: &str) {
        let session = {
            let mut map = self.sessions.write().await;
            map.remove(&(project_id.to_owned(), conversation_id.to_owned()))
        };
        if let Some(session) = session {
            session.shutdown().await;
        }
    }

    #[allow(dead_code)]
    pub(crate) async fn shutdown_all(&self) {
        self.shutting_down.store(true, Ordering::Release);
        let sessions: Vec<Arc<ConversationBrowser>> = {
            let mut map = self.sessions.write().await;
            map.drain().map(|(_, s)| s).collect()
        };
        for session in sessions {
            session.shutdown().await;
        }
    }

    /// Unified agent tool dispatcher implementing all 12 `lab_browser_*` tools.
    /// Records the action and emits live SSE `agent_action` events so human
    /// users can observe agent browser activity in real time.
    #[allow(dead_code, clippy::too_many_arguments)]
    pub(crate) async fn execute_agent_tool(
        &self,
        project_id: &str,
        conv_id: &str,
        workspace_dir: &Path,
        private_state_dir: &Path,
        actor_label: &str,
        tool_name: &str,
        args: Value,
    ) -> Result<Value, String> {
        let invocation_id = self.next_agent_action_id()?;
        let ctx = SessionContext {
            project_id: project_id.to_owned(),
            conversation_id: conv_id.to_owned(),
            private_state_dir: private_state_dir.to_path_buf(),
            actor: Actor::Agent(actor_label.to_owned()),
        };

        let actor_name = ctx.actor.label().unwrap_or(actor_label).to_owned();
        let pre_summary = pre_action_summary(tool_name, &args);
        let requested_tab_id = args
            .get("tab_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let is_read_only_tabs = tool_name == "lab_browser_tabs"
            && args
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or("list")
                .eq_ignore_ascii_case("list");
        let mutating_tool = !is_read_only_tabs
            && !matches!(
                tool_name,
                "lab_browser_snapshot"
                    | "lab_browser_wait"
                    | "lab_browser_screenshot"
                    | "lab_browser_console"
            );

        let mut started_action = None;
        let running_tab_id = if let Some(session) = self.get_session(project_id, conv_id).await {
            if mutating_tool && let Err(err) = session.ensure_agent_allowed(&ctx.actor).await {
                return Err(err.to_string());
            }
            let tid = {
                let mut st = session.state.write().await;
                let tid = requested_tab_id
                    .as_ref()
                    .filter(|id| st.tabs.contains_key(id.as_str()))
                    .cloned()
                    .or_else(|| st.active_tab_id.clone());
                let start_record = AgentActionSummary {
                    action_id: Some(invocation_id),
                    actor: actor_name.clone(),
                    tool: tool_name.to_owned(),
                    summary: pre_summary.clone(),
                    tab_id: tid.clone(),
                    ok: true,
                    error: None,
                    phase: Some("running".to_owned()),
                    rect: None,
                    timestamp_ms: now_ms(),
                };
                if let Some(ref active_tid) = tid
                    && let Some(tab) = st.tabs.get_mut(active_tid)
                {
                    tab.agent_active = true;
                    tab.agent_label = Some(pre_summary.clone());
                }
                st.last_agent_action = Some(start_record.clone());
                self.record_agent_action(project_id, &start_record, None);
                started_action = Some(start_record.clone());
                let _ = session
                    .events_tx
                    .send(BrowserUiEvent::AgentAction(start_record));
                tid
            };
            session.emit_status().await;
            tid
        } else {
            None
        };

        let result = self
            .dispatch_agent_tool(&ctx, workspace_dir, tool_name, args)
            .await;

        let (ok, summary, tab_id, rect, err_msg, output) = match result {
            Ok((val, summary, tid, rect)) => (true, summary, tid, rect, None, Ok(val)),
            Err(err) => {
                let msg = err.to_string();
                let summary = format!("{tool_name} failed ({})", err.code());
                (
                    false,
                    summary,
                    running_tab_id.clone(),
                    None,
                    Some(msg.clone()),
                    Err(msg),
                )
            }
        };

        if let Some(session) = self.get_session(project_id, conv_id).await {
            let record = AgentActionSummary {
                action_id: Some(invocation_id),
                actor: actor_name,
                tool: tool_name.to_owned(),
                summary,
                tab_id: tab_id.clone(),
                ok,
                error: err_msg,
                phase: Some(if ok { "done" } else { "error" }.to_owned()),
                rect,
                timestamp_ms: now_ms(),
            };
            self.record_agent_action(project_id, &record, started_action.as_ref());
            {
                let mut st = session.state.write().await;
                if let Some(ref prev_tid) = running_tab_id
                    && let Some(tab) = st.tabs.get_mut(prev_tid)
                {
                    tab.agent_active = false;
                    tab.agent_label = None;
                }
                if let Some(ref done_tid) = tab_id
                    && let Some(tab) = st.tabs.get_mut(done_tid)
                {
                    tab.agent_active = false;
                    tab.agent_label = None;
                }
                st.last_agent_action = Some(record.clone());
            }
            let _ = session.events_tx.send(BrowserUiEvent::AgentAction(record));
            session.emit_status().await;
        }

        output
    }

    async fn dispatch_agent_tool(
        &self,
        ctx: &SessionContext,
        workspace_dir: &Path,
        tool_name: &str,
        args: Value,
    ) -> Result<(Value, String, Option<String>, Option<[f64; 4]>), BrowserError> {
        match tool_name {
            "lab_browser_open" => {
                let req: OpenRequest = parse_tool_args(args)?;
                let log_url = redact_url_for_log(&req.url);
                let nav = self.open_or_navigate(ctx, req).await?;
                let tid = nav.tab.tab_id.clone();
                Ok((
                    serde_json::to_value(&nav).unwrap_or(Value::Null),
                    format!("open {log_url}"),
                    Some(tid),
                    None,
                ))
            }
            "lab_browser_snapshot" => {
                let req: SnapshotRequest = parse_tool_args(args)?;
                let snap = self.snapshot(ctx, req).await?;
                let summary = format!(
                    "snapshot gen={} ({} elements)",
                    snap.generation,
                    snap.elements.len()
                );
                let tid = snap.tab_id.clone();
                Ok((
                    serde_json::to_value(&snap).unwrap_or(Value::Null),
                    summary,
                    Some(tid),
                    None,
                ))
            }
            "lab_browser_click" => {
                let req: ClickRequest = parse_tool_args(args)?;
                let target_desc = req
                    .r#ref
                    .clone()
                    .or_else(|| req.selector.clone())
                    .unwrap_or_else(|| {
                        format!("({:.0},{:.0})", req.x.unwrap_or(0.0), req.y.unwrap_or(0.0))
                    });
                let res = self.click_target(ctx, req).await?;
                let tid = res.tab_id.clone();
                let rect = res.rect;
                Ok((
                    serde_json::to_value(&res).unwrap_or(Value::Null),
                    format!("click {target_desc}"),
                    Some(tid),
                    rect,
                ))
            }
            "lab_browser_type" => {
                let req: TypeRequest = parse_tool_args(args)?;
                let raw_text = req.text.clone();
                let res = self.type_target(ctx, req).await?;
                let preview = redact_text_for_activity(&raw_text, res.redacted);
                let tid = res.tab_id.clone();
                let rect = res.rect;
                Ok((
                    serde_json::to_value(&res).unwrap_or(Value::Null),
                    format!("type \"{preview}\""),
                    Some(tid),
                    rect,
                ))
            }
            "lab_browser_press" => {
                let req: PressKeyRequest = parse_tool_args(args)?;
                let key = req.key.clone();
                let res = self.press_key(ctx, req).await?;
                let tid = res.tab_id.clone();
                Ok((
                    serde_json::to_value(&res).unwrap_or(Value::Null),
                    format!("press {key}"),
                    Some(tid),
                    None,
                ))
            }
            "lab_browser_scroll" => {
                let req: ScrollRequest = parse_tool_args(args)?;
                let res = self.scroll(ctx, req).await?;
                let tid = res.tab_id.clone();
                let summary = format!("scroll ({:.0}, {:.0})", res.dx, res.dy);
                Ok((
                    serde_json::to_value(&res).unwrap_or(Value::Null),
                    summary,
                    Some(tid),
                    None,
                ))
            }
            "lab_browser_wait" => {
                let req: WaitRequest = parse_tool_args(args)?;
                let res = self.wait_for(ctx, req).await?;
                let tid = res.tab_id.clone();
                let summary = format!("wait matched ({}ms)", res.elapsed_ms);
                Ok((
                    serde_json::to_value(&res).unwrap_or(Value::Null),
                    summary,
                    Some(tid),
                    None,
                ))
            }
            "lab_browser_eval" => {
                let req: EvalRequest = parse_tool_args(args)?;
                let res = self.eval_js(ctx, req).await?;
                let tid = res.tab_id.clone();
                Ok((
                    serde_json::to_value(&res).unwrap_or(Value::Null),
                    "eval JavaScript".to_owned(),
                    Some(tid),
                    None,
                ))
            }
            "lab_browser_screenshot" => {
                #[derive(Deserialize, Default)]
                struct AgentShotArgs {
                    #[serde(default)]
                    tab_id: Option<String>,
                    #[serde(default)]
                    full_page: bool,
                    #[serde(default)]
                    r#ref: Option<String>,
                    #[serde(default)]
                    selector: Option<String>,
                    #[serde(default)]
                    label: Option<String>,
                }
                let parsed: AgentShotArgs = parse_tool_args(args)?;
                let label = parsed.label.clone();
                let req = ScreenshotRequest {
                    tab_id: parsed.tab_id,
                    full_page: parsed.full_page,
                    r#ref: parsed.r#ref,
                    selector: parsed.selector,
                };
                let shot = self.screenshot(ctx, req).await?;
                let rel_path =
                    save_png_attachment(workspace_dir, label.as_deref(), &shot.png_bytes)?;
                let tid = shot.tab_id.clone();
                let rect = shot.rect;
                let payload = json!({
                    "tab_id": tid,
                    "path": rel_path,
                    "bytes": shot.png_bytes.len(),
                    "width": shot.width,
                    "height": shot.height,
                    "url": shot.url,
                    "title": shot.title,
                    "full_page": shot.full_page,
                });
                Ok((
                    payload,
                    format!("screenshot -> {rel_path}"),
                    Some(tid),
                    rect,
                ))
            }
            "lab_browser_console" => {
                #[derive(Deserialize, Default)]
                struct ConsoleArgs {
                    #[serde(default)]
                    tab_id: Option<String>,
                    #[serde(default)]
                    kind: DiagnosticsKind,
                    #[serde(default)]
                    clear: bool,
                    #[serde(default)]
                    limit: Option<usize>,
                }
                let parsed: ConsoleArgs = parse_tool_args(args)?;
                let diag = self
                    .diagnostics(
                        ctx,
                        parsed.tab_id.as_deref(),
                        parsed.kind,
                        parsed.clear,
                        parsed.limit,
                    )
                    .await?;
                let tid = diag.tab_id.clone();
                let summary = format!(
                    "diagnostics (console={}, network={})",
                    diag.console.len(),
                    diag.network.len()
                );
                Ok((
                    serde_json::to_value(&diag).unwrap_or(Value::Null),
                    summary,
                    Some(tid),
                    None,
                ))
            }
            "lab_browser_tabs" => {
                #[derive(Deserialize, Default)]
                struct TabsArgs {
                    #[serde(default)]
                    action: Option<String>,
                    #[serde(default)]
                    tab_id: Option<String>,
                    #[serde(default)]
                    url: Option<String>,
                }
                let parsed: TabsArgs = parse_tool_args(args)?;
                let action = parsed
                    .action
                    .as_deref()
                    .unwrap_or("list")
                    .to_ascii_lowercase();
                match action.as_str() {
                    "list" => {
                        let st = self.status(&ctx.project_id, &ctx.conversation_id).await;
                        let summary = format!("list tabs ({})", st.tabs.len());
                        Ok((
                            json!({
                                "running": st.running,
                                "active_tab_id": st.active_tab_id,
                                "tabs": st.tabs,
                                "control_mode": st.control_mode,
                            }),
                            summary,
                            st.active_tab_id,
                            None,
                        ))
                    }
                    "new" => {
                        let url = parsed.url.unwrap_or_else(|| "about:blank".to_owned());
                        let nav = self
                            .open_or_navigate(
                                ctx,
                                OpenRequest {
                                    url,
                                    tab_id: None,
                                    new_tab: true,
                                    viewport: None,
                                },
                            )
                            .await?;
                        let tid = nav.tab.tab_id.clone();
                        Ok((
                            serde_json::to_value(&nav).unwrap_or(Value::Null),
                            format!("new tab {tid}"),
                            Some(tid),
                            None,
                        ))
                    }
                    "select" => {
                        let tid = parsed.tab_id.ok_or_else(|| {
                            BrowserError::InvalidRequest(
                                "tab_id is required for action 'select'".to_owned(),
                            )
                        })?;
                        let tab = self.select_tab(ctx, &tid).await?;
                        Ok((
                            serde_json::to_value(&tab).unwrap_or(Value::Null),
                            format!("select tab {tid}"),
                            Some(tid),
                            None,
                        ))
                    }
                    "close" => {
                        let tid = parsed.tab_id.ok_or_else(|| {
                            BrowserError::InvalidRequest(
                                "tab_id is required for action 'close'".to_owned(),
                            )
                        })?;
                        let snap = self.close_tab(ctx, &tid).await?;
                        Ok((
                            json!({
                                "closed_tab_id": tid,
                                "active_tab_id": snap.active_tab_id,
                                "tabs": snap.tabs,
                            }),
                            format!("close tab {tid}"),
                            snap.active_tab_id,
                            None,
                        ))
                    }
                    other => Err(BrowserError::InvalidRequest(format!(
                        "Unsupported lab_browser_tabs action '{other}'; expected list, new, select, or close."
                    ))),
                }
            }
            "lab_browser_dialog" => {
                let req: DialogRequest = parse_tool_args(args)?;
                let accept = req.accept;
                let tid = req.tab_id.clone();
                self.handle_dialog(ctx, req).await?;
                Ok((
                    json!({ "handled": true, "accept": accept }),
                    if accept {
                        "accept dialog".to_owned()
                    } else {
                        "dismiss dialog".to_owned()
                    },
                    tid,
                    None,
                ))
            }
            unknown => Err(BrowserError::InvalidRequest(format!(
                "Unknown browser tool '{unknown}'."
            ))),
        }
    }
}

fn pre_action_summary(tool_name: &str, args: &Value) -> String {
    match tool_name {
        "lab_browser_open" => {
            if let Some(url) = args.get("url").and_then(Value::as_str) {
                format!("open {}", redact_url_for_log(url))
            } else {
                "open page".to_owned()
            }
        }
        "lab_browser_snapshot" => "snapshot page".to_owned(),
        "lab_browser_click" => {
            if let Some(target) = args
                .get("ref")
                .and_then(Value::as_str)
                .or_else(|| args.get("selector").and_then(Value::as_str))
            {
                format!("click {}", truncate_chars(target, 60))
            } else {
                "click element".to_owned()
            }
        }
        "lab_browser_type" => "type text".to_owned(),
        "lab_browser_press" => {
            if let Some(key) = args.get("key").and_then(Value::as_str) {
                format!("press {}", truncate_chars(key, 32))
            } else {
                "press key".to_owned()
            }
        }
        "lab_browser_scroll" => "scroll page".to_owned(),
        "lab_browser_wait" => "wait for page".to_owned(),
        "lab_browser_eval" => "eval JavaScript".to_owned(),
        "lab_browser_screenshot" => "capture screenshot".to_owned(),
        "lab_browser_console" => "read diagnostics".to_owned(),
        "lab_browser_tabs" => {
            let action = args.get("action").and_then(Value::as_str).unwrap_or("list");
            format!("tabs: {action}")
        }
        "lab_browser_dialog" => "handle dialog".to_owned(),
        other => other.to_owned(),
    }
}

/// Saves PNG screenshot bytes safely into `<workspace_dir>/attachments/<YYYY-MM-DD>/browser-*.png`
/// without overwriting existing files and verifying canonical workspace containment.
pub(crate) fn save_png_attachment(
    workspace_dir: &Path,
    label: Option<&str>,
    png_bytes: &[u8],
) -> Result<String, BrowserError> {
    let day = today_utc();
    let directory =
        crate::attachments::attachment_directory(workspace_dir, &day).map_err(|_| {
            BrowserError::PolicyDenied("附件目录包含链接、重解析点或已离开工作区。".into())
        })?;

    let clean_label = label
        .map(sanitize_filename_segment)
        .filter(|s| !s.is_empty());
    let mut rand_bytes = [0u8; 4];
    let _ = getrandom::fill(&mut rand_bytes);
    let suffix = format!(
        "{:02x}{:02x}{:02x}{:02x}",
        rand_bytes[0], rand_bytes[1], rand_bytes[2], rand_bytes[3]
    );
    let base_stem = match clean_label {
        Some(lbl) => format!("browser-{lbl}-{suffix}"),
        None => format!("browser-{suffix}"),
    };

    for attempt in 0..100u32 {
        let filename = if attempt == 0 {
            format!("{base_stem}.png")
        } else {
            format!("{base_stem}-{attempt}.png")
        };
        let path = directory.path.join(&filename);
        match directory.create_new(&filename) {
            Ok(mut file) => {
                if let Err(err) = file.write_all(png_bytes).and_then(|()| file.sync_all()) {
                    drop(file);
                    let _ = fs::remove_file(&path);
                    return Err(BrowserError::Storage(format!(
                        "Failed writing screenshot attachment: {err}"
                    )));
                }
                return Ok(format!("attachments/{day}/{filename}"));
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(BrowserError::Storage(format!(
                    "Failed creating screenshot attachment: {err}"
                )));
            }
        }
    }
    Err(BrowserError::Storage(
        "Exhausted unique filenames for screenshot attachment.".to_owned(),
    ))
}

fn parse_tool_args<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, BrowserError> {
    let val = if args.is_null() { json!({}) } else { args };
    serde_json::from_value(val)
        .map_err(|err| BrowserError::InvalidRequest(format!("Invalid tool arguments: {err}")))
}

async fn apply_viewport_cdp(
    client: &Arc<CdpClient>,
    session_id: &str,
    vp: &Viewport,
) -> Result<(), BrowserError> {
    client
        .call_default(
            Some(session_id),
            "Emulation.setDeviceMetricsOverride",
            json!({
                "width": vp.width,
                "height": vp.height,
                "deviceScaleFactor": vp.dpr,
                "mobile": vp.preset == "mobile",
            }),
        )
        .await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn resolve_click_point(
    session: &ConversationBrowser,
    client: &Arc<CdpClient>,
    tab_id: &str,
    session_id: &str,
    ref_id: Option<&str>,
    selector: Option<&str>,
    x: Option<f64>,
    y: Option<f64>,
) -> Result<((f64, f64), Option<[f64; 4]>), BrowserError> {
    if ref_id.is_some() || selector.is_some() {
        let rect =
            resolve_element_rect(session, client, tab_id, session_id, ref_id, selector).await?;
        return Ok((
            (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0),
            Some([rect.x, rect.y, rect.width, rect.height]),
        ));
    }
    match (x, y) {
        (Some(cx), Some(cy)) => Ok((
            (cx, cy),
            Some([(cx - 12.0).max(0.0), (cy - 12.0).max(0.0), 24.0, 24.0]),
        )),
        _ => Err(BrowserError::InvalidRequest(
            "Provide ref, selector, or both x and y coordinates.".to_owned(),
        )),
    }
}

async fn page_scroll_offset(client: &Arc<CdpClient>, session_id: &str) -> (f64, f64) {
    if let Ok(metrics) = client
        .call(
            Some(session_id),
            "Page.getLayoutMetrics",
            json!({}),
            Duration::from_secs(3),
        )
        .await
        && let Some(vv) = metrics
            .get("cssVisualViewport")
            .or_else(|| metrics.get("visualViewport"))
            .or_else(|| metrics.get("cssLayoutViewport"))
            .or_else(|| metrics.get("layoutViewport"))
    {
        let sx = vv.get("pageX").and_then(Value::as_f64).unwrap_or(0.0);
        let sy = vv.get("pageY").and_then(Value::as_f64).unwrap_or(0.0);
        return (sx.max(0.0), sy.max(0.0));
    }
    (0.0, 0.0)
}

async fn resolve_element_rect(
    session: &ConversationBrowser,
    client: &Arc<CdpClient>,
    tab_id: &str,
    session_id: &str,
    ref_id: Option<&str>,
    selector: Option<&str>,
) -> Result<ElementRect, BrowserError> {
    if let Some(ref_str) = ref_id.map(str::trim).filter(|s| !s.is_empty()) {
        let (backend_id, role, name) = {
            let st = session.state.read().await;
            let tab = st
                .tabs
                .get(tab_id)
                .ok_or_else(|| BrowserError::TabNotFound(format!("Tab '{tab_id}' not found.")))?;
            let target = resolve_ref(ref_str, tab.ax_generation, &tab.ax_refs)?;
            (
                target.backend_dom_node_id,
                target.role.clone(),
                target.name.clone(),
            )
        };
        let label_desc = if name.is_empty() {
            role
        } else {
            format!("{role} \"{name}\"")
        };

        let _ = client
            .call(
                Some(session_id),
                "DOM.scrollIntoViewIfNeeded",
                json!({ "backendNodeId": backend_id }),
                Duration::from_secs(4),
            )
            .await;

        if let Ok(box_model) = client
            .call(
                Some(session_id),
                "DOM.getBoxModel",
                json!({ "backendNodeId": backend_id }),
                Duration::from_secs(4),
            )
            .await
            && let Some(rect) = rect_from_box_model(&box_model)
        {
            return Ok(rect);
        }

        // Fallback via DOM.resolveNode + getBoundingClientRect.
        let resolved = client
            .call_default(
                Some(session_id),
                "DOM.resolveNode",
                json!({ "backendNodeId": backend_id }),
            )
            .await?;
        let object_id = resolved
            .get("object")
            .and_then(|o| o.get("objectId"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                BrowserError::ElementNotFound(format!(
                    "Element '{ref_str}' ({label_desc}) is no longer attached to the DOM. Call lab_browser_snapshot."
                ))
            })?;
        let call_res = client
            .call_default(
                Some(session_id),
                "Runtime.callFunctionOn",
                json!({
                    "objectId": object_id,
                    "functionDeclaration": "function() { if (this.scrollIntoView) this.scrollIntoView({block:'center',inline:'center'}); const r = this.getBoundingClientRect ? this.getBoundingClientRect() : null; return r ? { x: r.left, y: r.top, width: r.width, height: r.height } : null; }",
                    "returnByValue": true
                }),
            )
            .await?;
        if let Some(val) = call_res.get("result").and_then(|r| r.get("value"))
            && val.is_object()
        {
            return Ok(ElementRect {
                x: val["x"].as_f64().unwrap_or(0.0),
                y: val["y"].as_f64().unwrap_or(0.0),
                width: val["width"].as_f64().unwrap_or(1.0).max(1.0),
                height: val["height"].as_f64().unwrap_or(1.0).max(1.0),
            });
        }
        return Err(BrowserError::ElementNotFound(format!(
            "Could not compute layout bounds for ref '{ref_str}' ({label_desc})."
        )));
    }

    if let Some(sel) = selector.map(str::trim).filter(|s| !s.is_empty()) {
        let sel_json = serde_json::to_string(sel)
            .map_err(|_| BrowserError::InvalidRequest("Invalid selector".to_owned()))?;
        let expr = format!(
            "(() => {{\
                const el = document.querySelector({sel_json});\
                if (!el) return null;\
                el.scrollIntoView({{ block: 'center', inline: 'center' }});\
                const r = el.getBoundingClientRect();\
                return {{ x: r.left, y: r.top, width: r.width, height: r.height }};\
            }})()"
        );
        let res = client
            .call_default(
                Some(session_id),
                "Runtime.evaluate",
                json!({ "expression": expr, "returnByValue": true }),
            )
            .await?;
        if let Some(val) = res.get("result").and_then(|r| r.get("value"))
            && val.is_object()
        {
            return Ok(ElementRect {
                x: val["x"].as_f64().unwrap_or(0.0),
                y: val["y"].as_f64().unwrap_or(0.0),
                width: val["width"].as_f64().unwrap_or(1.0).max(1.0),
                height: val["height"].as_f64().unwrap_or(1.0).max(1.0),
            });
        }
        return Err(BrowserError::ElementNotFound(format!(
            "No element matched selector '{sel}'."
        )));
    }

    Err(BrowserError::InvalidRequest(
        "Either ref or selector is required.".to_owned(),
    ))
}

/// Focuses the referenced element and returns `(is_password, optional_rect)`.
async fn focus_target(
    session: &ConversationBrowser,
    client: &Arc<CdpClient>,
    tab_id: &str,
    session_id: &str,
    ref_id: Option<&str>,
    selector: Option<&str>,
) -> Result<(bool, Option<[f64; 4]>), BrowserError> {
    let mut is_password = false;
    let mut rect = None;
    if let Some(ref_str) = ref_id.map(str::trim).filter(|s| !s.is_empty()) {
        let (backend_id, ax_pw) = {
            let st = session.state.read().await;
            let tab = st
                .tabs
                .get(tab_id)
                .ok_or_else(|| BrowserError::TabNotFound(format!("Tab '{tab_id}' not found.")))?;
            let target = resolve_ref(ref_str, tab.ax_generation, &tab.ax_refs)?;
            (target.backend_dom_node_id, target.is_password)
        };
        is_password = ax_pw;
        let _ = client
            .call(
                Some(session_id),
                "DOM.scrollIntoViewIfNeeded",
                json!({ "backendNodeId": backend_id }),
                Duration::from_secs(4),
            )
            .await;
        if client
            .call(
                Some(session_id),
                "DOM.focus",
                json!({ "backendNodeId": backend_id }),
                Duration::from_secs(4),
            )
            .await
            .is_err()
        {
            let r = resolve_element_rect(session, client, tab_id, session_id, Some(ref_str), None)
                .await?;
            rect = Some([r.x, r.y, r.width, r.height]);
            dispatch_mouse_click(
                client,
                session_id,
                r.x + r.width / 2.0,
                r.y + r.height / 2.0,
                "left",
                1,
                0,
            )
            .await?;
        } else if let Ok(box_model) = client
            .call(
                Some(session_id),
                "DOM.getBoxModel",
                json!({ "backendNodeId": backend_id }),
                Duration::from_secs(2),
            )
            .await
            && let Some(r) = rect_from_box_model(&box_model)
        {
            rect = Some([r.x, r.y, r.width, r.height]);
        }
        return Ok((is_password, rect));
    }

    if let Some(sel) = selector.map(str::trim).filter(|s| !s.is_empty()) {
        let sel_json = serde_json::to_string(sel)
            .map_err(|_| BrowserError::InvalidRequest("Invalid selector".to_owned()))?;
        let expr = format!(
            "(() => {{\
                const el = document.querySelector({sel_json});\
                if (!el) return null;\
                el.scrollIntoView({{ block: 'center', inline: 'center' }});\
                if (typeof el.focus === 'function') el.focus();\
                const r = el.getBoundingClientRect ? el.getBoundingClientRect() : null;\
                return {{\
                    isPassword: el.tagName === 'INPUT' && (el.type || '').toLowerCase() === 'password',\
                    rect: r && r.width > 0 && r.height > 0 ? [r.left, r.top, r.width, r.height] : null\
                }};\
            }})()"
        );
        let res = client
            .call_default(
                Some(session_id),
                "Runtime.evaluate",
                json!({ "expression": expr, "returnByValue": true }),
            )
            .await?;
        let val = res
            .get("result")
            .and_then(|r| r.get("value"))
            .filter(|v| v.is_object())
            .ok_or_else(|| {
                BrowserError::ElementNotFound(format!("No element matched selector '{sel}'."))
            })?;
        is_password = val["isPassword"].as_bool().unwrap_or(false);
        rect = parse_rect_array(val.get("rect"));
    }
    Ok((is_password, rect))
}

async fn active_element_info(
    client: &Arc<CdpClient>,
    session_id: &str,
) -> (bool, Option<[f64; 4]>) {
    let expr = "(() => { const el = document.activeElement; if (!el) return { isPassword: false, rect: null }; const r = el.getBoundingClientRect ? el.getBoundingClientRect() : null; return { isPassword: el.tagName === 'INPUT' && (el.type || '').toLowerCase() === 'password', rect: r && r.width > 0 && r.height > 0 ? [r.left, r.top, r.width, r.height] : null }; })()";
    let Ok(res) = client
        .call(
            Some(session_id),
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": true }),
            Duration::from_secs(2),
        )
        .await
    else {
        return (false, None);
    };
    let Some(val) = res.get("result").and_then(|r| r.get("value")) else {
        return (false, None);
    };
    let is_pw = val
        .get("isPassword")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let rect = parse_rect_array(val.get("rect"));
    (is_pw, rect)
}

fn parse_rect_array(val: Option<&Value>) -> Option<[f64; 4]> {
    let arr = val?.as_array()?;
    if arr.len() < 4 {
        return None;
    }
    Some([
        arr[0].as_f64()?,
        arr[1].as_f64()?,
        arr[2].as_f64()?,
        arr[3].as_f64()?,
    ])
}

fn rect_from_box_model(box_model: &Value) -> Option<ElementRect> {
    let model = box_model.get("model")?;
    let quad = model
        .get("border")
        .or_else(|| model.get("content"))
        .and_then(Value::as_array)?;
    if quad.len() < 8 {
        return None;
    }
    let xs = [
        quad[0].as_f64()?,
        quad[2].as_f64()?,
        quad[4].as_f64()?,
        quad[6].as_f64()?,
    ];
    let ys = [
        quad[1].as_f64()?,
        quad[3].as_f64()?,
        quad[5].as_f64()?,
        quad[7].as_f64()?,
    ];
    let min_x = xs.into_iter().fold(f64::INFINITY, f64::min);
    let max_x = xs.into_iter().fold(f64::NEG_INFINITY, f64::max);
    let min_y = ys.into_iter().fold(f64::INFINITY, f64::min);
    let max_y = ys.into_iter().fold(f64::NEG_INFINITY, f64::max);
    let width = (max_x - min_x).max(1.0);
    let height = (max_y - min_y).max(1.0);
    Some(ElementRect {
        x: min_x,
        y: min_y,
        width,
        height,
    })
}

async fn dispatch_mouse_click(
    client: &Arc<CdpClient>,
    session_id: &str,
    x: f64,
    y: f64,
    button: &str,
    click_count: u32,
    modifiers: u8,
) -> Result<(), BrowserError> {
    client
        .call_default(
            Some(session_id),
            "Input.dispatchMouseEvent",
            json!({
                "type": "mouseMoved",
                "x": x,
                "y": y,
                "modifiers": modifiers,
            }),
        )
        .await?;

    for n in 1..=click_count.max(1) {
        client
            .call_default(
                Some(session_id),
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mousePressed",
                    "x": x,
                    "y": y,
                    "button": button,
                    "clickCount": n,
                    "modifiers": modifiers,
                }),
            )
            .await?;
        client
            .call_default(
                Some(session_id),
                "Input.dispatchMouseEvent",
                json!({
                    "type": "mouseReleased",
                    "x": x,
                    "y": y,
                    "button": button,
                    "clickCount": n,
                    "modifiers": modifiers,
                }),
            )
            .await?;
    }
    Ok(())
}

fn normalize_mouse_button(raw: Option<&str>) -> &'static str {
    match raw
        .map(str::trim)
        .unwrap_or("left")
        .to_ascii_lowercase()
        .as_str()
    {
        "right" => "right",
        "middle" => "middle",
        _ => "left",
    }
}

struct KeyDescriptor {
    key: String,
    code: String,
    vk: u32,
    text: Option<String>,
    modifiers: u8,
}

fn parse_key_chord(raw: &str) -> KeyDescriptor {
    let mut modifiers = 0u8;
    let trimmed = if raw == " " { " " } else { raw.trim() };
    let (mod_prefix, base) = if trimmed == "+" {
        ("", "+")
    } else if let Some(rest) = trimmed.strip_suffix('+') {
        let prefix = rest.trim_end();
        if let Some(before) = prefix.strip_suffix('+') {
            (before, "+")
        } else if prefix.is_empty() {
            ("", "+")
        } else {
            (prefix, "+")
        }
    } else if let Some((before, last)) = trimmed.rsplit_once('+') {
        let last_key = if last == " " { " " } else { last.trim() };
        (before, last_key)
    } else {
        ("", trimmed)
    };
    if !mod_prefix.is_empty() {
        for part in mod_prefix.split('+') {
            match part.trim().to_ascii_lowercase().as_str() {
                "alt" | "option" => modifiers |= 1,
                "control" | "ctrl" => modifiers |= 2,
                "meta" | "cmd" | "command" | "super" => modifiers |= 4,
                "shift" => modifiers |= 8,
                _ => {}
            }
        }
    }

    let (key, code, vk, default_text) = match base.to_ascii_lowercase().as_str() {
        "enter" | "return" => (
            "Enter".to_owned(),
            "Enter".to_owned(),
            13,
            Some("\r".to_owned()),
        ),
        "tab" => ("Tab".to_owned(), "Tab".to_owned(), 9, None),
        "escape" | "esc" => ("Escape".to_owned(), "Escape".to_owned(), 27, None),
        "backspace" => ("Backspace".to_owned(), "Backspace".to_owned(), 8, None),
        "delete" | "del" => ("Delete".to_owned(), "Delete".to_owned(), 46, None),
        "space" | " " => (" ".to_owned(), "Space".to_owned(), 32, Some(" ".to_owned())),
        "+" => (
            "+".to_owned(),
            "Equal".to_owned(),
            187,
            Some("+".to_owned()),
        ),
        "arrowup" | "up" => ("ArrowUp".to_owned(), "ArrowUp".to_owned(), 38, None),
        "arrowdown" | "down" => ("ArrowDown".to_owned(), "ArrowDown".to_owned(), 40, None),
        "arrowleft" | "left" => ("ArrowLeft".to_owned(), "ArrowLeft".to_owned(), 37, None),
        "arrowright" | "right" => ("ArrowRight".to_owned(), "ArrowRight".to_owned(), 39, None),
        "home" => ("Home".to_owned(), "Home".to_owned(), 36, None),
        "end" => ("End".to_owned(), "End".to_owned(), 35, None),
        "pageup" => ("PageUp".to_owned(), "PageUp".to_owned(), 33, None),
        "pagedown" => ("PageDown".to_owned(), "PageDown".to_owned(), 34, None),
        "insert" => ("Insert".to_owned(), "Insert".to_owned(), 45, None),
        f_key if f_key.starts_with('f') && f_key.len() <= 3 => {
            if let Ok(num) = f_key[1..].parse::<u32>()
                && (1..=12).contains(&num)
            {
                let name = format!("F{num}");
                (name.clone(), name, 111 + num, None)
            } else {
                (base.to_owned(), base.to_owned(), 0, None)
            }
        }
        _ => {
            let mut chars = base.chars();
            if let (Some(ch), None) = (chars.next(), chars.next()) {
                let code = if ch.is_ascii_alphabetic() {
                    format!("Key{}", ch.to_ascii_uppercase())
                } else if ch.is_ascii_digit() {
                    format!("Digit{ch}")
                } else {
                    String::new()
                };
                let vk = if ch.is_ascii_alphabetic() {
                    u32::from(ch.to_ascii_uppercase() as u8)
                } else if ch.is_ascii_digit() {
                    u32::from(ch as u8)
                } else {
                    0
                };
                let text = if (modifiers & (1 | 2 | 4)) == 0 {
                    Some(ch.to_string())
                } else {
                    None
                };
                (ch.to_string(), code, vk, text)
            } else {
                (base.to_owned(), base.to_owned(), 0, None)
            }
        }
    };

    let text = if (modifiers & (1 | 2 | 4)) != 0 {
        None
    } else {
        default_text
    };

    KeyDescriptor {
        key,
        code,
        vk,
        text,
        modifiers,
    }
}

async fn dispatch_key_descriptor(
    client: &Arc<CdpClient>,
    session_id: &str,
    desc: &KeyDescriptor,
) -> Result<(), BrowserError> {
    let mut down = json!({
        "type": if desc.text.is_some() { "keyDown" } else { "rawKeyDown" },
        "key": desc.key,
        "code": desc.code,
        "windowsVirtualKeyCode": desc.vk,
        "nativeVirtualKeyCode": desc.vk,
        "modifiers": desc.modifiers,
    });
    if let Some(text) = &desc.text {
        down["text"] = json!(text);
        down["unmodifiedText"] = json!(text);
    }
    client
        .call_default(Some(session_id), "Input.dispatchKeyEvent", down)
        .await?;

    client
        .call_default(
            Some(session_id),
            "Input.dispatchKeyEvent",
            json!({
                "type": "keyUp",
                "key": desc.key,
                "code": desc.code,
                "windowsVirtualKeyCode": desc.vk,
                "nativeVirtualKeyCode": desc.vk,
                "modifiers": desc.modifiers,
            }),
        )
        .await?;
    Ok(())
}

async fn eval_string_capped(
    client: &Arc<CdpClient>,
    session_id: &str,
    expr: &str,
    max_bytes: usize,
) -> Result<String, BrowserError> {
    let res = client
        .call(
            Some(session_id),
            "Runtime.evaluate",
            json!({ "expression": expr, "returnByValue": true }),
            DEFAULT_CDP_TIMEOUT,
        )
        .await?;
    let text = res
        .get("result")
        .and_then(|r| r.get("value"))
        .and_then(Value::as_str)
        .unwrap_or("");
    Ok(truncate_bytes_utf8(text, max_bytes).0)
}

fn format_console_args(args: Option<&Value>) -> String {
    let Some(arr) = args.and_then(Value::as_array) else {
        return String::new();
    };
    let mut parts = Vec::with_capacity(arr.len());
    for arg in arr {
        if let Some(val) = arg.get("value") {
            match val {
                Value::String(s) => parts.push(s.clone()),
                other => parts.push(other.to_string()),
            }
        } else if let Some(desc) = arg.get("description").and_then(Value::as_str) {
            parts.push(desc.to_owned());
        } else if let Some(kind) = arg.get("type").and_then(Value::as_str) {
            parts.push(format!("[{kind}]"));
        }
    }
    parts.join(" ")
}

fn extract_exception_text(details: Option<&Value>) -> String {
    let Some(d) = details else {
        return "JavaScript exception".to_owned();
    };
    if let Some(desc) = d
        .get("exception")
        .and_then(|e| e.get("description"))
        .and_then(Value::as_str)
        && !desc.is_empty()
    {
        return desc.to_owned();
    }
    if let Some(text) = d.get("text").and_then(Value::as_str)
        && !text.is_empty()
    {
        return text.to_owned();
    }
    "JavaScript exception".to_owned()
}

fn truncate_bytes_utf8(input: &str, max_bytes: usize) -> (String, bool) {
    if input.len() <= max_bytes {
        return (input.to_owned(), false);
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    (input[..end].to_owned(), true)
}

fn sanitize_profile_segment(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(48)
        .collect();
    if cleaned.is_empty() || cleaned != raw {
        let digest = ring::digest::digest(&ring::digest::SHA256, raw.as_bytes());
        let b = digest.as_ref();
        let hex = format!("{:02x}{:02x}{:02x}{:02x}", b[0], b[1], b[2], b[3]);
        if cleaned.is_empty() {
            format!("conv-{hex}")
        } else {
            format!("{cleaned}-{hex}")
        }
    } else {
        cleaned
    }
}

fn sanitize_filename_segment(raw: &str) -> String {
    raw.trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .take(40)
        .collect::<String>()
        .trim_matches('-')
        .to_owned()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn today_utc() -> String {
    let days = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() / 86_400)
        .unwrap_or(0) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod action_invocation_id_tests {
    use super::*;

    #[test]
    fn action_invocation_ids_are_monotonic_and_do_not_wrap() {
        let hub = BrowserHub::new();
        assert_eq!(hub.next_agent_action_id().unwrap(), 1);
        assert_eq!(hub.next_agent_action_id().unwrap(), 2);

        hub.action_invocation_seq.store(u64::MAX, Ordering::Relaxed);
        assert!(hub.next_agent_action_id().is_err());
    }
}
