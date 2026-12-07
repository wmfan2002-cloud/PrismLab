use std::{
    collections::BTreeMap,
    fmt,
    fs::{self, OpenOptions},
    future::Future,
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{Router, middleware};
use hyper::server::conn::http1;
use hyper_util::{
    rt::{TokioIo, TokioTimer},
    service::TowerToHyperService,
};
use prismlab_collaboration::ProjectController;
use prismlab_host::WorkspaceLease;
use serde::Serialize;
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Semaphore, watch},
    task::JoinSet,
};

use crate::{
    Config, StartupError, api,
    error::ApiError,
    security::{self, Security},
};

mod static_files;

pub(crate) const WORK_SLOTS: usize = 64;

pub(crate) type OwnedWorkspace = ProjectController;

/// A token is compared in memory before reading the persisted feed counter.
/// Owner writes change it immediately; the periodic full tick observes writes
/// made through other database connections.
#[derive(Default)]
struct SchedulerFeeds {
    observed: BTreeMap<String, (u64, u64, u64, u64)>,
    summaries: BTreeMap<String, (u64, u64, u64, u64)>,
    #[cfg(test)]
    revision_reads: u64,
}

impl SchedulerFeeds {
    #[cfg(test)]
    fn publish(&mut self, projects: &crate::projects::Projects) {
        let Ok(opened) = projects.opened() else {
            return;
        };
        self.publish_opened(projects, &opened);
    }

    fn publish_opened(
        &mut self,
        projects: &crate::projects::Projects,
        opened: &[AppState],
    ) -> bool {
        self.observed.retain(|route, _| {
            opened
                .iter()
                .any(|project| project.bridge_route.as_ref() == route.as_str())
        });
        self.summaries
            .retain(|route, _| self.observed.contains_key(route));
        let mut all_idle = true;
        for project in opened {
            let Ok(owner) = project.owned.try_lock() else {
                all_idle = false;
                continue;
            };
            let token = owner.feed_change_token();
            let commands_gen = token.3;
            let idle = owner.scheduler_idle();
            all_idle &= idle;
            if idle && self.observed.get(project.bridge_route.as_ref()) == Some(&token) {
                continue;
            }
            #[cfg(test)]
            {
                self.revision_reads += 1;
            }
            let rev = owner.conversation.feed_rev();
            let state_version = owner.state_shared().ok().map(|state| state.version);
            let project_id = owner.registration.project_id.clone();
            let conversation_id = owner.conversation_registration.conversation_id.clone();
            let app_gen = owner.application_write_generation();
            drop(owner);
            if let (Ok(rev), Some(state_version)) = (rev, state_version) {
                project.push.publish(rev);
                let route = project.bridge_route.to_string();
                let previous = self.summaries.get(&route);
                let scope = format!("{project_id}/{conversation_id}");
                let events = projects.agents.events();
                if previous.is_none_or(|(_, _, old_rev, _)| *old_rev != rev) {
                    events.publish("feed", scope.clone(), serde_json::json!({
                        "project_id":project_id,"conversation_id":conversation_id,"rev":rev.to_string(),
                    }));
                }
                let summary = (state_version, app_gen, rev, commands_gen);
                if previous != Some(&summary) {
                    events.publish("conversation", scope, serde_json::json!({
                        "project_id":project_id,"conversation_id":conversation_id,
                        "state_version":state_version,"app_gen":app_gen,"feed_rev":rev.to_string(),
                    }));
                }
                self.summaries.insert(route, summary);
                self.observed
                    .insert(project.bridge_route.to_string(), token);
            }
        }
        all_idle
    }
}

#[cfg(test)]
type EvidenceGate = Arc<Mutex<Option<Arc<(std::sync::Barrier, std::sync::Barrier)>>>>;

#[derive(Clone)]
pub(crate) struct AppState {
    pub(crate) owned: Arc<Mutex<OwnedWorkspace>>,
    pub(crate) work_slots: Arc<Semaphore>,
    /// File reading/hashing must not exhaust the controller's control slots.
    pub(crate) evidence_slots: Arc<Semaphore>,
    #[cfg(test)]
    pub(crate) evidence_gate: EvidenceGate,
    #[cfg(test)]
    pub(crate) pdf_helper_override: Arc<Mutex<Option<crate::pdf_evidence::PdfHelper>>>,
    pub token: Arc<String>,
    /// Latest feed change counter for push invalidation; holds no owner.
    pub(crate) push: Arc<crate::feed_stream::FeedSignal>,
    /// A routing hint only; the owner still verifies the entire capability.
    pub(crate) bridge_route: Arc<str>,
    /// Deduplicates background coordinator warmup tasks per conversation.
    pub(crate) warming_coordinator: Arc<std::sync::atomic::AtomicBool>,
}

pub(crate) enum BridgeInspectionError {
    NotStarted(ApiError),
    Operation(prismlab_collaboration::CollaborationError),
}

impl AppState {
    pub(crate) fn new(owned: OwnedWorkspace, token: Arc<String>) -> Self {
        // A failed read only delays the first notification to the next tick.
        let rev = owned.conversation.feed_rev().unwrap_or(0);
        let bridge_route = Arc::from(owned.bridge_route());
        Self {
            owned: Arc::new(Mutex::new(owned)),
            work_slots: Arc::new(Semaphore::new(WORK_SLOTS)),
            evidence_slots: Arc::new(Semaphore::new(2)),
            #[cfg(test)]
            evidence_gate: Arc::new(Mutex::new(None)),
            #[cfg(test)]
            pdf_helper_override: Arc::new(Mutex::new(None)),
            token,
            push: Arc::new(crate::feed_stream::FeedSignal::new(rev)),
            bridge_route,
            warming_coordinator: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }
    pub(crate) fn pdf_helper(&self) -> Result<crate::pdf_evidence::PdfHelper, ApiError> {
        #[cfg(test)]
        if let Some(helper) = self
            .pdf_helper_override
            .lock()
            .map_err(|_| ApiError::storage())?
            .clone()
        {
            return Ok(helper);
        }
        Ok(crate::pdf_evidence::PdfHelper::current()?)
    }
    pub async fn inspect<T: Send + 'static>(
        &self,
        operation: impl FnOnce(&mut OwnedWorkspace) -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, ApiError> {
        let permit = tokio::time::timeout(
            Duration::from_secs(2),
            self.work_slots.clone().acquire_owned(),
        )
        .await
        .map_err(|_| ApiError::busy())?
        .map_err(|_| ApiError::busy())?;
        let owned = self.owned.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            let mut owned = owned.lock().map_err(|_| ApiError::storage())?;
            operation(&mut owned)
        })
        .await
        .map_err(|_| ApiError::storage())?
    }

    /// Bridge bursts wait for their own conversation instead of failing on
    /// the first busy slot of an unrelated owner. Only admission is timed;
    /// once the operation starts, its actual result must be returned.
    pub(crate) async fn inspect_bridge<T: Send + 'static>(
        &self,
        operation: impl FnOnce(
            &mut OwnedWorkspace,
        ) -> Result<T, prismlab_collaboration::CollaborationError>
        + Send
        + 'static,
    ) -> Result<T, BridgeInspectionError> {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let permit = tokio::time::timeout(
            Duration::from_secs(5),
            self.work_slots.clone().acquire_owned(),
        )
        .await
        .map_err(|_| BridgeInspectionError::NotStarted(ApiError::busy()))?
        .map_err(|_| BridgeInspectionError::NotStarted(ApiError::storage()))?;
        let owned = self.owned.clone();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            loop {
                match owned.try_lock() {
                    Ok(mut owner) => {
                        return operation(&mut owner).map_err(BridgeInspectionError::Operation);
                    }
                    Err(std::sync::TryLockError::Poisoned(_)) => {
                        return Err(BridgeInspectionError::NotStarted(ApiError::storage()));
                    }
                    Err(std::sync::TryLockError::WouldBlock)
                        if std::time::Instant::now() < deadline =>
                    {
                        std::thread::sleep(Duration::from_millis(5))
                    }
                    Err(_) => return Err(BridgeInspectionError::NotStarted(ApiError::busy())),
                }
            }
        })
        .await
        .map_err(|_| {
            BridgeInspectionError::Operation(prismlab_collaboration::CollaborationError::Storage)
        })?
    }

    pub(crate) async fn prepare_evidence<T: Send + 'static>(
        &self,
        operation: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
    ) -> Result<T, ApiError> {
        let permit = self
            .evidence_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| ApiError::busy())?;
        #[cfg(test)]
        let gate = self
            .evidence_gate
            .lock()
            .map_err(|_| ApiError::storage())?
            .take();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            #[cfg(test)]
            if let Some(gate) = gate {
                gate.0.wait();
                gate.1.wait();
            }
            operation()
        })
        .await
        .map_err(|_| ApiError::storage())?
    }
}

/// Bound loopback listener, authenticated router and exclusive workspace owner.
/// Dropping an unserved instance closes its store and releases the workspace.
pub struct LocalServer {
    listener: TcpListener,
    router: Router,
    address: SocketAddr,
    token: Arc<String>,
    ready_file: Option<ReadyFile>,
    state: AppState,
    projects: Arc<crate::projects::Projects>,
    service: Arc<crate::service::Service>,
    directory_picker: Arc<crate::directory_picker::DirectoryPicker>,
    executable_picker: Arc<crate::executable_picker::ExecutablePicker>,
}

impl fmt::Debug for LocalServer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalServer")
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

impl LocalServer {
    /// Opens PrismLab state without waiting for the optional channel store.
    /// Its background initialization cannot prevent the rest of Lab starting.
    /// A private ready-file publishes the launch URL; no runtime is executed.
    pub async fn bind(config: Config) -> Result<Self, StartupError> {
        crate::local_backup::check_startup_restore(&config)
            .map_err(StartupError::project_registration)?;
        let directory = crate::agents::AgentDirectory::from_startup(&config);
        let agent_config = crate::agent_config::Context::from_startup_with_search_paths(
            &config,
            directory.search_paths(),
        )?;
        let agents = Arc::new(directory.with_channels(agent_config.applied_channels()));
        Self::bind_with(config, agent_config, agents, None, None).await
    }

    /// Tests: the built-in catalog with an empty discovery environment, so no
    /// real PATH, home or agents.d is consulted.
    #[cfg(test)]
    pub(crate) async fn bind_with_agent_config(
        config: Config,
        agent_config: crate::agent_config::Context,
    ) -> Result<Self, StartupError> {
        let agents = crate::agents::AgentDirectory::load(None, |_| None);
        Self::bind_with(config, agent_config, Arc::new(agents), None, None).await
    }

    #[cfg(test)]
    pub(crate) async fn bind_with_agents(
        config: Config,
        agents: crate::agents::AgentDirectory,
    ) -> Result<Self, StartupError> {
        Self::bind_with(
            config,
            crate::agent_config::Context::default(),
            Arc::new(agents),
            None,
            None,
        )
        .await
    }

    /// Browser QA: the whole service with only the default Project's Agent
    /// channels replaced; nothing in it can start a native program.
    #[cfg(test)]
    pub(crate) async fn bind_with_channels(
        config: Config,
        channels: Box<dyn prismlab_collaboration::ChannelFactory>,
    ) -> Result<Self, StartupError> {
        let agents = crate::agents::AgentDirectory::load(None, |_| None);
        Self::bind_with(
            config,
            crate::agent_config::Context::default(),
            Arc::new(agents),
            Some(channels),
            None,
        )
        .await
    }

    #[cfg(test)]
    pub(crate) fn default_project(&self) -> AppState {
        self.state.clone()
    }

    #[cfg(test)]
    pub(crate) async fn bind_with_directory_picker(
        config: Config,
        picker: Arc<dyn crate::directory_picker::PickerBackend>,
    ) -> Result<Self, StartupError> {
        Self::bind_with(
            config,
            crate::agent_config::Context::default(),
            Arc::new(crate::agents::AgentDirectory::load(None, |_| None)),
            None,
            Some(picker),
        )
        .await
    }

    async fn bind_with(
        config: Config,
        agent_config: crate::agent_config::Context,
        agents: Arc<crate::agents::AgentDirectory>,
        channels: Option<Box<dyn prismlab_collaboration::ChannelFactory>>,
        picker: Option<Arc<dyn crate::directory_picker::PickerBackend>>,
    ) -> Result<Self, StartupError> {
        crate::local_backup::check_startup_restore(&config)
            .map_err(StartupError::project_registration)?;
        check_plain_ancestors(&config.private_state).map_err(|_| StartupError::ReadyFileWrite)?;
        let lease = WorkspaceLease::acquire(
            &config.workspace,
            &config.private_state,
            config.project.clone(),
        )
        .map_err(|error| crate::projects::startup_workspace_error(&config, error))?;
        use prismlab_host::agent_config::SystemAclBackend;
        SystemAclBackend
            .secure_private_directory_only(lease.private_directory())
            .map_err(|_| StartupError::ReadyFileWrite)?;
        let web_dir = if config.web_dir.as_os_str().is_empty() {
            PathBuf::new()
        } else {
            validate_web_directory(&config.web_dir, lease.private_directory())?
        };
        let service_id = prismlab_collaboration::fresh_id("service-")
            .map_err(|_| StartupError::RandomUnavailable)?;
        let ready_path = validate_ready_file(
            &config.ready_file.clone().unwrap_or_else(|| {
                lease
                    .private_directory()
                    .join(format!("web-ready-{service_id}.json"))
            }),
            lease.private_directory(),
        )?;
        let token = Arc::new(generate_token()?);
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, config.port))
            .await
            .map_err(|_| StartupError::Listen)?;
        let address = listener.local_addr().map_err(|_| StartupError::Listen)?;
        let host = address.to_string();
        let origin = format!("http://{host}");
        let ready_file = Some(publish_ready_file(
            &ready_path,
            &format!("{origin}/#token={token}"),
            &lease,
            &service_id,
        )?);
        let bridge_url = format!("{origin}/api/bridge/v1");
        let name = lease
            .workspace()
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("Project")
            .to_owned();
        let channels = match channels {
            Some(channels) => channels,
            None => Box::new(crate::native::NativeFactory {
                bridge_executable: crate::projects::bridge_executable()
                    .map_err(|_| StartupError::InvalidArguments)?,
                agents: agents.clone(),
            }),
        };
        let owned = ProjectController::open(
            lease,
            name,
            token.as_str().into(),
            channels,
            bridge_url.clone(),
        )
        .map_err(|_| StartupError::Storage(prismlab_application::ApplicationError::Storage))?;
        let service = crate::service::Service::new(&owned, service_id.clone())
            .map_err(|_| StartupError::ReadyFileWrite)?;
        let events = agents.events();
        service.attach_events(events.clone());
        let executable = std::env::current_exe().map_err(|_| StartupError::InvalidArguments)?;
        service
            .record_candidate(&executable, &web_dir)
            .map_err(|_| StartupError::ReadyFileWrite)?;
        publish_service_anchor(
            &owned.lease,
            &service_id,
            &ready_path,
            &executable,
            &web_dir,
        )?;
        let state = AppState::new(owned, token.clone());
        let projects = crate::projects::Projects::new(
            state.clone(),
            token.clone(),
            bridge_url,
            agents.clone(),
        )
        .map_err(StartupError::project_registration)?;
        projects.browser.set_service_port(address.port());
        projects.spawn_background_restore(config.project.as_str().to_owned());
        let security = Security {
            host,
            origin,
            token: token.clone(),
        };
        let lifecycle = crate::service::Context {
            service: service.clone(),
            projects: projects.clone(),
        };
        let static_routes = if web_dir.as_os_str().is_empty() {
            Router::new().fallback(|| async { axum::http::StatusCode::NOT_FOUND })
        } else {
            static_files::routes(web_dir)
        };
        let push = crate::feed_stream::Push::new(
            projects.clone(),
            service.streams(),
            crate::feed_stream::Timing::DEFAULT,
        );
        let browser = crate::browser::BrowserContext::new(
            projects.browser.clone(),
            projects.clone(),
            service.streams(),
        );
        let directory_picker =
            crate::directory_picker::DirectoryPicker::new(picker, service.streams());
        let executable_picker =
            crate::executable_picker::ExecutablePicker::new(None, service.streams());
        directory_picker.attach_events(events.clone());
        executable_picker.attach_events(events.clone());
        let router = api::routes(state.clone())
            .merge(crate::agent_config::routes_with_agents(
                agent_config.with_projects(projects.clone()),
                Some(agents),
                Some(executable_picker.clone()),
            ))
            .merge(crate::projects::routes(projects.clone()))
            .merge(crate::automations::routes().with_state(projects.clone()))
            .merge(crate::team_presets::routes().with_state(projects.clone()))
            .merge(crate::feed_stream::routes(push))
            .merge(crate::events::routes(events))
            .merge(crate::browser::routes(browser))
            .merge(crate::service::routes(lifecycle.clone()))
            .merge(crate::local_backup::routes(lifecycle.clone()))
            .merge(crate::directory_picker::routes(directory_picker.clone()))
            .merge(crate::time_travel::routes(projects.clone()))
            .merge(crate::html_sandbox::routes(
                crate::html_sandbox::HtmlSandboxStore::new(),
            ))
            .fallback_service(static_routes)
            .layer(middleware::from_fn_with_state(
                lifecycle,
                crate::service::admission,
            ))
            .layer(middleware::from_fn_with_state(security, security::protect));
        Ok(Self {
            listener,
            router,
            address,
            token,
            ready_file,
            state,
            projects,
            service,
            directory_picker,
            executable_picker,
        })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// Contains the credential intentionally. Only show it in the trusted local
    /// launcher; do not include it in diagnostic logs or shared workspace files.
    pub fn launch_url(&self) -> String {
        format!("http://{}/#token={}", self.address, self.token)
    }

    /// Stops accepting requests, drains accepted handlers, then releases SQLite
    /// and the workspace lease. The caller supplies Ctrl-C or its own stop signal.
    pub async fn run_until(
        self,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> Result<(), StartupError> {
        let _ready_file = self.ready_file;
        let scheduler_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_flag = scheduler_stop.clone();
        let projects = self.projects.clone();
        let service = self.service.clone();
        let scheduler = std::thread::spawn(move || {
            let mut feeds = SchedulerFeeds::default();
            while !stop_flag.load(std::sync::atomic::Ordering::Acquire) {
                let observed_wake = projects.scheduler_wake.generation();
                let mut delay = Duration::from_millis(50);
                {
                    let _admission = service.gate.blocking_read();
                    if matches!(service.phase(), Ok(crate::service::Phase::Running))
                        && !stop_flag.load(std::sync::atomic::Ordering::Acquire)
                    {
                        let opened = projects.opened().unwrap_or_default();
                        projects.tick_opened(&opened);
                        let now_ms = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map_or(0, |duration| duration.as_millis() as u64);
                        crate::automations::tick_due_automations(&projects, now_ms);
                        let idle = feeds.publish_opened(&projects, &opened);
                        if idle
                            && projects.checks.is_closed()
                            && crate::automations::scheduler_idle(&projects, now_ms)
                        {
                            delay = Duration::from_millis(250);
                        }
                    }
                }
                projects.scheduler_wake.wait(observed_wake, delay);
            }
        });
        let mut connections = JoinSet::new();
        let (stop, stopped) = watch::channel(false);
        tokio::pin!(shutdown);
        let mut finish = self.service.subscribe();
        let result = loop {
            tokio::select! {
                () = &mut shutdown => break Ok(()),
                changed = finish.changed() => {
                    if changed.is_err() || *finish.borrow() { break Ok(()); }
                },
                accepted = self.listener.accept() => {
                    let (stream, _) = match accepted { Ok(value) => value, Err(_) => break Err(StartupError::Serve) };
                    // Bound accepted sockets as well as serialized DB requests.
                    if connections.len() < 256 {
                        connections.spawn(connection(stream, self.router.clone(), stopped.clone()));
                    }
                },
                _ = connections.join_next(), if !connections.is_empty() => {},
            }
        };
        // Push streams never outlive the decision to stop: pages fall back to
        // ordinary reads and graceful connection draining is not held open.
        self.service.close_streams();
        self.directory_picker.close();
        self.executable_picker.close();
        scheduler_stop.store(true, std::sync::atomic::Ordering::Release);
        self.projects.begin_shutdown();
        let native_shutdown = crate::service::Service::force_shutdown(crate::service::Context {
            service: self.service.clone(),
            projects: self.projects.clone(),
        })
        .await;
        drop(self.listener);
        let _ = stop.send(true);
        let deadline = tokio::time::sleep(Duration::from_secs(5));
        tokio::pin!(deadline);
        while !connections.is_empty() {
            tokio::select! {
                _ = connections.join_next() => {},
                () = &mut deadline => {
                    connections.abort_all();
                    while connections.join_next().await.is_some() {}
                    break;
                },
            }
        }
        drop(self.router);
        self.projects.drain_background_tasks().await;
        // A disconnected HTTP client cannot cancel a database commit halfway
        // through. Wait for the bounded set of already-entered operations before
        // releasing the store and workspace; no new connection can enter now.
        let mut _operations = vec![];
        for project in self
            .projects
            .opened()
            .map_err(|_| StartupError::NativeShutdown)?
        {
            _operations.push(
                project
                    .work_slots
                    .clone()
                    .acquire_many_owned(WORK_SLOTS as u32)
                    .await,
            );
        }
        drop(self.state);
        let scheduler_join = tokio::task::spawn_blocking(move || scheduler.join()).await;
        let unconfirmed = self.service.unconfirmed().unwrap_or(true);
        let recorded = self.service.listener_closed();
        drop(self.projects);
        if native_shutdown.is_err()
            || !matches!(scheduler_join, Ok(Ok(())))
            || unconfirmed
            || recorded.is_err()
        {
            return Err(StartupError::NativeShutdown);
        }
        result
    }
}

async fn connection(stream: TcpStream, router: Router, mut stopped: watch::Receiver<bool>) {
    let mut builder = http1::Builder::new();
    builder
        .timer(TokioTimer::new())
        .header_read_timeout(Duration::from_secs(15))
        .max_buf_size(32 * 1024);
    let connection =
        builder.serve_connection(TokioIo::new(stream), TowerToHyperService::new(router));
    tokio::pin!(connection);
    tokio::select! {
        _ = &mut connection => {},
        _ = stopped.changed() => {
            connection.as_mut().graceful_shutdown();
            let _ = connection.await;
        },
    }
}

fn generate_token() -> Result<String, StartupError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| StartupError::RandomUnavailable)?;
    let mut token = String::with_capacity(64);
    use fmt::Write as _;
    for byte in bytes {
        write!(token, "{byte:02x}").expect("writing to String is infallible");
    }
    Ok(token)
}

fn validate_web_directory(path: &Path, private: &Path) -> Result<PathBuf, StartupError> {
    if !path.is_absolute() {
        return Err(StartupError::InvalidWebDirectory);
    }
    let root = fs::canonicalize(path).map_err(|_| StartupError::InvalidWebDirectory)?;
    if root.starts_with(private) || private.starts_with(&root) {
        return Err(StartupError::WebDirectoryOverlapsPrivateState);
    }
    let index =
        fs::canonicalize(root.join("index.html")).map_err(|_| StartupError::InvalidWebDirectory)?;
    if !root.is_dir() || !index.is_file() || !index.starts_with(&root) {
        return Err(StartupError::InvalidWebDirectory);
    }
    Ok(root)
}

fn validate_ready_file(path: &Path, private: &Path) -> Result<PathBuf, StartupError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
    {
        return Err(StartupError::InvalidReadyFile);
    }
    check_plain_ancestors(path.parent().ok_or(StartupError::InvalidReadyFile)?)
        .map_err(|_| StartupError::InvalidReadyFile)?;
    let parent = path
        .parent()
        .and_then(|parent| fs::canonicalize(parent).ok())
        .ok_or(StartupError::InvalidReadyFile)?;
    if !parent.starts_with(private) || !parent.is_dir() {
        return Err(StartupError::InvalidReadyFile);
    }
    let name = path.file_name().ok_or(StartupError::InvalidReadyFile)?;
    let target = parent.join(name);
    match fs::symlink_metadata(&target) {
        Ok(_) => Err(StartupError::ReadyFileExists),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(target),
        Err(_) => Err(StartupError::InvalidReadyFile),
    }
}

struct ReadyFile {
    path: PathBuf,
    contents: Vec<u8>,
}

impl Drop for ReadyFile {
    fn drop(&mut self) {
        // Remove only our exact bootstrap publication; never delete a file the
        // user replaced while the server was running. Parent cleanup may win.
        let mut actual = Vec::new();
        if open_plain_file(&self.path)
            .and_then(|file| {
                file.take(self.contents.len() as u64 + 1)
                    .read_to_end(&mut actual)
            })
            .is_ok()
            && actual == self.contents
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn publish_ready_file(
    path: &Path,
    url: &str,
    lease: &WorkspaceLease,
    service_id: &str,
) -> Result<ReadyFile, StartupError> {
    #[derive(Serialize)]
    struct Ready<'a> {
        url: &'a str,
        project_id: &'a str,
        workspace: &'a Path,
        service_id: &'a str,
    }
    let bytes = serde_json::to_vec(&Ready {
        url,
        project_id: lease.project().as_str(),
        workspace: lease.workspace(),
        service_id,
    })
    .map_err(|_| StartupError::ReadyFileWrite)?;
    check_plain_ancestors(path.parent().ok_or(StartupError::InvalidReadyFile)?)
        .map_err(|_| StartupError::InvalidReadyFile)?;
    match fs::symlink_metadata(path) {
        Ok(_) => return Err(StartupError::ReadyFileExists),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err(StartupError::ReadyFileWrite),
    }
    let temporary = path.with_file_name(
        prismlab_collaboration::fresh_id(".web-ready-")
            .map_err(|_| StartupError::ReadyFileWrite)?,
    );
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temporary)
        .map_err(|_| StartupError::ReadyFileWrite)?;
    let result = (|| {
        if !single_link_handle(&file) {
            return Err(StartupError::ReadyFileWrite);
        }
        prismlab_host::agent_config::SystemAclBackend
            .secure_private_file(&temporary)
            .map_err(|_| StartupError::ReadyFileWrite)?;
        file.write_all(&bytes)
            .and_then(|()| file.sync_all())
            .map_err(|_| StartupError::ReadyFileWrite)?;
        drop(file);
        check_plain_ancestors(path.parent().ok_or(StartupError::InvalidReadyFile)?)
            .map_err(|_| StartupError::InvalidReadyFile)?;
        match fs::symlink_metadata(path) {
            Ok(_) => return Err(StartupError::ReadyFileExists),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(StartupError::ReadyFileWrite),
        }
        fs::rename(&temporary, path).map_err(|_| StartupError::ReadyFileWrite)
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(&temporary);
        return Err(error);
    }
    Ok(ReadyFile {
        path: path.into(),
        contents: bytes,
    })
}

fn publish_service_anchor(
    lease: &WorkspaceLease,
    service_id: &str,
    ready_file: &Path,
    executable: &Path,
    web_dir: &Path,
) -> Result<(), StartupError> {
    let path = lease.private_directory().join("web-service.json");
    check_plain_ancestors(lease.private_directory()).map_err(|_| StartupError::ReadyFileWrite)?;
    match fs::symlink_metadata(&path) {
        Ok(_) => {
            let mut bytes = Vec::new();
            open_plain_file(&path)
                .and_then(|file| file.take(1024 * 1024).read_to_end(&mut bytes))
                .map_err(|_| StartupError::ReadyFileWrite)?;
            let previous: serde_json::Value =
                serde_json::from_slice(&bytes).map_err(|_| StartupError::ReadyFileExists)?;
            if previous["schema_version"] != 1
                || previous["project_id"] != lease.project().as_str()
                || previous["workspace"] != lease.workspace().to_string_lossy().as_ref()
            {
                return Err(StartupError::ReadyFileExists);
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(_) => return Err(StartupError::ReadyFileWrite),
    }
    let started_at_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| StartupError::ReadyFileWrite)?
        .as_millis();
    crate::service::atomic_json(&path,&serde_json::json!({"schema_version":1,"service_id":service_id,"pid":std::process::id(),"started_at_ms":started_at_ms,"ready_file":ready_file,"project_id":lease.project().as_str(),"workspace":lease.workspace(),"executable":executable,"web_dir":web_dir})).map_err(|_|StartupError::ReadyFileWrite)
}

pub(crate) fn single_link(path: &Path) -> bool {
    fs::File::open(path).is_ok_and(|file| single_link_handle(&file))
}

pub(crate) fn is_reparse_point(metadata: &fs::Metadata) -> bool {
    if metadata.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x0400 != 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn check_plain_ancestors(path: &Path) -> io::Result<()> {
    for ancestor in path.ancestors() {
        let metadata = fs::symlink_metadata(ancestor)?;
        if !metadata.is_dir() || is_reparse_point(&metadata) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unsafe private directory",
            ));
        }
    }
    Ok(())
}

fn open_plain_file(path: &Path) -> io::Result<fs::File> {
    check_plain_ancestors(path.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let before = fs::symlink_metadata(path)?;
    if !before.is_file() || is_reparse_point(&before) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(0x0002_0000); // O_NOFOLLOW
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd"
    ))]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(0x0100); // O_NOFOLLOW
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || is_reparse_point(&metadata) || !single_link_handle(&file) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

/// Reads the link count from an open handle, so the answer describes the
/// file behind that handle rather than whatever the path names later.
fn single_link_handle(file: &fs::File) -> bool {
    #[cfg(windows)]
    {
        winapi_util::file::information(file)
            .is_ok_and(|information| information.number_of_links() == 1)
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        file.metadata().is_ok_and(|metadata| metadata.nlink() == 1)
    }
}

#[cfg(test)]
#[path = "tests/server.rs"]
mod tests;
