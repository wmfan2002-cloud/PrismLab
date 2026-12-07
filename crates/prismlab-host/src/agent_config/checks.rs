//! Explicit, bounded provider checks and durable discovery operations.
//!
//! A preview grants no network permission. `begin_check` persists a non-sensitive
//! sending intent before returning a single-use execution ticket. Command replay
//! never returns another ticket. Per-operation filesystem leases distinguish an
//! active check in another Lab process from an interrupted operation.

mod http;

use std::{
    collections::BTreeMap,
    fmt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ConfigRuntime;
use super::{
    AgentConfigError, AgentConfigOperation, AgentConfigService, ApiAuthentication, ApiProtocol,
    ChannelModel, io, validation,
};

const SCHEMA: u32 = 1;
const CONNECTION_ROUTE_SCHEMA: u32 = 2;
const MAX_PREVIEWS: usize = 64;
const MAX_ACTIVE: usize = 4;
const MAX_OPERATIONS: usize = 4096;
const MAX_SCAN_BYTES: usize = 1024 * 1024;
// This is a local durability budget, separate from the provider's 20-second
// request deadline. Retrying this mutex never repeats HTTP or scanner work.
const COMPLETION_WAIT: Duration = Duration::from_secs(2);
const COMPLETION_RETRY: Duration = Duration::from_millis(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckKind {
    LocalConditions,
    Models,
    MinimalRequest,
}

/// Source selection is descriptive. No filesystem path or Agent launch can be
/// supplied through a check, and source compatibility may remain unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckSource {
    DirectLocal,
    CopyLocal,
    PrivateLogin,
    EnvironmentOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckRequest {
    pub channel_id: String,
    pub channel_version: u64,
    pub kind: CheckKind,
    pub runtime: Option<ConfigRuntime>,
    pub source: Option<CheckSource>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckConfirmation {
    pub preview_id: Option<String>,
    pub confirm_network: bool,
    pub confirm_possible_charge: bool,
}

/// The confirmed connection path, frozen with the operation rather than read
/// from a channel that may have changed after the check was sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CheckConnectionRoute {
    Direct,
    HttpProxy { origin: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckPreview {
    pub preview_id: String,
    pub request: CheckRequest,
    pub protocol: ApiProtocol,
    pub base_host: String,
    pub target_origin: String,
    pub target_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_route: Option<CheckConnectionRoute>,
    pub requires_network: bool,
    pub possible_charge: bool,
    pub valid_for_seconds: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckState {
    Sending,
    Succeeded,
    Failed,
    OutcomeUnknown,
}

/// Stable result codes, never an upstream message, body or transport Debug.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckFailure {
    Timeout,
    Transport,
    ProxyConnectFailed,
    ProxyAuthenticationRequired,
    ProxyForbidden,
    CertificateUntrusted,
    Unauthorized,
    Forbidden,
    RateLimited,
    RedirectBlocked,
    ResponseTooLarge,
    InvalidResponse,
    UnsupportedEncoding,
    PaginationLimit,
    InvalidPagination,
    HttpStatus,
    UnsupportedProtocol,
    NativeConfigurationInvalid,
    ConfigDrift,
    ConditionsUnknown,
    OutcomeUnknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LocalConditionStatus {
    Passed,
    Blocked,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalCondition {
    pub code: String,
    pub status: LocalConditionStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckView {
    pub check_id: String,
    pub command_id: String,
    pub request: CheckRequest,
    pub protocol: ApiProtocol,
    pub base_host: String,
    /// Missing on legacy direct checks and on checks that do not use a network.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection_route: Option<CheckConnectionRoute>,
    pub model: Option<String>,
    pub state: CheckState,
    pub code: Option<CheckFailure>,
    pub elapsed_ms: u64,
    pub models: Vec<ChannelModel>,
    pub local_conditions: Vec<LocalCondition>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScanView {
    pub operation_id: String,
    pub command_id: String,
    pub probe_versions: bool,
    pub state: CheckState,
    pub result: Option<Value>,
}

/// A one-time dispatch result. An idempotent replay contains no execution.
#[derive(Debug)]
pub struct CheckStart {
    pub view: CheckView,
    pub execution: Option<CheckExecution>,
}

#[derive(Debug)]
pub struct ScanStart {
    pub view: ScanView,
    pub execution: Option<ScanExecution>,
}

pub struct CheckExecution {
    ticket: Ticket,
    request: CheckRequest,
    connection: CheckConnection,
}

impl fmt::Debug for CheckExecution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CheckExecution([REDACTED])")
    }
}

/// Trusted scanner dispatch lease. It carries no shell or launch parameters.
pub struct ScanExecution {
    ticket: Ticket,
}

impl fmt::Debug for ScanExecution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ScanExecution([REDACTED])")
    }
}

pub(super) struct CheckConnection {
    pub protocol: ApiProtocol,
    pub auth: ApiAuthentication,
    pub base_url: String,
    pub key: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub http_proxy: Option<String>,
    pub default_model: Option<String>,
}

impl fmt::Debug for CheckConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CheckConnection([REDACTED])")
    }
}

#[derive(Debug, Clone, Copy)]
struct HttpLimits {
    total: Duration,
    connect: Duration,
    resolve: Duration,
    max_bytes: usize,
    max_pages: usize,
    max_models: usize,
}

impl Default for HttpLimits {
    fn default() -> Self {
        Self {
            total: Duration::from_secs(20),
            connect: Duration::from_secs(5),
            resolve: Duration::from_secs(5),
            max_bytes: 1024 * 1024,
            max_pages: 20,
            max_models: 5000,
        }
    }
}

#[derive(Debug)]
struct HttpCheckResult {
    models: Vec<ChannelModel>,
    model: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
enum Operation {
    Check(CheckView),
    Scan(ScanView),
}

impl Operation {
    fn id(&self) -> &str {
        match self {
            Self::Check(view) => &view.check_id,
            Self::Scan(view) => &view.operation_id,
        }
    }

    fn command(&self) -> &str {
        match self {
            Self::Check(view) => &view.command_id,
            Self::Scan(view) => &view.command_id,
        }
    }

    fn state(&self) -> CheckState {
        match self {
            Self::Check(view) => view.state,
            Self::Scan(view) => view.state,
        }
    }

    fn interrupt(&mut self) {
        match self {
            Self::Check(view) => {
                view.state = CheckState::OutcomeUnknown;
                view.code = Some(CheckFailure::OutcomeUnknown);
            }
            Self::Scan(view) => view.state = CheckState::OutcomeUnknown,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    schema_version: u32,
    operations: BTreeMap<String, Operation>,
    latest_scan: Option<String>,
}

impl Default for Journal {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA,
            operations: BTreeMap::new(),
            latest_scan: None,
        }
    }
}

impl Journal {
    fn load(root: &Path) -> Result<Self, AgentConfigError> {
        let journal: Self = match io::read(&root.join("checks.json"))? {
            None => Self::default(),
            Some(bytes) => {
                serde_json::from_slice(&bytes).map_err(|_| AgentConfigError::StorageUnavailable)?
            }
        };
        if !matches!(journal.schema_version, SCHEMA | CONNECTION_ROUTE_SCHEMA) {
            return Err(AgentConfigError::UnsupportedSchema);
        }
        if journal.operations.len() > MAX_OPERATIONS {
            return Err(AgentConfigError::StorageUnavailable);
        }
        for (command, operation) in &journal.operations {
            if command != operation.command()
                || validation::identifier(command).is_err()
                || validation::identifier(operation.id()).is_err()
            {
                return Err(AgentConfigError::StorageUnavailable);
            }
            if let Operation::Check(view) = operation
                && (journal.schema_version < CONNECTION_ROUTE_SCHEMA
                    && view.connection_route.is_some()
                    || view.request.kind == CheckKind::LocalConditions
                        && view.connection_route.is_some()
                    || matches!(&view.connection_route, Some(CheckConnectionRoute::HttpProxy { origin })
                        if validation::http_proxy(origin).ok().as_ref() != Some(origin)))
            {
                return Err(AgentConfigError::StorageUnavailable);
            }
        }
        Ok(journal)
    }

    fn save(&self, root: &Path) -> Result<(), AgentConfigError> {
        let bytes = serde_json::to_vec(self).map_err(|_| AgentConfigError::StorageUnavailable)?;
        io::write_private(&root.join("checks.json"), &bytes)
    }

    fn recover(&mut self, root: &Path) -> Result<(), AgentConfigError> {
        let mut changed = false;
        for operation in self.operations.values_mut() {
            if operation.state() == CheckState::Sending {
                match io::operation_lease(root, operation.id()) {
                    Ok(lease) => {
                        operation.interrupt();
                        drop(lease);
                        let _ = io::remove(&lease_path(root, operation.id()));
                        changed = true;
                    }
                    Err(AgentConfigError::Busy) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        if changed {
            self.save(root)?;
        }
        Ok(())
    }

    fn admit(&self) -> Result<(), AgentConfigError> {
        if self.operations.len() >= MAX_OPERATIONS
            || self
                .operations
                .values()
                .filter(|op| op.state() == CheckState::Sending)
                .count()
                >= MAX_ACTIVE
        {
            return Err(AgentConfigError::Busy);
        }
        Ok(())
    }
}

struct PreparedCheck {
    preview: CheckPreview,
    expires: Instant,
}

/// This user-level service shares P1's trusted paths and short filesystem lock.
/// Network/process work happens only after the lock has been released.
pub struct AgentCheckService {
    config: Arc<AgentConfigService>,
    previews: Mutex<BTreeMap<String, PreparedCheck>>,
    preview_lifetime: Duration,
}

impl fmt::Debug for AgentCheckService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AgentCheckService")
    }
}

impl AgentCheckService {
    pub fn open(config: Arc<AgentConfigService>) -> Result<Self, AgentConfigError> {
        {
            let root = config.check_root();
            let _lock = io::lock(root)?;
            Journal::load(root)?.recover(root)?;
        }
        Ok(Self {
            config,
            previews: Mutex::new(BTreeMap::new()),
            preview_lifetime: Duration::from_secs(120),
        })
    }

    pub fn preview(&self, request: CheckRequest) -> Result<CheckPreview, AgentConfigError> {
        validate_request(&request)?;
        let root = self.config.check_root();
        let _lock = io::lock(root)?;
        let connection = self
            .config
            .check_channel_locked(&request.channel_id, request.channel_version)?;
        let model = selected_model(&request, &connection)?;
        let mut request = request;
        request.model = model;
        let url = http::request_url(&connection.base_url, connection.protocol, request.kind);
        let target_path = url
            .split_once("://")
            .and_then(|(_, rest)| rest.split_once('/'))
            .map_or("/", |(_, path)| path)
            .to_owned();
        let preview = CheckPreview {
            preview_id: io::random_id()?,
            connection_route: connection_route(&request, &connection),
            request,
            protocol: connection.protocol,
            base_host: validation::endpoint_host(&connection.base_url, true)?,
            target_origin: connection
                .base_url
                .split_once("://")
                .map(|(scheme, rest)| {
                    format!("{scheme}://{}", rest.split('/').next().unwrap_or(""))
                })
                .ok_or(AgentConfigError::InvalidInput("检查地址无效。"))?,
            target_path: format!("/{}", target_path.trim_start_matches('/')),
            requires_network: true,
            possible_charge: false,
            valid_for_seconds: self.preview_lifetime.as_secs(),
        };
        let mut preview = preview;
        preview.requires_network = preview.request.kind != CheckKind::LocalConditions;
        preview.possible_charge = preview.request.kind == CheckKind::MinimalRequest;
        let mut previews = self
            .previews
            .lock()
            .map_err(|_| AgentConfigError::StorageUnavailable)?;
        let now = Instant::now();
        previews.retain(|_, value| value.expires > now);
        if previews.len() >= MAX_PREVIEWS {
            return Err(AgentConfigError::Busy);
        }
        previews.insert(
            preview.preview_id.clone(),
            PreparedCheck {
                preview: preview.clone(),
                expires: now + self.preview_lifetime,
            },
        );
        Ok(preview)
    }

    pub fn begin_check(
        &self,
        command_id: &str,
        expected_version: u64,
        mut request: CheckRequest,
        confirmation: CheckConfirmation,
    ) -> Result<CheckStart, AgentConfigError> {
        validation::identifier(command_id)?;
        validate_request(&request)?;
        let root = self.config.check_root();
        let _lock = io::lock(root)?;
        let mut journal = Journal::load(root)?;
        journal.recover(root)?;
        if let Some(operation) = journal.operations.get(command_id) {
            return match operation {
                Operation::Check(view) if same_request(&view.request, &request) => Ok(CheckStart {
                    view: hydrate_check(root, view.clone())?,
                    execution: None,
                }),
                _ => Err(AgentConfigError::CommandConflict),
            };
        }
        self.config.ensure_command_unused_locked(command_id)?;
        if expected_version != request.channel_version {
            return Err(AgentConfigError::VersionConflict);
        }
        let connection = self
            .config
            .check_channel_locked(&request.channel_id, request.channel_version)?;
        request.model = selected_model(&request, &connection)?;
        let mut previews = self
            .previews
            .lock()
            .map_err(|_| AgentConfigError::StorageUnavailable)?;
        if request.kind != CheckKind::LocalConditions {
            let preview_id = confirmation
                .preview_id
                .as_ref()
                .ok_or(AgentConfigError::ConfirmationRequired)?;
            let prepared = previews
                .get(preview_id)
                .ok_or(AgentConfigError::PreviewExpired)?;
            if prepared.expires <= Instant::now() {
                return Err(AgentConfigError::PreviewExpired);
            }
            if prepared.preview.request != request
                || prepared.preview.connection_route != connection_route(&request, &connection)
            {
                return Err(AgentConfigError::PreviewStale);
            }
            if !confirmation.confirm_network
                || request.kind == CheckKind::MinimalRequest
                    && !confirmation.confirm_possible_charge
            {
                return Err(AgentConfigError::ConfirmationRequired);
            }
        }
        journal.admit()?;
        let check_id = io::random_id()?;
        let mut ticket = Ticket::new(root, &check_id, command_id)?;
        let view = CheckView {
            check_id,
            command_id: command_id.into(),
            request: request.clone(),
            protocol: connection.protocol,
            base_host: validation::endpoint_host(&connection.base_url, true)?,
            connection_route: connection_route(&request, &connection),
            model: request.model.clone(),
            state: CheckState::Sending,
            code: None,
            elapsed_ms: 0,
            models: Vec::new(),
            local_conditions: Vec::new(),
        };
        if view.connection_route.is_some() && journal.schema_version < CONNECTION_ROUTE_SCHEMA {
            preserve_check_route_baseline(root)?;
            journal.schema_version = CONNECTION_ROUTE_SCHEMA;
        }
        journal
            .operations
            .insert(command_id.into(), Operation::Check(view.clone()));
        journal.save(root)?;
        ticket.arm();
        if let Some(id) = confirmation.preview_id {
            previews.remove(&id);
        }
        Ok(CheckStart {
            view,
            execution: Some(CheckExecution {
                ticket,
                request,
                connection,
            }),
        })
    }

    pub fn execute(&self, mut execution: CheckExecution) -> Result<CheckView, AgentConfigError> {
        execution.ticket.check_owner(self.config.check_root())?;
        let started = Instant::now();
        let mut local_conditions = Vec::new();
        let result = if execution.request.kind == CheckKind::LocalConditions {
            self.local_conditions(
                &execution.request,
                &execution.connection,
                &mut local_conditions,
            )
            .map(|()| HttpCheckResult {
                models: Vec::new(),
                model: execution.request.model.clone(),
            })
        } else {
            http::run_http(
                &execution.connection,
                execution.request.kind,
                execution.request.model.as_deref(),
                HttpLimits::default(),
            )
        };
        let root = self.config.check_root();
        let deadline = execution.ticket.start_finalization();
        let _lock = completion_lock(root, deadline)?;
        let mut journal = Journal::load(root)?;
        let Some(Operation::Check(view)) = journal.operations.get_mut(&execution.ticket.command_id)
        else {
            return Err(AgentConfigError::NotFound);
        };
        if view.check_id != execution.ticket.id
            || view.state != CheckState::Sending
            || view.request != execution.request
            || view.connection_route != connection_route(&execution.request, &execution.connection)
        {
            return Err(AgentConfigError::CommandConflict);
        }
        view.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        view.local_conditions = local_conditions;
        match result {
            Ok(result) => {
                view.state = CheckState::Succeeded;
                view.models = result.models;
                view.model = result.model;
            }
            Err(code) => {
                // A lost response cannot establish whether the provider ran
                // the request. In particular, never invite an idempotent POST
                // replay after a timeout or an unreadable completion.
                view.state = if matches!(code, CheckFailure::Timeout | CheckFailure::Transport)
                    || execution.request.kind == CheckKind::MinimalRequest
                        && matches!(
                            code,
                            CheckFailure::InvalidResponse
                                | CheckFailure::ResponseTooLarge
                                | CheckFailure::UnsupportedEncoding
                        ) {
                    CheckState::OutcomeUnknown
                } else {
                    CheckState::Failed
                };
                view.code = Some(code);
            }
        }
        let result = view.clone();
        persist_result(root, &execution.ticket.id, &result)?;
        view.models.clear();
        journal.save(root)?;
        execution.ticket.complete();
        Ok(result)
    }

    fn local_conditions(
        &self,
        request: &CheckRequest,
        connection: &CheckConnection,
        conditions: &mut Vec<LocalCondition>,
    ) -> Result<(), CheckFailure> {
        conditions.push(LocalCondition {
            code: "channel_fields".into(),
            status: LocalConditionStatus::Passed,
        });
        if let Some(runtime) = request.runtime {
            let compatible = match runtime {
                ConfigRuntime::Claude => {
                    connection.protocol == ApiProtocol::AnthropicMessages
                        && connection.auth != ApiAuthentication::None
                }
                ConfigRuntime::Codex => {
                    connection.protocol == ApiProtocol::OpenaiResponses
                        && connection.auth != ApiAuthentication::XApiKey
                }
                ConfigRuntime::OpenCode | ConfigRuntime::Pi | ConfigRuntime::Dsh => {
                    match connection.protocol {
                        ApiProtocol::AnthropicMessages => {
                            connection.auth == ApiAuthentication::XApiKey
                        }
                        ApiProtocol::OpenaiResponses | ApiProtocol::OpenaiChat => {
                            connection.auth == ApiAuthentication::Bearer
                        }
                    }
                }
                ConfigRuntime::Kimi | ConfigRuntime::Qwen => {
                    connection.protocol == ApiProtocol::OpenaiChat
                        && connection.auth == ApiAuthentication::Bearer
                }
                ConfigRuntime::Codebuddy => {
                    matches!(
                        connection.protocol,
                        ApiProtocol::OpenaiChat | ApiProtocol::OpenaiResponses
                    ) && connection.auth == ApiAuthentication::Bearer
                }
                ConfigRuntime::Copilot | ConfigRuntime::Droid | ConfigRuntime::GrokBuild => {
                    connection.protocol == ApiProtocol::AnthropicMessages
                        || connection.auth != ApiAuthentication::XApiKey
                }
            };
            conditions.push(LocalCondition {
                code: "native_protocol".into(),
                status: if compatible {
                    LocalConditionStatus::Passed
                } else {
                    LocalConditionStatus::Blocked
                },
            });
            if !compatible {
                return Err(CheckFailure::UnsupportedProtocol);
            }
            if request.source == Some(CheckSource::DirectLocal) {
                let result = self.config.check_native_configuration(
                    runtime,
                    &request.channel_id,
                    request.channel_version,
                );
                let status = match &result {
                    Ok(()) => LocalConditionStatus::Passed,
                    Err(AgentConfigError::Busy | AgentConfigError::VersionConflict) => {
                        LocalConditionStatus::Unknown
                    }
                    Err(_) => LocalConditionStatus::Blocked,
                };
                conditions.push(LocalCondition {
                    code: "native_configuration_and_drift".into(),
                    status,
                });
                if let Err(error) = result {
                    return Err(match error {
                        AgentConfigError::ConfigDrift(_) => CheckFailure::ConfigDrift,
                        AgentConfigError::Busy | AgentConfigError::VersionConflict => {
                            CheckFailure::ConditionsUnknown
                        }
                        _ => CheckFailure::NativeConfigurationInvalid,
                    });
                }
            } else {
                conditions.push(LocalCondition {
                    code: "selected_source_configuration".into(),
                    status: LocalConditionStatus::Unknown,
                });
            }
        }
        for code in [
            "executable_and_version",
            "authentication_validity",
            "restricted_mode",
            "native_launch",
        ] {
            conditions.push(LocalCondition {
                code: code.into(),
                status: LocalConditionStatus::Unknown,
            });
        }
        // Passing configuration validation is not proof that the Agent starts.
        Err(CheckFailure::ConditionsUnknown)
    }

    pub fn get(&self, check_id: &str) -> Result<CheckView, AgentConfigError> {
        validation::identifier(check_id)?;
        let root = self.config.check_root();
        let _lock = io::lock(root)?;
        let mut journal = Journal::load(root)?;
        journal.recover(root)?;
        journal
            .operations
            .values()
            .find_map(|operation| match operation {
                Operation::Check(view) if view.check_id == check_id => {
                    Some(hydrate_check(root, view.clone()))
                }
                _ => None,
            })
            .unwrap_or(Err(AgentConfigError::NotFound))
    }

    pub fn by_command(&self, command_id: &str) -> Result<CheckView, AgentConfigError> {
        validation::identifier(command_id)?;
        let root = self.config.check_root();
        let _lock = io::lock(root)?;
        let mut journal = Journal::load(root)?;
        journal.recover(root)?;
        match journal.operations.get(command_id) {
            Some(Operation::Check(view)) => hydrate_check(root, view.clone()),
            _ => Err(AgentConfigError::NotFound),
        }
    }

    pub fn begin_scan(
        &self,
        command_id: &str,
        probe_versions: bool,
    ) -> Result<ScanStart, AgentConfigError> {
        validation::identifier(command_id)?;
        let root = self.config.check_root();
        let _lock = io::lock(root)?;
        let mut journal = Journal::load(root)?;
        journal.recover(root)?;
        if let Some(operation) = journal.operations.get(command_id) {
            return match operation {
                Operation::Scan(view) if view.probe_versions == probe_versions => Ok(ScanStart {
                    view: hydrate_scan(root, view.clone())?,
                    execution: None,
                }),
                _ => Err(AgentConfigError::CommandConflict),
            };
        }
        self.config.ensure_command_unused_locked(command_id)?;
        journal.admit()?;
        let operation_id = io::random_id()?;
        let mut ticket = Ticket::new(root, &operation_id, command_id)?;
        let view = ScanView {
            operation_id,
            command_id: command_id.into(),
            probe_versions,
            state: CheckState::Sending,
            result: None,
        };
        journal
            .operations
            .insert(command_id.into(), Operation::Scan(view.clone()));
        journal.latest_scan = Some(command_id.into());
        journal.save(root)?;
        ticket.arm();
        Ok(ScanStart {
            view,
            execution: Some(ScanExecution { ticket }),
        })
    }

    /// `result` is constructed only by a trusted scanner. It must contain fixed
    /// diagnostics and metadata, never raw process output or native file data.
    pub fn finish_scan(
        &self,
        mut execution: ScanExecution,
        result: Value,
    ) -> Result<ScanView, AgentConfigError> {
        execution.ticket.check_owner(self.config.check_root())?;
        let bytes =
            serde_json::to_vec(&result).map_err(|_| AgentConfigError::StorageUnavailable)?;
        if bytes.len() > MAX_SCAN_BYTES {
            return Err(AgentConfigError::InvalidInput("发现结果超过大小上限。"));
        }
        let root = self.config.check_root();
        let deadline = execution.ticket.start_finalization();
        let _lock = completion_lock(root, deadline)?;
        let mut journal = Journal::load(root)?;
        let Some(Operation::Scan(view)) = journal.operations.get_mut(&execution.ticket.command_id)
        else {
            return Err(AgentConfigError::NotFound);
        };
        if view.operation_id != execution.ticket.id || view.state != CheckState::Sending {
            return Err(AgentConfigError::CommandConflict);
        }
        view.state = CheckState::Succeeded;
        view.result = Some(result);
        let result = view.clone();
        persist_result(root, &execution.ticket.id, &result)?;
        view.result = None;
        journal.save(root)?;
        execution.ticket.complete();
        Ok(result)
    }

    pub fn latest_scan(&self) -> Result<Option<ScanView>, AgentConfigError> {
        let root = self.config.check_root();
        let _lock = io::lock(root)?;
        let mut journal = Journal::load(root)?;
        journal.recover(root)?;
        match journal
            .latest_scan
            .as_ref()
            .and_then(|command| journal.operations.get(command))
        {
            Some(Operation::Scan(view)) => hydrate_scan(root, view.clone()).map(Some),
            None => Ok(None),
            _ => Err(AgentConfigError::StorageUnavailable),
        }
    }

    pub fn scan_by_command(&self, command_id: &str) -> Result<ScanView, AgentConfigError> {
        validation::identifier(command_id)?;
        let root = self.config.check_root();
        let _lock = io::lock(root)?;
        let mut journal = Journal::load(root)?;
        journal.recover(root)?;
        match journal.operations.get(command_id) {
            Some(Operation::Scan(view)) => hydrate_scan(root, view.clone()),
            _ => Err(AgentConfigError::NotFound),
        }
    }
}

fn validate_request(request: &CheckRequest) -> Result<(), AgentConfigError> {
    validation::identifier(&request.channel_id)?;
    if request.channel_version == 0
        || request.model.as_ref().is_some_and(|model| {
            model.is_empty()
                || model.len() > 256
                || model.trim() != model
                || model.chars().any(char::is_control)
        })
    {
        return Err(AgentConfigError::InvalidInput("检查渠道版本或模型无效。"));
    }
    Ok(())
}

fn selected_model(
    request: &CheckRequest,
    connection: &CheckConnection,
) -> Result<Option<String>, AgentConfigError> {
    let model = request
        .model
        .clone()
        .or_else(|| connection.default_model.clone());
    if connection.key.as_ref().is_some_and(|key| {
        connection.base_url.contains(key) || model.as_ref().is_some_and(|model| model.contains(key))
    }) {
        return Err(AgentConfigError::InvalidInput(
            "密钥不能出现在检查地址或模型中。",
        ));
    }
    if request.kind != CheckKind::MinimalRequest {
        return Ok(None);
    }
    if model.is_none() {
        return Err(AgentConfigError::InvalidInput("最小请求前请选择模型。"));
    }
    Ok(model)
}

fn same_request(saved: &CheckRequest, supplied: &CheckRequest) -> bool {
    let mut supplied = supplied.clone();
    // Only inference uses a model. Replaying a default-model inference request
    // uses the originally frozen choice, not a later channel default.
    if supplied.kind != CheckKind::MinimalRequest || supplied.model.is_none() {
        supplied.model.clone_from(&saved.model);
    }
    saved == &supplied
}

fn connection_route(
    request: &CheckRequest,
    connection: &CheckConnection,
) -> Option<CheckConnectionRoute> {
    if request.kind == CheckKind::LocalConditions {
        return None;
    }
    Some(match &connection.http_proxy {
        Some(origin) => CheckConnectionRoute::HttpProxy {
            origin: origin.clone(),
        },
        None => CheckConnectionRoute::Direct,
    })
}

/// The configuration lock covers the old journal and every referenced result.
/// Only committing checks.json as schema2 freezes this baseline; if admission
/// fails while the journal is still schema1, the next attempt recaptures it.
fn preserve_check_route_baseline(root: &Path) -> Result<(), AgentConfigError> {
    let journal = Journal::load(root)?;
    if journal.schema_version >= CONNECTION_ROUTE_SCHEMA {
        return Ok(());
    }
    let checks = io::read(&root.join("checks.json"))?;
    let directory = root.join("backups");
    let marker = directory.join("checks-before-schema2-manifest.json");
    let mut results = BTreeMap::new();
    io::remove(&marker)?;
    io::write_private(
        &directory.join("checks-before-schema2.json"),
        checks.as_deref().unwrap_or(b"null"),
    )?;
    for operation in journal.operations.values() {
        let id = operation.id();
        if results.contains_key(id) {
            continue;
        }
        let bytes = io::read(&result_path(root, id))?;
        if bytes.is_none()
            && matches!(
                operation.state(),
                CheckState::Succeeded | CheckState::Failed
            )
        {
            return Err(AgentConfigError::StorageUnavailable);
        }
        let target = directory.join(format!("checks-before-schema2-result-{id}.json"));
        if let Some(bytes) = &bytes {
            io::write_private(&target, bytes)?;
        } else {
            io::remove(&target)?;
        }
        results.insert(id.to_owned(), bytes.is_some());
    }
    let saved_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|time| u64::try_from(time.as_millis()).ok())
        .ok_or(AgentConfigError::StorageUnavailable)?;
    io::write_private(
        &marker,
        &serde_json::to_vec(&serde_json::json!({
            "schema_version": 1, "source_check_schema": journal.schema_version,
            "saved_at_ms": saved_at_ms, "had_checks": checks.is_some(),
            "results": results,
        }))
        .map_err(|_| AgentConfigError::StorageUnavailable)?,
    )
}

fn result_path(root: &Path, id: &str) -> PathBuf {
    root.join("checks").join(format!("{id}.json"))
}
fn lease_path(root: &Path, id: &str) -> PathBuf {
    root.join("checks").join(format!("{id}.lease"))
}

fn persist_result(root: &Path, id: &str, result: &impl Serialize) -> Result<(), AgentConfigError> {
    io::write_private(
        &result_path(root, id),
        &serde_json::to_vec(result).map_err(|_| AgentConfigError::StorageUnavailable)?,
    )
}

fn hydrate_check(root: &Path, summary: CheckView) -> Result<CheckView, AgentConfigError> {
    let mut view = if matches!(summary.state, CheckState::Succeeded | CheckState::Failed) {
        let bytes = io::read(&result_path(root, &summary.check_id))?
            .ok_or(AgentConfigError::StorageUnavailable)?;
        let result: CheckView =
            serde_json::from_slice(&bytes).map_err(|_| AgentConfigError::StorageUnavailable)?;
        if result.check_id != summary.check_id
            || result.command_id != summary.command_id
            || result.request != summary.request
            || result.protocol != summary.protocol
            || result.base_host != summary.base_host
            || result.connection_route != summary.connection_route
            || result.state != summary.state
        {
            return Err(AgentConfigError::StorageUnavailable);
        }
        result
    } else {
        summary
    };
    // Earlier records could freeze a default model for non-inference checks.
    // Keep their identity checks above, but do not present that unused choice.
    if view.request.kind != CheckKind::MinimalRequest {
        view.request.model = None;
        view.model = None;
    }
    Ok(view)
}

fn hydrate_scan(root: &Path, summary: ScanView) -> Result<ScanView, AgentConfigError> {
    if summary.state == CheckState::Succeeded {
        let bytes = io::read(&result_path(root, &summary.operation_id))?
            .ok_or(AgentConfigError::StorageUnavailable)?;
        let result: ScanView =
            serde_json::from_slice(&bytes).map_err(|_| AgentConfigError::StorageUnavailable)?;
        if result.operation_id != summary.operation_id
            || result.command_id != summary.command_id
            || result.probe_versions != summary.probe_versions
            || result.state != summary.state
        {
            return Err(AgentConfigError::StorageUnavailable);
        }
        Ok(result)
    } else {
        Ok(summary)
    }
}

struct Ticket {
    root: PathBuf,
    id: String,
    command_id: String,
    lease: Option<io::LockGuard>,
    armed: bool,
    finalization_deadline: Option<Instant>,
}

impl Ticket {
    fn new(root: &Path, id: &str, command_id: &str) -> Result<Self, AgentConfigError> {
        Ok(Self {
            root: root.into(),
            id: id.into(),
            command_id: command_id.into(),
            lease: Some(io::operation_lease(root, id)?),
            // There is no durable intent until the caller saves its journal.
            // A failed admission must not wait for the caller's own mutex.
            armed: false,
            finalization_deadline: None,
        })
    }

    fn arm(&mut self) {
        self.armed = true;
    }

    fn start_finalization(&mut self) -> Instant {
        *self
            .finalization_deadline
            .get_or_insert_with(|| Instant::now() + COMPLETION_WAIT)
    }

    fn check_owner(&self, root: &Path) -> Result<(), AgentConfigError> {
        if root == self.root && self.armed {
            Ok(())
        } else {
            Err(AgentConfigError::InvalidInput("执行票据不属于此配置服务。"))
        }
    }

    fn complete(&mut self) {
        self.armed = false;
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if self.armed
            && let Ok(_lock) = completion_lock(
                &self.root,
                self.finalization_deadline
                    .unwrap_or_else(|| Instant::now() + COMPLETION_WAIT),
            )
            && let Ok(mut journal) = Journal::load(&self.root)
            && let Some(operation) = journal.operations.get_mut(&self.command_id)
            && operation.id() == self.id
            && operation.state() == CheckState::Sending
        {
            operation.interrupt();
            let _ = journal.save(&self.root);
        }
        // Keep the lease while waiting: a polling reader must still see an
        // active operation, not manufacture a crash before this finalization.
        drop(self.lease.take());
        let _ = io::remove(&lease_path(&self.root, &self.id));
    }
}

/// Only local Busy is retryable. No network/parser/scanner work is inside this
/// loop; permanent storage errors return immediately. A failed finalization's
/// Drop shares its original deadline rather than adding another wait budget.
fn completion_lock(root: &Path, deadline: Instant) -> Result<io::LockGuard, AgentConfigError> {
    loop {
        match io::lock_nowait(root) {
            Err(AgentConfigError::Busy) => {
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    return Err(AgentConfigError::Busy);
                };
                #[cfg(test)]
                tests::observe_completion_busy(root);
                std::thread::sleep(COMPLETION_RETRY.min(remaining));
            }
            result => return result,
        }
    }
}

pub(super) fn ensure_command_unused(root: &Path, command_id: &str) -> Result<(), AgentConfigError> {
    if Journal::load(root)?.operations.contains_key(command_id) {
        Err(AgentConfigError::CommandConflict)
    } else {
        Ok(())
    }
}

/// Caller already holds the shared configuration lock.
pub(super) fn operation_locked(
    root: &Path,
    command_id: &str,
) -> Result<Option<AgentConfigOperation>, AgentConfigError> {
    let mut journal = Journal::load(root)?;
    journal.recover(root)?;
    journal
        .operations
        .get(command_id)
        .cloned()
        .map(|operation| match operation {
            Operation::Check(view) => hydrate_check(root, view).map(AgentConfigOperation::Check),
            Operation::Scan(view) => hydrate_scan(root, view).map(AgentConfigOperation::Scan),
        })
        .transpose()
}

#[cfg(test)]
#[path = "../../tests/agent_config_checks/tests.rs"]
mod tests;
