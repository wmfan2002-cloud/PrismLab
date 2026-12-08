use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, Request, State},
    http::{StatusCode, Uri},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{any, get, post, put},
};
use prismlab_collaboration::*;
use prismlab_domain::ProjectId;
use prismlab_host::{
    AutomaticApproval, CatalogLaunchAuthorization, CatalogLaunchError, CatalogLaunchSupport,
    NativeCapabilities, NativeProfileConsent, NativeProfileSelection, WorkspaceLease,
    agent_config::{AutoBypassAdapter, LabToolsStrategy},
    catalog_automatic_approval, catalog_capabilities, catalog_exact_resume, catalog_launch_support,
    check_catalog_model, find_catalog_executables, preview_native_profile, probe_catalog_version,
    suggested_native_source,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex, RwLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};
use tower::ServiceExt;

use crate::{
    Config, StartupError,
    agents::AgentDirectory,
    error::ApiError,
    native::{
        NativeFactory, ProfileChoice, catalog_authorization, native_executable_view_in,
        profile_request, runtime,
    },
    server::AppState,
};

/// Preserve the lease failure unless the existing registry independently
/// proves that this Project ID belongs to another workspace. No ownership
/// record, registry directory or SQLite store is created on this path.
pub(crate) fn startup_workspace_error(
    config: &Config,
    error: prismlab_host::WorkspaceError,
) -> StartupError {
    if error == prismlab_host::WorkspaceError::BindingMismatch
        && let Ok(private) = fs::canonicalize(&config.private_state)
        && let Some(parent) = private.parent()
        && ProjectRegistry::check_existing_workspace(
            &parent.join("project-registry"),
            config.project.as_str(),
            &config.workspace,
        ) == Err(CollaborationError::ProjectWorkspaceConflict)
    {
        return StartupError::project_registration(
            CollaborationError::ProjectWorkspaceConflict.into(),
        );
    }
    StartupError::Workspace(error)
}

pub(crate) struct Projects {
    pub(crate) templates: Arc<Mutex<TemplateStore>>,
    pub(crate) registry: Arc<Mutex<ProjectRegistry>>,
    _catalog_owner: Arc<crate::local_backup::CatalogOwnerLock>,
    projects: Arc<RwLock<BTreeMap<String, AppState>>>,
    conversations: Arc<RwLock<BTreeMap<(String, String), AppState>>>,
    runtimes: Arc<Mutex<BTreeMap<String, ProjectRuntime>>>,
    open_problems: Arc<Mutex<BTreeMap<(String, String), ApiError>>>,
    selected: Option<(String, String)>,
    token: Arc<String>,
    bridge_url: String,
    bridge_executable: PathBuf,
    pub(crate) agents: Arc<AgentDirectory>,
    /// MCP servers Agents use on demand, started by the Lab (`library`).
    pub(crate) mcp: Arc<prismlab_host::mcp_client::McpHub>,
    /// Shared built-in Chromium/Edge browser sessions per `(project, conversation)`.
    pub(crate) browser: Arc<crate::browser::BrowserHub>,
    pub(crate) concurrency: Arc<crate::concurrency::Settings>,
    pub(crate) checks: Arc<crate::readiness::Checks>,
    pub(crate) scheduler_wake: Arc<SchedulerWake>,
    shutting_down: Arc<AtomicBool>,
    restore_tasks: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>>,
    warmup_tasks: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>>,
}

#[derive(Default)]
pub(crate) struct SchedulerWake {
    generation: Mutex<u64>,
    changed: Condvar,
}

impl SchedulerWake {
    pub(crate) fn generation(&self) -> u64 {
        *self
            .generation
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    pub(crate) fn notify(&self) {
        let mut generation = self
            .generation
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        *generation = generation.wrapping_add(1);
        self.changed.notify_all();
    }

    pub(crate) fn wait(&self, observed: u64, timeout: std::time::Duration) {
        let guard = self
            .generation
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let _result = self
            .changed
            .wait_timeout_while(guard, timeout, |generation| *generation == observed);
    }
}

/// The Project's record of assistants that just failed for a reason of their
/// own, kept in its private state so that a restart does not forget it.
fn stored_failures(
    registration: &prismlab_collaboration::ProjectRegistration,
) -> prismlab_collaboration::RecentFailures {
    prismlab_collaboration::RecentFailures::stored(
        registration.private_state.join("recent-failures.json"),
    )
}

struct ProjectRuntime {
    lease: Arc<WorkspaceLease>,
    conversations: Arc<AtomicUsize>,
    /// Which assistants just failed for a reason of their own, shared by the
    /// Project's conversations so that a new one does not repeat the attempt.
    failures: prismlab_collaboration::RecentFailures,
    restore_spawned: bool,
}
impl Projects {
    pub fn new(
        default: AppState,
        token: Arc<String>,
        bridge_url: String,
        agents: Arc<AgentDirectory>,
    ) -> Result<Arc<Self>, ApiError> {
        let registration = default
            .owned
            .lock()
            .map_err(|_| ApiError::storage())?
            .registration
            .clone();
        let root = registration
            .private_state
            .parent()
            .ok_or_else(ApiError::storage)?
            .join("project-registry");
        fs::create_dir_all(&root).map_err(|_| ApiError::storage())?;
        let catalog_owner = crate::local_backup::acquire_catalog_owner(&root)?;
        let mut registry = ProjectRegistry::open(&root)?;
        let templates = TemplateStore::open(&root.join("templates.sqlite"))?;
        let concurrency = crate::concurrency::Settings::open(&root)?;
        registry.register_existing(&registration)?;
        let count = registry.conversations(&registration.project_id)?.len();
        let registry = Arc::new(Mutex::new(registry));
        let runtime = {
            let mut owner = default.owned.lock().map_err(|_| ApiError::storage())?;
            owner.attach_project_catalog(registry.clone())?;
            owner.set_admission_pool(concurrency.pool.clone())?;
            owner.conversation_count.store(count, Ordering::SeqCst);
            owner.recent_failures = stored_failures(&registration);
            ProjectRuntime {
                lease: owner.lease.clone(),
                conversations: owner.conversation_count.clone(),
                failures: owner.recent_failures.clone(),
                restore_spawned: false,
            }
        };
        let manager = Arc::new(Self {
            templates: Arc::new(Mutex::new(templates)),
            registry,
            _catalog_owner: catalog_owner,
            projects: Arc::new(RwLock::new(BTreeMap::from([(
                registration.project_id.clone(),
                default,
            )]))),
            conversations: Default::default(),
            runtimes: Arc::new(Mutex::new(BTreeMap::from([(
                registration.project_id,
                runtime,
            )]))),
            selected: None,
            open_problems: Default::default(),
            token,
            bridge_url,
            bridge_executable: bridge_executable()?,
            agents,
            mcp: Default::default(),
            browser: Arc::new(crate::browser::BrowserHub::new()),
            concurrency,
            checks: Default::default(),
            scheduler_wake: Default::default(),
            shutting_down: Arc::new(AtomicBool::new(false)),
            restore_tasks: Default::default(),
            warmup_tasks: Default::default(),
        });
        Ok(manager)
    }
    pub fn project(&self, id: &str) -> Result<AppState, ApiError> {
        if let Some((project, conversation)) = &self.selected {
            if project != id {
                return Err(ApiError::not_found());
            }
            return self.conversation(project, conversation);
        }
        self.projects
            .read()
            .map_err(|_| ApiError::storage())?
            .get(id)
            .cloned()
            .ok_or(ApiError {
                status: StatusCode::CONFLICT,
                code: "invalid_transition",
                message: "请先打开此项目。",
            })
    }

    pub(crate) fn any_opened_context(&self, project: &str) -> Result<AppState, ApiError> {
        if let Some((selected_project, conversation)) = &self.selected {
            if selected_project != project {
                return Err(ApiError::not_found());
            }
            return self.conversation(selected_project, conversation);
        }
        if let Some(state) = self
            .projects
            .read()
            .map_err(|_| ApiError::storage())?
            .get(project)
            .cloned()
        {
            return Ok(state);
        }
        if let Some(state) = self
            .conversations
            .read()
            .map_err(|_| ApiError::storage())?
            .iter()
            .find(|((pid, _), _)| pid == project)
            .map(|(_, state)| state.clone())
        {
            return Ok(state);
        }
        Err(ApiError {
            status: StatusCode::CONFLICT,
            code: "invalid_transition",
            message: "请先打开此项目。",
        })
    }

    pub(crate) fn conversation(
        &self,
        project: &str,
        conversation: &str,
    ) -> Result<AppState, ApiError> {
        self.opened_conversation(project, conversation)?
            .ok_or(ApiError {
                status: StatusCode::CONFLICT,
                code: "invalid_transition",
                message: "请先打开此对话。",
            })
    }

    pub(crate) fn opened_conversation(
        &self,
        project: &str,
        conversation: &str,
    ) -> Result<Option<AppState>, ApiError> {
        let primary = self.is_primary_conversation(project, conversation)?;
        let state = if conversation == DEFAULT_CONVERSATION || primary {
            self.projects
                .read()
                .map_err(|_| ApiError::storage())?
                .get(project)
                .cloned()
        } else {
            self.conversations
                .read()
                .map_err(|_| ApiError::storage())?
                .get(&(project.into(), conversation.into()))
                .cloned()
        };
        Ok(state)
    }

    /// Serializes conversation deletion with opens through registry and file
    /// cleanup. The operation decides when it has validated the deletion and
    /// invokes `evict` at that point; browser shutdown is awaited after this
    /// method releases the runtime lock.
    pub(crate) fn with_conversation_removal<T>(
        &self,
        project: &str,
        conversation: &str,
        operation: impl FnOnce(
            &mut dyn FnMut() -> Result<(), ApiError>,
            &mut dyn FnMut(usize),
        ) -> Result<T, ApiError>,
    ) -> Result<(Result<T, ApiError>, bool), ApiError> {
        let mut runtimes = self.runtimes.lock().map_err(|_| ApiError::storage())?;
        let mut evicted = false;
        let mut conversation_count = None;
        let result = {
            let mut evict = || {
                if !evicted {
                    self.evict_conversation_locked(project, conversation)?;
                    evicted = true;
                }
                Ok(())
            };
            let mut set_conversation_count = |count| conversation_count = Some(count);
            operation(&mut evict, &mut set_conversation_count)
        };
        if let Some(count) = conversation_count
            && let Some(runtime) = runtimes.get_mut(project)
        {
            runtime.conversations.store(count, Ordering::SeqCst);
        }
        Ok((result, evicted))
    }

    fn evict_conversation_locked(&self, project: &str, conversation: &str) -> Result<(), ApiError> {
        let primary = self.is_primary_conversation(project, conversation)?;
        let state = if conversation == DEFAULT_CONVERSATION || primary {
            self.projects
                .read()
                .map_err(|_| ApiError::storage())?
                .get(project)
                .cloned()
        } else {
            self.conversations
                .read()
                .map_err(|_| ApiError::storage())?
                .get(&(project.into(), conversation.into()))
                .cloned()
        };
        if let Some(state) = state {
            let mut owner = state.owned.lock().map_err(|_| ApiError::storage())?;
            owner.shutdown().map_err(ApiError::from)?;
            // Keep the registered owner available for retry unless every
            // native process closed and all file-backed stores detached.
            owner.detach_storage().map_err(ApiError::from)?;
            drop(owner);

            if conversation == DEFAULT_CONVERSATION || primary {
                self.projects
                    .write()
                    .map_err(|_| ApiError::storage())?
                    .remove(project);
            } else {
                self.conversations
                    .write()
                    .map_err(|_| ApiError::storage())?
                    .remove(&(project.into(), conversation.into()));
            }
            // Release the owner (and its SQLite connections) before filesystem
            // cleanup. This matters on Windows, where open handles prevent
            // removal of the conversation directory.
            drop(state);
        }
        self.open_problems
            .lock()
            .map_err(|_| ApiError::storage())?
            .remove(&(project.into(), conversation.into()));
        Ok(())
    }

    fn is_primary_conversation(&self, project: &str, conversation: &str) -> Result<bool, ApiError> {
        let state = self
            .projects
            .read()
            .map_err(|_| ApiError::storage())?
            .get(project)
            .cloned();
        let Some(state) = state else {
            return Ok(false);
        };
        let owner = state.owned.lock().map_err(|_| ApiError::storage())?;
        Ok(owner.conversation_registration.conversation_id == conversation)
    }

    pub(crate) async fn shutdown_conversation_session(&self, project: &str, conversation: &str) {
        self.browser.shutdown_session(project, conversation).await;
    }

    /// What a readiness check needs to start an assistant (`readiness`).
    pub(crate) fn launcher(&self) -> crate::readiness::Launcher {
        crate::readiness::Launcher {
            agents: self.agents.clone(),
            bridge_executable: self.bridge_executable.clone(),
            bridge_url: self.bridge_url.clone(),
            admission: self.concurrency.pool.clone(),
            checks: self.checks.clone(),
        }
    }

    pub(crate) fn scoped(&self, project: &str, conversation: &str) -> Arc<Self> {
        Arc::new(Self {
            templates: self.templates.clone(),
            registry: self.registry.clone(),
            _catalog_owner: self._catalog_owner.clone(),
            projects: self.projects.clone(),
            conversations: self.conversations.clone(),
            runtimes: self.runtimes.clone(),
            open_problems: self.open_problems.clone(),
            selected: Some((project.into(), conversation.into())),
            token: self.token.clone(),
            bridge_url: self.bridge_url.clone(),
            bridge_executable: self.bridge_executable.clone(),
            agents: self.agents.clone(),
            mcp: self.mcp.clone(),
            browser: self.browser.clone(),
            concurrency: self.concurrency.clone(),
            checks: self.checks.clone(),
            shutting_down: self.shutting_down.clone(),
            restore_tasks: self.restore_tasks.clone(),
            warmup_tasks: self.warmup_tasks.clone(),
            scheduler_wake: self.scheduler_wake.clone(),
        })
    }

    pub(crate) fn update_conversation_count(
        &self,
        project: &str,
        count: usize,
    ) -> Result<(), ApiError> {
        if let Some(runtime) = self
            .runtimes
            .lock()
            .map_err(|_| ApiError::storage())?
            .get(project)
        {
            runtime.conversations.store(count, Ordering::SeqCst);
        }
        Ok(())
    }

    /// Serialize catalog intent with the existing open gate. Filesystem work
    /// takes place after this short metadata section has released both locks.
    pub(crate) fn with_closed_project<T>(
        &self,
        project: &str,
        work: impl FnOnce(&mut ProjectRegistry) -> Result<T, ApiError>,
    ) -> Result<T, ApiError> {
        let runtimes = self.runtimes.lock().map_err(|_| ApiError::storage())?;
        if runtimes.contains_key(project) {
            return Err(ApiError {
                status: StatusCode::CONFLICT,
                code: "project_open",
                message: "请先关闭此 Project 所属的 Lab，再从其他已打开的工作区核对目录迁址。",
            });
        }
        let mut registry = self.registry.lock().map_err(|_| ApiError::storage())?;
        work(&mut registry)
    }

    pub(crate) fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::Acquire)
    }

    pub(crate) fn begin_shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
        self.scheduler_wake.notify();
    }

    fn track_restore_task(&self, handle: tokio::task::JoinHandle<()>) {
        if let Ok(mut tasks) = self.restore_tasks.lock() {
            tasks.retain(|h| !h.is_finished());
            tasks.push(handle);
        }
    }

    fn track_warmup_task(&self, handle: tokio::task::JoinHandle<()>) {
        if let Ok(mut tasks) = self.warmup_tasks.lock() {
            tasks.retain(|h| !h.is_finished());
            tasks.push(handle);
        }
    }

    pub(crate) async fn drain_restore_tasks(&self) {
        let handles = match self.restore_tasks.lock() {
            Ok(mut tasks) => std::mem::take(&mut *tasks),
            Err(_) => Vec::new(),
        };
        for handle in handles {
            let _ = handle.await;
        }
    }

    pub(crate) async fn drain_background_tasks(&self) {
        self.begin_shutdown();
        self.drain_restore_tasks().await;
        let handles = match self.warmup_tasks.lock() {
            Ok(mut tasks) => std::mem::take(&mut *tasks),
            Err(_) => Vec::new(),
        };
        for handle in handles {
            let _ = handle.await;
        }
    }

    /// Restores recorded sibling conversations of an owned Project off the
    /// startup / HTTP request path, at most once per Project lease.
    pub(crate) fn spawn_background_restore(self: &Arc<Self>, project_id: String) {
        if self.is_shutting_down() {
            return;
        }
        let should_spawn = match self.runtimes.lock() {
            Ok(mut runtimes) => match runtimes.get_mut(&project_id) {
                Some(runtime) if !runtime.restore_spawned => {
                    runtime.restore_spawned = true;
                    true
                }
                _ => false,
            },
            Err(_) => false,
        };
        if !should_spawn {
            return;
        }
        let manager = Arc::downgrade(self);
        let handle = tokio::task::spawn_blocking(move || {
            let Some(manager) = manager.upgrade() else {
                return;
            };
            if manager.is_shutting_down() {
                return;
            }
            let _ = manager.restore_project_conversations(&project_id);
        });
        self.track_restore_task(handle);
    }

    /// Starts the selected coordinator asynchronously after `POST /open`
    /// returns, bumping `feed_rev` and publishing a push notification on
    /// completion or startup failure.
    pub(crate) fn spawn_coordinator_warmup(self: &Arc<Self>, state: AppState) {
        struct WarmupReset(Arc<AtomicBool>);
        impl Drop for WarmupReset {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        if self.is_shutting_down() {
            return;
        }
        if state
            .warming_coordinator
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return;
        }
        let manager = Arc::clone(self);
        let handle = tokio::spawn(async move {
            let _reset = WarmupReset(state.warming_coordinator.clone());
            if manager.is_shutting_down() {
                return;
            }
            let Ok(permit) = state.work_slots.clone().acquire_owned().await else {
                return;
            };
            if manager.is_shutting_down() {
                drop(permit);
                return;
            }
            let owned = state.owned.clone();
            let push = state.push.clone();
            let shutting_down = manager.shutting_down.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                if shutting_down.load(Ordering::Acquire) {
                    return;
                }
                let Ok(mut owner) = owned.lock() else {
                    return;
                };
                if shutting_down.load(Ordering::Acquire) {
                    return;
                }
                let has_coordinator = owner.state().ok().is_some_and(|s| s.coordinator.is_some());
                if !has_coordinator {
                    return;
                }
                let before = owner
                    .coordinator_process()
                    .ok()
                    .and_then(|v| serde_json::to_value(v).ok());
                let outcome = owner.autostart_coordinator();
                let after = owner
                    .coordinator_process()
                    .ok()
                    .and_then(|v| serde_json::to_value(v).ok());
                if (outcome.is_err() || before != after)
                    && let Ok(rev) = owner.conversation.bump_feed_rev()
                {
                    let _ = push.publish(rev);
                }
            })
            .await;
        });
        self.track_warmup_task(handle);
    }

    /// Opens a conversation off the Tokio runtime, kicks off one-time
    /// background sibling restoration, returns the immediate snapshot, and
    /// warms up the selected coordinator asynchronously.
    pub(crate) async fn open_and_warmup(
        self: &Arc<Self>,
        project: String,
        conversation: String,
    ) -> Result<Value, ApiError> {
        let manager = Arc::clone(self);
        let project_for_open = project.clone();
        let state = tokio::task::spawn_blocking(move || {
            manager.open_conversation(&project_for_open, &conversation)
        })
        .await
        .map_err(|_| ApiError::storage())??;
        self.spawn_background_restore(project.clone());
        let snapshot = state.inspect(|owner| snapshot_value(owner)).await?;
        self.spawn_coordinator_warmup(state);
        self.scheduler_wake.notify();
        self.agents.events().publish(
            "projects",
            project.clone(),
            json!({"reason":"opened","project_id":project}),
        );
        Ok(snapshot)
    }

    pub(crate) fn open_conversation(
        &self,
        project: &str,
        conversation: &str,
    ) -> Result<AppState, ApiError> {
        // One lock orders all opens before a new owner or private DB is made.
        // A duplicate request gets the existing owner, never a second process.
        let mut runtimes = self.runtimes.lock().map_err(|_| ApiError::storage())?;
        if conversation == DEFAULT_CONVERSATION {
            let registry = self.registry.lock().map_err(|_| ApiError::storage())?;
            let registration = registry.project(project)?;
            if crate::conversations::Flags::read(&registration)?.deleted_default {
                return Err(ApiError::not_found());
            }
        }
        if let Ok(state) = self.conversation(project, conversation) {
            return Ok(state);
        }
        if self.is_shutting_down() {
            return Err(ApiError {
                status: StatusCode::CONFLICT,
                code: "service_stopping",
                message: "服务已停止接收新操作；项目保持暂停，请先完成退出核对。",
            });
        }
        let (registration, identity, count) = {
            let registry = self.registry.lock().map_err(|_| ApiError::storage())?;
            registry.ensure_project_openable(project)?;
            let registration = registry.project(project)?;
            let conversations = registry.conversations(project)?;
            let flags = crate::conversations::Flags::read(&registration)?;
            let count = crate::conversations::filter_visible_conversations(
                &registration,
                conversations,
                &flags,
            )
            .len();
            (
                registration,
                registry.conversation(project, conversation)?,
                count,
            )
        };
        let is_primary = primary_conversation_id(&registration)?.as_deref() == Some(conversation);
        if !runtimes.contains_key(project) {
            let lease = WorkspaceLease::acquire(
                &registration.workspace,
                &registration.private_state,
                ProjectId::new(project).map_err(|_| ApiError::invalid())?,
            )
            .map_err(|_| ApiError {
                status: StatusCode::CONFLICT,
                code: "invalid_transition",
                message: "无法打开项目；目录绑定或另一个宿主的占用需要核对。",
            })?;
            runtimes.insert(
                project.into(),
                ProjectRuntime {
                    lease: Arc::new(lease),
                    conversations: Arc::new(AtomicUsize::new(count)),
                    failures: stored_failures(&registration),
                    restore_spawned: false,
                },
            );
        }
        let runtime = runtimes.get(project).ok_or_else(ApiError::storage)?;
        let mut owner = ProjectController::open_conversation(
            runtime.lease.clone(),
            registration,
            identity,
            self.token.as_str().into(),
            Box::new(NativeFactory {
                bridge_executable: self.bridge_executable.clone(),
                agents: self.agents.clone(),
            }),
            self.bridge_url.clone(),
        )?;
        owner.conversation_count = runtime.conversations.clone();
        owner.recent_failures = runtime.failures.clone();
        owner.attach_project_catalog(self.registry.clone())?;
        owner.set_admission_pool(self.concurrency.pool.clone())?;
        let _ = crate::team::refresh_stale_auto_profiles(&mut owner, &self.agents);
        let state = AppState::new(owner, self.token.clone());
        self.open_problems
            .lock()
            .map_err(|_| ApiError::storage())?
            .remove(&(project.into(), conversation.into()));
        if conversation == DEFAULT_CONVERSATION || is_primary {
            self.projects
                .write()
                .map_err(|_| ApiError::storage())?
                .insert(project.into(), state.clone());
        } else {
            self.conversations
                .write()
                .map_err(|_| ApiError::storage())?
                .insert((project.into(), conversation.into()), state.clone());
        }
        Ok(state)
    }
    /// Restore recorded conversations of a Project whose workspace this
    /// service already owns. Mere entries for other Projects grant no lease
    /// or authority. Interrupted rounds remain fenced by the controller.
    fn restore_project_conversations(&self, project: &str) -> Result<(), ApiError> {
        let (registration, conversations, deleted_default) = {
            let registry = self.registry.lock().map_err(|_| ApiError::storage())?;
            registry.ensure_project_openable(project)?;
            let registration = registry.project(project)?;
            let deleted_default = crate::conversations::Flags::read(&registration)?.deleted_default;
            (
                registration,
                registry.conversations(project)?,
                deleted_default,
            )
        };
        for conversation in conversations {
            if self.is_shutting_down() {
                return Ok(());
            }
            let id = conversation.conversation_id;
            if id == DEFAULT_CONVERSATION && deleted_default {
                continue;
            }
            let root = if id == DEFAULT_CONVERSATION {
                registration.private_state.clone()
            } else {
                registration.private_state.join("conversations").join(&id)
            };
            if !root.join("collaboration.sqlite").exists() {
                continue;
            }
            if let Err(error) = self.open_conversation(project, &id) {
                if self.is_shutting_down() {
                    return Ok(());
                }
                self.open_problems
                    .lock()
                    .map_err(|_| ApiError::storage())?
                    .insert((project.into(), id), error);
            }
        }
        Ok(())
    }
    pub(crate) fn conversation_open_problem(
        &self,
        project: &str,
        conversation: &str,
    ) -> Option<ApiError> {
        self.open_problems
            .lock()
            .ok()?
            .get(&(project.into(), conversation.into()))
            .copied()
    }
    pub(crate) fn project_has_open_problem(&self, project: &str) -> bool {
        self.open_problems
            .lock()
            .ok()
            .is_some_and(|problems| problems.keys().any(|(pid, _)| pid == project))
    }
    pub(crate) fn opened(&self) -> Result<Vec<AppState>, ApiError> {
        let mut states: Vec<_> = self
            .projects
            .read()
            .map_err(|_| ApiError::storage())?
            .values()
            .cloned()
            .collect();
        states.extend(
            self.conversations
                .read()
                .map_err(|_| ApiError::storage())?
                .values()
                .cloned(),
        );
        Ok(states)
    }
    pub(crate) fn project_contexts(&self, project: &str) -> Result<Vec<AppState>, ApiError> {
        let mut states = Vec::new();
        if let Some(state) = self
            .projects
            .read()
            .map_err(|_| ApiError::storage())?
            .get(project)
        {
            states.push(state.clone());
        }
        states.extend(
            self.conversations
                .read()
                .map_err(|_| ApiError::storage())?
                .iter()
                .filter(|((id, _), _)| id == project)
                .map(|(_, state)| state.clone()),
        );
        Ok(states)
    }
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn tick(&self) {
        let projects = match self.opened() {
            Ok(projects) => projects,
            Err(_) => return,
        };
        self.tick_opened(&projects);
    }

    pub(crate) fn tick_opened(&self, projects: &[AppState]) {
        prismlab_host::reconcile_pending_startup_closures();
        self.checks.tick();
        self.mcp.sweep(prismlab_host::mcp_client::MCP_IDLE);
        self.reclaim_global_capacity(projects);
        let checks_active = !self.checks.is_closed();
        for project in projects {
            if let Ok(mut owner) = project.owned.try_lock() {
                if let Err(error) = owner.tick() {
                    Self::record_tick_problem(&mut owner, error);
                }
                if checks_active {
                    self.checks.stop_if_not_permitted(&owner);
                }
            }
        }
    }

    fn record_tick_problem(owner: &mut ProjectController, error: CollaborationError) {
        let must_pause = matches!(
            error,
            CollaborationError::Storage
                | CollaborationError::CorruptStore
                | CollaborationError::StartupClosureUnconfirmed(_)
        );
        if must_pause {
            let _ = owner.record_problem(&error.to_string());
        } else if error != CollaborationError::Busy {
            // State races and individual channel failures stay local.
            // Busy is retried silently on the next tick; stable IDs
            // coalesce other nonfatal errors into one diagnostic.
            let diagnostic = ChatMessage {
                id: format!("background-tick-{}", error.code()),
                sequence: 0,
                author: MessageAuthor::Lab,
                instance_id: None,
                task_id: None,
                run_id: None,
                kind: MessageKind::Status,
                text: format!("后台协作尝试失败（错误码：{}）：{}", error.code(), error),
                delivery: MessageDelivery::Failed,
                turn_id: None,
                recipient: None,
                source_outbox: None,
                target_run: None,
            };
            if let Err(persist_error) = owner.conversation.append(diagnostic)
                && matches!(
                    persist_error,
                    CollaborationError::Storage
                        | CollaborationError::CorruptStore
                        | CollaborationError::StartupClosureUnconfirmed(_)
                )
            {
                let _ = owner.record_problem(&format!(
                    "无法保存后台协作错误状态（错误码：{}）：{}",
                    persist_error.code(),
                    persist_error
                ));
            }
        }
    }

    fn reclaim_global_capacity(&self, projects: &[AppState]) {
        let Ok(usage) = self.concurrency.pool.snapshot() else {
            return;
        };
        if usage
            .limits
            .max_live_processes
            .is_none_or(|limit| usage.live_processes < limit as usize)
        {
            return;
        }
        let mut waiting = false;
        let mut oldest: Option<(AppState, IdleProcessCandidate)> = None;
        for state in projects {
            let Ok(owner) = state.owned.try_lock() else {
                continue;
            };
            waiting |= matches!(
                owner.coordinator_queue_reason(),
                Ok(Some("global_process_limit"))
            ) || owner.queue_reasons().is_ok_and(|reasons| {
                reasons
                    .values()
                    .any(|reason| *reason == "global_process_limit")
            });
            if let Ok(candidates) = owner.idle_process_candidates() {
                for candidate in candidates {
                    if oldest
                        .as_ref()
                        .is_none_or(|(_, previous)| candidate.idle_for_ms > previous.idle_for_ms)
                    {
                        oldest = Some((state.clone(), candidate));
                    }
                }
            }
        }
        if waiting
            && let Some((state, candidate)) = oldest
            && let Ok(mut owner) = state.owned.try_lock()
            && let Err(error) = owner.park_idle_process(&candidate.session_id)
        {
            Self::record_tick_problem(&mut owner, error);
        }
    }
    #[cfg(test)]
    pub fn shutdown(&self) -> Result<(), ApiError> {
        let projects = self.opened()?;
        let mut problem = None;
        for project in projects {
            match project.owned.lock() {
                Ok(mut owner) => {
                    if let Err(error) = owner.shutdown() {
                        let _ = owner.record_problem(&error.to_string());
                        problem.get_or_insert(ApiError::from(error));
                    }
                }
                Err(_) => {
                    problem.get_or_insert(ApiError::storage());
                }
            }
        }
        problem.map_or(Ok(()), Err)
    }
}

pub(crate) fn bridge_executable() -> Result<PathBuf, ApiError> {
    let path = std::env::current_exe().map_err(|_| ApiError::storage())?;
    Ok(path.with_file_name(if cfg!(windows) {
        "prismlab-bridge.exe"
    } else {
        "prismlab-bridge"
    }))
}

pub(crate) fn routes(projects: Arc<Projects>) -> Router {
    Router::new()
        .merge(crate::conversations::routes())
        .merge(crate::publications::routes())
        .merge(crate::project_knowledge::routes())
        .merge(crate::experiment_ledger::routes())
        .merge(crate::independent_review::routes())
        .merge(crate::material_comments::routes())
        .merge(crate::team_overview::routes())
        .merge(crate::models::routes())
        .merge(crate::login_terminal::routes())
        .merge(crate::execution_policy::project_routes())
        .merge(crate::customization::catalog_routes())
        .merge(crate::materials::routes())
        .merge(crate::workspace_files::routes())
        .merge(crate::workspace_index::routes())
        .merge(crate::diagrams::routes())
        .merge(crate::editor::routes())
        .merge(crate::git_write::routes())
        .merge(crate::context_audit::routes())
        .merge(crate::research_api::routes())
        .merge(crate::search::routes())
        .merge(crate::diagnostics::routes())
        .merge(crate::concurrency::routes())
        .merge(crate::drafts::routes())
        .merge(crate::attachments::routes())
        .merge(crate::team::routes())
        .merge(crate::feed::routes())
        .merge(crate::run_changes::routes())
        .merge(crate::process_resources::routes())
        .merge(crate::background_work::routes())
        .merge(crate::native_quota::routes())
        .merge(crate::scheduled_checks::routes())
        .merge(crate::storage_locations::routes())
        .merge(crate::project_relocation::routes())
        .merge(crate::usage_pricing::routes())
        .route("/api/v1/projects", get(list).post(register))
        .route("/api/v1/projects/scratch", post(open_scratch))
        .route("/api/v1/projects/create", post(create_directory))
        .route(
            "/api/v1/projects/create/{command}/reconcile",
            post(reconcile_directory),
        )
        .route("/api/v1/projects/{project}", get(snapshot))
        .route("/api/v1/projects/{project}/open", post(open))
        .route("/api/v1/agent-runtimes", get(agent_runtimes))
        .route(
            "/api/v1/agent-runtimes/login-status",
            post(agent_runtime_login),
        )
        .route(
            "/api/v1/agent-runtimes/{runtime}/executable-path",
            post(agent_runtime_executable_path).delete(agent_runtime_clear_executable_path),
        )
        .route(
            "/api/v1/agent-runtimes/{runtime}/version",
            post(agent_runtime_version_probe),
        )
        .route("/api/v1/projects/{project}/instances", get(instances))
        .route(
            "/api/v1/projects/{project}/instances/{instance}",
            put(instance),
        )
        .route(
            "/api/v1/projects/{project}/instances/{instance}/profile",
            get(profile).put(save_profile),
        )
        .route(
            "/api/v1/projects/{project}/instances/{instance}/launch",
            get(launch).put(save_launch),
        )
        .route(
            "/api/v1/projects/{project}/instances/{instance}/restart",
            post(restart),
        )
        .route(
            "/api/v1/projects/{project}/instances/{instance}/profile/preview",
            post(preview_profile),
        )
        .route("/api/v1/projects/{project}/coordinator", post(coordinator))
        .route(
            "/api/v1/projects/{project}/coordinator/preview",
            post(coordinator_preview),
        )
        .route("/api/v1/projects/{project}/authorize", post(authorize))
        .route(
            "/api/v1/projects/{project}/messages",
            get(messages).post(send),
        )
        .route(
            "/api/v1/projects/{project}/messages/{message}/next",
            post(queue_current_message_next),
        )
        .route("/api/v1/projects/{project}/control", post(control))
        .route(
            "/api/v1/projects/{project}/coordinator-wakeup",
            post(coordinator_wakeup),
        )
        .route("/api/v1/projects/{project}/recovery", post(recover))
        .route(
            "/api/v1/projects/{project}/turns/{turn}/redeliver",
            post(redeliver),
        )
        .route(
            "/api/v1/projects/{project}/session-recovery",
            post(recover_session),
        )
        .route("/api/v1/projects/{project}/tasks", get(workers))
        .route(
            "/api/v1/projects/{project}/tasks/{task}/messages",
            get(task_messages).post(send_worker),
        )
        .route(
            "/api/v1/projects/{project}/questions/{question}/answer",
            post(answer),
        )
        .route(
            "/api/v1/projects/{project}/approvals/{approval}",
            post(approve),
        )
        .route(
            "/api/v1/projects/{project}/side-questions",
            post(side_question),
        )
        .route("/api/v1/projects/{project}/task-records", any(task_records))
        .route(
            "/api/v1/projects/{project}/task-records/{*tail}",
            any(task_records),
        )
        .route("/api/v1/projects/{project}/sessions", any(project_sessions))
        .route("/api/bridge/v1", post(bridge))
        .layer(DefaultBodyLimit::max(128 * 1024))
        .layer(middleware::from_fn(json_rejections))
        .layer(middleware::from_fn_with_state(
            projects.clone(),
            publish_mutation,
        ))
        .with_state(projects)
}

async fn publish_mutation(
    State(manager): State<Arc<Projects>>,
    request: Request,
    next: Next,
) -> Response {
    let mutation = !matches!(
        *request.method(),
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
    );
    let path = request.uri().path().to_owned();
    let response = next.run(request).await;
    if mutation {
        manager.scheduler_wake.notify();
    }
    if mutation && response.status().is_success() {
        let parts = path.trim_matches('/').split('/').collect::<Vec<_>>();
        if parts.get(2) == Some(&"projects") {
            let project = parts
                .get(3)
                .filter(|id| !matches!(**id, "scratch" | "create"))
                .copied()
                .map(str::to_owned);
            let conversation = if parts.get(4) == Some(&"conversations") {
                parts.get(5).copied().map(str::to_owned)
            } else {
                None
            };
            let mut event = json!({"reason":"changed"});
            if let Some(project) = &project {
                event["project_id"] = json!(project);
            }
            if let Some(conversation) = &conversation {
                event["conversation_id"] = json!(conversation);
            }
            manager.agents.events().publish(
                "projects",
                format!("{project:?}/{conversation:?}"),
                event,
            );
            let manager_for_read = Arc::downgrade(&manager);
            tokio::spawn(async move {
                let _ = tokio::task::spawn_blocking(move || {
                    let Some(manager_for_read) = manager_for_read.upgrade() else {
                        return;
                    };
                    if manager_for_read.is_shutting_down() {
                        return;
                    }
                    let Some(project) = project else { return; };
                    let state = match conversation {
                        Some(conversation) => manager_for_read.conversation(&project, &conversation),
                        None => manager_for_read.project(&project),
                    };
                    let Ok(state) = state else { return; };
                    let Ok(owner) = state.owned.try_lock() else { return; };
                    let Ok(state) = owner.state_shared() else { return; };
                    let Ok(rev) = owner.conversation.feed_rev() else { return; };
                    let conversation = owner.conversation_registration.conversation_id.clone();
                    let version = state.version;
                    let app_gen = owner.application_write_generation();
                    drop(owner);
                    let scope = format!("{project}/{conversation}");
                    let bus = manager_for_read.agents.events();
                    bus.publish("feed", scope.clone(), json!({"project_id":project,"conversation_id":conversation,"rev":rev.to_string()}));
                    bus.publish("conversation", scope, json!({"project_id":project,"conversation_id":conversation,"state_version":version,"app_gen":app_gen,"feed_rev":rev.to_string()}));
                }).await;
            });
        }
    }
    response
}

async fn json_rejections(request: Request, next: Next) -> Response {
    let response = next.run(request).await;
    if matches!(response.status().as_u16(), 400 | 405 | 413 | 415 | 422)
        && !response
            .headers()
            .get("content-type")
            .is_some_and(|value| value.as_bytes().starts_with(b"application/json"))
    {
        return ApiError::invalid().into_response();
    }
    response
}

pub(crate) fn project_value(
    registration: &ProjectRegistration,
    owner: Option<&ProjectController>,
) -> Result<Value, ApiError> {
    let status = if let Some(owner) = owner {
        if owner.state_shared()?.control == LabControl::Paused {
            "paused"
        } else if owner.active() {
            "running"
        } else if !owner.conversation.active_turns()?.is_empty() {
            "needs_attention"
        } else {
            "idle"
        }
    } else {
        "closed"
    };
    let conversation_count = if let Some(owner) = owner {
        owner.conversation_count.load(Ordering::SeqCst)
    } else {
        let flags = crate::conversations::Flags::read(registration)?;
        crate::conversations::filter_visible_conversations(
            registration,
            vec![ConversationRegistration::default_for(registration)],
            &flags,
        )
        .len()
    };
    let (coordinator_runtime, coordinator_label) = if let Some(owner) = owner {
        let state = owner.state_shared()?;
        match state
            .coordinator
            .as_ref()
            .and_then(|coord| state.instances.get(&coord.instance_id))
        {
            Some(instance) => (
                Some(instance.runtime.as_str().to_owned()),
                Some(instance.label.clone()),
            ),
            None => (None, None),
        }
    } else {
        (None, None)
    };
    let default_conversation_id =
        primary_conversation_id(registration)?.unwrap_or_else(|| DEFAULT_CONVERSATION.into());
    let mut result = json!({"project_id":registration.project_id,"name":registration.name,"workspace":registration.workspace,"is_scratch":is_scratch_project(registration),"open":owner.is_some(),"status":status,"default_conversation_id":default_conversation_id,"conversation_count":conversation_count});
    if let Some(runtime) = coordinator_runtime {
        result["coordinator_runtime"] = json!(runtime);
    }
    if let Some(label) = coordinator_label {
        result["coordinator_label"] = json!(label);
    }
    Ok(result)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PrimaryConversation {
    conversation_id: String,
}

fn primary_conversation_path(registration: &ProjectRegistration) -> PathBuf {
    registration.private_state.join("primary-conversation.json")
}

fn primary_conversation_id(registration: &ProjectRegistration) -> Result<Option<String>, ApiError> {
    let path = primary_conversation_path(registration);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(ApiError::storage()),
    };
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || !crate::server::single_link(&path)
    {
        return Err(ApiError::storage());
    }
    let saved: PrimaryConversation =
        serde_json::from_slice(&fs::read(path).map_err(|_| ApiError::storage())?)
            .map_err(|_| ApiError::storage())?;
    crate::dto::identity(&saved.conversation_id)?;
    Ok(Some(saved.conversation_id))
}

fn write_primary_conversation(
    registration: &ProjectRegistration,
    conversation_id: &str,
) -> Result<(), ApiError> {
    if let Some(existing) = primary_conversation_id(registration)? {
        return if existing == conversation_id {
            Ok(())
        } else {
            Err(ApiError::storage())
        };
    }
    let path = primary_conversation_path(registration);
    let partial = path.with_extension("json.partial");
    let bytes = serde_json::to_vec(&PrimaryConversation {
        conversation_id: conversation_id.into(),
    })
    .map_err(|_| ApiError::storage())?;
    fs::write(&partial, bytes).map_err(|_| ApiError::storage())?;
    fs::rename(&partial, &path).map_err(|_| ApiError::storage())
}

fn hide_empty_legacy_default(registration: &ProjectRegistration) -> Result<(), ApiError> {
    if crate::conversations::Flags::read(registration)?.deleted_default {
        return Ok(());
    }
    let path = registration.private_state.join("conversation-flags.json");
    let mut flags = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes).map_err(|_| ApiError::storage())?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(_) => return Err(ApiError::storage()),
    };
    let object = flags.as_object_mut().ok_or_else(ApiError::storage)?;
    object.insert("deleted_default".into(), json!(true));
    let partial = path.with_extension("json.partial");
    let bytes = serde_json::to_vec_pretty(&flags).map_err(|_| ApiError::storage())?;
    fs::write(&partial, bytes).map_err(|_| ApiError::storage())?;
    fs::rename(&partial, &path).map_err(|_| ApiError::storage())
}

fn has_legacy_default_state(registration: &ProjectRegistration) -> bool {
    ["lab.sqlite", "collaboration.sqlite", "ui-drafts.sqlite"]
        .iter()
        .any(|name| registration.private_state.join(name).exists())
}

/// New projects use a registry-issued ID for their first conversation. Projects
/// with any root default state keep that conversation and its files in place.
fn ensure_real_first_conversation(
    registry: &mut ProjectRegistry,
    registration: &ProjectRegistration,
) -> Result<Option<String>, ApiError> {
    if is_scratch_project(registration) {
        return Ok(None);
    }
    if let Some(id) = primary_conversation_id(registration)? {
        registry.conversation(&registration.project_id, &id)?;
        hide_empty_legacy_default(registration)?;
        return Ok(Some(id));
    }
    if has_legacy_default_state(registration) {
        return Ok(None);
    }
    let conversations = registry.conversations(&registration.project_id)?;
    if conversations
        .iter()
        .any(|item| item.conversation_id == DEFAULT_CONVERSATION && item.name != "主要对话")
    {
        return Ok(None);
    }
    let mut peers = conversations
        .into_iter()
        .filter(|item| item.conversation_id != DEFAULT_CONVERSATION);
    let primary = if let Some(existing) = peers.next() {
        if peers.next().is_some() {
            return Ok(None);
        }
        existing
    } else {
        registry.create_conversation(
            &registration.project_id,
            &format!("primary-{}", registration.project_id),
            "主要对话",
        )?
    };
    write_primary_conversation(registration, &primary.conversation_id)?;
    hide_empty_legacy_default(registration)?;
    Ok(Some(primary.conversation_id))
}

pub(crate) fn is_scratch_project(registration: &ProjectRegistration) -> bool {
    let Some(private_root) = registration.private_state.parent() else {
        return false;
    };
    let data_root = if private_root
        .file_name()
        .is_some_and(|name| name == "project-registry")
    {
        let Some(data_root) = private_root.parent() else {
            return false;
        };
        data_root
    } else {
        private_root
    };
    let Ok(data_root) = fs::canonicalize(data_root) else {
        return false;
    };
    registration.workspace == data_root.join("scratch-workspace")
}

fn scratch_workspace(manager: &Projects) -> Result<PathBuf, ApiError> {
    let data_root = {
        let registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
        registry
            .private_root()
            .parent()
            .ok_or_else(ApiError::storage)?
            .to_path_buf()
    };
    let data_root = fs::canonicalize(data_root).map_err(|_| ApiError::storage())?;
    let workspace = data_root.join("scratch-workspace");
    fs::create_dir_all(&workspace).map_err(|_| ApiError::storage())?;
    let metadata = fs::symlink_metadata(&workspace).map_err(|_| ApiError::storage())?;
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(ApiError::storage());
    }
    let canonical = fs::canonicalize(&workspace).map_err(|_| ApiError::storage())?;
    if canonical != workspace {
        return Err(ApiError::storage());
    }
    Ok(canonical)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenScratch {
    command_id: String,
    #[serde(default)]
    create_conversation: bool,
    #[serde(default)]
    name: Option<String>,
}

async fn open_scratch(
    State(manager): State<Arc<Projects>>,
    Json(body): Json<OpenScratch>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&body.command_id)?;
    let workspace = scratch_workspace(&manager)?;
    let registry = manager.registry.clone();
    let command = body.command_id.clone();
    let registration = tokio::task::spawn_blocking(move || {
        registry
            .lock()
            .map_err(|_| ApiError::storage())?
            .register(&command, &workspace, "独立对话")
            .map_err(ApiError::from)
    })
    .await
    .map_err(|_| ApiError::storage())??;

    let project_id = registration.project_id.clone();
    let should_create_conversation = if body.create_conversation {
        true
    } else if is_scratch_project(&registration) {
        let registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
        let conversations = registry
            .conversations(&project_id)
            .map_err(ApiError::from)?;
        let flags = crate::conversations::Flags::read(&registration)?;
        crate::conversations::filter_visible_conversations(&registration, conversations, &flags)
            .is_empty()
    } else {
        false
    };
    let (conversation, active_conversation_id) = if should_create_conversation {
        let registry = manager.registry.clone();
        let command = body.command_id.clone();
        let requested_name = body.name.unwrap_or_else(|| "新对话".into());
        let project_for_conversation = project_id.clone();
        let registration_for_count = registration.clone();
        let (conversation, count) = tokio::task::spawn_blocking(move || {
            let mut registry = registry.lock().map_err(|_| ApiError::storage())?;
            let existing = registry
                .conversations(&project_for_conversation)
                .map_err(ApiError::from)?;
            let conversation = crate::conversations::create_conversation_with_placeholder(
                &mut registry,
                &project_for_conversation,
                &command,
                &requested_name,
                &existing,
            )
            .map_err(ApiError::from)?;
            let conversations = registry
                .conversations(&project_for_conversation)
                .map_err(ApiError::from)?;
            let count = crate::conversations::filter_visible_conversations(
                &registration_for_count,
                conversations,
                &crate::conversations::Flags::read(&registration_for_count)?,
            )
            .len();
            Ok::<_, ApiError>((conversation, count))
        })
        .await
        .map_err(|_| ApiError::storage())??;
        manager.update_conversation_count(&project_id, count)?;
        let conversation_id = conversation.conversation_id.clone();
        manager
            .open_and_warmup(project_id.clone(), conversation_id.clone())
            .await?;
        let opened = manager.conversation(&project_id, &conversation.conversation_id)?;
        let (value, updated_at_ms) = opened
            .inspect(|owner| {
                Ok((
                    project_value(&owner.registration, Some(owner))?,
                    crate::conversations::conversation_updated_at_ms(owner),
                ))
            })
            .await?;
        (
            Some(crate::conversations::summary(
                &registration,
                &conversation,
                value,
                updated_at_ms,
            )),
            conversation_id,
        )
    } else {
        let conversation_id = {
            let registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
            let conversations = registry
                .conversations(&project_id)
                .map_err(ApiError::from)?;
            crate::conversations::preferred_open_conversation(
                &registration,
                conversations,
                &crate::conversations::Flags::read(&registration)?,
            )?
        };
        manager
            .open_and_warmup(project_id.clone(), conversation_id.clone())
            .await?;
        (None, conversation_id)
    };

    let project = manager
        .conversation(&project_id, &active_conversation_id)?
        .inspect(|owner| project_value(&owner.registration, Some(owner)))
        .await?;
    Ok(Json(
        json!({"project": project, "conversation": conversation}),
    ))
}

pub(crate) fn pending_approval(approval: &Approval) -> bool {
    prismlab_collaboration::approval_requires_user(approval)
}

fn registered_coordinator_session(
    owner: &ProjectController,
    instance_id: &str,
    session_id: &str,
) -> Option<(String, Option<String>)> {
    let state = owner.state().ok()?;
    let instance = state.instances.get(instance_id)?;
    let record = owner.application.session(session_id).ok()?;
    if record.session_id.as_str() != session_id
        || record.intent.project.as_str() != owner.registration.project_id.as_str()
        || record.intent.instance.as_str() != instance_id
        || record.intent.runtime.as_str() != instance.runtime.as_str()
    {
        return None;
    }
    let native_session_id = record.native_session_id?;
    prismlab_domain::NativeSessionId::new(native_session_id.clone()).ok()?;
    let command = resume_command(&record.intent.runtime, &native_session_id);
    Some((native_session_id, command))
}

fn resume_command(runtime: &str, native_session_id: &str) -> Option<String> {
    let prefix = match runtime {
        "claude" => "claude --resume",
        "codex" => "codex resume",
        "opencode" => "opencode -s",
        "gemini" => "gemini --resume",
        "pi" => "pi --session",
        "kimi" => "kimi --session",
        _ => return None,
    };
    Some(format!("{prefix} {}", shell_argument(native_session_id)))
}

fn shell_argument(value: &str) -> String {
    if value
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || "-_.:/".contains(character))
    {
        return value.into();
    }
    #[cfg(windows)]
    {
        format!("'{}'", value.replace('\'', "''"))
    }
    #[cfg(not(windows))]
    {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

fn add_session_metadata(value: &mut Value, metadata: Option<(String, Option<String>)>) {
    if let Some(object) = value.as_object_mut() {
        let (native_session_id, resume_command) =
            metadata.map_or((None, None), |(native, command)| (Some(native), command));
        object.insert("native_session_id".into(), json!(native_session_id));
        object.insert("resume_command".into(), json!(resume_command));
    }
}

pub(crate) fn snapshot_value(owner: &ProjectController) -> Result<Value, ApiError> {
    let state = owner.state_shared()?;
    let reported_budget = owner.conversation.reported_budget()?;
    let reason = owner.coordinator_lock_reason()?;
    // Keeping the coordinator and mode, only unfinished input locks the roster.
    let roster_reason = owner.roster_lock_reason()?;
    let mut value = project_value(&owner.registration, Some(owner))?;
    let mut coordinator =
        serde_json::to_value(&state.coordinator).map_err(|_| ApiError::storage())?;
    if let Some(selected) = state.coordinator.as_ref() {
        let metadata = selected.session_id.as_deref().and_then(|session| {
            registered_coordinator_session(owner, &selected.instance_id, session)
        });
        add_session_metadata(&mut coordinator, metadata);
    }
    let mut actions = vec!["authorize"];
    let recovery = owner.recovery()?;
    if recovery.as_ref().is_some_and(|recovery| recovery.available)
        && state.authorization.native_config
        && state.authorization.model_calls
        && !state.authorization.turns_exhausted()
        && !reported_budget.blocked()
    {
        actions.push("recover");
    }
    if reason.is_none() {
        actions.push("select_coordinator");
    }
    if roster_reason.is_none() {
        actions.push("edit_executors");
    }
    if state.coordinator.is_some()
        && state.authorization.native_config
        && state.authorization.model_calls
    {
        actions.push("send");
    }
    if state.control == LabControl::Paused {
        actions.push("resume");
    } else {
        actions.push("pause");
    }
    if owner.can_stop() {
        actions.push("stop");
    }
    let questions = owner
        .pending_questions()?
        .iter()
        .map(question_value)
        .collect::<Vec<_>>();
    let approvals=state.approvals.values().filter(|approval|pending_approval(approval)).map(|approval| {
        let configuration=owner.approval_configuration(approval)?;
        let allow=configuration.plan_blocker.is_none() && configuration.execution_preview.as_ref().is_none_or(|preview|preview.available) && configuration.dispatch_preview.as_ref().is_none_or(|preview|preview.status=="selected" && preview.blockers.is_empty()) && approval.payload["response_delivery"]!="reconcile" && (matches!(approval.kind.as_str(),"dispatch"|"revision") || approval.payload["allow_available"]==true) && !(matches!(approval.kind.as_str(),"dispatch"|"revision"|"task_mutation"|"plan") && approval.decision==Some(false));
        let summary=if approval.payload["response_delivery"]=="reconcile" {format!("{}\n权限答复投递结果待核对；请先停止并核对原进程。",approval.summary)}else if let Some(error)=approval.payload["last_error"].as_str(){format!("{}\n尚未完成：{error}",approval.summary)}else{approval.summary.clone()};
        let mut value=json!({"id":approval.id,"task_id":approval.task_id,"instance_id":approval.instance_id,"kind":approval.kind,"summary":summary,"allow_available":allow,"recorded_decision":approval.decision.map(|allow|if allow {"allow"} else {"deny"}),"deny_reason":approval.payload["deny_reason"].as_str(),"deny_reason_command":approval.payload["deny_reason_command"].as_str()});
        if approval.payload["high_risk"] == true {
            value["high_risk"] = json!(true);
        }
        if let Some(warnings) = approval.payload["risk_warnings"]
            .as_array()
            .filter(|warnings| !warnings.is_empty())
        {
            value["risk_warnings"] = json!(warnings);
        }
        value.as_object_mut().ok_or_else(ApiError::storage)?.extend(serde_json::to_value(configuration).map_err(|_|ApiError::storage())?.as_object().ok_or_else(ApiError::storage)?.clone());
        // Advisory scope facts found when the task was dispatched; they never
        // change whether the request can be approved.
        if let Some(guard)=owner.approval_dispatch_guard(approval)? {
            if !guard.overlaps.is_empty() { value["dispatch_overlaps"]=json!(guard.overlaps); }
            if !guard.scope_paths.is_empty() { value["dispatch_scope_paths"]=json!(guard.scope_paths); }
        }
        if let Some((domains, preapproval)) = owner.approval_fine_domains(approval)? {
            value["fine_domains"] = json!(domains);
            value["fine_preapproval"] = json!(preapproval);
        }
        Ok::<_,ApiError>(value)
    }).collect::<Result<Vec<_>,_>>()?;
    let coordinator_context = owner.coordinator_compaction_support();
    let side_question = owner.side_question_availability();
    let mut side_question_history = state.side_questions.values().collect::<Vec<_>>();
    side_question_history.sort_by_key(|exchange| {
        (
            std::cmp::Reverse(exchange.asked_at_ms),
            std::cmp::Reverse(exchange.id.as_str()),
        )
    });
    let side_questions = side_question_history
        .into_iter()
        .map(|exchange| {
            json!({
                "id":exchange.id,
                "command_id":exchange.command_id,
                "question":exchange.question,
                "answer":exchange.answer,
                "status":exchange.status,
                "error":exchange.error,
                "asked_at_ms":exchange.asked_at_ms,
                "answered_at_ms":exchange.answered_at_ms
            })
        })
        .collect::<Vec<_>>();
    let fields = json!({
        "conversation_id":owner.conversation_registration.conversation_id,
        "conversation_name":owner.conversation_registration.name,
        "version":state.version.to_string(),"coordinator":coordinator,
        // No selection: the team follows the assistants that can run (`/team`).
        "team_automatic":state.executor_ids.is_empty(),
        "executor_ids":state.executor_ids,"mode":state.mode,"coordinator_wakeup_mode":state.coordinator_wakeup_mode,
        "pending_coordinator_wakeup":owner.pending_coordinator_wakeup()?,
        "authorization":state.authorization,"reported_budget":reported_budget,
        "require_dispatch_rule":state.require_dispatch_rule,
        "available_actions":actions,"coordinator_lock_reason":reason,"roster_lock_reason":roster_reason,
        "pending_questions":questions,"pending_approvals":approvals,
        "coordinator_context":{
            "compaction":coordinator_context.supported,
            "compaction_reason":coordinator_context.reason
        },
        "coordinator_commands":owner.coordinator_native_commands(),
        "side_question":side_question,
        "side_questions":side_questions,
        "open_material_comments":owner.open_material_comment_count()?,
        "summary_reports":owner.summary_reports()?
        ,"handoffs":state.handoffs,"handoff_pending":state.pending_handoff.is_some(),
        "handoff_recovery":state.pending_handoff.as_ref().map(|pending|{
            let p=&pending.confirmation.expected_preview;
            json!({"command_id":pending.command_id,"expected_version":p.version,"instance_id":p.to.as_ref().map(|i|&i.instance_id),"executor_ids":p.executor_ids,"mode":p.mode,"handoff":pending.confirmation})
        })
    });
    value
        .as_object_mut()
        .ok_or_else(ApiError::storage)?
        .extend(fields.as_object().ok_or_else(ApiError::storage)?.clone());
    value["recovery"] = serde_json::to_value(recovery).map_err(|_| ApiError::storage())?;
    value["recovery_items"] =
        serde_json::to_value(owner.recovery_items()?).map_err(|_| ApiError::storage())?;
    value["stoppable_scopes"] =
        serde_json::to_value(owner.stoppable_scopes()).map_err(|_| ApiError::storage())?;
    value["question_history"] = serde_json::to_value(
        state
            .questions
            .values()
            .map(question_value)
            .collect::<Vec<_>>(),
    )
    .map_err(|_| ApiError::storage())?;
    let process = owner.coordinator_process()?;
    let mut process_value = serde_json::to_value(&process).map_err(|_| ApiError::storage())?;
    if process.is_some()
        && let Some(selected) = state.coordinator.as_ref()
    {
        let metadata = selected.session_id.as_deref().and_then(|session| {
            registered_coordinator_session(owner, &selected.instance_id, session)
        });
        add_session_metadata(&mut process_value, metadata);
    }
    value["coordinator_process"] = process_value;
    value["current_turn_target"] = json!(owner.current_turn_target(None, None)?);
    value["coordinator_queue_reason"] = json!(owner.coordinator_queue_reason()?);
    value["coordinator_native_retry"] = json!(owner.coordinator_native_retry());
    value["coordinator_retry"] = json!(owner.coordinator_retry_view()?);
    value["instance_restarts"] =
        serde_json::to_value(owner.instance_restarts()?).map_err(|_| ApiError::storage())?;
    value["write_scope_warnings"] = serde_json::to_value(owner.active_write_scope_warnings()?)
        .map_err(|_| ApiError::storage())?;
    Ok(value)
}

fn question_value(question: &prismlab_collaboration::Question) -> Value {
    json!({"id":question.id,"task_id":question.task_id,"run_id":question.run_id,
        "instance_id":question.instance_id,"revision":question.revision,"dependent_work":question.dependent_work,
        "question":question.question,"options":question.options,"allow_custom":question.allow_custom,"answer":question.answer,"answered_by":question.answered_by,
        "answers":question.answers,"closed_reason":question.closed_reason,
        "native":question.native.as_ref().map(|native| json!({"input":native.input,
            "response_delivery":native.response_delivery,"cancelled":native.cancelled}))})
}

pub(crate) fn instance_value(
    owner: &ProjectController,
    agents: &AgentDirectory,
    instance: &AgentInstance,
) -> Result<Value, ApiError> {
    let availability = owner.availability(instance);
    Ok(instance_read_value(
        agents,
        instance,
        owner.can_coordinate(instance),
        availability,
        crate::models::configured_model_for_instance(owner, agents, instance),
        owner.instance_instructions(&instance.instance_id)?,
    ))
}

fn instance_read_value(
    agents: &AgentDirectory,
    instance: &AgentInstance,
    can_coordinate: bool,
    availability: Availability,
    configured_model: Option<String>,
    instructions: Option<String>,
) -> Value {
    // A runtime without Lab tools only executes (RUNTIMES DESIGN §7).
    let roles = if can_coordinate {
        vec!["coordinator", "executor"]
    } else {
        vec!["executor"]
    };
    json!({"instance_id":instance.instance_id,"version":instance.version.to_string(),"label":instance.label,"runtime":instance.runtime,"runtime_label":agents.display_name(&instance.runtime),"model":instance.model,"configured_model":configured_model,"reasoning_effort":instance.reasoning_effort,"service_tier":instance.service_tier,"fast_mode":instance.fast_mode,"ultracode":instance.ultracode,"roles":roles,"availability":availability.availability,"detail":availability.detail,"instructions":instructions})
}

pub(crate) fn message_value(message: ChatMessage) -> Value {
    let display_text = display_message(&message);
    json!({"id":message.id,"sequence":message.sequence.to_string(),"author":message.author,"instance_id":message.instance_id,"task_id":message.task_id,"run_id":message.run_id,"target_run":message.target_run,"kind":message.kind,"text":message.text,"display_text":display_text,"delivery":message.delivery,"delivery_applicable":message.recipient.is_some(),"recipient":message.recipient,"turn_id":message.turn_id})
}

pub(crate) fn message_delivery_value(
    value: &mut Value,
    view: &prismlab_collaboration::MessageDeliveryView,
    revision: u64,
) {
    value["effective_pending"] = json!(view.effective_pending);
    value["retirement"] = json!(view.retirement);
    value["delivery_view_rev"] = json!(revision.to_string());
    if let Some(current) = &view.current_turn {
        value["current_delivery"] = json!(current);
    }
}

pub(crate) fn message_value_with_references(
    store: &ConversationStore,
    message: ChatMessage,
) -> Result<Value, CollaborationError> {
    let references = store.message_references(&message.id)?;
    let comment = prismlab_collaboration::saved_material_comment_notice(store, &message)?;
    let mut value = message_value(message);
    if let Some(comment) = comment {
        let action = match comment.action.as_str() {
            "comment" => "新增评论",
            "reply" => "答复评论",
            "suggest_resolve" => "建议解决",
            "resolve" => "已解决讨论",
            "reopen" => "重新打开讨论",
            _ => return Err(CollaborationError::CorruptStore),
        };
        let mut lines = vec![format!(
            "材料讨论 · {} v{} · {action}",
            comment.source.title, comment.source.material.version
        )];
        lines.push(comment.location_label);
        if let Some(excerpt) = comment.excerpt {
            lines.push(format!("原文：{excerpt}"));
        }
        lines.push(comment.text);
        value["display_text"] = json!(lines.join("\n"));
    }
    if !references.evidence_refs.is_empty() {
        value["evidence_refs"] = json!(references.evidence_refs);
    }
    if !references.resource_refs.is_empty() {
        value["resource_refs"] = json!(references.resource_refs);
    }
    if !references.member_refs.is_empty() {
        value["member_refs"] = json!(references.member_refs);
    }
    if !references.file_refs.is_empty() {
        value["file_refs"] = json!(references.file_refs);
    }
    Ok(value)
}

/// One read-only projection for browser rendering. It never changes stored text,
/// native prompts or authorization, and does not interpret ordinary agent text.
fn display_message(message: &ChatMessage) -> Option<String> {
    if let Some(text) = crate::dto::recovery_display_text(message) {
        return Some(text.into());
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Assignment {
        task: String,
        run: String,
        revision: u32,
        requirements: prismlab_application::Requirements,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct QuestionOptionText {
        #[serde(rename = "label")]
        _label: String,
        #[serde(default, rename = "description")]
        _description: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct QuestionText {
        question_id: String,
        question: String,
        #[serde(default, rename = "options")]
        _options: Vec<QuestionOptionText>,
        #[serde(default, rename = "allow_custom")]
        _allow_custom: Option<bool>,
        #[serde(default, rename = "dependent_work")]
        _dependent_work: Option<String>,
        // The native dialog's structured choices travel to the coordinator;
        // the display keeps the original readable question title.
        #[serde(default, rename = "input")]
        _input: Option<prismlab_host::ChannelQuestionInput>,
        #[serde(default, rename = "answer_format")]
        _answer_format: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct SubmissionText {
        summary: String,
        artifacts: Vec<String>,
        checks: Vec<String>,
        remaining_work: Vec<String>,
        revision: u32,
        applied: bool,
        #[serde(default)]
        outcome: Option<String>,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct PlanDecision {
        plan_decision: PlanDecisionText,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct PlanDecisionText {
        #[serde(rename = "plan_id")]
        _plan_id: String,
        version: String,
        name: String,
        confirmed: bool,
        tasks: Vec<prismlab_application::PlanTask>,
        #[serde(rename = "instructions")]
        _instructions: String,
    }
    match (message.author, message.kind) {
        (MessageAuthor::Lab, MessageKind::Status)
            if message.task_id.is_none()
                && message.run_id.is_none()
                && message.recipient.is_some()
                && message.id.ends_with("-plan-decision") =>
        {
            let value = serde_json::from_str::<PlanDecision>(&message.text)
                .ok()?
                .plan_decision;
            Some(if value.confirmed {
                format!(
                    "计划「{}」v{} 已确认，已生成 {} 项任务。每项任务执行前仍需批准派发。",
                    value.name,
                    value.version,
                    value.tasks.len()
                )
            } else {
                format!(
                    "计划「{}」v{} 已退回调整，草稿保留，本次未生成任务。",
                    value.name, value.version
                )
            })
        }
        (MessageAuthor::Coordinator | MessageAuthor::User, MessageKind::Text)
            if message.task_id.is_some()
                && message.run_id.is_some()
                && (message.author == MessageAuthor::Coordinator
                    || (message.recipient.is_some()
                        && message
                            .id
                            .strip_prefix("user-dispatch-")
                            .and_then(|id| id.strip_suffix("-assignment"))
                            .is_some_and(|command| {
                                message.run_id.as_deref()
                                    == Some(format!("run-user-dispatch-{command}").as_str())
                            }))) =>
        {
            let value: Assignment = serde_json::from_str(&message.text).ok()?;
            if message.task_id.as_deref() != Some(&value.task)
                || message.run_id.as_deref() != Some(&value.run)
            {
                return None;
            }
            if message.author == MessageAuthor::User {
                return Some(format!(
                    "已安排任务（修订 {}）\n{}\n交付：{}",
                    value.revision,
                    value.requirements.goal,
                    value.requirements.deliverables.join("；")
                ));
            }
            Some(format!(
                "已派发任务（修订 {}）\n{}\n范围：{}\n交付：{}\n验收：{}",
                value.revision,
                value.requirements.goal,
                value.requirements.work_scope,
                value.requirements.deliverables.join("；"),
                value.requirements.acceptance_criteria.join("；")
            ))
        }
        (MessageAuthor::Coordinator | MessageAuthor::Executor, MessageKind::Question) => {
            let value: QuestionText = serde_json::from_str(&message.text).ok()?;
            if value.question_id != message.id {
                return None;
            }
            Some(format!("提问：{}", value.question))
        }
        (MessageAuthor::Executor, MessageKind::Submission) => {
            let value: SubmissionText = serde_json::from_str(&message.text).ok()?;
            let mut lines = vec![format!(
                "{}{}（修订 {}）：{}",
                if value.applied {
                    "已提交"
                } else {
                    "提交已保存，等待运行证据"
                },
                match value.outcome.as_deref() {
                    Some("blocked") => " · 受阻",
                    Some("no_change") => " · 无需改动",
                    _ => "",
                },
                value.revision,
                value.summary
            )];
            for (label, items) in [
                ("产物", value.artifacts),
                ("检查", value.checks),
                ("未完成项", value.remaining_work),
            ] {
                if !items.is_empty() {
                    lines.push(format!("{label}：{}", items.join("；")));
                }
            }
            Some(lines.join("\n"))
        }
        (MessageAuthor::Lab, MessageKind::Status) if message.task_id.is_some() => {
            let command: prismlab_application::Command =
                serde_json::from_str(&message.text).ok()?;
            let prismlab_application::Command::RecordFact(fact) = command else {
                return None;
            };
            if message.run_id.as_deref() != Some(&fact.run_id)
                || message.instance_id.as_deref() != Some(&fact.instance_id)
            {
                return None;
            }
            Some(match fact.kind {
                prismlab_application::FactKind::Delivery => "执行者已确认收到任务输入".into(),
                prismlab_application::FactKind::Started => {
                    format!("执行者已开始运行（修订 {}）", fact.revision)
                }
                prismlab_application::FactKind::Adoption { .. } => {
                    format!("执行者已声明采用修订 {}", fact.revision)
                }
                prismlab_application::FactKind::Submitted(submission) => format!(
                    "执行者已正式提交{}：{}",
                    match submission.outcome {
                        prismlab_application::ReportedOutcome::Blocked => "（受阻）",
                        prismlab_application::ReportedOutcome::NoChange => "（无需改动）",
                        prismlab_application::ReportedOutcome::Completed => "",
                    },
                    submission.summary
                ),
                prismlab_application::FactKind::Exited(exit) => format!(
                    "原生进程已退出：{}",
                    match exit {
                        prismlab_application::Exit::Succeeded => "成功",
                        prismlab_application::Exit::Failed => "失败",
                        prismlab_application::Exit::Interrupted => "中断",
                    }
                ),
                prismlab_application::FactKind::Observation { category, detail } => {
                    format!("原生观察：{category}\n{detail}")
                }
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod projection_tests {
    use super::*;
    fn message(author: MessageAuthor, kind: MessageKind, text: Value) -> ChatMessage {
        ChatMessage {
            id: "message".into(),
            sequence: 1,
            author,
            instance_id: Some("worker".into()),
            task_id: Some("task".into()),
            run_id: Some("run".into()),
            kind,
            text: text.to_string(),
            delivery: MessageDelivery::Processed,
            turn_id: None,
            recipient: None,
            source_outbox: None,
            target_run: None,
        }
    }
    #[test]
    fn plan_decisions_keep_machine_context_and_only_project_lab_receipts() {
        let body = json!({"plan_decision":{"plan_id":"exact-plan","version":"2","name":"研究安排","confirmed":true,"tasks":[{"step_id":"collect","task_id":"exact-task"}],"instructions":"Read lab_task_status before dispatch."}});
        let mut record = message(MessageAuthor::Lab, MessageKind::Status, body.clone());
        record.id = "original-call-plan-decision".into();
        record.task_id = None;
        record.run_id = None;
        record.recipient = Some("main".into());
        let projected = message_value(record.clone());
        assert_eq!(projected["text"], body.to_string());
        assert_eq!(
            projected["display_text"],
            "计划「研究安排」v2 已确认，已生成 1 项任务。每项任务执行前仍需批准派发。"
        );
        let mut denied = body;
        denied["plan_decision"]["confirmed"] = json!(false);
        denied["plan_decision"]["tasks"] = json!([]);
        record.text = denied.to_string();
        assert_eq!(
            display_message(&record).unwrap(),
            "计划「研究安排」v2 已退回调整，草稿保留，本次未生成任务。"
        );
        record.author = MessageAuthor::User;
        assert!(display_message(&record).is_none());
        record.author = MessageAuthor::Lab;
        record.recipient = None;
        assert!(display_message(&record).is_none());
    }
    #[test]
    fn structured_display_is_a_projection_and_never_reinterprets_ordinary_json() {
        let assignment = json!({"task":"task","run":"run","revision":1,"requirements":{"goal":"可读目标","work_scope":"src","deliverables":["artifact"],"acceptance_criteria":["checked"]}});
        let record = message(
            MessageAuthor::Coordinator,
            MessageKind::Text,
            assignment.clone(),
        );
        let projected = message_value(record.clone());
        assert!(
            projected["display_text"]
                .as_str()
                .unwrap()
                .contains("可读目标")
        );
        assert_eq!(projected["text"], record.text);
        let mut ordinary = record.clone();
        ordinary.task_id = None;
        assert!(display_message(&ordinary).is_none());
        ordinary = record.clone();
        ordinary.author = MessageAuthor::User;
        assert!(display_message(&ordinary).is_none());
        ordinary = record;
        ordinary.run_id = Some("other".into());
        assert!(display_message(&ordinary).is_none());
        let mut unexpected = assignment;
        unexpected["new_field"] = json!(1);
        assert!(
            display_message(&message(
                MessageAuthor::Coordinator,
                MessageKind::Text,
                unexpected
            ))
            .is_none()
        );
    }
    #[test]
    fn questions_submissions_and_facts_keep_their_actual_meaning() {
        let question = message(
            MessageAuthor::Executor,
            MessageKind::Question,
            json!({"question_id":"message","question":"用哪个数据集？"}),
        );
        assert_eq!(
            display_message(&question).as_deref(),
            Some("提问：用哪个数据集？")
        );
        let structured_question = message(
            MessageAuthor::Coordinator,
            MessageKind::Question,
            json!({
                "question_id": "message",
                "question": "该子任务如何继续处理？",
                "options": [
                    {"label": "等待额度恢复后重试", "description": "保留原任务"},
                    {"label": "改用其他执行器"}
                ],
                "allow_custom": true,
                "dependent_work": null
            }),
        );
        assert_eq!(
            display_message(&structured_question).as_deref(),
            Some("提问：该子任务如何继续处理？")
        );
        let invalid_question = message(
            MessageAuthor::Coordinator,
            MessageKind::Question,
            json!({"question_id":"message","question":"未知字段","unexpected":true}),
        );
        assert!(display_message(&invalid_question).is_none());
        let pending = message(
            MessageAuthor::Executor,
            MessageKind::Submission,
            json!({"summary":"result","artifacts":["file"],"checks":["test"],"remaining_work":["follow up"],"revision":2,"applied":false}),
        );
        assert!(display_message(&pending).unwrap().contains("等待运行证据"));
        let fact = message(
            MessageAuthor::Lab,
            MessageKind::Status,
            json!({"RecordFact":{"run_id":"run","revision":2,"instance_id":"worker","kind":{"Exited":"Failed"}}}),
        );
        assert_eq!(
            display_message(&fact).as_deref(),
            Some("原生进程已退出：失败")
        );
        let mut mismatch = fact;
        mismatch.instance_id = Some("another".into());
        assert!(display_message(&mismatch).is_none());
        assert!(
            display_message(&message(
                MessageAuthor::Lab,
                MessageKind::Status,
                json!({"future":"shape"})
            ))
            .is_none()
        );
    }

    #[test]
    fn resume_commands_are_only_emitted_for_verified_cli_templates() {
        assert_eq!(
            resume_command("claude", "session-123").as_deref(),
            Some("claude --resume session-123")
        );
        assert_eq!(
            resume_command("codex", "session-123").as_deref(),
            Some("codex resume session-123")
        );
        assert_eq!(
            resume_command("opencode", "session-123").as_deref(),
            Some("opencode -s session-123")
        );
        assert_eq!(resume_command("unverified", "session-123"), None);
        assert_eq!(
            resume_command("claude", "session;123").as_deref(),
            Some("claude --resume 'session;123'")
        );
    }
}

pub(crate) async fn read_project<T: std::marker::Send + 'static>(
    state: AppState,
    read: impl FnOnce(&ProjectController) -> Result<T, ApiError> + std::marker::Send + 'static,
) -> Result<T, ApiError> {
    // A concurrent service preview temporarily owns all work slots. Catalog
    // reads wait for that snapshot rather than treating normal contention as
    // a lost connection; they still read the actual owner under the same bound.
    let permit = state
        .work_slots
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| ApiError::storage())?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let owner = state.owned.lock().map_err(|_| ApiError::storage())?;
        read(&owner)
    })
    .await
    .map_err(|_| ApiError::storage())?
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ListProjectsQuery {
    #[serde(default)]
    include: Option<String>,
    #[serde(default)]
    include_conversations: Option<String>,
}

async fn list(
    State(manager): State<Arc<Projects>>,
    Query(query): Query<ListProjectsQuery>,
) -> Result<Json<Value>, ApiError> {
    let mut include_conversations = match query.include_conversations.as_deref().map(str::trim) {
        None | Some("") | Some("0") | Some("false") => false,
        Some("1") | Some("true") => true,
        Some(_) => return Err(ApiError::invalid()),
    };
    if let Some(include) = query.include.as_deref() {
        for part in include.split(',').map(str::trim).filter(|p| !p.is_empty()) {
            if part == "conversations" {
                include_conversations = true;
            } else {
                return Err(ApiError::invalid());
            }
        }
    }
    let registry = manager.registry.clone();
    let entries: Vec<(ProjectRegistration, Vec<ConversationRegistration>, Value)> =
        tokio::task::spawn_blocking(move || {
            let registry = registry.lock().map_err(|_| ApiError::storage())?;
            let registrations = registry.list()?;
            let mut out = Vec::with_capacity(registrations.len());
            for registration in registrations {
                let conversations = crate::conversations::filter_visible_conversations(
                    &registration,
                    registry.conversations(&registration.project_id)?,
                    &crate::conversations::Flags::read(&registration)?,
                );
                let value = project_value(&registration, None)?;
                out.push((registration, conversations, value));
            }
            Ok::<_, ApiError>(out)
        })
        .await
        .map_err(|_| ApiError::storage())??;

    let total = entries.len();
    let mut set = tokio::task::JoinSet::new();
    for (idx, (registration, conversations, mut value)) in entries.into_iter().enumerate() {
        let manager = Arc::clone(&manager);
        set.spawn(async move {
            let conv_count = conversations.len();
            let (statuses, conv_items) = if include_conversations {
                let (items, statuses) = crate::conversations::project_conversation_items(
                    &manager,
                    &registration,
                    conversations,
                )
                .await?;
                (statuses, Some(items))
            } else {
                let states = manager.project_contexts(&registration.project_id)?;
                let mut state_set = tokio::task::JoinSet::new();
                for state in states {
                    state_set.spawn(async move {
                        let snapshot = read_project(state, |owner| {
                            project_value(&owner.registration, Some(owner))
                        })
                        .await?;
                        snapshot["status"]
                            .as_str()
                            .ok_or_else(ApiError::storage)
                            .map(str::to_owned)
                    });
                }
                let mut statuses = Vec::new();
                while let Some(res) = state_set.join_next().await {
                    statuses.push(res.map_err(|_| ApiError::storage())??);
                }
                (statuses, None)
            };
            let has_open_problem = manager.project_has_open_problem(&registration.project_id);
            value["open"] = json!(!statuses.is_empty());
            value["status"] = json!(if statuses.iter().any(|status| status == "running") {
                "running"
            } else if statuses.iter().any(|status| status == "needs_attention") || has_open_problem
            {
                "needs_attention"
            } else if !statuses.is_empty() && statuses.iter().all(|status| status == "paused") {
                "paused"
            } else if statuses.is_empty() {
                "closed"
            } else {
                "idle"
            });
            value["conversation_count"] = json!(conv_count);
            if let Some(conv_items) = conv_items {
                value["conversations"] = json!(conv_items);
            }
            Ok::<_, ApiError>((idx, value))
        });
    }
    let mut ordered: Vec<Option<Value>> = vec![None; total];
    while let Some(res) = set.join_next().await {
        let (idx, value) = res.map_err(|_| ApiError::storage())??;
        ordered[idx] = Some(value);
    }
    let items: Vec<Value> = ordered.into_iter().flatten().collect();
    Ok(Json(json!({"items": items})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Register {
    command_id: String,
    workspace: PathBuf,
    name: String,
}
async fn register(
    State(manager): State<Arc<Projects>>,
    Json(body): Json<Register>,
) -> Result<Json<Value>, ApiError> {
    if !body.workspace.is_absolute() {
        return Err(ApiError::invalid());
    }
    match fs::metadata(&body.workspace) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => {
            return Err(ApiError {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                code: "workspace_not_directory",
                message: "此路径不是目录，请选择项目所在的文件夹。",
            });
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ApiError {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                code: "workspace_not_found",
                message: "目录不存在。请先创建该目录，或打开一个已有的项目目录。",
            });
        }
        Err(_) => {
            return Err(ApiError {
                status: StatusCode::FORBIDDEN,
                code: "workspace_unreadable",
                message: "无法读取此目录，请检查本机目录权限后重试。",
            });
        }
    }
    let registration = {
        let mut registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
        let registration = registry.register(&body.command_id, &body.workspace, &body.name)?;
        ensure_real_first_conversation(&mut registry, &registration)?;
        registration
    };
    let mut value = project_value(&registration, None)?;
    let conversation_count = {
        let registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
        let conversations = registry.conversations(&registration.project_id)?;
        let flags = crate::conversations::Flags::read(&registration)?;
        crate::conversations::filter_visible_conversations(&registration, conversations, &flags)
            .len()
    };
    value["conversation_count"] = json!(conversation_count);
    Ok(Json(value))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CommandId {
    command_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateDirectory {
    command_id: String,
    parent: PathBuf,
    directory_name: String,
    name: String,
}
fn creation_value(created: ProjectCreation, manager: &Projects) -> Result<Value, ApiError> {
    if let Some(registration) = &created.project {
        let mut registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
        ensure_real_first_conversation(&mut registry, registration)?;
    }
    let project = created
        .project
        .as_ref()
        .map(|p| {
            let mut value = project_value(p, None)?;
            let conversation_count = {
                let registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
                let conversations = registry.conversations(&p.project_id)?;
                let flags = crate::conversations::Flags::read(p)?;
                crate::conversations::filter_visible_conversations(p, conversations, &flags).len()
            };
            value["conversation_count"] = json!(conversation_count);
            Ok::<_, ApiError>(value)
        })
        .transpose()?;
    Ok(
        json!({"command_id":created.command_id,"workspace":created.workspace,"status":created.status,"project":project}),
    )
}
async fn create_directory(
    State(manager): State<Arc<Projects>>,
    Json(body): Json<CreateDirectory>,
) -> Result<Json<Value>, ApiError> {
    let created = manager
        .registry
        .lock()
        .map_err(|_| ApiError::storage())?
        .create(
            &body.command_id,
            &body.parent,
            &body.directory_name,
            &body.name,
        )?;
    Ok(Json(creation_value(created, &manager)?))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReconcileDirectory {
    command_id: String,
    expected_workspace: PathBuf,
    confirm_existing: bool,
}
async fn reconcile_directory(
    State(manager): State<Arc<Projects>>,
    Path(command): Path<String>,
    Json(body): Json<ReconcileDirectory>,
) -> Result<Json<Value>, ApiError> {
    let created = manager
        .registry
        .lock()
        .map_err(|_| ApiError::storage())?
        .reconcile_creation(
            &command,
            &body.command_id,
            &body.expected_workspace,
            body.confirm_existing,
        )?;
    Ok(Json(creation_value(created, &manager)?))
}
async fn open(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<CommandId>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&body.command_id)?;
    let conversation = {
        let registry = manager.registry.lock().map_err(|_| ApiError::storage())?;
        let registration = registry.project(&project)?;
        let conversations = registry.conversations(&project)?;
        crate::conversations::preferred_open_conversation(
            &registration,
            conversations,
            &crate::conversations::Flags::read(&registration)?,
        )?
    };
    Ok(Json(manager.open_and_warmup(project, conversation).await?))
}
async fn snapshot(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
) -> Result<Json<Value>, ApiError> {
    manager
        .project(&project)?
        .inspect(|owner| Ok(Json(snapshot_value(owner)?)))
        .await
}
async fn instances(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let agents = manager.agents.clone();
    let state = tokio::task::spawn_blocking(move || manager.project(&project))
        .await
        .map_err(|_| ApiError::storage())??;
    let permit = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        state.work_slots.clone().acquire_owned(),
    )
    .await
    .map_err(|_| ApiError::busy())?
    .map_err(|_| ApiError::busy())?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let owner = state.owned.lock().map_err(|_| ApiError::storage())?;
        let runtime_registration = owner.runtime_registration();
        let availability_reader = owner.detached_availability();
        let instances = owner
            .state()?
            .instances
            .into_values()
            .map(|instance| {
                let can_coordinate = owner.can_coordinate(&instance);
                let current_model = owner
                    .instance_native_model_options(&instance)
                    .and_then(|menu| menu.current);
                let instructions = owner.instance_instructions(&instance.instance_id)?;
                let availability = availability_reader
                    .is_none()
                    .then(|| owner.availability(&instance));
                Ok((
                    instance,
                    can_coordinate,
                    current_model,
                    instructions,
                    availability,
                ))
            })
            .collect::<Result<Vec<_>, ApiError>>()?;
        drop(owner);

        let items = instances
            .into_iter()
            .map(
                |(instance, can_coordinate, current_model, instructions, availability)| {
                    let availability = match availability {
                        Some(availability) => availability,
                        None => {
                            availability_reader.as_ref().ok_or_else(ApiError::storage)?(&instance)
                        }
                    };
                    let configured_model = crate::models::configured_model_for_snapshot(
                        &agents,
                        &runtime_registration,
                        &instance,
                        current_model,
                    );
                    Ok(instance_read_value(
                        &agents,
                        &instance,
                        can_coordinate,
                        availability,
                        configured_model,
                        instructions,
                    ))
                },
            )
            .collect::<Result<Vec<_>, ApiError>>()?;
        Ok(Json(json!({"items": items})))
    })
    .await
    .map_err(|_| ApiError::storage())?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InstanceInput {
    command_id: String,
    expected_version: String,
    label: String,
    runtime: AgentRuntime,
    model: Option<String>,
    #[serde(default, deserialize_with = "present_effort")]
    reasoning_effort: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_effort")]
    service_tier: Option<Option<String>>,
    #[serde(default, deserialize_with = "present_boolean")]
    fast_mode: Option<Option<bool>>,
    #[serde(default, deserialize_with = "present_boolean")]
    ultracode: Option<Option<bool>>,
    #[serde(default, deserialize_with = "present_effort")]
    instructions: Option<Option<String>>,
}
fn present_effort<'de, D: serde::Deserializer<'de>>(
    value: D,
) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(value).map(Some)
}
fn present_boolean<'de, D: serde::Deserializer<'de>>(
    value: D,
) -> Result<Option<Option<bool>>, D::Error> {
    Option::<bool>::deserialize(value).map(Some)
}
async fn instance(
    State(manager): State<Arc<Projects>>,
    Path((project, id)): Path<(String, String)>,
    Json(body): Json<InstanceInput>,
) -> Result<Json<Value>, ApiError> {
    let version = crate::dto::decimal(&body.expected_version)?;
    let agents = manager.agents.clone();
    manager
        .project(&project)?
        .inspect(move |owner| {
            let state = owner.state()?;
            // Replay reconstructs the same original request even after a successful write changed this instance.
            let existing = if version == 0 {
                None
            } else {
                state
                    .instances
                    .get(&id)
                    .filter(|item| item.version == version)
                    .or_else(|| {
                        state
                            .instance_versions
                            .get(&id)
                            .and_then(|versions| versions.get(&version))
                    })
                    .cloned()
            };
            // A catalog Agent is checked against the loaded catalog when it is
            // chosen; an existing instance keeps its runtime even if unlisted.
            // A changed model must still be one the listed recipe can pass.
            if existing
                .as_ref()
                .is_none_or(|existing| existing.runtime != body.runtime)
            {
                catalog_choice(&agents, &body.runtime, body.model.as_deref())?;
            } else if let Some(entry) = body.runtime.catalog_id().and_then(|id| agents.entry(id))
                && existing
                    .as_ref()
                    .is_some_and(|existing| existing.model != body.model)
            {
                check_catalog_model(entry, body.model.as_deref()).map_err(catalog_refusal)?;
            }
            // An edit keeps the confirmed native profile source of the same
            // runtime; a new instance or another runtime needs its own source.
            let previous = existing
                .as_ref()
                .filter(|existing| existing.runtime == body.runtime);
            let reasoning_effort = body
                .reasoning_effort
                .unwrap_or_else(|| previous.and_then(|value| value.reasoning_effort.clone()));
            let changed_effort =
                previous.is_none_or(|value| value.reasoning_effort != reasoning_effort);
            if !prismlab_runtime::reasoning::valid_reasoning_effort(
                body.runtime.as_str(),
                reasoning_effort.as_deref(),
            ) || changed_effort
                && reasoning_effort.is_some()
                && agents.entry(body.runtime.as_str()).is_none_or(|entry| {
                    prismlab_host::check_catalog_reasoning(entry, reasoning_effort.as_deref())
                        .is_err()
                })
            {
                return Err(ApiError {
                    status: StatusCode::BAD_REQUEST,
                    code: "unsupported_reasoning_effort",
                    message: "所选思考档位尚无可用的设置入口；请选择当前可选值，或沿用会话设置。",
                });
            }
            let profile = previous.and_then(|existing| existing.profile.clone()).or_else(|| {
                previous.is_none().then(|| agents.entry(body.runtime.as_str())
                    .and_then(|entry| crate::team::default_profile_any(&agents, entry))).flatten()
            });
            let service_tier_explicit = body.service_tier.is_some();
            let fast_mode_explicit = body.fast_mode.is_some();
            let ultracode_explicit = body.ultracode.is_some();
            let mut service_tier = body.service_tier.unwrap_or_else(|| previous.and_then(|value| value.service_tier.clone()));
            let mut fast_mode = body.fast_mode.unwrap_or_else(|| previous.and_then(|value| value.fast_mode));
            let mut ultracode = body.ultracode.unwrap_or_else(|| previous.and_then(|value| value.ultracode));
            if service_tier.is_some() && body.runtime.as_str() != "codex" {
                if service_tier_explicit {
                    return Err(ApiError { status: StatusCode::UNPROCESSABLE_ENTITY, code: "unsupported_runtime_option", message: "服务档位仅用于 Codex；快速模式与 Ultracode 仅用于 Claude Code。" });
                }
                service_tier = None;
            }
            if fast_mode.is_some() && body.runtime.as_str() != "claude" {
                if fast_mode_explicit {
                    return Err(ApiError { status: StatusCode::UNPROCESSABLE_ENTITY, code: "unsupported_runtime_option", message: "服务档位仅用于 Codex；快速模式与 Ultracode 仅用于 Claude Code。" });
                }
                fast_mode = None;
            }
            if ultracode.is_some() && body.runtime.as_str() != "claude" {
                if ultracode_explicit {
                    return Err(ApiError { status: StatusCode::UNPROCESSABLE_ENTITY, code: "unsupported_runtime_option", message: "服务档位仅用于 Codex；快速模式与 Ultracode 仅用于 Claude Code。" });
                }
                ultracode = None;
            }
            service_tier = service_tier.map(|tier| {
                prismlab_host::agent_config::native_models::codex_service_tier(&tier).map(str::to_owned)
                    .ok_or(ApiError { status: StatusCode::UNPROCESSABLE_ENTITY, code: "unsupported_service_tier", message: "所选 Codex 服务档位无效。" })
            }).transpose()?;
            let role_description = previous.and_then(|value| value.role_description.clone());
            // Per-model controls come from the same local catalog as the picker.
            // Omitted inherited controls that are incompatible with a newly chosen model
            // are cleared rather than blocking model switches with 422.
            if (service_tier.is_some() || fast_mode == Some(true) || ultracode == Some(true))
                && let Some(entry) = agents.entry(body.runtime.as_str()) {
                let candidate = AgentInstance {
                    instance_id: id.clone(), version, label: body.label.clone(), runtime: body.runtime.clone(),
                    model: body.model.clone(), reasoning_effort: reasoning_effort.clone(), service_tier: service_tier.clone(),
                    fast_mode, ultracode, reasoning_native_reset: false, role_description: role_description.clone(), profile: profile.clone(),
                };
                let root = crate::models::catalog_root(&owner.registration, &candidate)?;
                let catalog = crate::models::configured_models(&agents, entry, &owner.registration.workspace, root);
                let model = body.model.as_deref().or(catalog.default_model.as_deref());
                let controls = crate::native::resolved_controls_with_channels(
                    &agents,
                    body.runtime.as_str(),
                    &catalog,
                    model,
                );
                let controls = controls.as_ref();
                if fast_mode == Some(true) && controls.is_none_or(|controls| controls.fast_mode_supported != Some(true)) {
                    if fast_mode_explicit {
                        return Err(ApiError { status: StatusCode::UNPROCESSABLE_ENTITY, code: "unsupported_runtime_option", message: "当前原生版本或模型未提供所选快速模式／Ultracode；请选择该模型可用的选项。" });
                    }
                    fast_mode = None;
                }
                if ultracode == Some(true) && controls.is_none_or(|controls| controls.ultracode_supported != Some(true)) {
                    if ultracode_explicit {
                        return Err(ApiError { status: StatusCode::UNPROCESSABLE_ENTITY, code: "unsupported_runtime_option", message: "当前原生版本或模型未提供所选快速模式／Ultracode；请选择该模型可用的选项。" });
                    }
                    ultracode = None;
                }
                if let Some(tier) = service_tier.as_deref()
                    && !matches!(tier, "default" | "flex")
                    && controls.is_none_or(|controls| !controls.service_tiers.iter().any(|option| option.value == tier)) {
                    if service_tier_explicit {
                        return Err(ApiError { status: StatusCode::UNPROCESSABLE_ENTITY, code: "unsupported_service_tier", message: "当前 Codex 模型目录未提供所选服务档位。" });
                    }
                    service_tier = None;
                }
            }
            let instance = owner.put_instance_with_instructions(
                &body.command_id,
                version,
                AgentInstance {
                    instance_id: id,
                    version,
                    label: body.label,
                    runtime: body.runtime,
                    model: body.model,
                    reasoning_effort,
                    service_tier,
                    fast_mode,
                    ultracode,
                    reasoning_native_reset: false, // Derived by put_instance from the expected version.
                    role_description,
                    profile,
                },
                body.instructions,
            )?;
            Ok(Json(instance_value(owner, &agents, &instance)?))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RestartBody {
    command_id: String,
    expected_instance_version: String,
    target_revision: String,
    when: RestartWhen,
}
/// RestartInstance (CONFIG DESIGN §6.3): the browser names only the instance and
/// the prompt it answers; the native identity always comes from the registration.
async fn restart(
    State(manager): State<Arc<Projects>>,
    Path((project, id)): Path<(String, String)>,
    Json(body): Json<RestartBody>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&body.command_id)?;
    crate::dto::identity(&id)?;
    let input = RestartInput {
        expected_instance_version: crate::dto::decimal(&body.expected_instance_version)?,
        target_revision: crate::dto::decimal(&body.target_revision)?,
        when: body.when,
    };
    manager
        .project(&project)?
        .inspect(move |owner| {
            let request = owner.restart_instance(&body.command_id, &id, input)?;
            let mut value = snapshot_value(owner)?;
            value["restart"] = serde_json::to_value(RestartRequestView::from(&request))
                .map_err(|_| ApiError::storage())?;
            Ok(Json(value))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Select {
    command_id: String,
    expected_version: String,
    instance_id: Option<String>,
    executor_ids: Vec<String>,
    mode: ControlMode,
    handoff: Option<HandoffConfirmation>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PreviewCoordinator {
    instance_id: Option<String>,
    executor_ids: Vec<String>,
    mode: ControlMode,
}
async fn coordinator_preview(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<PreviewCoordinator>,
) -> Result<Json<Value>, ApiError> {
    manager
        .project(&project)?
        .inspect(move |owner| {
            Ok(Json(
                serde_json::to_value(owner.coordinator_preview(
                    body.instance_id.as_deref(),
                    body.executor_ids,
                    body.mode,
                )?)
                .map_err(|_| ApiError::storage())?,
            ))
        })
        .await
}
async fn coordinator(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<Select>,
) -> Result<Json<Value>, ApiError> {
    let version = crate::dto::decimal(&body.expected_version)?;
    let state = manager.project(&project)?;
    let agents = manager.agents.clone();
    let (snapshot, warmup) = state
        .inspect(move |owner| {
            if let Some(handoff) = body.handoff {
                owner.confirm_coordinator_handoff(
                    &body.command_id,
                    version,
                    body.instance_id,
                    body.executor_ids,
                    body.mode,
                    handoff,
                )?;
                return Ok((snapshot_value(owner)?, false));
            }
            let warmup = match body.instance_id {
                Some(instance) => {
                    let target = owner.state()?.instances.get(&instance).cloned();
                    let replace = target
                        .as_ref()
                        .is_some_and(|item| crate::team::default_profile_stale(&agents, item));
                    let profile = target
                        .as_ref()
                        .and_then(|item| agents.entry(item.runtime.as_str()))
                        .and_then(|entry| crate::team::default_profile_any(&agents, entry));
                    let version = owner.prepare_coordinator_profile(
                        &body.command_id,
                        version,
                        &instance,
                        profile,
                        replace,
                    )?;
                    owner.select_coordinator(
                        &body.command_id,
                        version,
                        &instance,
                        body.executor_ids,
                        body.mode,
                    )?;
                    true
                }
                None => {
                    owner.configure_without_coordinator(
                        &body.command_id,
                        version,
                        body.executor_ids,
                        body.mode,
                    )?;
                    false
                }
            };
            Ok((snapshot_value(owner)?, warmup))
        })
        .await?;
    if warmup {
        // As when the conversation is opened: warm up the native coordinator
        // process asynchronously while the user writes, without blocking the
        // HTTP response. No model request is made until there is input.
        manager.spawn_coordinator_warmup(state);
    }
    Ok(Json(snapshot))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Authorization {
    command_id: String,
    expected_version: String,
    allow_native_config: bool,
    allow_model_calls: bool,
    max_turns: u32,
    #[serde(default)]
    reported_budget: Option<ReportedBudgetUpdate>,
}
async fn authorize(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<Authorization>,
) -> Result<Json<Value>, ApiError> {
    let version = crate::dto::decimal(&body.expected_version)?;
    let checks = manager.checks.clone();
    manager
        .project(&project)?
        .inspect(move |owner| {
            if let Some(limits) = body.reported_budget {
                owner.authorize_reported_budget(
                    &body.command_id,
                    version,
                    body.allow_native_config,
                    body.allow_model_calls,
                    body.max_turns,
                    limits,
                )?;
            } else {
                owner.authorize(
                    &body.command_id,
                    version,
                    body.allow_native_config,
                    body.allow_model_calls,
                    body.max_turns,
                )?;
            }
            checks.stop_if_not_permitted(owner);
            Ok(Json(snapshot_value(owner)?))
        })
        .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Send {
    command_id: String,
    expected_version: String,
    text: String,
    #[serde(default)]
    timing: MessageTiming,
    #[serde(default)]
    current_turn: Option<CurrentTurnBinding>,
    #[serde(default)]
    evidence_refs: Vec<prismlab_application::MaterialEvidenceRef>,
    #[serde(default)]
    resource_refs: Vec<ResourceProposal>,
    #[serde(default)]
    member_refs: Vec<MemberMention>,
    #[serde(default)]
    file_refs: Vec<prismlab_collaboration::WorkspaceFileReference>,
}
async fn send(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<Send>,
) -> Result<Json<Value>, ApiError> {
    let version = crate::dto::decimal(&body.expected_version)?;
    if body.timing == MessageTiming::Current {
        let target = body
            .current_turn
            .ok_or(CollaborationError::CurrentTurnUnavailable)?;
        if target.task_id.is_some() || target.run_id.is_some() {
            return Err(ApiError::invalid());
        }
        crate::message_references::send_current(
            &manager,
            &project,
            body.command_id,
            version,
            body.text,
            MessageReferences {
                evidence_refs: body.evidence_refs,
                resource_refs: body.resource_refs,
                member_refs: body.member_refs,
                file_refs: body.file_refs,
            },
            target,
        )
        .await?;
        return manager
            .project(&project)?
            .inspect(|owner| Ok(Json(snapshot_value(owner)?)))
            .await;
    }
    if body.current_turn.is_some() {
        return Err(ApiError::invalid());
    }
    if !body.evidence_refs.is_empty()
        || !body.resource_refs.is_empty()
        || !body.member_refs.is_empty()
        || !body.file_refs.is_empty()
    {
        crate::message_references::send(
            &manager,
            &project,
            body.command_id,
            version,
            body.text,
            MessageReferences {
                evidence_refs: body.evidence_refs,
                resource_refs: body.resource_refs,
                member_refs: body.member_refs,
                file_refs: body.file_refs,
            },
        )
        .await?;
        // Same readiness start as a plain message, so a message with
        // references does not skip the team's unknown-readiness checks.
        let launcher = manager.launcher();
        return manager
            .project(&project)?
            .inspect(move |owner| {
                crate::readiness::begin_unknown(owner, &launcher);
                Ok(Json(snapshot_value(owner)?))
            })
            .await;
    }
    let launcher = manager.launcher();
    manager
        .project(&project)?
        .inspect(move |owner| {
            owner.send(&body.command_id, version, &body.text)?;
            crate::readiness::begin_unknown(owner, &launcher);
            Ok(Json(snapshot_value(owner)?))
        })
        .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct QueueCurrentMessage {
    command_id: String,
    expected_version: String,
}
async fn queue_current_message_next(
    State(manager): State<Arc<Projects>>,
    Path((project, message)): Path<(String, String)>,
    Json(body): Json<QueueCurrentMessage>,
) -> Result<Json<Value>, ApiError> {
    let expected = crate::dto::decimal(&body.expected_version)?;
    manager
        .project(&project)?
        .inspect(move |owner| {
            owner.queue_current_input_next(&body.command_id, expected, &message)?;
            Ok(Json(snapshot_value(owner)?))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Control {
    command_id: String,
    expected_version: String,
    action: String,
    #[serde(default = "project_scope")]
    scope: ControlScope,
    #[serde(default)]
    notify_coordinator: Option<bool>,
}
fn project_scope() -> ControlScope {
    ControlScope::Project
}
async fn control(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<Control>,
) -> Result<Json<Value>, ApiError> {
    let version = crate::dto::decimal(&body.expected_version)?;
    let checks = manager.checks.clone();
    manager
        .project(&project)?
        .inspect(move |owner| {
            let notify_coordinator =
                if body.action == "stop" && matches!(body.scope, ControlScope::Run { .. }) {
                    Some(body.notify_coordinator.unwrap_or(false))
                } else {
                    body.notify_coordinator
                };
            owner.control_scoped_with_options(
                &body.command_id,
                version,
                &body.action,
                body.scope,
                notify_coordinator,
            )?;
            checks.stop_if_not_permitted(owner);
            Ok(Json(snapshot_value(owner)?))
        })
        .await
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum CoordinatorWakeupInput {
    SetMode {
        command_id: String,
        mode: CoordinatorWakeupMode,
    },
    Send {
        command_id: String,
        up_to_sequence: u64,
    },
    Dismiss {
        command_id: String,
        up_to_sequence: u64,
    },
}

async fn coordinator_wakeup(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<CoordinatorWakeupInput>,
) -> Result<Json<Value>, ApiError> {
    match &body {
        CoordinatorWakeupInput::SetMode { command_id, .. }
        | CoordinatorWakeupInput::Send { command_id, .. }
        | CoordinatorWakeupInput::Dismiss { command_id, .. } => {
            crate::dto::identity(command_id)?;
        }
    }
    manager
        .project(&project)?
        .inspect(move |owner| {
            match body {
                CoordinatorWakeupInput::SetMode { command_id, mode } => {
                    owner.set_coordinator_wakeup_mode(&command_id, mode)?;
                }
                CoordinatorWakeupInput::Send {
                    command_id,
                    up_to_sequence,
                } => {
                    owner.approve_coordinator_wakeup(&command_id, up_to_sequence)?;
                }
                CoordinatorWakeupInput::Dismiss {
                    command_id,
                    up_to_sequence,
                } => {
                    owner.dismiss_coordinator_wakeup(&command_id, up_to_sequence)?;
                }
            }
            Ok(Json(snapshot_value(owner)?))
        })
        .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    command_id: String,
    text: Option<String>,
    #[serde(default)]
    cancel: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recover {
    command_id: String,
    expected_version: String,
    session_id: String,
    #[serde(default = "default_true")]
    confirm_process_stopped: bool,
    #[serde(default = "default_true")]
    acknowledge_uncertain_effects: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Redeliver {
    command_id: String,
    expected_version: String,
}
async fn redeliver(
    State(manager): State<Arc<Projects>>,
    Path((project, turn)): Path<(String, String)>,
    Json(body): Json<Redeliver>,
) -> Result<Json<Value>, ApiError> {
    let expected = crate::dto::decimal(&body.expected_version)?;
    manager
        .project(&project)?
        .inspect(move |owner| {
            owner.redeliver_turn(&body.command_id, expected, &turn)?;
            Ok(Json(snapshot_value(owner)?))
        })
        .await
}
async fn recover(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<Recover>,
) -> Result<Json<Value>, ApiError> {
    let expected = crate::dto::decimal(&body.expected_version)?;
    manager
        .project(&project)?
        .inspect(move |owner| {
            owner.recover(
                &body.command_id,
                expected,
                &body.session_id,
                body.confirm_process_stopped,
                body.acknowledge_uncertain_effects,
            )?;
            Ok(Json(snapshot_value(owner)?))
        })
        .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionRecoveryInput {
    command_id: String,
    expected_version: String,
    session_id: String,
    action: RecoveryAction,
    #[serde(default = "default_true")]
    process_stopped: bool,
    #[serde(default = "default_true")]
    effects_checked: bool,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    notify_coordinator: bool,
}

fn default_true() -> bool {
    true
}

async fn recover_session(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(mut body): Json<SessionRecoveryInput>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&body.command_id)?;
    crate::dto::identity(&body.session_id)?;
    let expected = crate::dto::decimal(&body.expected_version)?;
    if body.reason.trim().is_empty() {
        body.reason = "继续会话".into();
    }
    if !crate::dto::text_valid(&body.reason) {
        return Err(ApiError::invalid());
    }
    manager
        .project(&project)?
        .inspect(move |owner| {
            owner.recover_session_with_options(
                &body.command_id,
                expected,
                SessionRecoveryRequest {
                    session_id: body.session_id,
                    action: body.action,
                    process_stopped: body.process_stopped,
                    effects_checked: body.effects_checked,
                    reason: body.reason,
                },
                body.notify_coordinator,
            )?;
            Ok(Json(snapshot_value(owner)?))
        })
        .await
}
async fn answer(
    State(manager): State<Arc<Projects>>,
    Path((project, question)): Path<(String, String)>,
    Json(body): Json<Answer>,
) -> Result<Json<Value>, ApiError> {
    manager
        .project(&project)?
        .inspect(move |owner| {
            match (body.text, body.cancel) {
                (Some(text), false) => owner.answer(&body.command_id, &question, &text, None)?,
                (None, true) => owner.cancel_question(&body.command_id, &question)?,
                _ => return Err(ApiError::invalid()),
            }
            Ok(Json(snapshot_value(owner)?))
        })
        .await
}

async fn side_question(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Json(body): Json<SideQuestionRequest>,
) -> Result<Response, ApiError> {
    let request = body.normalized()?;
    let outcome = manager
        .project(&project)?
        .inspect(move |owner| match owner.ask_side_question(request) {
            Ok(()) => Ok(Ok(snapshot_value(owner)?)),
            Err(
                error @ (CollaborationError::Unsupported
                | CollaborationError::InvalidTransition
                | CollaborationError::BudgetExhausted),
            ) => {
                let availability = owner.side_question_availability();
                if !availability.available {
                    Ok(Err(availability
                        .reason
                        .unwrap_or_else(|| "当前不能启动旁路提问。".into())))
                } else {
                    Err(error.into())
                }
            }
            Err(error) => Err(error.into()),
        })
        .await?;
    match outcome {
        Ok(snapshot) => Ok(Json(snapshot).into_response()),
        Err(reason) => Ok((
            StatusCode::CONFLICT,
            Json(json!({"error":{"code":"side_question_unavailable","message":reason}})),
        )
            .into_response()),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Approve {
    command_id: String,
    decision: String,
    #[serde(default)]
    expected_configuration: Option<ConfigurationExpectation>,
    expected_selection: Option<prismlab_application::DispatchSelection>,
    reason: Option<String>,
    #[serde(default)]
    fine_domains: Option<prismlab_application::GranularApprovalDomains>,
    #[serde(default)]
    context_action: Option<prismlab_collaboration::PlanContextAction>,
}
async fn approve(
    State(manager): State<Arc<Projects>>,
    Path((project, approval)): Path<(String, String)>,
    Json(body): Json<Approve>,
) -> Result<Json<Value>, ApiError> {
    if !matches!(body.decision.as_str(), "allow" | "deny")
        || (body.fine_domains.is_some() && body.decision != "allow")
    {
        return Err(ApiError::invalid());
    }
    if let Some(selection) = &body.expected_selection {
        crate::execution_policy::validate_selection(selection)?;
    }
    let state = manager.project(&project)?;
    let (hub, agents, owner_state, id) = (
        manager.mcp.clone(),
        manager.agents.clone(),
        state.clone(),
        approval.clone(),
    );
    let answer = state
        .inspect(move |owner| {
            let approval_kind = owner
                .state()?
                .approvals
                .get(&approval)
                .map(|value| value.kind.clone())
                .ok_or(CollaborationError::NotFound)?;
            if body.context_action.is_some()
                && (approval_kind != "plan" || body.decision != "allow")
            {
                return Err(CollaborationError::InvalidInput.into());
            }
            if let Some(domains) = body.fine_domains {
                owner.choose_fine_domains(&body.command_id, &approval, domains)?;
            }
            if approval_kind == "plan" && body.decision == "allow" {
                owner.approve_plan_with_context_action_and_reason(
                    &body.command_id,
                    &approval,
                    true,
                    body.context_action.unwrap_or_default(),
                    body.reason.as_deref(),
                )?;
            } else if owner
                .state()?
                .approvals
                .get(&approval)
                .is_some_and(|value| !value.payload["governance"].is_null())
            {
                owner.approve_governed_dispatch_with_reason(
                    &body.command_id,
                    &approval,
                    body.decision == "allow",
                    body.expected_selection,
                    body.reason.as_deref(),
                )?;
            } else {
                owner.approve_with_configuration_and_reason(
                    &body.command_id,
                    &approval,
                    body.decision == "allow",
                    body.expected_configuration,
                    body.reason.as_deref(),
                )?;
            }
            let call = owner.begin_approved_mcp(&approval)?;
            Ok((Json(snapshot_value(owner)?), call))
        })
        .await?;
    let (snapshot, call) = answer;
    // The durable claim above is the single execution boundary. The host
    // runs without the owner lock and returns its captured result as a message.
    if let Some(call) = call {
        tokio::spawn(async move {
            let done = tokio::task::spawn_blocking(move || {
                crate::library::mcp_tool(&hub, agents.resources().as_deref(), &call)
            })
            .await;
            let outcome = done.unwrap_or_else(|_| Err("工具服务调用中断。".into()));
            loop {
                let (id, result) = (id.clone(), outcome.clone());
                match owner_state
                    .inspect_bridge(move |owner| owner.finish_approved_mcp(&id, result))
                    .await
                {
                    Ok(()) => break,
                    Err(crate::server::BridgeInspectionError::NotStarted(error))
                        if error.code == "busy" =>
                    {
                        // No owner received the result yet; retain it and retry
                        // only delivery, never the external operation.
                        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    }
                    Err(crate::server::BridgeInspectionError::Operation(
                        prismlab_collaboration::CollaborationError::Busy
                        | prismlab_collaboration::CollaborationError::Storage,
                    )) => {
                        // The owner retains this outcome for persistence and
                        // idempotent delivery on subsequent ticks.
                        eprintln!("PrismLab MCP result persistence pending");
                        break;
                    }
                    Err(_) => {
                        eprintln!("PrismLab MCP result requires recovery");
                        break;
                    }
                }
            }
        });
    }
    Ok(snapshot)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MessageQuery {
    after: Option<String>,
    limit: Option<u16>,
}
async fn message_page(
    manager: Arc<Projects>,
    project: String,
    task: Option<String>,
    query: MessageQuery,
) -> Result<Json<Value>, ApiError> {
    let after = query
        .after
        .as_deref()
        .map(crate::dto::decimal)
        .transpose()?;
    manager
        .project(&project)?
        .inspect(move |owner| {
            let page =
                owner
                    .conversation
                    .messages(after, task.as_deref(), query.limit.unwrap_or(50))?;
            let deliveries = owner.message_delivery_views(&page.items)?;
            let revision = owner.conversation.feed_rev()?;
            let items = page
                .items
                .into_iter()
                .map(|message| {
                    let delivery = deliveries
                        .get(&message.id)
                        .ok_or(CollaborationError::CorruptStore)?;
                    let mut value = message_value_with_references(&owner.conversation, message)?;
                    message_delivery_value(&mut value, delivery, revision);
                    Ok::<_, CollaborationError>(value)
                })
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Json(
                json!({"items":items,"next_after":page.next_after.map(|seq|seq.to_string())}),
            ))
        })
        .await
}
async fn messages(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
    Query(query): Query<MessageQuery>,
) -> Result<Json<Value>, ApiError> {
    message_page(manager, project, None, query).await
}
async fn task_messages(
    State(manager): State<Arc<Projects>>,
    Path((project, task)): Path<(String, String)>,
    Query(query): Query<MessageQuery>,
) -> Result<Json<Value>, ApiError> {
    message_page(manager, project, Some(task), query).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkerMessage {
    command_id: String,
    run_id: String,
    text: String,
    #[serde(default)]
    timing: MessageTiming,
    #[serde(default)]
    current_turn: Option<CurrentTurnBinding>,
}

async fn send_worker(
    State(manager): State<Arc<Projects>>,
    Path((project, task)): Path<(String, String)>,
    Json(body): Json<WorkerMessage>,
) -> Result<Json<Value>, ApiError> {
    crate::dto::identity(&body.command_id)?;
    crate::dto::identity(&task)?;
    crate::dto::identity(&body.run_id)?;
    if !crate::dto::text_valid(&body.text) {
        return Err(ApiError::invalid());
    }
    manager
        .project(&project)?
        .inspect(move |owner| {
            if body.timing == MessageTiming::Current {
                owner.send_current_worker_message(
                    &body.command_id,
                    &task,
                    &body.run_id,
                    &body.text,
                    body.current_turn
                        .ok_or(CollaborationError::CurrentTurnUnavailable)?,
                )?;
            } else {
                if body.current_turn.is_some() {
                    return Err(ApiError::invalid());
                }
                owner.send_worker(&body.command_id, &task, &body.run_id, &body.text)?;
            }
            Ok(Json(snapshot_value(owner)?))
        })
        .await
}

/// `turn_state` is the latest turn of the card's Run: what that turn did
/// (failed, interrupted, needs reconciliation) is told apart from the Task.
fn worker_value(
    view: &prismlab_application::TaskView,
    state: &LabState,
    turn_state: Option<TurnState>,
) -> Result<Value, ApiError> {
    let task = &view.task;
    let run = task.runs().last();
    let revision = run
        .map(prismlab_domain::RunRecord::revision_for_progress)
        .unwrap_or(task.current_revision().number);
    let requirements = task
        .revisions()
        .iter()
        .find(|item| item.number == revision)
        .ok_or_else(ApiError::storage)?;
    let submission = run.and_then(|run| {
        task.submissions()
            .iter()
            .rev()
            .find(|submission| submission.run_id == run.id && submission.revision == revision)
    });
    let instance = run.map(|run| run.instance_id.as_str());
    let summary = serde_json::to_value(crate::dto::TaskSummary::from(view))
        .map_err(|_| ApiError::storage())?;
    Ok(json!({
        "task_id":task.id().as_str(),"task_version":view.version.to_string(),
        "run_id":run.map(|run|run.id.as_str()),"instance_id":instance,
        "label":instance.and_then(|id|state.instances.get(id)).map(|item|item.label.as_str()).unwrap_or("未分派"),
        "goal":requirements.requirements.goal(),"revision":revision.get(),
        "current_goal":task.current_revision().requirements.goal(),
        "current_revision":task.current_revision().number.get(),
        "status":if run.is_some_and(|r|r.withdrawal.is_some()){json!("withdrawn")}else{summary["status"].clone()},"control":summary["control"],
        "coordinator_id":run.and_then(|r|r.coordinator.as_ref()).map(|c|c.as_str()),
        "withdrawal":run.and_then(|r|r.withdrawal.as_ref()).map(|w|json!({"command_id":w.command_id,"reason":w.reason})),
        "delivered":run.is_some_and(|run|run.delivered),"started":run.is_some_and(|run|run.started),
        "turn_state":turn_state,
        "exit":run.and_then(|run|run.exit).map(|exit|match exit {
            prismlab_domain::RunExit::Succeeded=>"succeeded",
            prismlab_domain::RunExit::Failed=>"failed",
            prismlab_domain::RunExit::Interrupted=>"interrupted",
        }),
        "submitted":submission.is_some(),"submission_id":submission.map(|item|item.id.as_str()),
        "submission_revision":submission.map(|item|item.revision.get()),
        "summary":submission.map(|item|item.content.summary()),
        "artifacts":submission.map(|item|item.content.artifacts()).unwrap_or(&[]),
        "checks":submission.map(|item|item.content.checks()).unwrap_or(&[]),
        "remaining_work":submission.map(|item|item.content.remaining_work()).unwrap_or(&[]),
        "submission_outcome":submission.map(|item|prismlab_application::ReportedOutcome::of(item.content.outcome()).as_str()),
        "pending_question":state.questions.values().find(|question|
            question.task_id.as_deref()==Some(task.id().as_str()) && question.answer.is_none()
            && question.closed_reason.is_none()
            && question.run_id.as_deref()==run.map(|run|run.id.as_str())
        ).map(|question|question.question.as_str()),
    }))
}

#[cfg(test)]
#[path = "tests/project_views.rs"]
mod view_tests;

async fn workers(
    State(manager): State<Arc<Projects>>,
    Path(project): Path<String>,
) -> Result<Json<Value>, ApiError> {
    manager
        .project(&project)?
        .inspect(|owner| {
            if let Some(value) = owner.cached_read_projection("web/workers")? {
                return Ok(Json(value));
            }
            let stamp = owner.read_projection_stamp()?;
            let state = owner.state()?;
            let queued = owner.queue_reasons()?;
            let retries = owner.executor_retry_views()?;
            let native_retries = owner.native_retry_views();
            let stops = owner.run_stop_states();
            // The same stage the coordinator's task board shows.
            let facts = owner.stage_facts()?;
            let mut after = None;
            let mut items = vec![];
            loop {
                let page = owner.application.task_page(after.as_deref(), 256)?;
                after = page.next_after;
                for view in page.items {
                    let turn = match view.task.runs().last() {
                        Some(run) => owner
                            .conversation
                            .latest_run_turn(view.task.id().as_str(), run.id.as_str())?,
                        None => None,
                    };
                    let mut value = worker_value(&view, &state, turn.map(|turn| turn.state))?;
                    value["current_turn_target"] = match view.task.runs().last() {
                        Some(run) => json!(owner.current_turn_target(
                            Some(view.task.id().as_str()),
                            Some(run.id.as_str())
                        )?),
                        None => Value::Null,
                    };
                    let tool_evidence = view
                        .task
                        .runs()
                        .last()
                        .map(|run| {
                            owner
                                .conversation
                                .run_tool_evidence(view.task.id().as_str(), run.id.as_str())
                        })
                        .transpose()?
                        .flatten();
                    value["startup_failure"] =
                        json!(crate::dto::startup_failure(&state, tool_evidence.as_ref()));
                    value["stage"] = json!(owner.task_stage(&facts, &view)?);
                    let progress = owner.worker_progress(&view)?;
                    value["review_policy"] = json!(progress.review_policy);
                    value["queue_reason"] = json!(
                        view.task
                            .runs()
                            .last()
                            .and_then(|run| queued.get(run.id.as_str()))
                    );
                    value["auto_retry"] = json!(
                        view.task
                            .runs()
                            .last()
                            .and_then(|run| retries.get(run.id.as_str()))
                    );
                    value["native_retry"] = json!(
                        view.task
                            .runs()
                            .last()
                            .and_then(|run| native_retries.get(run.id.as_str()))
                    );
                    value["stop_state"] = json!(
                        view.task
                            .runs()
                            .last()
                            .and_then(|run| stops.get(run.id.as_str()))
                    );
                    value["session_parked"] = json!(
                        view.task
                            .runs()
                            .last()
                            .map(|run| owner.run_is_parked(run.id.as_str()))
                            .transpose()?
                            .unwrap_or(false)
                    );
                    value["result_return"] = json!(progress.result_return);
                    value["material_count"] = json!(match view.task.runs().last() {
                        Some(run) => owner
                            .application
                            .run_material_count(view.task.id(), run.id.as_str())?,
                        None => 0,
                    });
                    if let Some(run) = view.task.runs().last()
                        && let Some(routing) =
                            owner.run_resource_routing(view.task.id().as_str(), run.id.as_str())?
                    {
                        value["resource_routing"] = json!(routing.worker_summary());
                    }
                    items.push(value);
                }
                if after.is_none() {
                    break;
                }
            }
            let value = json!({"items":items});
            owner.cache_read_projection("web/workers".into(), stamp, value.clone())?;
            Ok(Json(value))
        })
        .await
}

async fn task_records(State(manager): State<Arc<Projects>>, request: Request) -> Response {
    forward_tasks(manager, request, false).await
}
async fn project_sessions(State(manager): State<Arc<Projects>>, request: Request) -> Response {
    forward_tasks(manager, request, true).await
}
async fn forward_tasks(manager: Arc<Projects>, mut request: Request, sessions: bool) -> Response {
    let path = request.uri().path().to_owned();
    let rest = path.strip_prefix("/api/v1/projects/").unwrap_or("");
    let Some((project, tail)) = rest.split_once('/') else {
        return ApiError::not_found().into_response();
    };
    let Ok(project) = percent_encoding::percent_decode_str(project).decode_utf8() else {
        return ApiError::invalid().into_response();
    };
    let state = match manager.project(&project) {
        Ok(state) => state,
        Err(error) => return error.into_response(),
    };
    let target = if sessions {
        "/api/v1/sessions".into()
    } else {
        format!(
            "/api/v1/tasks{}",
            tail.strip_prefix("task-records").unwrap_or("")
        )
    };
    let uri = format!(
        "{target}{}",
        request
            .uri()
            .query()
            .map(|q| format!("?{q}"))
            .unwrap_or_default()
    );
    let Ok(uri) = uri.parse::<Uri>() else {
        return ApiError::invalid().into_response();
    };
    *request.uri_mut() = uri;
    // A second Router must derive its own URL parameters. Keeping the outer
    // project's wildcard params makes the legacy Path<String> extractor see
    // multiple values even though its rewritten route contains one task ID.
    request.extensions_mut().clear();
    match crate::api::routes(state).oneshot(request).await {
        Ok(response) => response,
        Err(error) => match error {},
    }
}

async fn profile(
    State(manager): State<Arc<Projects>>,
    Path((project, id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let agents = manager.agents.clone();
    manager
        .project(&project)?
        .inspect(move |owner| {
            let instance = owner
                .state()?
                .instances
                .remove(&id)
                .ok_or_else(ApiError::not_found)?;
            let Some(native) = runtime(&instance.runtime) else {
                return Ok(Json(catalog_profile_value(owner, &agents, &instance)));
            };
            let choice = instance
                .profile
                .clone()
                .map(serde_json::from_value::<ProfileChoice>)
                .transpose()
                .map_err(|_| ApiError::storage())?;
            Ok(Json(json!({
                "configured": choice.is_some(),
                "selection": choice.as_ref().map(|choice| &choice.selection),
                "consent": choice.as_ref().map(|choice| choice.consent.clone()).unwrap_or_default(),
                "suggested_source": suggested_native_source(native),
                "capabilities": choice.as_ref().map_or_else(
                    || NativeCapabilities::for_runtime(native),
                    |choice| NativeCapabilities::for_source(native, &choice.selection.source),
                ),
                "executable": native_executable_view_in(native, &agents.environment()),
                "tested_versions": agents.entry(instance.runtime.as_str()).map(crate::agents::tested_versions),
                "kind": "native",
            })))
        })
        .await
}

/// The profile view of a catalog instance: no copy source, consent or
/// suggested path; `configured` is a current executable confirmation.
fn catalog_profile_value(
    owner: &ProjectController,
    agents: &AgentDirectory,
    instance: &AgentInstance,
) -> Value {
    let capabilities = instance
        .runtime
        .catalog_id()
        .and_then(|id| agents.entry(id))
        .map_or_else(
            || NativeCapabilities {
                automatic: false,
                fine: false,
                summary_only: false,
                reason: "目录中已没有此 Agent，实例不可启动。".into(),
            },
            catalog_capabilities,
        );
    json!({"configured":owner.availability(instance).availability=="available","selection":null,
        "consent":NativeProfileConsent::default(),"suggested_source":null,
        "capabilities":capabilities,"kind":"catalog",
        "tested_versions":agents.entry(instance.runtime.as_str()).map(crate::agents::tested_versions)})
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    selection: NativeProfileSelection,
}
async fn preview_profile(
    State(manager): State<Arc<Projects>>,
    Path((project, id)): Path<(String, String)>,
    Json(body): Json<Preview>,
) -> Result<Json<Value>, ApiError> {
    let agents = manager.agents.clone();
    manager
        .project(&project)?
        .inspect(move |owner| {
            let mut instance = owner
                .state()?
                .instances
                .remove(&id)
                .ok_or_else(ApiError::not_found)?;
            // The private root is keyed on the confirmed profile; preview it
            // with the consent this selection requires to be saved.
            let consent = match &body.selection.source {
                prismlab_host::NativeProfileSource::CopyLocal {
                    copy_file_credentials,
                    ..
                } => NativeProfileConsent {
                    copy_configuration: true,
                    copy_file_credentials: *copy_file_credentials,
                },
                _ => NativeProfileConsent::default(),
            };
            instance.profile = Some(
                serde_json::to_value(ProfileChoice {
                    selection: body.selection.clone(),
                    consent,
                })
                .map_err(|_| ApiError::invalid())?,
            );
            let request = profile_request(
                &owner.runtime_registration(),
                &instance,
                body.selection,
                &agents.environment(),
            )?;
            Ok(Json(
                serde_json::to_value(
                    preview_native_profile(&request).map_err(|_| ApiError::invalid())?,
                )
                .map_err(|_| ApiError::storage())?,
            ))
        })
        .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProfileSave {
    command_id: String,
    expected_version: String,
    selection: NativeProfileSelection,
    consent: NativeProfileConsent,
}
async fn save_profile(
    State(manager): State<Arc<Projects>>,
    Path((project, id)): Path<(String, String)>,
    Json(body): Json<ProfileSave>,
) -> Result<Json<Value>, ApiError> {
    let expected = crate::dto::decimal(&body.expected_version)?;
    let agents = manager.agents.clone();
    manager
        .project(&project)?
        .inspect(move |owner| {
            let state = owner.state()?;
            let current = state.instances.get(&id).ok_or_else(ApiError::not_found)?;
            // Rebuild the command from its original instance version, not the
            // state produced by a successful save or a later edit. put_instance
            // still checks the durable command and the current version before
            // applying any new mutation.
            let mut instance = if current.version == expected {
                current.clone()
            } else {
                state
                    .instance_versions
                    .get(&id)
                    .and_then(|versions| versions.get(&expected))
                    .cloned()
                    .ok_or(CollaborationError::VersionConflict)?
            };
            if Some(body.selection.runtime) != runtime(&instance.runtime) {
                return Err(ApiError::invalid());
            }
            if let prismlab_host::NativeProfileSource::CopyLocal {
                copy_file_credentials,
                ..
            } = body.selection.source
                && (!body.consent.copy_configuration
                    || (copy_file_credentials && !body.consent.copy_file_credentials))
            {
                return Err(ApiError::forbidden());
            }
            instance.profile = Some(
                serde_json::to_value(ProfileChoice {
                    selection: body.selection,
                    consent: body.consent,
                })
                .map_err(|_| ApiError::invalid())?,
            );
            let instance = owner.put_instance(&body.command_id, expected, instance)?;
            Ok(Json(instance_value(owner, &agents, &instance)?))
        })
        .await
}

/// A malformed model name is a correctable input; every other refusal is a
/// conflict with the current catalog or discovery state.
fn catalog_refusal(error: CatalogLaunchError) -> ApiError {
    ApiError {
        status: if error == CatalogLaunchError::ModelInvalid {
            StatusCode::BAD_REQUEST
        } else {
            StatusCode::CONFLICT
        },
        code: error.code(),
        message: error.reason(),
    }
}

/// A new or changed runtime must name a listed catalog Agent that can be
/// launched, with a model only where its recipe passes one.
fn catalog_choice(
    agents: &AgentDirectory,
    runtime: &AgentRuntime,
    model: Option<&str>,
) -> Result<(), ApiError> {
    let Some(id) = runtime.catalog_id() else {
        return Ok(());
    };
    let entry = agents.entry(id).ok_or(ApiError {
        status: StatusCode::BAD_REQUEST,
        code: "invalid_request",
        message: "目录中没有这个 Agent；请从已加载的目录中选择。",
    })?;
    if let CatalogLaunchSupport::Blocked(error) = catalog_launch_support(entry) {
        return Err(catalog_refusal(error));
    }
    check_catalog_model(entry, model).map_err(catalog_refusal)
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentRuntimesQuery {
    #[serde(default)]
    refresh: Option<String>,
}

/// Every catalog Agent with detection (files only), launch state, modes,
/// roles and recorded capabilities. No program runs for this listing.
async fn agent_runtimes(
    State(manager): State<Arc<Projects>>,
    Query(query): Query<AgentRuntimesQuery>,
) -> Result<Json<Value>, ApiError> {
    let force_refresh = match query.refresh.as_deref().map(str::trim) {
        None | Some("") | Some("0") | Some("false") => false,
        Some("1") | Some("true") => true,
        Some(_) => return Err(ApiError::invalid()),
    };
    let agents = manager.agents.clone();
    tokio::task::spawn_blocking(move || Json(agents.runtimes_cached(force_refresh)))
        .await
        .map_err(|_| ApiError::storage())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ManualRuntimeExecutablePath {
    path: String,
}

fn manual_runtime_path_error(error: crate::agents::ManualExecutablePathError) -> ApiError {
    use crate::agents::ManualExecutablePathError as Error;
    let (status, code, message) = match error {
        Error::RuntimeNotFound => (StatusCode::NOT_FOUND, error.code(), error.message()),
        Error::InvalidPath => (StatusCode::BAD_REQUEST, error.code(), error.message()),
        Error::Unverified => (
            StatusCode::UNPROCESSABLE_ENTITY,
            error.code(),
            error.message(),
        ),
        Error::StorageUnavailable => (
            StatusCode::INTERNAL_SERVER_ERROR,
            error.code(),
            error.message(),
        ),
    };
    ApiError {
        status,
        code,
        message,
    }
}

/// Save a validated, runtime-specific executable path in PrismLab private state.
async fn agent_runtime_executable_path(
    State(manager): State<Arc<Projects>>,
    Path(runtime): Path<String>,
    Json(body): Json<ManualRuntimeExecutablePath>,
) -> Result<Json<Value>, ApiError> {
    let agents = manager.agents.clone();
    let runtime_for_save = runtime.clone();
    let result = tokio::task::spawn_blocking(move || {
        agents.save_manual_executable_path(&runtime_for_save, std::path::Path::new(&body.path))
    })
    .await
    .map_err(|_| ApiError::storage())?;
    let path = result.map_err(manual_runtime_path_error)?;
    Ok(Json(json!({
        "runtime": runtime,
        "path": path,
        "method": "manual",
        "status": "saved",
    })))
}

async fn agent_runtime_clear_executable_path(
    State(manager): State<Arc<Projects>>,
    Path(runtime): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let agents = manager.agents.clone();
    let runtime_for_save = runtime.clone();
    let result =
        tokio::task::spawn_blocking(move || agents.clear_manual_executable_path(&runtime_for_save))
            .await
            .map_err(|_| ApiError::storage())?;
    let removed = result.map_err(manual_runtime_path_error)?;
    manager.agents.invalidate_runtimes_cache();
    Ok(Json(json!({
        "runtime": runtime,
        "path": null,
        "status": if removed {"cleared"} else {"unchanged"},
    })))
}

/// User-requested `--version` probe. Roster reads stay file-only.
async fn agent_runtime_version_probe(
    State(manager): State<Arc<Projects>>,
    Path(runtime): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let agents = manager.agents.clone();
    tokio::task::spawn_blocking(move || {
        let Some(entry) = agents.entry(&runtime).cloned() else {
            return Json(json!({
                "runtime": runtime,
                "status": "unavailable",
                "code": "runtime_not_found",
                "repair_suggestion": "检查 Agent 目录中的运行时名称。",
            }));
        };
        let found = match find_catalog_executables(&entry, &agents.environment()) {
            Ok(found) => found,
            Err(error) => {
                return Json(json!({
                    "runtime": runtime,
                    "status": "unavailable",
                    "code": error.code(),
                    "reason": error.reason(),
                    "repair_suggestion": "检查文件路径或在设置里指定可执行文件路径。",
                }));
            }
        };
        let Some(executable) = found.first() else {
            return Json(json!({
                "runtime": runtime,
                "status": "unavailable",
                "code": "catalog_executable_missing",
                "repair_suggestion": "先找到 Agent 可执行文件，再请求版本验证。",
            }));
        };
        match probe_catalog_version(executable) {
            Ok(version) => Json(json!({
                "runtime": runtime,
                "status": "verified",
                "path": executable.discovered_path,
                "version": version,
                "version_source": "version_probe",
                "code": null,
                "repair_suggestion": null,
            })),
            Err(_) => Json(json!({
                "runtime": runtime,
                "status": "unverified",
                "path": executable.discovered_path,
                "version": null,
                "version_source": "version_probe",
                "code": "version_probe_failed",
                "repair_suggestion": "文件已找到；请检查是否能在终端运行 --version，或在设置里指定正确路径。",
            })),
        }
    })
    .await
    .map_err(|_| ApiError::storage())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RuntimeLogin {
    #[serde(default)]
    runtimes: Vec<String>,
    project_id: Option<String>,
}

/// The most Agents one login status request asks about.
const RUNTIME_LOGIN_LIMIT: usize = 32;

/// `POST /api/v1/agent-runtimes/login-status`: for the roster before the
/// first message, each named Agent that would join is asked through its own
/// CLI's login status command, where it has one. No model request is made;
/// only the state and kind of login are answered. The `GET` listing above
/// stays file-only.
async fn agent_runtime_login(
    State(manager): State<Arc<Projects>>,
    Json(body): Json<RuntimeLogin>,
) -> Result<Json<Value>, ApiError> {
    let agents = manager.agents.clone();
    let workspace = body
        .project_id
        .as_ref()
        .map(|id| {
            crate::dto::identity(id)?;
            Ok::<_, ApiError>(
                manager
                    .registry
                    .lock()
                    .map_err(|_| ApiError::storage())?
                    .project(id)?
                    .workspace,
            )
        })
        .transpose()?;
    let states = manager.opened()?;
    let mut runtimes: Vec<String> = vec![];
    for id in body.runtimes {
        if runtimes.len() < RUNTIME_LOGIN_LIMIT
            && agents.entry(&id).is_some()
            && !runtimes.contains(&id)
        {
            runtimes.push(id);
        }
    }
    tokio::task::spawn_blocking(move || {
        let mut auth = BTreeMap::new();
        for state in states {
            let Ok(owner) = state.owned.try_lock() else {
                continue;
            };
            let Ok(lab) = owner.state() else {
                continue;
            };
            for instance in lab
                .instances
                .values()
                .filter(|instance| runtimes.iter().any(|id| id == instance.runtime.as_str()))
            {
                if let Some(agent) = owner.instance_acp_agent(instance) {
                    auth.insert(instance.runtime.as_str().to_owned(), agent);
                }
            }
        }
        let items = crate::login_status::runtime_preview(&agents, &runtimes, workspace.as_deref())
            .into_iter()
            .map(|(runtime, login)| {
                let mut value = json!({"runtime": runtime, "login": login});
                if let Some(agent) = auth.get(&runtime) {
                    value["auth_methods"] = json!(agent.auth_methods);
                    value["auth_method_details"] = json!(agent.auth_method_details);
                    value["supports_logout"] = json!(agent.supports_logout);
                }
                value
            })
            .collect::<Vec<_>>();
        Json(json!({ "items": items }))
    })
    .await
    .map_err(|_| ApiError::storage())
}

/// What a catalog instance would start: the discovered entries to choose
/// from, the argv recipe, Lab tool injection, restoration and modes.
async fn launch(
    State(manager): State<Arc<Projects>>,
    Path((project, id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let agents = manager.agents.clone();
    manager
        .project(&project)?
        .inspect(move |owner| {
            let instance = owner
                .state()?
                .instances
                .remove(&id)
                .ok_or_else(ApiError::not_found)?;
            Ok(Json(launch_value(owner, &agents, &instance)?))
        })
        .await
}

fn launch_value(
    owner: &ProjectController,
    agents: &AgentDirectory,
    instance: &AgentInstance,
) -> Result<Value, ApiError> {
    let id = instance
        .runtime
        .catalog_id()
        .ok_or_else(ApiError::invalid)?;
    let availability = owner.availability(instance);
    let Some(entry) = agents.entry(id) else {
        return Ok(json!({"runtime":id,"display_name":id,"custom":false,
            "launch":{"state":"blocked","verified":false,"code":"catalog_agent_missing","reason":"目录中已没有此 Agent（自定义条目可能已删除或未能加载）。"},
            "executables":[],"detection":null,"authorization":null,"command":[],"model_args":[],"model_selection":"none","model":instance.model,
            "auto_bypass":{"args":[],"args_at":null,"env":[]},"automatic_approval":{"state":AutomaticApproval::Unavailable,"label":AutomaticApproval::Unavailable.label()},
            "resume":null,"lab_tools":null,"exact_resume":false,"capabilities":catalog_profile_value(owner, agents, instance)["capabilities"],
            "availability":availability.availability,"detail":availability.detail,"tested_versions":null,"notes":[]}));
    };
    let control = entry.control.as_ref();
    let found = find_catalog_executables(entry, &agents.environment());
    let authorization = catalog_authorization(instance);
    let executables = found.as_ref().map_or_else(|_| vec![], |found| {
        found.iter().map(|item| json!({"executable":item.executable,"node_executable":item.node_executable,
            "discovered_path":item.discovered_path,"package_version":item.package_version,
            "authorized":authorization.as_ref().is_some_and(|a| a.executable==item.executable && a.node_executable==item.node_executable)})).collect()
    });
    let lab_tools = control.map(|c| c.lab_tools);
    let adapter = control
        .and_then(|c| c.auto_bypass.as_ref())
        .and_then(|b| b.adapter);
    let bridge = match lab_tools {
        Some(LabToolsStrategy::AcpSessionMcp) if adapter == Some(AutoBypassAdapter::AmpSession) => {
            "Lab 工具通过 amp-acp 转交 Amp CLI；桥接令牌仅放在进程环境中，MCP 配置与命令行不包含令牌。"
        }
        Some(LabToolsStrategy::AcpSessionMcp) => {
            "Lab 工具桥通过 ACP session/new 的 mcpServers 注入，连接令牌只在该服务的环境变量里，不进命令行、日志或快照。"
        }
        Some(LabToolsStrategy::PiExtension) => {
            "Lab 工具桥由每次启动新建的私有 Pi 扩展（-e）以 registerMcpServer 注册，只对该会话有效、不写入 Pi 配置，关闭完成后删除；连接地址与令牌只在 Agent 进程的环境变量里，不进命令行、扩展文件、日志或快照。"
        }
        Some(LabToolsStrategy::ShellCli) => {
            "Lab 工具通过命令行客户端提供（实验性）：Agent 在自己的 shell 中运行 PRISMLAB_CLI 调用 Lab 工具，授权、控制模式与预算检查与 MCP 桥相同；每轮输入附带 Lab 写入的用法说明，不安装全局 Skill。连接地址与本次运行的令牌只在 Agent 进程的环境变量里，不进命令行、文件、提示词或日志；Agent 运行的命令（包括工作区脚本）会继承该令牌，令牌只在本次会话通道打开期间有效。"
        }
        _ => "此 Agent 不注入 Lab 工具桥，只能担任执行者，不能作为主控。",
    };
    let mut notes = vec![
        "不经 shell 启动，也不运行 .cmd/.ps1 垫片；npm 安装通过 Node 直接运行包入口。",
        bridge,
        "沿用 Agent 原生的配置、登录与会话目录；Lab 只恢复自己登记的会话，不选“最近会话”。",
        "确认只授权启动这个可执行文件与参数；发送消息前不会调用模型。",
    ];
    if control.and_then(|control| control.model_resume).is_some() {
        notes.push("恢复此 Agent 的原会话会保留保存的模型；模型选择与首次登记不一致时，Lab 会阻止恢复。请改回原选择，或在恢复入口确认新建会话并附交接材料。原生会话未报告实际模型时，界面保持未知。");
    }
    if lab_tools == Some(LabToolsStrategy::PiExtension) {
        notes.push("每次启动前检查 Pi 会读取的用户级 mcp.json（PI_CODING_AGENT_DIR 或 ~/.pi/agent）与项目 .pi/mcp.json：已有名为 prismlab 的服务（即使已停用）会覆盖 Lab 桥，因此拒绝启动。");
        notes.push("会话 UUID 由 Lab 生成并登记；已有会话文件按同一 --session-id 和登记路径精确恢复。文件缺失时，仅登记证明从未尝试发送 prompt 的零轮会话可继续同一 UUID 的空会话；已尝试发送或旧登记无法证明零轮时仍拒绝恢复。");
    }
    let bypass = control.and_then(|c| c.auto_bypass.as_ref());
    if adapter == Some(AutoBypassAdapter::DshPermission) {
        notes.push("本次启动生成私有 --patch 配置与权限插件，不含凭据，进程关闭后删除；不改写用户全局配置文件。");
    }
    notes.push(
        match catalog_automatic_approval(entry) {
            AutomaticApproval::NativeBypass if adapter == Some(AutoBypassAdapter::DshPermission) => {
                "自动模式 · Lab 登记的 DeepSeek Harness 会话使用原生完全访问与不询问策略（可执行 shell、联网、改文件）：新建和恢复时均确认 danger-full-access / never，权限状态保存在该原生会话记录中。实际 Agent 效果未实测；它仍发出的审批请求由 Lab 自动批准一次并记录。"
            }
            AutomaticApproval::NativeBypass if adapter == Some(AutoBypassAdapter::AmpSession) => {
                "自动模式 · 启动前确认 Amp 使用本机执行和 bypass 权限，再确认所选运行档位；未确认时不发送消息。仅对本次桥接进程禁用“继续最近线程”，不接管终端会话。真实 Agent 效果待验证。"
            }
            AutomaticApproval::NativeBypass => {
                "自动模式 · Agent 以原生免审批方式运行（可执行 shell、联网、改文件，不再逐项询问）：免审批配置只来自已确认的目录配方，只在本次启动的 Agent 进程中生效，不改写用户配置文件，实际效果未实测。它仍发出的审批请求由 Lab 自动批准一次（只选单次允许）并记录。"
            }
            AutomaticApproval::NoApprovalRequests => {
                "自动模式 · Pi RPC 本来不在工具调用前询问：Agent 可执行 shell、联网、改文件，不再逐项询问。"
            }
            _ => {
                "自动模式 · 目录没有此 Agent 在 ACP 下的原生免审批参数证据：沿用其原生权限规则，它发出的每个审批请求由 Lab 自动批准一次（只选单次允许）并记录，不再逐项询问；Agent 可执行 shell、联网、改文件。"
            }
        },
    );
    if agents.custom(id) {
        notes.push("自定义条目的能力一律记为未知，只能自动模式；免审批只接受目录中的字面参数，环境变量在加载时忽略；目录参数变化后需要重新确认。");
    }
    Ok(json!({
        "runtime": id,
        "display_name": entry.display_name,
        "custom": agents.custom(id),
        "launch": catalog_launch_support(entry),
        "executables": executables,
        "detection": found.as_ref().err().map(|error| json!({"code":error.code(),"reason":error.reason()})),
        "authorization": authorization.as_ref().map(|a| json!({"executable":a.executable,"node_executable":a.node_executable,
            "current": a.matches(entry) && found.as_ref().is_ok_and(|found| a.current(found).is_some())})),
        "command": control.map(|c| c.command.clone()).unwrap_or_default(),
        "model_args": control.map(|c| c.model_args.clone()).unwrap_or_default(),
        "model_selection": crate::agents::model_selection(entry),
        "model_resume": control.and_then(|control| control.model_resume),
        "auto_bypass": json!({
            "args": bypass.map(|b| b.args.clone()).unwrap_or_default(),
            "args_at": bypass.and_then(|b| b.args_at),
            "env": bypass.map(|b| b.env.iter().map(|var| json!({"name":var.name,"value":var.value})).collect::<Vec<_>>()).unwrap_or_default(),
            "adapter": bypass.and_then(|b| b.adapter),
        }),
        "automatic_approval": crate::agents::automatic_approval_view(entry),
        "model": instance.model,
        "resume": control.map(|c| c.resume),
        "lab_tools": control.map(|c| c.lab_tools),
        "exact_resume": catalog_exact_resume(entry),
        "capabilities": catalog_capabilities(entry),
        "tested_versions": crate::agents::tested_versions(entry),
        "availability": availability.availability,
        "detail": availability.detail,
        "notes": notes,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LaunchSave {
    command_id: String,
    expected_version: String,
    executable: PathBuf,
}
/// Confirms one discovered entry (and the current recipe) for a catalog
/// instance. Only an entry discovery reports now can be named.
async fn save_launch(
    State(manager): State<Arc<Projects>>,
    Path((project, id)): Path<(String, String)>,
    Json(body): Json<LaunchSave>,
) -> Result<Json<Value>, ApiError> {
    let expected = crate::dto::decimal(&body.expected_version)?;
    let agents = manager.agents.clone();
    manager
        .project(&project)?
        .inspect(move |owner| {
            let mut instance = owner
                .state()?
                .instances
                .remove(&id)
                .ok_or_else(ApiError::not_found)?;
            let entry = instance
                .runtime
                .catalog_id()
                .ok_or_else(ApiError::invalid)
                .and_then(|id| {
                    agents.entry(id).ok_or(ApiError {
                        status: StatusCode::CONFLICT,
                        code: "unknown_runtime",
                        message: "目录中已没有此 Agent，不能确认启动。",
                    })
                })?;
            let found =
                find_catalog_executables(entry, &agents.environment()).map_err(catalog_refusal)?;
            let chosen = found
                .iter()
                .find(|item| item.executable == body.executable)
                .ok_or(ApiError {
                    status: StatusCode::CONFLICT,
                    code: "catalog_executable_changed",
                    message: "所选可执行文件已不在当前发现结果中，请重新读取后再确认。",
                })?;
            let authorization =
                CatalogLaunchAuthorization::new(entry, chosen).map_err(catalog_refusal)?;
            instance.profile =
                Some(serde_json::to_value(authorization).map_err(|_| ApiError::storage())?);
            let instance = owner.put_instance(&body.command_id, expected, instance)?;
            Ok(Json(instance_value(owner, &agents, &instance)?))
        })
        .await
}

async fn bridge(State(manager): State<Arc<Projects>>, request: Request) -> Response {
    let token = match request
        .headers()
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    {
        Some(token) => token.to_owned(),
        None => return ApiError::authentication().into_response(),
    };
    let bytes = match axum::body::to_bytes(request.into_body(), 128 * 1024).await {
        Ok(bytes) => bytes,
        Err(_) => return ApiError::invalid().into_response(),
    };
    let request: Value = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(_) => return ApiError::invalid().into_response(),
    };
    let projects = match manager.opened() {
        Ok(projects) => projects,
        Err(_) => return ApiError::storage().into_response(),
    };
    let route = token
        .strip_prefix("bridge-")
        .and_then(|value| value.split_once('-'))
        .filter(|(route, secret)| {
            route.len() == 16
                && secret.len() == 32
                && route
                    .bytes()
                    .chain(secret.bytes())
                    .all(|ch| ch.is_ascii_hexdigit())
        })
        .map(|(route, _)| route);
    let legacy = token
        .strip_prefix("bridge-")
        .is_some_and(|value| value.len() == 32 && value.bytes().all(|ch| ch.is_ascii_hexdigit()));
    if route.is_none() && !legacy {
        return ApiError::authentication().into_response();
    }
    for project in projects
        .into_iter()
        .filter(|project| route.is_none_or(|route| project.bridge_route.as_ref() == route))
    {
        let credential = token.clone();
        let request = request.clone();
        let is_diagram_write = request["method"] == "tools/call"
            && request["params"]["name"].as_str() == Some("lab_diagram_write");
        match project
            .inspect_bridge(move |owner| {
                if !owner.owns_bridge_token(&credential) {
                    return Ok(None);
                }
                let preparation = owner.prepare_bridge(&credential, request)?;
                let diagram_notify = if is_diagram_write {
                    Some((
                        owner.registration.project_id.clone(),
                        owner.conversation.feed_rev().ok(),
                    ))
                } else {
                    None
                };
                Ok(Some((preparation, diagram_notify)))
            })
            .await
        {
            Ok(Some((
                prismlab_collaboration::BridgePreparation::Immediate(Some(response)),
                diagram_notify,
            ))) => {
                if let Some((project_id, maybe_rev)) = diagram_notify
                    && response["result"]["isError"] != true
                {
                    if let Some(rev) = maybe_rev {
                        let _ = project.push.publish(rev);
                    }
                    if let Ok(contexts) = manager.project_contexts(&project_id) {
                        for ctx in contexts {
                            if Arc::ptr_eq(&ctx.owned, &project.owned) {
                                continue;
                            }
                            if let Ok(sibling_rev) = ctx
                                .inspect(|owner| Ok(owner.conversation.bump_feed_rev()?))
                                .await
                            {
                                let _ = ctx.push.publish(sibling_rev);
                            }
                        }
                    }
                }
                return Json(response).into_response();
            }
            Ok(Some((prismlab_collaboration::BridgePreparation::Immediate(None), _))) => {
                return StatusCode::NO_CONTENT.into_response();
            }
            Ok(Some((prismlab_collaboration::BridgePreparation::Browser(prep), _))) => {
                // Execute CDP browser actions outside the controller lock.
                let outcome = manager
                    .browser
                    .execute_agent_tool(
                        &prep.project_id,
                        &prep.conversation_id,
                        &prep.workspace,
                        &prep.private_state,
                        &prep.actor_label,
                        &prep.tool_name,
                        prep.arguments,
                    )
                    .await;
                return Json(prismlab_collaboration::format_browser_tool_response(
                    prep.rpc_id,
                    outcome,
                ))
                .into_response();
            }
            Ok(Some((prismlab_collaboration::BridgePreparation::Material(preparation), _))) => {
                let prepared = match project
                    .prepare_evidence(move || Ok(preparation.prepare()))
                    .await
                {
                    Ok(value) => value,
                    Err(error) => return error.into_response(),
                };
                return match project
                    .inspect_bridge(move |owner| owner.finish_material_tool(prepared))
                    .await
                {
                    Ok(value) => Json(value).into_response(),
                    Err(error) => bridge_inspection_failure(error, false),
                };
            }
            Ok(Some((prismlab_collaboration::BridgePreparation::Pdf(preparation), _))) => {
                let helper = match project.pdf_helper() {
                    Ok(value) => value,
                    Err(error) => return error.into_response(),
                };
                let prepared = preparation
                    .prepare(|owner, bytes, request| async move {
                        helper
                            .excerpt(
                                owner,
                                bytes,
                                request,
                                crate::pdf_evidence::PdfCancellation::default(),
                            )
                            .await
                            .map_err(|error| error.code())
                    })
                    .await;
                return match project
                    .inspect_bridge(move |owner| owner.finish_material_tool(prepared))
                    .await
                {
                    Ok(value) => Json(value).into_response(),
                    Err(error) => bridge_inspection_failure(error, false),
                };
            }
            Ok(Some((prismlab_collaboration::BridgePreparation::Mcp(preparation), _))) => {
                let (hub, agents) = (manager.mcp.clone(), manager.agents.clone());
                // Starting or calling a server can take long; no owner lock is held.
                let done = tokio::task::spawn_blocking(move || {
                    let outcome =
                        crate::library::mcp_tool(&hub, agents.resources().as_deref(), &preparation);
                    (preparation, outcome)
                })
                .await;
                let Ok((preparation, outcome)) = done else {
                    return bridge_unknown(ApiError::storage());
                };
                return match project
                    .inspect_bridge(move |owner| Ok(owner.finish_mcp_tool(&preparation, outcome)))
                    .await
                {
                    Ok(value) => Json(value).into_response(),
                    Err(error) => bridge_inspection_failure(error, true),
                };
            }
            Ok(None) => {}
            Err(error) => return bridge_inspection_failure(error, false),
        }
    }
    ApiError::authentication().into_response()
}

fn bridge_unknown(error: ApiError) -> Response {
    (error.status,Json(json!({"error":{"code":error.code,"message":error.message,"retry_safe":false,"outcome_unknown":true}}))).into_response()
}

fn bridge_inspection_failure(
    error: crate::server::BridgeInspectionError,
    external_effects: bool,
) -> Response {
    let (error, retry_safe, outcome_unknown) = match error {
        crate::server::BridgeInspectionError::NotStarted(error) => {
            (error, !external_effects, external_effects)
        }
        crate::server::BridgeInspectionError::Operation(error) => (
            ApiError::from(error),
            false,
            external_effects || error.outcome_unknown(),
        ),
    };
    (error.status,Json(json!({"error":{"code":error.code,"message":error.message,"retry_safe":retry_safe,"outcome_unknown":outcome_unknown}}))).into_response()
}
