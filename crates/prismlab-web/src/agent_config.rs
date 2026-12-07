//! User-level channel management. Paths and discovery environment come from the
//! trusted launcher; no HTTP DTO accepts a filesystem path or launch program.

use std::{
    collections::BTreeMap,
    ffi::OsString,
    fmt,
    path::{Component, Path as FilePath, PathBuf},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

use axum::{
    Json, Router,
    extract::{
        DefaultBodyLimit, Path, Request, State,
        rejection::{JsonRejection, PathRejection},
    },
    http::StatusCode,
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{any, get, post, put},
};
use prismlab_host::agent_config::native_models::native_model_choices;
use prismlab_host::agent_config::{
    AclBackend, AdditionalConfigTargets, AgentCatalog, AgentCheckService, AgentConfigError,
    AgentConfigPaths, AgentConfigService, AgentDiscovery, ApiAuthentication, ApiProtocol,
    AppliedChannelState, ChannelInput, ChannelModel, CheckConfirmation, CheckKind, CheckRequest,
    CheckSource, ConfigRuntime, CustomAgentDiagnosticKind, DiscoveryEnvironment,
    MagpieImportRequest, NativeActionKind, NativeConfigAction, NativePreviewRequest,
    RuntimeAuthWrite, SecretUpdate, SystemAclBackend, builtin_catalog, detect_magpie,
    discover_agent, load_custom_agents, probe_discovered_version,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use crate::{
    Config, StartupError, agents::AgentDirectory, config_restart, dto, error::ApiError,
    projects::Projects,
};

type InitializationResult = Result<Arc<Configured>, InitializationFailure>;

mod resources;

#[cfg(test)]
#[path = "tests/magpie_and_accounts_http.rs"]
mod magpie_and_accounts_http;

#[derive(Clone, Default)]
pub(crate) struct Context {
    initialized: Option<Arc<OnceLock<InitializationResult>>>,
    /// Opened Projects told about confirmed native writes (DESIGN §6.3).
    projects: Arc<OnceLock<Arc<Projects>>>,
    oauth_observers: Arc<Mutex<BTreeMap<String, String>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum TeamPreferenceMode {
    AllInstalled,
    Selected,
}

impl Default for TeamPreferenceMode {
    fn default() -> Self {
        Self::Selected
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TeamMemberPreference {
    pub enabled: bool,
    #[serde(default)]
    pub default_model: Option<String>,
    #[serde(default)]
    pub role_description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct TeamPreferences {
    pub mode: TeamPreferenceMode,
    pub members: BTreeMap<String, TeamMemberPreference>,
}

const TEAM_PREFERENCES_FILE: &str = "team-preferences.json";
pub(crate) const CONVERSATION_TEAM_PREFERENCES_FILE: &str = "conversation-team-preferences.json";
const TEAM_PREFERENCES_MAX_BYTES: u64 = 128 * 1024;

/// Automatic team assembly uses the same private Agent configuration root as
/// the settings API. If Agent configuration is not enabled, its defaults apply.
pub(crate) fn load_team_preferences(agents: &AgentDirectory) -> Result<TeamPreferences, ApiError> {
    let Some(configuration) = agents.resources() else {
        return Ok(TeamPreferences::default());
    };
    read_team_preferences(configuration.private_root())
}

/// Read-only view of the applied channel state for launch observations
/// (CONFIG DESIGN §6.2), shared with the native factory through the Agent
/// directory. It observes the one startup initialization and never starts,
/// waits for or retries it.
#[derive(Clone, Default)]
pub(crate) struct AppliedChannels {
    initialized: Option<Arc<OnceLock<InitializationResult>>>,
}

impl AppliedChannels {
    pub(crate) fn resources(&self) -> Option<Arc<AgentConfigService>> {
        Some(
            self.initialized
                .as_ref()?
                .get()?
                .as_ref()
                .ok()?
                .channels
                .clone(),
        )
    }
    /// `None` when channel management is not enabled, still starting, failed,
    /// busy or unreadable: the launch is then recorded as unavailable.
    pub(crate) fn state(&self, runtime: impl Into<ConfigRuntime>) -> Option<AppliedChannelState> {
        let configured = self.initialized.as_ref()?.get()?.as_ref().ok()?;
        configured.channels.applied_channel(runtime).ok()
    }
    pub(crate) fn state_for_model(
        &self,
        runtime: ConfigRuntime,
        model: Option<&str>,
    ) -> Option<AppliedChannelState> {
        let state = self.state(runtime)?;
        let (AppliedChannelState::Active(facts), Some(model)) = (&state, model) else {
            return Some(state);
        };
        if !matches!(
            runtime,
            ConfigRuntime::Codebuddy
                | ConfigRuntime::Copilot
                | ConfigRuntime::Droid
                | ConfigRuntime::GrokBuild
                | ConfigRuntime::Dsh
        ) {
            return Some(state);
        }
        let raw = match runtime {
            ConfigRuntime::Droid => model.strip_prefix("custom:prismlab/").map(str::to_owned),
            ConfigRuntime::Copilot | ConfigRuntime::GrokBuild => {
                model.strip_prefix("prismlab/").map(str::to_owned)
            }
            ConfigRuntime::Dsh => {
                model
                    .strip_prefix("prismlab/")
                    .map(str::to_owned)
                    .or_else(|| {
                        serde_json::from_str::<[String; 2]>(model)
                            .ok()
                            .and_then(|[provider, id]| (provider == "prismlab").then_some(id))
                    })
            }
            _ => Some(model.trim_start_matches("custom-local:").to_owned()),
        };
        let configured = self.initialized.as_ref()?.get()?.as_ref().ok()?;
        let matches = configured
            .channels
            .channels()
            .ok()?
            .into_iter()
            .find(|channel| channel.id == facts.channel_id)
            .is_some_and(|channel| {
                raw.as_deref().is_some_and(|raw| {
                    channel.models.iter().any(|item| item.id == raw)
                        || channel.default_model.as_deref() == Some(raw)
                })
            });
        Some(if matches {
            state
        } else {
            AppliedChannelState::Unmanaged
        })
    }
}

impl fmt::Debug for AppliedChannels {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AppliedChannels")
            .field("enabled", &self.initialized.is_some())
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InitializationFailure {
    AclUnavailable,
    InvalidRoot,
    StorageSchemaUnsupported,
    StorageUnavailable,
    WorkerUnavailable,
}

impl InitializationFailure {
    fn code(self) -> &'static str {
        match self {
            Self::AclUnavailable => "acl_unavailable",
            Self::InvalidRoot => "invalid_root",
            Self::StorageSchemaUnsupported => "storage_schema_unsupported",
            Self::StorageUnavailable => "storage_unavailable",
            Self::WorkerUnavailable => "worker_unavailable",
        }
    }
}

impl From<AgentConfigError> for InitializationFailure {
    fn from(error: AgentConfigError) -> Self {
        match error {
            AgentConfigError::UnsafePath | AgentConfigError::PathOverlap => Self::InvalidRoot,
            AgentConfigError::UnsupportedSchema => Self::StorageSchemaUnsupported,
            _ => Self::StorageUnavailable,
        }
    }
}

#[derive(Clone, Copy)]
enum AvailabilityError {
    NotConfigured,
    Starting,
    Unavailable(InitializationFailure),
}

impl AvailabilityError {
    fn api_error(self) -> ApiError {
        let (code, message) = match self {
            Self::NotConfigured => (
                "agent_config_not_configured",
                "本次服务未启用 Agent 配置管理，请从配套启动器重新启动。",
            ),
            Self::Starting => (
                "agent_config_starting",
                "渠道配置正在初始化，请稍后再试；Lab 其他功能可正常使用。",
            ),
            Self::Unavailable(_) => (
                "agent_config_unavailable",
                "渠道配置初始化失败，Lab 其他功能可正常使用。请检查本机存储或安全策略，重启 Lab 后再试。",
            ),
        };
        ApiError {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code,
            message,
        }
    }
}

impl IntoResponse for AvailabilityError {
    fn into_response(self) -> Response {
        let error = self.api_error();
        if let Self::Unavailable(reason) = self {
            return (
                error.status,
                Json(json!({"error": {
                    "code": error.code, "message": error.message, "reason": reason.code()
                }})),
            )
                .into_response();
        }
        error.into_response()
    }
}

/// Classify ACL failures without retaining paths or the OS/helper error text.
struct StartupAcl {
    backend: Arc<dyn AclBackend>,
    failed: AtomicBool,
}

impl AclBackend for StartupAcl {
    fn secure_private_directory(&self, path: &FilePath) -> Result<(), AgentConfigError> {
        let result = self.backend.secure_private_directory(path);
        if result.is_err() {
            self.failed.store(true, Ordering::Relaxed);
        }
        result
    }

    fn copy_acl(&self, source: &FilePath, destination: &FilePath) -> Result<(), AgentConfigError> {
        self.backend.copy_acl(source, destination)
    }
}

struct Configured {
    channels: Arc<AgentConfigService>,
    checks: Arc<AgentCheckService>,
    catalog: AgentCatalog,
    catalog_diagnostics: Vec<Value>,
    environment: DiscoveryEnvironment,
    search_paths: Arc<crate::discovery::SearchPaths>,
    slots: Arc<Semaphore>,
    network_slots: Arc<Semaphore>,
    store_gate: Arc<tokio::sync::Mutex<()>>,
    startup_handoff: OnceLock<()>,
    notification_gate: Mutex<()>,
    #[cfg(test)]
    notification_observer: OnceLock<Arc<dyn Fn() + Send + Sync>>,
}

impl Configured {
    fn environment(&self) -> DiscoveryEnvironment {
        let mut environment = self.environment.clone();
        environment.path = self.search_paths.refresh(false).path;
        environment
    }

    fn notify_startup(&self, projects: &Projects) {
        self.startup_handoff.get_or_init(|| {
            self.notify_pending(projects);
        });
    }

    fn notify_pending(&self, projects: &Projects) {
        // Keep this gate across snapshot, Project publication and journal ack.
        // Otherwise a delayed snapshot could reach a newly opened Project
        // after a newer version, where the old version has no dedup receipt.
        let Ok(_gate) = self.notification_gate.lock() else {
            return;
        };
        #[cfg(test)]
        if let Some(observer) = self.notification_observer.get() {
            config_restart::notify_pending_observed(&self.channels, projects, observer.as_ref());
            return;
        }
        config_restart::notify_pending(&self.channels, projects);
    }

    fn receipt_summary(
        &self,
        projects: Option<&Projects>,
        command_id: &str,
        change: &prismlab_host::agent_config::NativeConfigChanged,
    ) -> Result<config_restart::RestartSummary, AgentConfigError> {
        let _gate = self
            .notification_gate
            .lock()
            .map_err(|_| AgentConfigError::StorageUnavailable)?;
        Ok(config_restart::receipt_summary(
            &self.channels,
            projects,
            command_id,
            change,
        ))
    }
}

impl fmt::Debug for Context {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AgentConfigContext")
            .field("enabled", &self.initialized.is_some())
            .finish_non_exhaustive()
    }
}

impl Context {
    /// An omitted option never resolves or opens a native user directory.
    #[cfg(test)]
    pub(crate) fn from_startup(config: &Config) -> Result<Self, StartupError> {
        let path = std::env::var_os("PATH")
            .map(|value| std::env::split_paths(&value).collect())
            .unwrap_or_default();
        Self::from_startup_with_search_paths(
            config,
            Arc::new(crate::discovery::SearchPaths::live(path)),
        )
    }

    pub(crate) fn from_startup_with_search_paths(
        config: &Config,
        search_paths: Arc<crate::discovery::SearchPaths>,
    ) -> Result<Self, StartupError> {
        let Some(root) = config.agent_config_root.clone() else {
            return Ok(Self::default());
        };
        let forbidden = startup_forbidden_roots(config);
        validate_startup_root(&root, &forbidden)?;
        let custom = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .map(|path| path.join("PrismLab/agents.d"));
        Ok(Self::background(move || {
            let (catalog, diagnostics) = load_catalog(custom)?;
            let environment = startup_environment(&catalog, |name| std::env::var_os(name));
            let paths = startup_paths(root, &environment, forbidden)
                .map_err(|_| InitializationFailure::InvalidRoot)?;
            Self::open(
                paths,
                environment,
                catalog,
                diagnostics,
                Arc::new(SystemAclBackend),
                Some(search_paths),
            )
        }))
    }

    /// One attempt per Lab startup. Requests only observe the monotonic result;
    /// neither polling nor a failed worker can dispatch another initialization.
    fn background(initialize: impl FnOnce() -> InitializationResult + Send + 'static) -> Self {
        let initialized = Arc::new(OnceLock::new());
        let result = initialized.clone();
        let projects = Arc::new(OnceLock::<Arc<Projects>>::new());
        let consumer_projects = Arc::downgrade(&projects);
        tokio::spawn(async move {
            let outcome = tokio::task::spawn_blocking(initialize)
                .await
                .unwrap_or(Err(InitializationFailure::WorkerUnavailable));
            if let Err(reason) = &outcome {
                eprintln!("PrismLab agent_config_unavailable reason={}", reason.code());
            }
            let _ = result.set(outcome);
            if let (Some(Ok(configured)), Some(projects_slot)) =
                (result.get(), consumer_projects.upgrade())
                && let Some(projects) = projects_slot.get()
            {
                let configured = configured.clone();
                let projects = projects.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    let _store = configured.store_gate.blocking_lock();
                    configured.notify_startup(&projects);
                })
                .await;
            }
        });
        Self {
            initialized: Some(initialized),
            projects,
            oauth_observers: Default::default(),
        }
    }

    /// The applied channel state as launches observe it.
    pub(crate) fn applied_channels(&self) -> AppliedChannels {
        AppliedChannels {
            initialized: self.initialized.clone(),
        }
    }

    /// A confirmed write that changed native fields is handed to every
    /// Project opened in this Lab, whose running instances that read the file
    /// then show the pending-restart prompt.
    pub(crate) fn with_projects(self, projects: Arc<Projects>) -> Self {
        let projects = self.projects.get_or_init(|| projects);
        projects.checks.attach_events(projects.agents.events());
        // Initialization and Projects assembly can complete in either order.
        // Both sides observe the shared cells; duplicate delivery is safe and
        // never starts/restarts an Agent. Do not consume receipts before this.
        if let Ok(configured) = self.get() {
            // This is startup assembly, before routes can accept requests.
            // Complete the short receipt handoff here rather than race the
            // first request with an unnecessary background journal lock.
            configured.notify_startup(projects);
        }
        self
    }

    fn publish_operation(&self, kind: &'static str, id: &str, state: &str) {
        if let Some(projects) = self.projects.get() {
            projects.agents.events().operation(kind, id, state);
        }
    }

    fn open(
        paths: AgentConfigPaths,
        environment: DiscoveryEnvironment,
        catalog: AgentCatalog,
        diagnostics: Vec<Value>,
        backend: Arc<dyn AclBackend>,
        search_paths: Option<Arc<crate::discovery::SearchPaths>>,
    ) -> InitializationResult {
        let acl = Arc::new(StartupAcl {
            backend,
            failed: AtomicBool::new(false),
        });
        let channels = AgentConfigService::open_with_target_files(
            paths,
            additional_config_targets(&environment),
            secondary_config_targets(&environment),
            acl.clone(),
        )
        .map_err(|error| {
            if acl.failed.load(Ordering::Relaxed) {
                InitializationFailure::AclUnavailable
            } else {
                error.into()
            }
        })?;
        let channels = channels.with_legacy_kimi(legacy_kimi_configuration(&environment));
        Self::assemble(
            Arc::new(channels),
            environment,
            catalog,
            diagnostics,
            search_paths,
        )
        .map_err(Into::into)
    }

    #[cfg(test)]
    pub(crate) fn initializing_with_acl(
        paths: AgentConfigPaths,
        environment: DiscoveryEnvironment,
        backend: Arc<dyn AclBackend>,
    ) -> Self {
        Self::background(move || {
            let (catalog, diagnostics) = load_catalog(None)?;
            Self::open(paths, environment, catalog, diagnostics, backend, None)
        })
    }

    #[cfg(test)]
    pub(crate) fn configured(
        channels: Arc<AgentConfigService>,
        environment: DiscoveryEnvironment,
        custom_directory: Option<PathBuf>,
    ) -> Result<Self, AgentConfigError> {
        let (catalog, diagnostics) = load_catalog(custom_directory)?;
        Ok(Self {
            initialized: Some(Arc::new(OnceLock::from(Ok(Self::assemble(
                channels,
                environment,
                catalog,
                diagnostics,
                None,
            )?)))),
            projects: Arc::new(OnceLock::new()),
            oauth_observers: Default::default(),
        })
    }

    #[cfg(test)]
    pub(crate) fn observe_notification_snapshot(&self, observer: Arc<dyn Fn() + Send + Sync>) {
        assert!(
            self.get()
                .unwrap()
                .notification_observer
                .set(observer)
                .is_ok()
        );
    }

    #[cfg(test)]
    pub(crate) fn notification_busy(&self) -> bool {
        let configured = self.get().unwrap();
        matches!(
            configured.notification_gate.try_lock(),
            Err(std::sync::TryLockError::WouldBlock)
        )
    }

    fn assemble(
        channels: Arc<AgentConfigService>,
        environment: DiscoveryEnvironment,
        catalog: AgentCatalog,
        diagnostics: Vec<Value>,
        search_paths: Option<Arc<crate::discovery::SearchPaths>>,
    ) -> Result<Arc<Configured>, AgentConfigError> {
        let checks = Arc::new(AgentCheckService::open(channels.clone())?);
        Ok(Arc::new(Configured {
            channels,
            checks,
            catalog,
            catalog_diagnostics: diagnostics,
            search_paths: search_paths.unwrap_or_else(|| {
                Arc::new(crate::discovery::SearchPaths::fixed(
                    environment.path.clone(),
                ))
            }),
            environment,
            slots: Arc::new(Semaphore::new(8)),
            network_slots: Arc::new(Semaphore::new(4)),
            store_gate: Arc::new(tokio::sync::Mutex::new(())),
            startup_handoff: OnceLock::new(),
            notification_gate: Mutex::new(()),
            #[cfg(test)]
            notification_observer: OnceLock::new(),
        }))
    }

    fn get(&self) -> Result<Arc<Configured>, ApiError> {
        self.readiness().map_err(AvailabilityError::api_error)
    }

    fn readiness(&self) -> Result<Arc<Configured>, AvailabilityError> {
        let initialized = self
            .initialized
            .as_ref()
            .ok_or(AvailabilityError::NotConfigured)?;
        match initialized.get() {
            None => Err(AvailabilityError::Starting),
            Some(Ok(configured)) => Ok(configured.clone()),
            Some(Err(reason)) => Err(AvailabilityError::Unavailable(*reason)),
        }
    }

    /// Serializes intra-process access to `state.channels` so sibling browser requests
    /// (e.g. ResourceLibrary or Settings mounting concurrent reads) never self-collide
    /// on the OS exclusive lock file with spurious 503 `busy`. External-process lock
    /// contention still returns `AgentConfigError::Busy` immediately.
    async fn inspect<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Configured) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, ApiError> {
        self.inspect_inner(true, operation).await
    }

    /// Runs a read-only filesystem scan (such as `local_resources`) without holding
    /// `store_gate` during the scan itself, while still serializing the brief
    /// `notify_startup` / `notify_pending` journal checks against `store_gate`.
    async fn inspect_unlocked<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Configured) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, ApiError> {
        self.inspect_inner(false, operation).await
    }

    /// Acquires a bounded `network_slots` permit and runs a blocking remote
    /// HTTP operation off `store_gate` so slow upstream calls never starve
    /// intra-process configuration reads or writes.
    async fn inspect_network<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&Configured) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, ApiError> {
        let configured = self.get()?;
        let net_permit = configured
            .network_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| agent_error(AgentConfigError::Busy))?;
        self.inspect_unlocked(move |state| {
            let _net_permit = net_permit;
            operation(state)
        })
        .await
    }

    async fn inspect_inner<T: Send + 'static>(
        &self,
        serialize_store: bool,
        operation: impl FnOnce(&Configured) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, ApiError> {
        let configured = self.get()?;
        let permit = configured
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| agent_error(AgentConfigError::Busy))?;
        let store_guard = if serialize_store {
            Some(configured.store_gate.clone().lock_owned().await)
        } else {
            None
        };
        let projects = self.projects.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let _store_guard = store_guard;
            if let Some(projects) = projects.get() {
                if _store_guard.is_none() {
                    let _notify = configured.store_gate.blocking_lock();
                    configured.notify_startup(projects);
                    configured.notify_pending(projects);
                } else {
                    configured.notify_startup(projects);
                    configured.notify_pending(projects);
                }
            }
            let result = operation(&configured);
            // A failed confirm can still have a recovered, completed receipt.
            // Preserve its error while delivering only recorded side effects.
            if let Some(projects) = projects.get() {
                if _store_guard.is_none() {
                    let _notify = configured.store_gate.blocking_lock();
                    configured.notify_pending(projects);
                } else {
                    configured.notify_pending(projects);
                }
            }
            result
        })
        .await
        .map_err(|_| agent_error(AgentConfigError::StorageUnavailable))?
    }

    /// An existing command needs no dispatch capacity. The host begin method
    /// still validates its original operation type, object and request; this
    /// lookup alone never grants a replay across command namespaces.
    async fn replay<T: Send + 'static>(
        &self,
        command_id: String,
        operation: impl FnOnce(&Configured) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<Option<T>, ApiError> {
        self.inspect(move |state| match state.channels.operation(&command_id) {
            Ok(_) => operation(state).map(Some),
            Err(AgentConfigError::NotFound) => Ok(None),
            Err(error) => Err(agent_error(error)),
        })
        .await
    }
}

/// Only lexical assembly errors are fatal to Lab. Filesystem validation and ACL
/// enforcement remain in the background host initializer, never relaxed.
fn startup_forbidden_roots(config: &Config) -> Vec<PathBuf> {
    let mut roots = vec![config.workspace.clone(), config.private_state.clone()];
    if !config.web_dir.as_os_str().is_empty() {
        roots.push(config.web_dir.clone());
    }
    roots
}

fn validate_startup_root(root: &FilePath, forbidden: &[PathBuf]) -> Result<(), StartupError> {
    let normalize = |path: &FilePath| -> Result<PathBuf, StartupError> {
        if !path.is_absolute()
            || path
                .components()
                .any(|part| matches!(part, Component::ParentDir))
        {
            return Err(StartupError::InvalidArguments);
        }
        Ok(path.components().collect())
    };
    let root = normalize(root)?;
    for path in forbidden {
        let path = normalize(path)?;
        let same = |left: &FilePath, right: &FilePath| {
            #[cfg(windows)]
            {
                left.to_string_lossy().to_lowercase() == right.to_string_lossy().to_lowercase()
            }
            #[cfg(not(windows))]
            {
                left == right
            }
        };
        if root.ancestors().any(|part| same(part, &path))
            || path.ancestors().any(|part| same(part, &root))
        {
            return Err(StartupError::InvalidArguments);
        }
    }
    Ok(())
}

pub(crate) fn load_catalog(
    custom_directory: Option<PathBuf>,
) -> Result<(AgentCatalog, Vec<Value>), AgentConfigError> {
    let mut catalog = builtin_catalog().map_err(|_| AgentConfigError::UnsupportedSchema)?;
    let mut diagnostics = Vec::new();
    if let Some(directory) = custom_directory {
        let custom = load_custom_agents(&directory)?;
        catalog.agents.extend(custom.agents);
        diagnostics = custom
            .diagnostics
            .into_iter()
            .map(
                |item| json!({"file_name":item.file_name,"code":custom_diagnostic_code(item.kind)}),
            )
            .collect();
    }
    Ok((catalog, diagnostics))
}

fn custom_diagnostic_code(kind: CustomAgentDiagnosticKind) -> &'static str {
    match kind {
        CustomAgentDiagnosticKind::InvalidDocument => "invalid_document",
        CustomAgentDiagnosticKind::UnsafeOrUnreadableFile => "unsafe_or_unreadable_file",
        CustomAgentDiagnosticKind::FileTooLarge => "file_too_large",
        CustomAgentDiagnosticKind::TooManyFiles => "too_many_files",
        CustomAgentDiagnosticKind::IdConflict => "id_conflict",
    }
}

pub(crate) fn startup_environment(
    catalog: &AgentCatalog,
    read: impl Fn(&str) -> Option<OsString>,
) -> DiscoveryEnvironment {
    let mut environment = DiscoveryEnvironment {
        path: read("PATH")
            .map(|value| std::env::split_paths(&value).collect())
            .unwrap_or_default(),
        home: read("USERPROFILE")
            .or_else(|| read("HOME"))
            .map(PathBuf::from),
        appdata: read("APPDATA").map(PathBuf::from),
        localappdata: read("LOCALAPPDATA").map(PathBuf::from),
        ..DiscoveryEnvironment::default()
    };
    for agent in &catalog.agents {
        for rule in agent
            .config_paths
            .iter()
            .chain(&agent.session_paths)
            .chain(&agent.extra_search_dirs)
            .chain(&agent.identity_signals.trusted_executable_dirs)
        {
            for template in &rule.alternatives {
                if let Some(name) = template
                    .strip_prefix("{env:")
                    .and_then(|value| value.split_once('}'))
                    .map(|(name, _)| name)
                    && let Some(path) = read(name)
                {
                    environment.variables.insert(name.into(), path.into());
                }
            }
        }
    }
    for name in [
        "OPENCODE_CONFIG",
        "OPENCODE_CONFIG_DIR",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "PRISMLAB_TOOLS_DIR",
        "MAGPIE_ADDR",
        "PI_CODING_AGENT_DIR",
        "KIMI_CODE_HOME",
        "KIMI_SHARE_DIR",
        "QWEN_HOME",
        "CODEBUDDY_CONFIG_DIR",
        "WORKBUDDY_CONFIG_DIR",
        "CODEBUDDY_PROJECT_CONFIG_DIR",
        "CODEBUDDY_DISABLE_CUSTOM_MODELS_FILE",
        "CODEBUDDY_MODEL",
        "COPILOT_HOME",
        "COPILOT_PROVIDERS_CONFIG",
        "FACTORY_HOME_OVERRIDE",
        "FACTORY_RUNTIME_SETTINGS_PATH",
        "NPM_CONFIG_PREFIX",
        "NVM_HOME",
        "NVM_DIR",
        "NVM_SYMLINK",
        "PNPM_HOME",
        "FNM_DIR",
        "VOLTA_HOME",
        "BUN_INSTALL",
        "YARN_GLOBAL_FOLDER",
        "CARGO_HOME",
        "UV_TOOL_BIN_DIR",
        "UV_TOOL_DIR",
        "PIPX_BIN_DIR",
        "SCOOP",
        "ChocolateyInstall",
    ] {
        if let Some(path) = read(name) {
            environment.variables.insert(name.into(), path.into());
        }
    }
    environment
}

/// Native configuration locations follow each Agent's own environment and
/// existing-file precedence. No config contents or authentication are read.
pub(crate) fn additional_config_targets(
    environment: &DiscoveryEnvironment,
) -> AdditionalConfigTargets {
    let mut targets = AdditionalConfigTargets::new();
    let Some(home) = environment.home.as_ref().filter(|path| path.is_absolute()) else {
        return targets;
    };
    let root = |name: &str, fallback: PathBuf| {
        environment
            .variables
            .get(name)
            .filter(|path| path.is_absolute())
            .cloned()
            .unwrap_or(fallback)
    };
    let config_home = root("XDG_CONFIG_HOME", home.join(".config"));
    let opencode_dir = root("OPENCODE_CONFIG_DIR", config_home.join("opencode"));
    let opencode = environment
        .variables
        .get("OPENCODE_CONFIG")
        .filter(|path| path.is_absolute())
        .cloned()
        .unwrap_or_else(|| {
            ["opencode.jsonc", "opencode.json", "config.json"]
                .iter()
                .map(|name| opencode_dir.join(name))
                .find(|path| path.is_file())
                .unwrap_or_else(|| opencode_dir.join("opencode.json"))
        });
    targets.insert(ConfigRuntime::OpenCode, opencode);
    let pi_root = environment
        .variables
        .get("PI_CODING_AGENT_DIR")
        .map(|value| {
            let text = value.to_string_lossy();
            if text == "~" {
                home.clone()
            } else if let Some(relative) =
                text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\"))
            {
                home.join(relative)
            } else {
                value.clone()
            }
        })
        .unwrap_or_else(|| home.join(".pi/agent"));
    targets.insert(ConfigRuntime::Pi, pi_root.join("settings.json"));
    let kimi = environment
        .variables
        .get("KIMI_CODE_HOME")
        .filter(|path| path.is_absolute())
        .cloned()
        .or_else(|| {
            home.join(".kimi-code")
                .is_dir()
                .then(|| home.join(".kimi-code"))
        })
        .or_else(|| {
            environment
                .variables
                .get("KIMI_SHARE_DIR")
                .filter(|path| path.is_absolute())
                .cloned()
        })
        .or_else(|| home.join(".kimi").is_dir().then(|| home.join(".kimi")))
        .unwrap_or_else(|| home.join(".kimi-code"));
    targets.insert(ConfigRuntime::Kimi, kimi.join("config.toml"));
    targets.insert(
        ConfigRuntime::Qwen,
        root("QWEN_HOME", home.join(".qwen")).join("settings.json"),
    );
    for runtime in [
        ConfigRuntime::Codebuddy,
        ConfigRuntime::Copilot,
        ConfigRuntime::Dsh,
    ] {
        if let Some((primary, _)) =
            prismlab_host::agent_config::paired_config_paths(runtime, environment)
        {
            targets.insert(runtime, primary);
        }
    }
    if let Some(target) = prismlab_host::agent_config::droid_config_path(environment) {
        targets.insert(ConfigRuntime::Droid, target);
    }
    targets.insert(
        ConfigRuntime::GrokBuild,
        root("GROK_HOME", home.join(".grok")).join("config.toml"),
    );
    targets
}

pub(crate) fn secondary_config_targets(
    environment: &DiscoveryEnvironment,
) -> AdditionalConfigTargets {
    [
        ConfigRuntime::Codebuddy,
        ConfigRuntime::Copilot,
        ConfigRuntime::Dsh,
    ]
    .into_iter()
    .filter_map(|runtime| {
        prismlab_host::agent_config::paired_config_paths(runtime, environment)
            .map(|(_, secondary)| (runtime, secondary))
    })
    .collect()
}

fn legacy_kimi_configuration(environment: &DiscoveryEnvironment) -> bool {
    !environment.variables.contains_key("KIMI_CODE_HOME")
        && !environment
            .home
            .as_ref()
            .is_some_and(|home| home.join(".kimi-code").is_dir())
        && (environment.variables.contains_key("KIMI_SHARE_DIR")
            || environment
                .home
                .as_ref()
                .is_some_and(|home| home.join(".kimi").is_dir()))
}

fn startup_paths(
    private_root: PathBuf,
    environment: &DiscoveryEnvironment,
    forbidden_roots: Vec<PathBuf>,
) -> Result<AgentConfigPaths, StartupError> {
    let root = |name: &str, fallback: &str| {
        environment
            .variables
            .get(name)
            .cloned()
            .or_else(|| environment.home.as_ref().map(|home| home.join(fallback)))
            .filter(|path| path.is_absolute())
            .ok_or(StartupError::InvalidArguments)
    };
    if !private_root.is_absolute() {
        return Err(StartupError::InvalidArguments);
    }
    Ok(AgentConfigPaths {
        private_root,
        claude_settings: root("CLAUDE_CONFIG_DIR", ".claude")?.join("settings.json"),
        codex_config: root("CODEX_HOME", ".codex")?.join("config.toml"),
        forbidden_roots,
    })
}

fn read_team_preferences(root: &FilePath) -> Result<TeamPreferences, ApiError> {
    Ok(read_team_preferences_in(root, TEAM_PREFERENCES_FILE)?.unwrap_or_default())
}

/// Reads preferences stored under `directory`; absence is distinct from an
/// empty preferences file so conversation scope can inherit global settings.
pub(crate) fn read_team_preferences_in(
    directory: &FilePath,
    filename: &str,
) -> Result<Option<TeamPreferences>, ApiError> {
    let path = directory.join(filename);
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(None);
        }
        Err(_) => return Err(ApiError::storage()),
    };
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || !crate::server::single_link(&path)
        || metadata.len() > TEAM_PREFERENCES_MAX_BYTES
    {
        return Err(ApiError::storage());
    }
    let bytes = std::fs::read(path).map_err(|_| ApiError::storage())?;
    if bytes.len() as u64 > TEAM_PREFERENCES_MAX_BYTES {
        return Err(ApiError::storage());
    }
    let preferences: TeamPreferences =
        serde_json::from_slice(&bytes).map_err(|_| ApiError::storage())?;
    sanitize_team_preferences(preferences)
        .map(Some)
        .map_err(|_| ApiError::storage())
}

pub(crate) fn sanitize_team_preferences(
    mut preferences: TeamPreferences,
) -> Result<TeamPreferences, ()> {
    if preferences.members.len() > 512 {
        return Err(());
    }
    for (runtime, member) in &mut preferences.members {
        if prismlab_collaboration::AgentRuntime::parse(runtime).is_none() {
            return Err(());
        }
        member.default_model = sanitize_optional_text(member.default_model.take(), 200)?;
        member.role_description = sanitize_optional_text(member.role_description.take(), 500)?;
    }
    Ok(preferences)
}

/// Writes a validated preferences document using the service's atomic,
/// private-file persistence path.
pub(crate) fn write_team_preferences_in(
    directory: &FilePath,
    filename: &str,
    preferences: TeamPreferences,
) -> Result<TeamPreferences, ApiError> {
    let preferences = sanitize_team_preferences(preferences).map_err(|_| invalid())?;
    let encoded = serde_json::to_vec(&preferences).map_err(|_| ApiError::storage())?;
    if encoded.len() as u64 > TEAM_PREFERENCES_MAX_BYTES {
        return Err(invalid());
    }
    let path = directory.join(filename);
    crate::service::atomic_json(&path, &preferences)?;
    Ok(preferences)
}

/// Removes a preferences override if it exists, rejecting links and other
/// unexpected file types before touching the path.
pub(crate) fn clear_team_preferences_in(
    directory: &FilePath,
    filename: &str,
) -> Result<(), ApiError> {
    let path = directory.join(filename);
    match std::fs::symlink_metadata(&path) {
        Ok(metadata)
            if metadata.is_file()
                && !metadata.file_type().is_symlink()
                && crate::server::single_link(&path) =>
        {
            std::fs::remove_file(path).map_err(|_| ApiError::storage())
        }
        Ok(_) => Err(ApiError::storage()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(ApiError::storage()),
    }
}

fn sanitize_optional_text(value: Option<String>, max_chars: usize) -> Result<Option<String>, ()> {
    let Some(value) = value else {
        return Ok(None);
    };
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if value.chars().count() > max_chars {
        return Err(());
    }
    Ok(Some(value.to_owned()))
}

async fn get_team_preferences(
    State(context): State<Context>,
) -> Result<Json<TeamPreferences>, ApiError> {
    let preferences = context
        .inspect(|configured| read_team_preferences(configured.channels.private_root()))
        .await?;
    Ok(Json(preferences))
}

async fn put_team_preferences(
    State(context): State<Context>,
    Json(preferences): Json<TeamPreferences>,
) -> Result<Json<TeamPreferences>, ApiError> {
    let projects = context.projects.get().cloned();
    let preferences = context
        .inspect(move |configured| {
            let preferences = write_team_preferences_in(
                configured.channels.private_root(),
                TEAM_PREFERENCES_FILE,
                preferences,
            )?;
            Ok(preferences)
        })
        .await?;
    if let Some(projects) = projects {
        let sync_id = format!(
            "team-pref-sync-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        );
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(opened) = projects.opened() {
                for (index, project) in opened.into_iter().enumerate() {
                    if let Ok(mut owner) = project.owned.lock()
                        && crate::agent_config::read_team_preferences_in(
                            owner.private_state(),
                            CONVERSATION_TEAM_PREFERENCES_FILE,
                        )
                        .is_ok_and(|override_preferences| override_preferences.is_none())
                        && owner
                            .state()
                            .is_ok_and(|state| state.executor_ids.is_empty())
                    {
                        let _ = crate::team::assemble_team(
                            &mut owner,
                            &projects.agents,
                            &format!("{sync_id}-{index}"),
                        );
                    }
                }
            }
        })
        .await;
    }
    Ok(Json(preferences))
}

#[cfg(test)]
pub(crate) fn routes(context: Context) -> Router {
    routes_with_agents(context, None, None)
}

pub(crate) fn routes_with_agents(
    context: Context,
    agents: Option<Arc<crate::agents::AgentDirectory>>,
    executable_picker: Option<Arc<crate::executable_picker::ExecutablePicker>>,
) -> Router {
    let mut routes = Router::new()
        .merge(resources::routes())
        .route(
            "/team-preferences",
            get(get_team_preferences).put(put_team_preferences),
        )
        .route("/catalog", get(catalog))
        .route("/presets", get(presets))
        .route("/channels", get(channels))
        .route(
            "/channels/{id}",
            put(put_channel).layer(DefaultBodyLimit::max(2 * 1024 * 1024)),
        )
        .route("/channels/{id}/delete", post(delete_channel))
        .route("/magpie/detect", get(magpie_detect))
        .route("/magpie/import", post(magpie_import))
        .route("/native-drafts", get(all_native_drafts))
        .route("/provider-accounts", get(provider_accounts))
        .route("/agents/{runtime}/model-source", get(agent_model_source))
        .route("/agents/{runtime}/applied", get(applied))
        .route("/agents/{runtime}/models", get(agent_models))
        .route(
            "/agents/{runtime}/channel-drafts",
            get(native_channel_drafts),
        )
        .route(
            "/agents/antigravity/auth",
            get(antigravity_auth).put(put_antigravity_auth),
        )
        .route("/agents/{runtime}/preview", post(native_preview))
        .route("/agents/{runtime}/apply", post(native_apply))
        .route("/agents/{runtime}/restore", post(native_restore))
        .route("/agents/{runtime}/rollback", post(native_rollback))
        .route("/agents/{runtime}/release", post(release))
        .route("/detections", get(detections))
        .route("/detections/scan", post(scan))
        .route("/checks/preview", post(check_preview))
        .route("/checks", post(run_check))
        .route("/checks/{id}", get(check_result))
        .route("/operations/{id}", get(operation))
        .fallback(|| async { ApiError::not_found() })
        .method_not_allowed_fallback(|| async { invalid() })
        .layer(DefaultBodyLimit::max(128 * 1024))
        .with_state(context.clone());
    if let Some(agents) = agents {
        routes = routes
            .merge(crate::agent_updates::routes_for_projects(
                agents.clone(),
                context.projects.clone(),
            ))
            .merge(crate::antigravity_login::routes(agents));
    }
    if let Some(picker) = executable_picker {
        routes = routes.merge(crate::executable_picker::routes(picker));
    }
    Router::new()
        .route(
            "/api/v1/agent-config",
            any(|| async { ApiError::not_found() }),
        )
        .route(
            "/api/v1/agent-config/",
            any(|| async { ApiError::not_found() }),
        )
        .route(
            "/api/v1/agent-config/{*tail}",
            any(|| async { ApiError::not_found() }),
        )
        .nest("/api/v1/agent-config", routes)
        .layer(middleware::from_fn_with_state(context, require_ready))
}

async fn require_ready(State(context): State<Context>, request: Request, next: Next) -> Response {
    match context.readiness() {
        Ok(_) => next.run(request).await,
        Err(AvailabilityError::NotConfigured) if allows_not_configured(&request) => {
            next.run(request).await
        }
        Err(error) => error.into_response(),
    }
}

fn allows_not_configured(request: &Request) -> bool {
    let path = request.uri().path();
    let method = request.method();
    if matches!(*method, axum::http::Method::GET | axum::http::Method::HEAD) {
        path == "/api/v1/agent-config/resources/builtin"
            || path == "/api/v1/agent-config/updates"
            || path == "/api/v1/agent-config/executable-picker"
            || path
                .strip_prefix("/api/v1/agent-config/executable-picker/")
                .is_some_and(|tail| !tail.is_empty() && !tail.contains('/'))
            || path == "/api/v1/agent-config/agents/antigravity/oauth"
            || path
                .strip_prefix("/api/v1/agent-config/resources/builtin/skills/")
                .is_some_and(|tail| !tail.is_empty() && !tail.contains('/'))
    } else if *method == axum::http::Method::POST {
        path == "/api/v1/agent-config/resources/skills/review"
            || path == "/api/v1/agent-config/updates/check"
            || path == "/api/v1/agent-config/updates/run"
            || path == "/api/v1/agent-config/executable-picker"
            || matches!(
                path,
                "/api/v1/agent-config/agents/antigravity/oauth/start"
                    | "/api/v1/agent-config/agents/antigravity/oauth/code"
                    | "/api/v1/agent-config/agents/antigravity/oauth/cancel"
                    | "/api/v1/agent-config/agents/antigravity/oauth/open-browser"
            )
    } else {
        false
    }
}

fn invalid() -> ApiError {
    ApiError {
        status: StatusCode::BAD_REQUEST,
        code: "invalid_config",
        message: "配置请求格式或字段不符合要求。",
    }
}

pub(crate) fn agent_error(error: AgentConfigError) -> ApiError {
    use AgentConfigError as E;
    let (status, code, message) = match error {
        E::InvalidInput(message) => (StatusCode::BAD_REQUEST, "invalid_config", message),
        E::NotFound => (StatusCode::NOT_FOUND, "not_found", "未找到配置或操作记录。"),
        E::VersionConflict => (
            StatusCode::CONFLICT,
            "version_conflict",
            "配置版本已变化，请重新载入并预览。",
        ),
        E::PreviewExpired => (
            StatusCode::CONFLICT,
            "preview_expired",
            "预览已过期或不存在，请重新预览。",
        ),
        E::PreviewStale => (
            StatusCode::CONFLICT,
            "preview_stale",
            "目标配置已变化，请重新预览。",
        ),
        E::ConfigDrift(_) => (
            StatusCode::CONFLICT,
            "config_drift",
            "这些字段已在 Lab 外修改，未覆盖。请处理冲突或停止由 Lab 管理。",
        ),
        E::ProviderIdConflict => (
            StatusCode::CONFLICT,
            "provider_id_conflict",
            "原生配置已有同名提供方或模型，未覆盖。请调整模型 ID 或处理原有配置。",
        ),
        E::ActiveChannel => (
            StatusCode::CONFLICT,
            "active_channel",
            "渠道仍在使用，请先切换、恢复或停止管理。",
        ),
        E::CommandConflict => (
            StatusCode::CONFLICT,
            "command_conflict",
            "此命令编号已用于其他对象或操作。",
        ),
        E::UnsupportedProtocol => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "protocol_not_supported",
            "此运行时不支持所选协议或认证方式。",
        ),
        E::InvalidNativeConfiguration => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "native_config_invalid",
            "原生配置损坏或格式不受支持，未覆盖。",
        ),
        E::ConfirmationRequired => (
            StatusCode::FORBIDDEN,
            "confirmation_required",
            "请明确确认本次写入、联网或可能产生费用的请求。",
        ),
        E::Busy => (
            StatusCode::SERVICE_UNAVAILABLE,
            "busy",
            "另一项配置操作正在进行，请稍后查询原命令。",
        ),
        E::StorageUnavailable | E::UnsafePath | E::PathOverlap | E::UnsupportedSchema => (
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_unavailable",
            "配置存储不可用，未确认操作完成。",
        ),
    };
    ApiError {
        status,
        code,
        message,
    }
}

fn runtime(value: &str) -> Result<ConfigRuntime, ApiError> {
    match value {
        "claude" => Ok(ConfigRuntime::Claude),
        "codex" => Ok(ConfigRuntime::Codex),
        "opencode" => Ok(ConfigRuntime::OpenCode),
        "pi" => Ok(ConfigRuntime::Pi),
        "kimi" => Ok(ConfigRuntime::Kimi),
        "qwen" => Ok(ConfigRuntime::Qwen),
        "codebuddy" => Ok(ConfigRuntime::Codebuddy),
        "copilot" => Ok(ConfigRuntime::Copilot),
        "droid" => Ok(ConfigRuntime::Droid),
        "grok-build" => Ok(ConfigRuntime::GrokBuild),
        "dsh" => Ok(ConfigRuntime::Dsh),
        _ => Err(invalid()),
    }
}

fn decimal(value: &str) -> Result<u64, ApiError> {
    dto::decimal(value).map_err(|_| invalid())
}

type AgentPath = Result<Path<String>, PathRejection>;

fn path(input: AgentPath) -> Result<String, ApiError> {
    Ok(input.map_err(|_| invalid())?.0)
}

fn identity(value: &str) -> Result<(), ApiError> {
    if value.is_empty()
        || value.len() > 96
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
    {
        return Err(invalid());
    }
    Ok(())
}

/// HTTP business versions are decimal strings, independently of host storage.
fn view(value: impl Serialize) -> Result<Json<Value>, ApiError> {
    let mut value = serde_json::to_value(value)
        .map_err(|_| agent_error(AgentConfigError::StorageUnavailable))?;
    stringify_versions(&mut value);
    Ok(Json(value))
}

fn stringify_versions(value: &mut Value) {
    match value {
        Value::Array(items) => items.iter_mut().for_each(stringify_versions),
        Value::Object(items) => {
            for (key, value) in items {
                if matches!(
                    key.as_str(),
                    "version"
                        | "expected_version"
                        | "channel_version"
                        | "applied_version"
                        | "deleted_version"
                ) && let Some(number) = value.as_u64()
                {
                    *value = Value::String(number.to_string());
                } else {
                    stringify_versions(value);
                }
            }
        }
        _ => {}
    }
}

async fn catalog(State(context): State<Context>) -> Result<Json<Value>, ApiError> {
    context.inspect(|state| view(json!({"schema_version":state.catalog.schema_version,"agents":state.catalog.agents.iter().map(crate::agents::catalog_entry_view).collect::<Vec<_>>(),"diagnostics":state.catalog_diagnostics}))).await
}

async fn presets(State(context): State<Context>) -> Result<Json<Value>, ApiError> {
    context.get()?;
    view(json!({"items":[
        {"id":"anthropic","name":"Anthropic","protocol":"anthropic-messages","base_url":"https://api.anthropic.com","auth":"x-api-key"},
        {"id":"openai-responses","name":"OpenAI Responses","protocol":"openai-responses","base_url":"https://api.openai.com/v1","auth":"bearer"},
        {"id":"openai-chat","name":"OpenAI Chat Completions","protocol":"openai-chat","base_url":"https://api.openai.com/v1","auth":"bearer"}
    ]}))
}

async fn channels(State(context): State<Context>) -> Result<Json<Value>, ApiError> {
    context
        .inspect(|state| view(json!({"items":state.channels.channels().map_err(agent_error)?})))
        .await
}

async fn magpie_detect(State(context): State<Context>) -> Result<Json<Value>, ApiError> {
    let detection = context
        .inspect_network(|state| detect_magpie(&state.environment()).map_err(agent_error))
        .await?;
    context
        .inspect(move |state| {
            let mut detection = detection;
            state
                .channels
                .attach_magpie_channels(&mut detection)
                .map_err(agent_error)?;
            for channel in state.channels.channels().map_err(agent_error)? {
                if detection.existing_channel_ids.contains(&channel.id)
                    && !detection.existing_protocols.contains(&channel.protocol)
                {
                    detection.existing_protocols.push(channel.protocol);
                }
            }
            view(detection)
        })
        .await
}

async fn magpie_import(
    State(context): State<Context>,
    body: Result<Json<MagpieImportRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let request = body.map_err(|_| invalid())?.0;
    identity(&request.command_id)?;
    let replay_request = request.clone();
    if let Some(result) = context
        .inspect(move |state| {
            state
                .channels
                .replay_magpie_import(&replay_request)
                .map_err(agent_error)
        })
        .await?
    {
        return view(result);
    }
    let projects = context.projects.clone();
    context
        .inspect_network(move |state| {
            let detection = request.detect(&state.environment()).map_err(agent_error)?;
            // Network work uses its own permit; commit is serialized with other
            // settings operations and the host store rechecks command replay.
            let _store = state.store_gate.blocking_lock();
            let receipt = state
                .channels
                .import_magpie(&request, &detection)
                .map_err(agent_error)?;
            if let Some(projects) = projects.get() {
                projects.agents.invalidate_runtimes_cache();
            }
            view(receipt)
        })
        .await
}

async fn all_native_drafts(State(context): State<Context>) -> Result<Json<Value>, ApiError> {
    context
        .inspect(|state| {
            let items = state
                .channels
                .all_native_channel_drafts_in(&state.environment())
                .map_err(agent_error)?;
            let notices = if items.iter().any(|item| {
                item.notices
                    .iter()
                    .any(|notice| notice == "magpie_drafts_collapsed")
            }) {
                vec!["magpie_drafts_collapsed"]
            } else {
                Vec::new()
            };
            view(json!({"items": items, "notices": notices}))
        })
        .await
}

async fn provider_accounts(State(context): State<Context>) -> Result<Json<Value>, ApiError> {
    context
        .inspect(|state| {
            view(json!({"items": state.channels.provider_accounts(&state.environment(), &state.catalog).map_err(agent_error)?}))
        })
        .await
}

async fn agent_model_source(
    State(context): State<Context>,
    route: AgentPath,
) -> Result<Json<Value>, ApiError> {
    let runtime = path(route)?;
    if !catalog_agent_id(&runtime) {
        return Err(invalid());
    }
    context
        .inspect(move |state| {
            view(
                state
                    .channels
                    .agent_model_source(&runtime, &state.environment())
                    .map_err(agent_error)?,
            )
        })
        .await
}

async fn agent_models(
    State(context): State<Context>,
    route: AgentPath,
) -> Result<Json<Value>, ApiError> {
    let runtime = path(route)?;
    if !catalog_agent_id(&runtime) {
        return Err(invalid());
    }
    context
        .inspect(move |state| {
            let entry = state.catalog.get(&runtime).ok_or_else(ApiError::not_found)?;
            let environment = state.environment();
            if entry.id == "antigravity"
                && state
                    .channels
                    .antigravity_auth(&environment)
                    .is_ok_and(|auth| {
                        auth.resolved
                            == prismlab_host::agent_config::AntigravityResolvedAuth::GoogleAccount
                    })
            {
                return view(json!({
                    "runtime": entry.id,
                    "display_name": entry.display_name,
                    "config_writer": entry.config_writer,
                    "default_model": Value::Null,
                    "default_thinking": Value::Null,
                    "notices": [
                        "当前已启用官方 Google 账号（OAuth）登录，已忽略本机 API Key 配置中的自定义模型；实际可用模型将在启动会话后按账号权限动态提供。"
                    ],
                    "controls": Value::Null,
                    "items": [],
                }));
            }
            let choices = native_model_choices(
                entry,
                &environment,
                None,
                &crate::models::model_environment(),
            );
            view(json!({
                "runtime": entry.id,
                "display_name": entry.display_name,
                "config_writer": entry.config_writer,
                "default_model": choices.default_model,
                "default_thinking": choices.default_thinking,
                "notices": choices.notices,
                "controls": choices.controls,
                "items": choices.items,
            }))
        })
        .await
}

fn catalog_agent_id(value: &str) -> bool {
    let mut bytes = value.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit())
        && value.len() <= 80
        && bytes.all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"._-".contains(&byte)
        })
}

async fn antigravity_auth(State(context): State<Context>) -> Result<Json<Value>, ApiError> {
    context
        .inspect(|state| {
            view(
                state
                    .channels
                    .antigravity_auth(&state.environment())
                    .map_err(agent_error)?,
            )
        })
        .await
}

async fn put_antigravity_auth(
    State(context): State<Context>,
    body: Result<Json<RuntimeAuthWrite>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let request = body.map_err(|_| invalid())?.0;
    let expected_version = decimal(&request.expected_version)?;
    identity(&request.command_id)?;
    let projects = context.projects.clone();
    context
        .inspect(move |state| {
            let receipt = state
                .channels
                .set_antigravity_auth(
                    &request.command_id,
                    expected_version,
                    request.mode,
                    &state.environment(),
                )
                .map_err(agent_error)?;
            if let Some(projects) = projects.get() {
                projects.agents.invalidate_runtimes_cache();
            }
            view(receipt)
        })
        .await
}

async fn native_channel_drafts(
    State(context): State<Context>,
    route: AgentPath,
) -> Result<Json<Value>, ApiError> {
    let runtime = runtime(&path(route)?)?;
    context
        .inspect(move |state| {
            view(
                state
                    .channels
                    .native_channel_drafts(runtime)
                    .map_err(agent_error)?,
            )
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PutChannel {
    command_id: String,
    expected_version: String,
    name: String,
    preset_id: Option<String>,
    provider_label: String,
    protocol: ApiProtocol,
    base_url: String,
    auth: ApiAuthentication,
    key: SecretUpdate,
    #[serde(default)]
    headers: BTreeMap<String, SecretUpdate>,
    #[serde(default)]
    http_proxy: Option<prismlab_host::agent_config::HttpProxyUpdate>,
    models: Vec<ChannelModel>,
    default_model: Option<String>,
    #[serde(default)]
    allow_loopback_http: bool,
}

async fn put_channel(
    State(context): State<Context>,
    route: AgentPath,
    body: Result<Json<PutChannel>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let id = path(route)?;
    let request = body.map_err(|_| invalid())?.0;
    let expected = decimal(&request.expected_version)?;
    identity(&request.command_id)?;
    identity(&id)?;
    let projects = context.projects.clone();
    context
        .inspect(move |state| {
            let receipt = state
                .channels
                .put_channel(
                    &request.command_id,
                    &id,
                    expected,
                    ChannelInput {
                        name: request.name,
                        preset_id: request.preset_id,
                        provider_label: request.provider_label,
                        protocol: request.protocol,
                        base_url: request.base_url,
                        auth: request.auth,
                        key: request.key,
                        headers: request.headers,
                        http_proxy: request.http_proxy,
                        models: request.models,
                        default_model: request.default_model,
                        allow_loopback_http: request.allow_loopback_http,
                    },
                )
                .map_err(agent_error)?;
            if let Some(projects) = projects.get() {
                projects.agents.invalidate_runtimes_cache();
            }
            view(receipt)
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VersionedCommand {
    command_id: String,
    expected_version: String,
}

async fn delete_channel(
    State(context): State<Context>,
    route: AgentPath,
    body: Result<Json<VersionedCommand>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let id = path(route)?;
    let request = body.map_err(|_| invalid())?.0;
    let expected = decimal(&request.expected_version)?;
    identity(&request.command_id)?;
    identity(&id)?;
    let projects = context.projects.clone();
    context
        .inspect(move |state| {
            let receipt = state
                .channels
                .delete_channel(&request.command_id, &id, expected)
                .map_err(agent_error)?;
            if let Some(projects) = projects.get() {
                projects.agents.invalidate_runtimes_cache();
            }
            view(receipt)
        })
        .await
}

async fn applied(
    State(context): State<Context>,
    route: AgentPath,
) -> Result<Json<Value>, ApiError> {
    let runtime = runtime(&path(route)?)?;
    context
        .inspect(move |state| view(state.channels.applied(runtime).map_err(agent_error)?))
        .await
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum PreviewRequest {
    Apply {
        expected_version: String,
        channel_id: String,
        channel_version: String,
        #[serde(default)]
        model: Option<String>,
    },
    Restore {
        expected_version: String,
    },
    Rollback {
        expected_version: String,
    },
}

async fn native_preview(
    State(context): State<Context>,
    route: AgentPath,
    body: Result<Json<PreviewRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let runtime = runtime(&path(route)?)?;
    let (expected_version, action, model) = match body.map_err(|_| invalid())?.0 {
        PreviewRequest::Apply {
            expected_version,
            channel_id,
            channel_version,
            model,
        } => {
            identity(&channel_id)?;
            (
                decimal(&expected_version)?,
                NativeConfigAction::Apply {
                    channel_id,
                    channel_version: decimal(&channel_version)?,
                },
                model,
            )
        }
        PreviewRequest::Restore { expected_version } => (
            decimal(&expected_version)?,
            NativeConfigAction::Restore,
            None,
        ),
        PreviewRequest::Rollback { expected_version } => (
            decimal(&expected_version)?,
            NativeConfigAction::Rollback,
            None,
        ),
    };
    context
        .inspect(move |state| {
            if runtime == ConfigRuntime::Codebuddy
                && matches!(action, NativeConfigAction::Apply { .. })
            {
                if state
                    .environment
                    .variables
                    .get("CODEBUDDY_DISABLE_CUSTOM_MODELS_FILE")
                    .is_some_and(|value| value == FilePath::new("1"))
                {
                    return Err(agent_error(AgentConfigError::InvalidInput(
                        "CodeBuddy 的自定义模型文件已被环境设置禁用，请先取消该设置后重启工作台。",
                    )));
                }
                if state
                    .catalog
                    .agents
                    .iter()
                    .find(|entry| entry.id == "codebuddy")
                    .and_then(|entry| {
                        prismlab_host::find_catalog_executables(entry, &state.environment()).ok()
                    })
                    .is_some_and(|entries| {
                        entries.iter().any(|entry| {
                            prismlab_host::agent_config::codebuddy_custom_layout(&entry.executable)
                        })
                    })
                {
                    return Err(agent_error(AgentConfigError::InvalidInput(
                        "此 CodeBuddy 发行版带有自定义配置布局，暂时沿用其自身设置。",
                    )));
                }
            }
            view(
                state
                    .channels
                    .preview_with_model(
                        NativePreviewRequest {
                            runtime,
                            expected_version,
                            action,
                        },
                        model.as_deref(),
                    )
                    .map_err(agent_error)?,
            )
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfirmRequest {
    command_id: String,
    expected_version: String,
    preview_id: String,
    confirm_native_write: bool,
}

async fn native_apply(
    State(context): State<Context>,
    route: AgentPath,
    body: Result<Json<ConfirmRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    confirm_native(context, path(route)?, body, NativeActionKind::Apply).await
}

async fn native_restore(
    State(context): State<Context>,
    route: AgentPath,
    body: Result<Json<ConfirmRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    confirm_native(context, path(route)?, body, NativeActionKind::Restore).await
}

async fn native_rollback(
    State(context): State<Context>,
    route: AgentPath,
    body: Result<Json<ConfirmRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    confirm_native(context, path(route)?, body, NativeActionKind::Rollback).await
}

async fn confirm_native(
    context: Context,
    name: String,
    body: Result<Json<ConfirmRequest>, JsonRejection>,
    kind: NativeActionKind,
) -> Result<Json<Value>, ApiError> {
    let runtime = runtime(&name)?;
    let request = body.map_err(|_| invalid())?.0;
    let expected = decimal(&request.expected_version)?;
    identity(&request.command_id)?;
    let projects = context.projects.clone();
    context
        .inspect(move |state| {
            let receipt = state
                .channels
                .confirm_for(
                    &request.command_id,
                    &request.preview_id,
                    expected,
                    request.confirm_native_write,
                    runtime,
                    kind,
                )
                .map_err(agent_error)?;
            if let Some(projects) = projects.get() {
                projects.agents.invalidate_runtimes_cache();
            }
            // All publication goes through the ordered durable outbox. An
            // acknowledged replay only reads the current restart summary.
            let restart = receipt
                .change
                .as_ref()
                .map(|change| {
                    state.receipt_summary(
                        projects.get().map(Arc::as_ref),
                        &receipt.command_id,
                        change,
                    )
                })
                .transpose()
                .map_err(agent_error)?;
            let mut value = serde_json::to_value(&receipt)
                .map_err(|_| agent_error(AgentConfigError::StorageUnavailable))?;
            value["restart"] = serde_json::to_value(restart)
                .map_err(|_| agent_error(AgentConfigError::StorageUnavailable))?;
            view(value)
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReleaseRequest {
    command_id: String,
    expected_version: String,
    confirm_release: bool,
}

async fn release(
    State(context): State<Context>,
    route: AgentPath,
    body: Result<Json<ReleaseRequest>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let runtime = runtime(&path(route)?)?;
    let request = body.map_err(|_| invalid())?.0;
    identity(&request.command_id)?;
    let expected = decimal(&request.expected_version)?;
    let projects = context.projects.clone();
    context
        .inspect(move |state| {
            let receipt = state
                .channels
                .release(
                    &request.command_id,
                    runtime,
                    expected,
                    request.confirm_release,
                )
                .map_err(agent_error)?;
            if let Some(projects) = projects.get() {
                projects.agents.invalidate_runtimes_cache();
            }
            view(receipt)
        })
        .await
}

async fn operation(
    State(context): State<Context>,
    route: AgentPath,
) -> Result<Json<Value>, ApiError> {
    let id = path(route)?;
    identity(&id)?;
    context
        .inspect(move |state| view(state.channels.operation(&id).map_err(agent_error)?))
        .await
}

async fn detections(State(context): State<Context>) -> Result<Json<Value>, ApiError> {
    context
        .inspect(
            |state| match state.checks.latest_scan().map_err(agent_error)? {
                Some(scan) => view(scan),
                None => view(json!({"state":"not_scanned", "items":[]})),
            },
        )
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScanRequest {
    command_id: String,
    #[serde(default)]
    probe_versions: bool,
}

async fn scan(
    State(context): State<Context>,
    body: Result<Json<ScanRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let request = body.map_err(|_| invalid())?.0;
    identity(&request.command_id)?;
    let probe_versions = request.probe_versions;
    let command_id = request.command_id.clone();
    if let Some(response) = context
        .replay(request.command_id.clone(), move |state| {
            let replay = state
                .checks
                .begin_scan(&command_id, probe_versions)
                .map_err(agent_error)?;
            debug_assert!(replay.execution.is_none());
            view(replay.view)
        })
        .await?
    {
        return Ok((StatusCode::ACCEPTED, response));
    }
    let configured = context.get()?;
    let control = context
        .projects
        .get()
        .map(|projects| projects.checks.operation())
        .transpose()?;
    let permit = configured
        .network_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| agent_error(AgentConfigError::Busy))?;
    let start = context
        .inspect(move |state| {
            state
                .checks
                .begin_scan(&request.command_id, request.probe_versions)
                .map_err(agent_error)
        })
        .await?;
    let operation_id = start.view.command_id.clone();
    context.publish_operation(
        "agent_config",
        &operation_id,
        check_state_name(start.view.state),
    );
    let response = view(start.view)?;
    if let Some(ticket) = start.execution {
        let projects = context.projects.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let search = configured.search_paths.refresh(true);
            let mut environment = configured.environment.clone();
            environment.path = search.path;
            let mut items = Vec::new();
            for entry in &configured.catalog.agents {
                if control.as_ref().is_some_and(|control| control.cancelled()) {
                    break;
                }
                let discovery = discover_agent(entry, &environment);
                let versions = if probe_versions {
                    let mut versions = Vec::new();
                    for executable in &discovery.executables {
                        if control.as_ref().is_some_and(|control| control.cancelled()) {
                            break;
                        }
                        versions.push(match probe_discovered_version(executable) {
                            Ok(version) => json!({"executable":executable.executable, "version":numeric_version(&version)}),
                            Err(prismlab_host::agent_config::ExecutableSearchError::StartupClosureUnconfirmed(_)) => json!({"executable":executable.executable,"code":"native_closure_unconfirmed"}),
                            Err(_) => json!({"executable":executable.executable,"code":"version_probe_failed"}),
                        });
                    }
                    versions
                } else {
                    Vec::new()
                };
                items.push(discovery_view(discovery, versions));
            }
            let result = configured
                .checks
                .finish_scan(ticket, json!({"items":items, "notices":search.notices, "truncated":control.as_ref().is_some_and(|control|control.cancelled())}));
            if let Some(projects) = projects.get() {
                projects.agents.invalidate_runtimes_cache();
                projects.agents.events().operation(
                    "agent_config",
                    &operation_id,
                    result
                        .as_ref()
                        .map_or("outcome_unknown", |view| check_state_name(view.state)),
                );
            }
        });
    }
    Ok((StatusCode::ACCEPTED, response))
}

fn numeric_version(text: &str) -> Option<&str> {
    text.split(|character: char| !character.is_ascii_digit() && character != '.')
        .find(|part| {
            part.split('.').count() >= 2
                && part.split('.').all(|number| {
                    !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
                })
        })
}

fn check_state_name(state: prismlab_host::agent_config::CheckState) -> &'static str {
    use prismlab_host::agent_config::CheckState;
    match state {
        CheckState::Sending => "sending",
        CheckState::Succeeded => "succeeded",
        CheckState::Failed => "failed",
        CheckState::OutcomeUnknown => "outcome_unknown",
    }
}

fn discovery_view(discovery: AgentDiscovery, versions: Vec<Value>) -> Value {
    json!({"agent_id":discovery.agent_id,"status":discovery.status,"executables":discovery.executables,"traces":discovery.traces,"diagnostics":discovery.diagnostics,"versions":versions})
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckInput {
    channel_id: String,
    channel_version: String,
    kind: CheckKind,
    runtime: Option<ConfigRuntime>,
    source: Option<CheckSource>,
    model: Option<String>,
}

impl CheckInput {
    fn into_request(self) -> Result<CheckRequest, ApiError> {
        identity(&self.channel_id)?;
        Ok(CheckRequest {
            channel_id: self.channel_id,
            channel_version: decimal(&self.channel_version)?,
            kind: self.kind,
            runtime: self.runtime,
            source: self.source,
            model: self.model,
        })
    }
}

async fn check_preview(
    State(context): State<Context>,
    body: Result<Json<CheckInput>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let request = body.map_err(|_| invalid())?.0.into_request()?;
    context
        .inspect(move |state| view(state.checks.preview(request).map_err(agent_error)?))
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RunCheckRequest {
    command_id: String,
    expected_version: String,
    request: CheckInput,
    preview_id: Option<String>,
    #[serde(default)]
    confirm_network: bool,
    #[serde(default)]
    confirm_possible_charge: bool,
}

async fn run_check(
    State(context): State<Context>,
    body: Result<Json<RunCheckRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let request = body.map_err(|_| invalid())?.0;
    identity(&request.command_id)?;
    let expected = decimal(&request.expected_version)?;
    let check = request.request.into_request()?;
    let command_id = request.command_id.clone();
    let replay_check = check.clone();
    let confirmation = CheckConfirmation {
        preview_id: request.preview_id,
        confirm_network: request.confirm_network,
        confirm_possible_charge: request.confirm_possible_charge,
    };
    let replay_confirmation = confirmation.clone();
    if let Some(response) = context
        .replay(request.command_id.clone(), move |state| {
            let replay = state
                .checks
                .begin_check(&command_id, expected, replay_check, replay_confirmation)
                .map_err(agent_error)?;
            debug_assert!(replay.execution.is_none());
            view(replay.view)
        })
        .await?
    {
        return Ok((StatusCode::ACCEPTED, response));
    }
    let configured = context.get()?;
    let permit = configured
        .network_slots
        .clone()
        .try_acquire_owned()
        .map_err(|_| agent_error(AgentConfigError::Busy))?;
    let start = context
        .inspect(move |state| {
            state
                .checks
                .begin_check(&request.command_id, expected, check, confirmation)
                .map_err(agent_error)
        })
        .await?;
    let check_id = start.view.check_id.clone();
    context.publish_operation(
        "agent_config",
        &check_id,
        check_state_name(start.view.state),
    );
    let response = view(start.view)?;
    if let Some(ticket) = start.execution {
        let context = context.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let result = configured.checks.execute(ticket);
            context.publish_operation(
                "agent_config",
                &check_id,
                result
                    .as_ref()
                    .map_or("outcome_unknown", |view| check_state_name(view.state)),
            );
        });
    }
    Ok((StatusCode::ACCEPTED, response))
}

async fn check_result(
    State(context): State<Context>,
    route: AgentPath,
) -> Result<Json<Value>, ApiError> {
    let id = path(route)?;
    identity(&id)?;
    context
        .inspect(move |state| view(state.checks.get(&id).map_err(agent_error)?))
        .await
}

#[cfg(test)]
#[path = "tests/agent_config.rs"]
mod tests;
