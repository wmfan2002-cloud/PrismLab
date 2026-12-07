//! Catalog Agents known to this Lab process: the built-in catalog plus the
//! user's agents.d entries, with the discovery environment the trusted
//! launcher supplied. Loaded once at startup; HTTP never names a path, and
//! listing an Agent only inspects files (it never runs a program).

use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use prismlab_collaboration::AgentRuntime;
use prismlab_host::{
    CatalogLaunchError, CatalogLaunchSupport, NativeExecutable, NativeProfileError, NativeRuntime,
    agent_config::{
        AgentCatalog, AgentDiscovery, AgentDiscoveryBatchResult, AgentEntry, CapabilityAssessment,
        ControlDriver, DiscoveredExecutable, DiscoveryDiagnostic, DiscoveryEnvironment,
        FreshSearchPath, builtin_catalog, discover_agents, native_models::NativeModelChoices,
        resolve_catalog_executable,
    },
    catalog_automatic_approval, catalog_can_coordinate, catalog_capabilities, catalog_exact_resume,
    catalog_launch_support, discover_native_executable_in, find_catalog_executables,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Config, agent_config};

/// How Automatic mode avoids per-call prompts for this entry (display only).
pub(crate) fn automatic_approval_view(entry: &AgentEntry) -> Value {
    let state = catalog_automatic_approval(entry);
    json!({"state": state, "label": state.label()})
}

/// Exact versions from recorded real-Agent runs, across the catalog's capabilities.
pub(crate) fn tested_versions(entry: &AgentEntry) -> BTreeSet<String> {
    let capabilities = &entry.capabilities;
    [
        &capabilities.coordinator,
        &capabilities.worker,
        &capabilities.exact_resume,
        &capabilities.structured_events,
        &capabilities.pre_execution_approval,
        &capabilities.disable_all_tools,
        &capabilities.model_override,
        &capabilities.lab_tool_injection,
    ]
    .into_iter()
    .flat_map(|capability| &capability.evidence)
    .filter(|evidence| evidence.is_runtime_test())
    .filter_map(|evidence| evidence.version.clone())
    .collect()
}

const RUNTIMES_CACHE_TTL: Duration = Duration::from_secs(30);

struct RuntimesCache {
    value: Value,
    cached_at: Instant,
}

struct ReadCacheValue<T> {
    value: T,
    cached_at: Instant,
}

// Only readers of the same key wait for its disk scan. No directory-wide
// mutex is held while reading files or resolving authentication mode.
type ReadCache<T> = Arc<Mutex<Option<ReadCacheValue<T>>>>;
type ModelCacheKey = (String, PathBuf, Option<PathBuf>);
type CatalogExecutableCache = ReadCache<Result<Vec<DiscoveredExecutable>, CatalogLaunchError>>;
type NativeExecutableCache = ReadCache<Result<NativeExecutable, NativeProfileError>>;

#[derive(Default)]
struct RuntimesCacheState {
    cached: Option<RuntimesCache>,
    in_flight: Option<Arc<RuntimesScanFlight>>,
    invalidation_generation: u64,
    catalog_executables: BTreeMap<String, CatalogExecutableCache>,
    native_executables: BTreeMap<String, NativeExecutableCache>,
    models: BTreeMap<ModelCacheKey, ReadCache<Arc<NativeModelChoices>>>,
}

struct RuntimesScanFlight {
    result: Mutex<Option<Value>>,
    ready: Condvar,
    force_refresh: bool,
    generation: u64,
}

impl RuntimesScanFlight {
    fn new(force_refresh: bool, generation: u64) -> Self {
        Self {
            result: Mutex::new(None),
            ready: Condvar::new(),
            force_refresh,
            generation,
        }
    }

    fn wait(&self) -> Value {
        let mut result = self
            .result
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        while result.is_none() {
            result = self
                .ready
                .wait(result)
                .unwrap_or_else(|error| error.into_inner());
        }
        result.as_ref().expect("completed roster scan").clone()
    }

    fn complete(&self, value: Value) {
        let mut result = self
            .result
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *result = Some(value);
        self.ready.notify_all();
    }
}

/// Releases the in-flight slot when the scanning thread unwinds, so joined
/// requests retry instead of waiting on a scan that will never complete.
struct AbandonedScanGuard<'a> {
    state: &'a Mutex<RuntimesCacheState>,
    flight: &'a Arc<RuntimesScanFlight>,
}

impl Drop for AbandonedScanGuard<'_> {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            if state
                .in_flight
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, self.flight))
            {
                state.in_flight = None;
                state.invalidation_generation = state.invalidation_generation.wrapping_add(1);
                state.catalog_executables.clear();
                state.native_executables.clear();
                state.models.clear();
            }
        }
        self.flight.complete(Value::Null);
    }
}

const MANUAL_EXECUTABLE_PATHS_SCHEMA: u32 = 1;
const MANUAL_EXECUTABLE_PATHS_MAX_BYTES: u64 = 64 * 1024;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct StoredManualExecutablePaths {
    schema_version: u32,
    paths: BTreeMap<String, String>,
}

impl Default for StoredManualExecutablePaths {
    fn default() -> Self {
        Self {
            schema_version: MANUAL_EXECUTABLE_PATHS_SCHEMA,
            paths: BTreeMap::new(),
        }
    }
}

fn read_manual_executable_paths(path: &Path) -> Result<BTreeMap<String, PathBuf>, ()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(_) => return Err(()),
    };
    if metadata.file_type().is_symlink()
        || !metadata.is_file()
        || metadata.len() > MANUAL_EXECUTABLE_PATHS_MAX_BYTES
    {
        return Err(());
    }
    let bytes = fs::read(path).map_err(|_| ())?;
    let stored: StoredManualExecutablePaths = serde_json::from_slice(&bytes).map_err(|_| ())?;
    if stored.schema_version != MANUAL_EXECUTABLE_PATHS_SCHEMA {
        return Err(());
    }
    stored
        .paths
        .into_iter()
        .map(|(runtime, value)| {
            let path = PathBuf::from(&value);
            if runtime.is_empty()
                || runtime.len() > 128
                || !path.is_absolute()
                || value.len() > 4096
                || value.chars().any(char::is_control)
            {
                return Err(());
            }
            Ok((runtime, path))
        })
        .collect()
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum ManualExecutablePathError {
    RuntimeNotFound,
    InvalidPath,
    Unverified,
    StorageUnavailable,
}

impl ManualExecutablePathError {
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::RuntimeNotFound => "runtime_not_found",
            Self::InvalidPath => "invalid_executable_path",
            Self::Unverified => "executable_unverified",
            Self::StorageUnavailable => "storage_error",
        }
    }

    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::RuntimeNotFound => "目录中没有这个 Agent。",
            Self::InvalidPath => "请指定此 Agent 的绝对可执行文件路径。",
            Self::Unverified => "无法核实该路径是可运行的此 Agent，请检查文件并重新指定。",
            Self::StorageUnavailable => "无法保存该运行时路径，请检查 PrismLab 私有状态目录。",
        }
    }
}

pub(crate) struct AgentDirectory {
    events: Arc<crate::events::EventBus>,
    catalog: AgentCatalog,
    custom: BTreeSet<String>,
    diagnostics: Vec<Value>,
    environment: DiscoveryEnvironment,
    search_paths: Arc<crate::discovery::SearchPaths>,
    /// The user-level channel state launches are observed against.
    channels: agent_config::AppliedChannels,
    /// Where Skills are written for Agents to read: beside the user-level
    /// configuration root, never inside it, because that root holds secrets.
    skills_root: PathBuf,
    /// Short-lived cache for the read-only `GET /api/v1/agent-runtimes` disk scan.
    runtimes_cache: Mutex<RuntimesCacheState>,
    #[cfg(test)]
    executable_scans: std::sync::atomic::AtomicU64,
    #[cfg(test)]
    model_scans: std::sync::atomic::AtomicU64,
    manual_executable_paths: Mutex<BTreeMap<String, PathBuf>>,
    manual_executable_paths_file: Option<PathBuf>,
    manual_executable_paths_unavailable: Mutex<bool>,
}

impl AgentDirectory {
    pub(crate) fn events(&self) -> Arc<crate::events::EventBus> {
        self.events.clone()
    }
    pub(crate) fn resources(
        &self,
    ) -> Option<std::sync::Arc<prismlab_host::agent_config::AgentConfigService>> {
        self.channels.resources()
    }
    /// agents.d is read under the same launcher condition as the user-level
    /// channel store (`--agent-config-root`), from `%LOCALAPPDATA%\PrismLab`.
    pub(crate) fn from_startup(config: &Config) -> Self {
        let custom = config
            .agent_config_root
            .as_ref()
            .and_then(|_| std::env::var_os("LOCALAPPDATA"))
            .map(|path| PathBuf::from(path).join("PrismLab").join("agents.d"));
        let mut directory = Self::load(custom, |name| std::env::var_os(name));
        directory.load_manual_executable_paths(
            config
                .private_state
                .join("agent-runtime-executable-paths.json"),
        );
        directory.search_paths = Arc::new(crate::discovery::SearchPaths::live(
            directory.environment.path.clone(),
        ));
        if let Some(root) = config
            .agent_config_root
            .as_ref()
            .and_then(|root| root.parent())
        {
            directory.skills_root = root.join("skills");
        }
        directory
    }

    fn load_manual_executable_paths(&mut self, path: PathBuf) {
        self.manual_executable_paths_file = Some(path.clone());
        match read_manual_executable_paths(&path) {
            Ok(paths) => {
                if let Ok(mut current) = self.manual_executable_paths.lock() {
                    *current = paths
                }
            }
            Err(()) => {
                if let Ok(mut unavailable) = self.manual_executable_paths_unavailable.lock() {
                    *unavailable = true;
                }
            }
        }
    }

    pub(crate) fn manual_executable_path(&self, runtime: &str) -> Option<PathBuf> {
        self.manual_executable_paths
            .lock()
            .ok()
            .and_then(|paths| paths.get(runtime).cloned())
    }

    pub(crate) fn save_manual_executable_path(
        &self,
        runtime: &str,
        requested: &Path,
    ) -> Result<PathBuf, ManualExecutablePathError> {
        let entry = self
            .entry(runtime)
            .ok_or(ManualExecutablePathError::RuntimeNotFound)?;
        if !requested.is_absolute()
            || requested.to_string_lossy().len() > 4096
            || requested.to_string_lossy().chars().any(char::is_control)
        {
            return Err(ManualExecutablePathError::InvalidPath);
        }
        let resolved = resolve_catalog_executable(entry, requested, None, &self.environment())
            .map_err(|_| ManualExecutablePathError::Unverified)?;
        let selected = resolved.discovered_path;
        let mut paths = self
            .manual_executable_paths
            .lock()
            .map_err(|_| ManualExecutablePathError::StorageUnavailable)?
            .clone();
        paths.insert(runtime.to_owned(), selected.to_path_buf());
        self.persist_manual_executable_paths(&paths)?;
        *self
            .manual_executable_paths
            .lock()
            .map_err(|_| ManualExecutablePathError::StorageUnavailable)? = paths;
        if let Ok(mut unavailable) = self.manual_executable_paths_unavailable.lock() {
            *unavailable = false;
        }
        self.invalidate_runtimes_cache();
        Ok(selected)
    }

    pub(crate) fn clear_manual_executable_path(
        &self,
        runtime: &str,
    ) -> Result<bool, ManualExecutablePathError> {
        self.entry(runtime)
            .ok_or(ManualExecutablePathError::RuntimeNotFound)?;
        let mut paths = self
            .manual_executable_paths
            .lock()
            .map_err(|_| ManualExecutablePathError::StorageUnavailable)?
            .clone();
        let removed = paths.remove(runtime).is_some();
        self.persist_manual_executable_paths(&paths)?;
        *self
            .manual_executable_paths
            .lock()
            .map_err(|_| ManualExecutablePathError::StorageUnavailable)? = paths;
        if let Ok(mut unavailable) = self.manual_executable_paths_unavailable.lock() {
            *unavailable = false;
        }
        self.invalidate_runtimes_cache();
        Ok(removed)
    }

    fn persist_manual_executable_paths(
        &self,
        paths: &BTreeMap<String, PathBuf>,
    ) -> Result<(), ManualExecutablePathError> {
        let file = self
            .manual_executable_paths_file
            .as_ref()
            .ok_or(ManualExecutablePathError::StorageUnavailable)?;
        let parent = file
            .parent()
            .ok_or(ManualExecutablePathError::StorageUnavailable)?;
        fs::create_dir_all(parent).map_err(|_| ManualExecutablePathError::StorageUnavailable)?;
        let stored = StoredManualExecutablePaths {
            schema_version: MANUAL_EXECUTABLE_PATHS_SCHEMA,
            paths: paths
                .iter()
                .map(|(runtime, path)| (runtime.clone(), path.to_string_lossy().into_owned()))
                .collect(),
        };
        let bytes = serde_json::to_vec(&stored)
            .map_err(|_| ManualExecutablePathError::StorageUnavailable)?;
        if bytes.len() as u64 > MANUAL_EXECUTABLE_PATHS_MAX_BYTES {
            return Err(ManualExecutablePathError::StorageUnavailable);
        }
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let temporary = parent.join(format!(
            ".agent-runtime-paths-{}-{nonce}.tmp",
            std::process::id()
        ));
        fs::write(&temporary, bytes).map_err(|_| ManualExecutablePathError::StorageUnavailable)?;
        if fs::rename(&temporary, file).is_err() {
            let _ = fs::remove_file(&temporary);
            return Err(ManualExecutablePathError::StorageUnavailable);
        }
        Ok(())
    }

    /// An unreadable agents.d leaves the built-in catalog usable.
    pub(crate) fn load(custom: Option<PathBuf>, read: impl Fn(&str) -> Option<OsString>) -> Self {
        let builtin_ids = builtin_catalog()
            .map(|catalog| catalog.agents.into_iter().map(|agent| agent.id).collect())
            .unwrap_or_else(|_| BTreeSet::new());
        let (catalog, diagnostics) = agent_config::load_catalog(custom)
            .or_else(|_| agent_config::load_catalog(None))
            .unwrap_or_else(|_| {
                (
                    AgentCatalog {
                        schema_version: 1,
                        agents: Vec::new(),
                    },
                    Vec::new(),
                )
            });
        let mut environment = agent_config::startup_environment(&catalog, &read);
        // The record a session load is checked against, and the MCP files a
        // Pi launch is checked against, may name their own roots.
        for rule in catalog
            .agents
            .iter()
            .filter_map(|agent| agent.control.as_ref())
            .flat_map(|control| {
                control
                    .resume_check
                    .as_ref()
                    .map(|check| &check.root)
                    .into_iter()
                    .chain(control.bridge_conflicts.as_ref().map(|check| &check.user))
            })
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
        let custom = catalog
            .agents
            .iter()
            .map(|agent| agent.id.clone())
            .filter(|id| !builtin_ids.contains(id))
            .collect();
        Self {
            catalog,
            events: crate::events::EventBus::new(),
            custom,
            diagnostics,
            search_paths: Arc::new(crate::discovery::SearchPaths::fixed(
                environment.path.clone(),
            )),
            environment,
            channels: agent_config::AppliedChannels::default(),
            skills_root: std::env::temp_dir().join("prismlab-skills"),
            runtimes_cache: Mutex::new(RuntimesCacheState::default()),
            #[cfg(test)]
            executable_scans: std::sync::atomic::AtomicU64::new(0),
            #[cfg(test)]
            model_scans: std::sync::atomic::AtomicU64::new(0),
            manual_executable_paths: Mutex::new(BTreeMap::new()),
            manual_executable_paths_file: None,
            manual_executable_paths_unavailable: Mutex::new(false),
        }
    }

    pub(crate) fn skills_root(&self) -> &std::path::Path {
        &self.skills_root
    }

    /// Launch observations read the channel state of this Lab's channel store.
    pub(crate) fn with_channels(mut self, channels: agent_config::AppliedChannels) -> Self {
        self.channels = channels;
        self
    }

    pub(crate) fn channels(&self) -> &agent_config::AppliedChannels {
        &self.channels
    }

    #[cfg(test)]
    pub(crate) fn with(catalog: AgentCatalog, environment: DiscoveryEnvironment) -> Self {
        let builtin: BTreeSet<_> = builtin_catalog()
            .unwrap()
            .agents
            .into_iter()
            .map(|agent| agent.id)
            .collect();
        Self {
            custom: catalog
                .agents
                .iter()
                .map(|agent| agent.id.clone())
                .filter(|id| !builtin.contains(id))
                .collect(),
            events: crate::events::EventBus::new(),
            catalog,
            diagnostics: Vec::new(),
            search_paths: Arc::new(crate::discovery::SearchPaths::fixed(
                environment.path.clone(),
            )),
            environment,
            channels: agent_config::AppliedChannels::default(),
            skills_root: std::env::temp_dir().join("prismlab-skills"),
            runtimes_cache: Mutex::new(RuntimesCacheState::default()),
            executable_scans: std::sync::atomic::AtomicU64::new(0),
            model_scans: std::sync::atomic::AtomicU64::new(0),
            manual_executable_paths: Mutex::new(BTreeMap::new()),
            manual_executable_paths_file: None,
            manual_executable_paths_unavailable: Mutex::new(false),
        }
    }

    pub(crate) fn entry(&self, id: &str) -> Option<&AgentEntry> {
        self.catalog.get(id)
    }

    pub(crate) fn catalog(&self) -> &AgentCatalog {
        &self.catalog
    }

    /// Every loaded entry, built-in and custom, in catalog order.
    pub(crate) fn entries(&self) -> &[AgentEntry] {
        &self.catalog.agents
    }

    /// Read current catalog discovery facts for the explicit update-check API.
    pub(crate) fn discoveries(&self) -> Vec<AgentDiscovery> {
        let environment = self.environment();
        discover_agents(&self.catalog.agents, &environment)
            .into_iter()
            .map(|scan| scan.discovery)
            .collect()
    }

    fn environment_with_search(&self, search: FreshSearchPath) -> DiscoveryEnvironment {
        let mut environment = self.environment.clone();
        environment.path = search.path;
        environment.variables.extend(search.variables);
        if let Ok(paths) = self.manual_executable_paths.lock() {
            for (runtime, path) in paths.iter() {
                environment.variables.insert(
                    prismlab_host::agent_config::manual_executable_path_key(runtime),
                    path.clone(),
                );
            }
        }
        environment
    }

    pub(crate) fn environment(&self) -> DiscoveryEnvironment {
        self.environment_with_search(self.search_paths.refresh(false))
    }

    pub(crate) fn search_paths(&self) -> Arc<crate::discovery::SearchPaths> {
        self.search_paths.clone()
    }

    pub(crate) fn custom(&self, id: &str) -> bool {
        self.custom.contains(id)
    }

    pub(crate) fn display_name(&self, runtime: &AgentRuntime) -> String {
        self.entry(runtime.as_str()).map_or_else(
            || runtime.as_str().to_owned(),
            |entry| entry.display_name.clone(),
        )
    }

    /// `GET /api/v1/agent-runtimes`: every catalog Agent with its detection,
    /// launch state, modes, roles and recorded capabilities.
    /// Caches the read-only disk scan for 30 seconds unless `force_refresh` is true.
    #[cfg(test)]
    pub(crate) fn runtimes(&self) -> Value {
        self.runtimes_cached(false)
    }

    pub(crate) fn invalidate_runtimes_cache(&self) {
        let mut state = self
            .runtimes_cache
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        state.cached = None;
        state.invalidation_generation = state.invalidation_generation.wrapping_add(1);
        state.catalog_executables.clear();
        state.native_executables.clear();
        state.models.clear();
        drop(state);
        self.events.agents_changed();
    }

    pub(crate) fn runtimes_cached(&self, force_refresh: bool) -> Value {
        if force_refresh {
            self.invalidate_runtimes_cache();
        }
        self.runtimes_cached_inner(force_refresh)
    }

    fn runtimes_cached_inner(&self, force_refresh: bool) -> Value {
        let (flight, scan_owner, generation, retry_force_refresh) = {
            let mut state = self
                .runtimes_cache
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if let Some(flight) = &state.in_flight {
                let retry_force_refresh = force_refresh && !flight.force_refresh;
                (
                    flight.clone(),
                    false,
                    flight.generation,
                    retry_force_refresh,
                )
            } else if !force_refresh
                && let Some(cached) = state.cached.as_ref()
                && cached.cached_at.elapsed() < RUNTIMES_CACHE_TTL
            {
                return cached.value.clone();
            } else {
                let generation = state.invalidation_generation;
                let flight = Arc::new(RuntimesScanFlight::new(force_refresh, generation));
                state.in_flight = Some(flight.clone());
                (flight, true, generation, false)
            }
        };

        if !scan_owner {
            let value = flight.wait();
            let invalidated = self
                .runtimes_cache
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .invalidation_generation
                != generation;
            return if retry_force_refresh || invalidated {
                self.runtimes_cached_inner(force_refresh || retry_force_refresh)
            } else {
                value
            };
        }

        let value = {
            let _abandoned = AbandonedScanGuard {
                state: &self.runtimes_cache,
                flight: &flight,
            };
            self.scan_runtimes(force_refresh)
        };
        let invalidated = {
            let mut state = self
                .runtimes_cache
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            if state
                .in_flight
                .as_ref()
                .is_some_and(|active| Arc::ptr_eq(active, &flight))
            {
                if state.invalidation_generation == generation {
                    state.cached = Some(RuntimesCache {
                        value: value.clone(),
                        cached_at: Instant::now(),
                    });
                }
                state.in_flight = None;
            }
            state.invalidation_generation != generation
        };
        flight.complete(value.clone());
        if invalidated {
            self.runtimes_cached_inner(force_refresh)
        } else {
            value
        }
    }

    fn read_cached<K: Ord + Clone, T: Clone>(
        &self,
        key: K,
        cache: impl Fn(&mut RuntimesCacheState) -> &mut BTreeMap<K, ReadCache<T>>,
        read: impl Fn() -> T,
    ) -> T {
        loop {
            let (generation, cell) = {
                let mut state = self
                    .runtimes_cache
                    .lock()
                    .unwrap_or_else(|error| error.into_inner());
                let generation = state.invalidation_generation;
                let cell = cache(&mut state).entry(key.clone()).or_default().clone();
                (generation, cell)
            };
            let mut cached = cell.lock().unwrap_or_else(|error| error.into_inner());
            let value = if let Some(cached) = cached.as_ref()
                && cached.cached_at.elapsed() < RUNTIMES_CACHE_TTL
            {
                cached.value.clone()
            } else {
                let value = read();
                *cached = Some(ReadCacheValue {
                    value: value.clone(),
                    cached_at: Instant::now(),
                });
                value
            };
            // A write may finish while this scan is in flight. Never publish
            // its obsolete result after that write invalidates the directory.
            if self
                .runtimes_cache
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .invalidation_generation
                == generation
            {
                return value;
            }
        }
    }

    /// Display-only discovery. Launch and probe callers keep using the host's
    /// fresh resolvers, including the exact executable authorization checks.
    pub(crate) fn catalog_executables_cached(
        &self,
        entry: &AgentEntry,
    ) -> Result<Vec<DiscoveredExecutable>, CatalogLaunchError> {
        self.read_cached(
            entry.id.clone(),
            |state| &mut state.catalog_executables,
            || {
                #[cfg(test)]
                self.executable_scans
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                find_catalog_executables(entry, &self.environment())
            },
        )
    }

    pub(crate) fn native_executable_cached(
        &self,
        runtime: NativeRuntime,
    ) -> Result<NativeExecutable, NativeProfileError> {
        let key = match runtime {
            NativeRuntime::Claude => "claude",
            NativeRuntime::Codex => "codex",
        };
        self.read_cached(
            key.to_owned(),
            |state| &mut state.native_executables,
            || {
                #[cfg(test)]
                self.executable_scans
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                discover_native_executable_in(runtime, &self.environment())
            },
        )
    }

    pub(crate) fn models_cached(
        &self,
        runtime: &str,
        workspace: &Path,
        private_root: Option<&Path>,
        read: impl Fn() -> NativeModelChoices,
    ) -> NativeModelChoices {
        // The shared generation also identifies Antigravity's selected auth
        // mode: successful auth writes invalidate it without storing secrets.
        let key = (
            runtime.to_owned(),
            workspace.to_owned(),
            private_root.map(Path::to_owned),
        );
        let value = self.read_cached(
            key,
            |state| &mut state.models,
            || {
                #[cfg(test)]
                self.model_scans
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Arc::new(read())
            },
        );
        NativeModelChoices {
            items: value.items.clone(),
            default_model: value.default_model.clone(),
            default_thinking: value.default_thinking.clone(),
            notices: value.notices.clone(),
            controls: value.controls.clone(),
        }
    }

    #[cfg(test)]
    pub(crate) fn read_cache_scan_counts(&self) -> (u64, u64) {
        (
            self.executable_scans
                .load(std::sync::atomic::Ordering::Relaxed),
            self.model_scans.load(std::sync::atomic::Ordering::Relaxed),
        )
    }

    fn scan_runtimes(&self, force_refresh: bool) -> Value {
        let search = self.search_paths.refresh(force_refresh);
        let environment = self.environment_with_search(search.clone());
        let mut notices = search
            .notices
            .iter()
            .map(|code| json!({"code": code, "message": "系统搜索目录暂时无法刷新，继续使用上次发现的目录。"}))
            .collect::<Vec<_>>();
        if self
            .manual_executable_paths_unavailable
            .lock()
            .is_ok_and(|unavailable| *unavailable)
        {
            notices.push(json!({
                "code": "manual_runtime_paths_unavailable",
                "message": "手动 Agent 路径设置无法读取；请在设置里重新指定路径。"
            }));
        }
        let discoveries = discover_agents(&self.catalog.agents, &environment);
        let value = json!({
            "items": self.catalog.agents.iter().zip(&discoveries).map(|(entry, discovery)| self.runtime_view_with_discovery(entry, discovery, &environment)).collect::<Vec<_>>(),
            "diagnostics": self.diagnostics,
            "notices": notices,
        });
        value
    }

    pub(crate) fn runtime_view(&self, entry: &AgentEntry) -> Value {
        let environment = self.environment();
        let discovery = discover_agents(std::slice::from_ref(entry), &environment)
            .pop()
            .expect("one discovery result per catalog Agent");
        self.runtime_view_with_discovery(entry, &discovery, &environment)
    }

    fn runtime_view_with_discovery(
        &self,
        entry: &AgentEntry,
        discovery: &AgentDiscoveryBatchResult,
        environment: &DiscoveryEnvironment,
    ) -> Value {
        let support = catalog_launch_support(entry);
        let detection = self.detection(entry, support, discovery, environment);
        let version = detection["version"].as_str().map(str::to_owned);
        let launchable = matches!(
            support,
            CatalogLaunchSupport::Dedicated | CatalogLaunchSupport::Launchable { .. }
        );
        let mut roles = Vec::new();
        if launchable && catalog_can_coordinate(entry) {
            roles.push("coordinator");
        }
        if launchable {
            roles.push("executor");
        }
        let capabilities = &entry.capabilities;
        let capability = |key: &str, label: &str, item: &CapabilityAssessment| {
            let versions = item
                .evidence
                .iter()
                .filter(|evidence| evidence.is_runtime_test())
                .filter_map(|evidence| evidence.version.clone())
                .collect::<BTreeSet<_>>();
            json!({
                "key": key,
                "label": label,
                "status": item.status,
                "verified": item.verified(),
                "versions": versions,
                // Only a known installed version can be compared with evidence.
                "version_verified": version.as_ref()
                    .map(|version| versions.contains(version)),
            })
        };
        json!({
            "runtime": entry.id,
            "display_name": entry.display_name,
            "custom": self.custom(&entry.id),
            "driver": entry.control.as_ref().map(|control| control.driver),
            "integration_status": entry.integration_status,
            "launch": support,
            "detection": detection,
            "modes": catalog_capabilities(entry),
            "automatic_approval": automatic_approval_view(entry),
            "roles": roles,
            "login_guides":entry.login_guides,
            "reasoning_efforts": prismlab_runtime::reasoning::reasoning_efforts(&entry.id),
            "reasoning_selection": reasoning_selection(entry),
            "model_arguments": entry.control.as_ref().is_some_and(|control| {
                !control.model_args.is_empty() || matches!(support, CatalogLaunchSupport::Dedicated)
            }),
            "model_selection": model_selection(entry),
            "model_resume": entry.control.as_ref().and_then(|control| control.model_resume),
            "exact_resume": catalog_exact_resume(entry),
            "capabilities": [
                capability("coordinator", "主控", &capabilities.coordinator),
                capability("worker", "执行者", &capabilities.worker),
                capability("exact_resume", "精确恢复", &capabilities.exact_resume),
                capability("structured_events", "结构化事件", &capabilities.structured_events),
                capability("pre_execution_approval", "执行前审批", &capabilities.pre_execution_approval),
                capability("disable_all_tools", "禁用全部工具", &capabilities.disable_all_tools),
                capability("model_override", "模型覆盖", &capabilities.model_override),
                capability("lab_tool_injection", "Lab 工具注入", &capabilities.lab_tool_injection),
            ],
            "notices": entry.notices.iter().map(|notice| json!({"code":notice.code,"message":notice.message})).collect::<Vec<_>>(),
        })
    }

    /// File facts only. A caller must use the explicit version-check endpoint
    /// for any process probe.
    fn detection(
        &self,
        entry: &AgentEntry,
        support: CatalogLaunchSupport,
        discovery: &AgentDiscoveryBatchResult,
        environment: &DiscoveryEnvironment,
    ) -> Value {
        let found = if discovery.executables.is_empty() {
            let error = if discovery
                .diagnostics
                .contains(&DiscoveryDiagnostic::NodeMissing)
            {
                CatalogLaunchError::NodeMissing
            } else if discovery.powershell_shim_only {
                CatalogLaunchError::PowerShellShimOnly
            } else if discovery.diagnostics.iter().any(|diagnostic| {
                matches!(
                    diagnostic,
                    DiscoveryDiagnostic::UnsupportedEntry
                        | DiscoveryDiagnostic::IdentityUnverified
                        | DiscoveryDiagnostic::InvalidMetadata
                )
            }) {
                CatalogLaunchError::ExecutableUnverified
            } else if discovery
                .diagnostics
                .contains(&DiscoveryDiagnostic::FilesystemUnavailable)
            {
                CatalogLaunchError::ExecutableUnavailable
            } else {
                CatalogLaunchError::ExecutableMissing
            };
            let error = if matches!(support, CatalogLaunchSupport::Dedicated)
                && error == CatalogLaunchError::ExecutableMissing
            {
                None
            } else {
                Some(error)
            };
            Err(error)
        } else {
            Ok(discovery.executables.clone())
        };
        let manual_path = self.manual_executable_path(&entry.id);
        match found {
            Ok(found) => {
                let primary = found.first();
                let version = primary.and_then(|item| item.package_version.as_deref());
                let version_source = primary.map(detection_version_source);
                let method = primary.map(|item| {
                    detection_method(
                        entry,
                        &item.discovered_path,
                        manual_path.as_deref(),
                        environment,
                    )
                });
                json!({
                    "status": "found",
                    "count": found.len(),
                    "path": primary.map(|item| &item.discovered_path),
                    "method": method,
                    "version": version,
                    "version_source": version_source,
                    "executables": found.iter().map(|item| json!({
                        "path": item.discovered_path,
                        "executable": item.executable,
                        "method": detection_method(entry, &item.discovered_path, manual_path.as_deref(), environment),
                        "version": item.package_version,
                        "version_source": detection_version_source(item),
                    })).collect::<Vec<_>>(),
                    "searched_locations": [],
                    "repair_suggestion": null,
                    "diagnostics": discovery.diagnostics,
                    "code": null,
                    "reason": null,
                })
            }
            Err(error) => {
                let missing =
                    error.is_none_or(|error| error.code() == "catalog_executable_missing");
                json!({
                    "status": if missing {"missing"} else {"unusable"},
                    "count": 0,
                    "path": manual_path,
                    "method": manual_path.as_ref().map(|_| "manual"),
                    "version": null,
                    "version_source": "unknown",
                    "executables": [],
                    "searched_locations": discovery.searched_locations,
                    "repair_suggestion": if missing {
                        format!("请安装 {}，或在设置里指定此 Agent 的可执行文件路径。", entry.display_name)
                    } else {
                        "找到同名文件但无法核实其身份；请检查目录，或在设置里指定正确的可执行文件。".to_owned()
                    },
                    "diagnostics": discovery.diagnostics,
                    "code": error.map(|error| error.code()),
                    "reason": error.map_or("未在 PATH 与常见安装位置找到此 Agent。", |error| error.reason()),
                })
            }
        }
    }
}

fn normalized_executable_path(path: &Path) -> String {
    let normalized = path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    normalized
        .strip_prefix("//?/")
        .unwrap_or(&normalized)
        .to_owned()
}

fn detection_method(
    entry: &AgentEntry,
    path: &Path,
    manual: Option<&Path>,
    environment: &DiscoveryEnvironment,
) -> &'static str {
    let path_text = normalized_executable_path(path);
    if manual.is_some_and(|manual| normalized_executable_path(manual) == path_text) {
        return "manual";
    }
    if entry.id == "antigravity"
        && (path_text.contains("/prismlab/tools/antigravity-acp/")
            || environment
                .variables
                .get("PRISMLAB_TOOLS_DIR")
                .is_some_and(|root| {
                    path_text.starts_with(&format!(
                        "{}/antigravity-acp/",
                        normalized_executable_path(root).trim_end_matches('/')
                    ))
                }))
    {
        return "managed_tool";
    }
    if path_text.contains("/scoop/") {
        return "scoop";
    }
    if path_text.contains("/chocolatey/") || path_text.contains("/choco/") {
        return "chocolatey";
    }
    if path_text.contains("/.cargo/bin/") || path_text.contains("/cargo/bin/") {
        return "cargo";
    }
    if path_text.contains("/homebrew/")
        || path_text.contains("/.linuxbrew/")
        || path_text.contains("/cellar/")
        || path_text.contains("/caskroom/")
        || path_text.contains("/opt/homebrew/")
    {
        return "homebrew";
    }
    if path_text.contains("/volta/") || path_text.contains("/.volta/") {
        return "volta";
    }
    if path_text.contains("/fnm/") || path_text.contains("/fnm_multishells/") {
        return "fnm";
    }
    if path_text.contains("/nvm/") || path_text.contains("/.nvm/") {
        return "nvm";
    }
    if path_text.contains("/pnpm/")
        || environment.variables.get("PNPM_HOME").is_some_and(|root| {
            normalized_executable_path(path).starts_with(&normalized_executable_path(root))
        })
    {
        return "pnpm_global";
    }
    if path_text.contains("/yarn/") || path_text.contains("/.yarn/") {
        return "yarn_global";
    }
    if path_text.contains("/.bun/") || path_text.contains("/bun/install/") {
        return "bun_global";
    }
    if environment
        .variables
        .get("UV_TOOL_BIN_DIR")
        .is_some_and(|root| path_text.starts_with(&normalized_executable_path(root)))
    {
        return "uv_tool";
    }
    if environment
        .variables
        .get("PIPX_BIN_DIR")
        .is_some_and(|root| path_text.starts_with(&normalized_executable_path(root)))
    {
        return "pipx";
    }
    if path_text.contains("/npm/")
        || path_text.contains("node_modules/")
        || path_text.contains("/.npm-global/")
    {
        return "npm_global";
    }
    if path_text.contains("/windowsapps/") || path_text.contains("/winget/") {
        return "app_package";
    }
    if matches!(
        entry.id.as_str(),
        "antigravity" | "pi" | "omp" | "hermes" | "kimi" | "grok-build" | "opencode"
    ) && (path_text.contains("/agy/bin/")
        || path_text.contains("/.pi/agent/bin/")
        || path_text.contains("/localappdata/omp/")
        || path_text.contains("/hermes/bin/")
        || path_text.contains("/hermes-agent/venv/scripts/")
        || path_text.contains("/.gemini/antigravity-cli/bin/")
        || path_text.contains("/.kimi-code/bin/")
        || path_text.contains("/.grok/bin/")
        || path_text.contains("/.opencode/bin/"))
        || (path_text.contains("/programs/claude/") && entry.id == "claude")
        || (path_text.contains("/programs/openai/codex/") && entry.id == "codex")
        || (path_text.contains("/.local/bin/")
            && matches!(
                entry.id.as_str(),
                "claude" | "antigravity" | "omp" | "hermes"
            ))
        || (entry.id == "droid"
            && environment.home.as_ref().is_some_and(|home| {
                normalized_executable_path(path)
                    .starts_with(&format!("{}/bin/droid.", normalized_executable_path(home)))
            }))
    {
        return "official_installer";
    }
    "path"
}

fn detection_version_source(
    executable: &prismlab_host::agent_config::DiscoveredExecutable,
) -> &'static str {
    if executable.package_name.is_some() {
        "package_json"
    } else if executable.package_version.is_some() {
        "pe_resource"
    } else {
        "unknown"
    }
}

/// How a launch sets the thinking level: by the adapter's own option
/// (`native`, `pi_rpc`), as an ACP session option, or not at all yet.
pub(crate) fn reasoning_selection(entry: &AgentEntry) -> &'static str {
    match entry.control.as_ref().map(|control| control.driver) {
        Some(ControlDriver::Acp) => "session_config",
        Some(ControlDriver::PiRpc) if entry.id == "pi" => "pi_rpc",
        Some(ControlDriver::CodexAppServer) if entry.id == "codex" => "native",
        Some(ControlDriver::ClaudeStreamJson) if entry.id == "claude" => "native",
        _ => "not_integrated",
    }
}

/// Runtime listings and launch previews must describe the same model route.
pub(crate) fn model_selection(entry: &AgentEntry) -> &'static str {
    match catalog_launch_support(entry) {
        CatalogLaunchSupport::Dedicated => "arguments",
        CatalogLaunchSupport::Launchable { .. } => match &entry.control {
            Some(control) if !control.model_args.is_empty() => "arguments",
            Some(control) if control.driver == ControlDriver::Acp => "session_config",
            _ => "none",
        },
        CatalogLaunchSupport::Blocked(_) => "none",
    }
}

/// Capability evidence is enriched only in this read-only DTO. The catalog
/// and control recipes retain their validated persistence schema unchanged.
pub(crate) fn catalog_entry_view(entry: &AgentEntry) -> Value {
    let mut view = json!(entry);
    for (key, capability) in [
        ("coordinator", &entry.capabilities.coordinator),
        ("worker", &entry.capabilities.worker),
        ("exact_resume", &entry.capabilities.exact_resume),
        ("structured_events", &entry.capabilities.structured_events),
        (
            "pre_execution_approval",
            &entry.capabilities.pre_execution_approval,
        ),
        ("disable_all_tools", &entry.capabilities.disable_all_tools),
        ("model_override", &entry.capabilities.model_override),
        ("lab_tool_injection", &entry.capabilities.lab_tool_injection),
    ] {
        view["capabilities"][key]["verified"] = json!(capability.verified());
    }
    view
}

#[cfg(test)]
#[path = "tests/agents.rs"]
mod tests;
