//! Lab-owned process lifecycle: start the selected coordinator when a Project is
//! opened, and restart a process so it loads changed configuration (CONFIG
//! DESIGN §6.3). Neither path sends input or calls a model, selects a "latest"
//! native session or switches the coordinator. A session with a native
//! identity or any input resumes exactly that session; only a coordinator
//! session that has neither starts a fresh native process, inside the same Lab
//! session record. Pause, stop and missing authorization take precedence.
//!
//! Executor processes belong to one Run (closing one records that Run's exit),
//! so they are only marked here and use new configuration on their next Run.

use super::*;
use prismlab_application::SessionAttemptState;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const ENDED: &str = "原进程已结束；下次启动将使用新配置，无需重启。";
const STALE: &str = "选择重启后配置又有更新；请按最新提示重新选择。";
const SOURCE_CHANGED: &str =
    "配置来源已改变，原会话不能在新来源下恢复；请改回原来源，或重新选择主控以新建会话。";
const UNCONFIRMED: &str =
    "原会话已收到输入，但原生身份尚未确认；不会另建会话代替，请按恢复提示核对。";
const FRESH: &str =
    "此前没有对话（原会话从未建立原生会话，也未收到输入），已在同一 Lab 会话中以新进程开始。";
const CLEARED_MODEL: &str = "已清除的模型设置无法应用到已有的 Codex 会话：恢复的会话仍使用它创建时的模型，新会话才使用原生默认模型。";
const TERMINAL_HINT: &str =
    "本机配置也影响普通终端；请自行结束并重新打开相应 Agent。已运行进程是否重读配置尚待验证。";
const NOT_LOSSLESS: &str = "此 Agent 不能精确恢复原会话：重启会新建会话并附交接材料，须你确认，Lab 不会自动执行。如需加载新配置，请先停止主控，再在恢复入口确认新建会话。";
const HISTORY: usize = 32;

/// When a restart may happen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestartWhen {
    /// Only while no turn runs (`TurnActive` otherwise); also while paused.
    Now,
    /// A barrier: no new turn starts before the restart, which follows the
    /// current turn and waits while the Project is paused.
    AfterTurn,
    /// Keep the prompt; the process keeps running with its old configuration.
    Later,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestartState {
    Scheduled,
    /// The old process closed; the same Lab session is starting again.
    Restarting,
    /// The new process accepts input again in the same Lab session.
    Resumed,
    Deferred,
    Blocked,
    /// The old process closed but the new one did not start; the session is retained.
    Failed,
    /// Closure or a turn result is unknown; no second process was started.
    ReconciliationRequired,
}

/// One live Lab-owned process attempt that started before a configuration change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestartTarget {
    pub session_id: String,
    pub attempt_id: String,
    pub role: MessageAuthor,
}

/// Pending restart of an instance. Keeps change categories only: no values,
/// paths or credentials.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestartMarker {
    pub instance_id: String,
    /// Lab state version that recorded the latest change; the request's CAS token.
    pub revision: u64,
    pub categories: BTreeSet<String>,
    pub instance_change: bool,
    pub native_config: bool,
    pub applied_version: Option<u64>,
    pub targets: Vec<RestartTarget>,
}

/// A RestartInstance decision of one instance and its observed result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RestartRequest {
    pub command_id: String,
    pub instance_id: String,
    pub when: RestartWhen,
    pub target_revision: u64,
    pub instance_version: u64,
    pub state: RestartState,
    pub reason: Option<String>,
    pub session_id: Option<String>,
    pub old_attempt_id: Option<String>,
    pub new_attempt_id: Option<String>,
    /// The session had no conversation; a fresh process started inside it.
    #[serde(default)]
    pub fresh_process: bool,
    /// Kept for audit; the browser only learns whether it is confirmed.
    pub native_session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestartInput {
    pub expected_instance_version: u64,
    pub target_revision: u64,
    pub when: RestartWhen,
}

/// A confirmed write to a runtime's own configuration (the config writer's
/// `NativeConfigChanged`). `target_path` stays with the caller; the Project
/// store keeps only sanitized categories and the applied version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeConfigChange {
    pub runtime: AgentRuntime,
    pub target_path: PathBuf,
    pub categories: Vec<String>,
    pub applied_version: u64,
}

/// Running instances of the runtime: those that read the written configuration
/// are marked; the others use Lab private copies and are only reported.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct NativeConfigImpact {
    pub marked: Vec<String>,
    pub unaffected: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CoordinatorProcessState {
    Starting,
    Ready,
    Running,
    Restarting,
    Stopping,
    NeedsAttention,
    NotStarted,
}

/// Process view of the selected coordinator for the chat header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CoordinatorProcess {
    pub state: CoordinatorProcessState,
    pub reason: Option<String>,
    pub session_id: Option<String>,
    /// Claude confirms its native identity only with the first input.
    pub native_confirmed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestartRunView {
    pub task_id: String,
    pub run_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PendingRestartView {
    pub revision: String,
    pub instance_version: String,
    pub categories: Vec<String>,
    /// Non-sensitive labels of the changed categories.
    pub reason: String,
    pub native_config: bool,
    /// Reload without a restart is not verified for any runtime or version.
    pub hot_reload: &'static str,
    /// The coordinator process of this instance runs the older configuration.
    pub restartable: bool,
    /// A turn is running: `now` is unavailable and `after_turn` waits for it.
    pub turn_active: bool,
    /// Why `now`/`after_turn` cannot start a process (authorization, exit, handoff).
    pub launch_blocked: Option<&'static str>,
    /// The session has no conversation: a restart starts a fresh native process.
    pub fresh_process: bool,
    /// The runtime restores its registered session exactly. Without it a
    /// restart would need a new session with handoff material: `launch_blocked`
    /// then explains that the user decides, and nothing restarts by itself.
    pub exact_resume: bool,
    /// Executor Runs keep their launch configuration until they end.
    pub executor_runs: Vec<RestartRunView>,
    pub terminal_hint: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestartRequestView {
    pub command_id: String,
    pub when: RestartWhen,
    pub state: RestartState,
    pub reason: Option<String>,
    pub target_revision: String,
    pub session_id: Option<String>,
    pub old_attempt_id: Option<String>,
    pub new_attempt_id: Option<String>,
    pub fresh_process: bool,
    pub native_confirmed: bool,
}
impl From<&RestartRequest> for RestartRequestView {
    fn from(request: &RestartRequest) -> Self {
        Self {
            command_id: request.command_id.clone(),
            when: request.when,
            state: request.state,
            reason: request.reason.clone(),
            target_revision: request.target_revision.to_string(),
            session_id: request.session_id.clone(),
            old_attempt_id: request.old_attempt_id.clone(),
            new_attempt_id: request.new_attempt_id.clone(),
            fresh_process: request.fresh_process,
            native_confirmed: request.native_session_id.is_some(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstanceRestartView {
    pub instance_id: String,
    pub pending: Option<PendingRestartView>,
    pub request: Option<RestartRequestView>,
}

/// Process-local launch facts; never persisted.
#[derive(Default)]
pub(crate) struct Lifecycle {
    /// Lab state version after a failed auto-start, and its explanation.
    autostart_failure: Option<(u64, String)>,
}

fn sanitize_category(raw: &str) -> String {
    if !raw.is_empty()
        && raw.len() <= 32
        && raw
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        raw.into()
    } else {
        "other".into()
    }
}

fn category_label(id: &str) -> &'static str {
    match id {
        "model" => "模型",
        "reasoning_effort" => "思考档位",
        "service_tier" => "服务档位",
        "fast_mode" => "快速模式",
        "ultracode" => "Ultracode",
        "provider" => "提供方",
        "base_url" | "endpoint" => "接口地址",
        "auth" | "credential" | "api_key" => "认证",
        "profile" | "source" => "配置来源",
        "mcp" | "tools" => "工具配置",
        _ => "其他设置",
    }
}

fn reason(categories: &BTreeSet<String>) -> String {
    let mut labels = Vec::new();
    for label in categories.iter().map(|id| category_label(id)) {
        if !labels.contains(&label) {
            labels.push(label);
        }
    }
    format!("已更新：{}", labels.join("、"))
}

/// Binds the coordinator to its Lab session and completes an explicit
/// new-session recovery that was waiting for it.
pub(crate) fn bind_coordinator_session(
    state: &mut LabState,
    session: &str,
    instance: &str,
) -> Result<(), E> {
    if let Some(command) = state.coordinator_session_recovery.as_deref() {
        let recovery = state
            .session_recovery_results
            .get_mut(command)
            .ok_or(E::CorruptStore)?;
        if recovery.request.action == RecoveryAction::NewCoordinatorSession
            && recovery.instance_id == instance
            && recovery.replacement_session_id.is_none()
        {
            recovery.replacement_session_id = Some(session.into());
            state.coordinator_session_recovery = None;
        }
    }
    state
        .coordinator
        .as_mut()
        .ok_or(E::InvalidTransition)?
        .session_id = Some(session.into());
    Ok(())
}

/// Records that the given live processes started before a configuration
/// change. The revision is the Lab state version this decision commits.
pub(crate) fn mark_restart(
    state: &mut LabState,
    instance: &str,
    targets: Vec<RestartTarget>,
    categories: impl IntoIterator<Item = String>,
    applied_version: Option<u64>,
) {
    if targets.is_empty() {
        return;
    }
    let revision = state.version.saturating_add(1);
    let marker = state
        .restart_markers
        .entry(instance.into())
        .or_insert_with(|| RestartMarker {
            instance_id: instance.into(),
            revision,
            categories: BTreeSet::new(),
            instance_change: false,
            native_config: false,
            applied_version: None,
            targets: vec![],
        });
    marker.revision = revision;
    marker.categories.extend(categories);
    if applied_version.is_some() {
        marker.native_config = true;
        marker.applied_version = applied_version;
    } else {
        marker.instance_change = true;
    }
    for target in targets {
        if !marker.targets.contains(&target) {
            marker.targets.push(target);
        }
    }
}

/// A new choice replaces the instance's previous one, which stays findable
/// by its command for a bounded while.
fn record_request(state: &mut LabState, record: RestartRequest) {
    if let Some(mut previous) = state.restarts.insert(record.instance_id.clone(), record) {
        if previous.state == RestartState::Scheduled {
            previous.state = RestartState::Deferred;
            previous.reason = Some("已被之后的选择取代。".into());
        }
        state.restart_history.push(previous);
        let excess = state.restart_history.len().saturating_sub(HISTORY);
        state.restart_history.drain(..excess);
    }
}

/// An explicit stop outranks a restart the user scheduled earlier, and one
/// still confirming its old process's closure: no new process follows it.
pub(crate) fn cancel_scheduled_restarts(state: &mut LabState) {
    for request in state.restarts.values_mut() {
        if request.state == RestartState::Scheduled {
            request.state = RestartState::Blocked;
            request.reason = Some("已请求停止，排定的重启已取消；提示保留，可重新选择。".into());
        } else if request.state == RestartState::Restarting && request.new_attempt_id.is_none() {
            request.state = RestartState::Blocked;
            request.reason = Some(
                "已请求停止，进行中的重启已取消，不再启动新进程；原进程仍按停止确认关闭，之后启动即使用新配置。"
                    .into(),
            );
        }
    }
}

/// A restart past its durable intent and before its relaunch owns the close of
/// its old process: an exhausted close is that restart's
/// `reconciliation_required`, not a generic tick failure.
pub(crate) fn restart_owns_close(state: &LabState, session: &str, attempt: &str) -> bool {
    state.restarts.values().any(|request| {
        request.state == RestartState::Restarting
            && request.new_attempt_id.is_none()
            && request.session_id.as_deref() == Some(session)
            && request.old_attempt_id.as_deref() == Some(attempt)
    })
}

/// A reopened Project owns no process of the previous owner: every pending
/// marker is moot, and an unfinished restart is reported, never continued.
pub(crate) fn settle_restarts_on_open(conversation: &mut ConversationStore) -> Result<(), E> {
    let state = conversation.state()?;
    if state.restart_markers.is_empty()
        && !state.restarts.values().any(|request| {
            matches!(
                request.state,
                RestartState::Scheduled | RestartState::Restarting
            )
        })
    {
        return Ok(());
    }
    conversation.decide(
        &fresh_id("reopen-restarts-")?,
        None,
        &"reopen-restarts",
        |state| {
            state.restart_markers.clear();
            for request in state.restarts.values_mut() {
                match request.state {
                    RestartState::Scheduled => {
                        request.state = RestartState::Deferred;
                        request.reason =
                            Some("Lab 已重新打开，原进程已结束；下次启动即使用新配置。".into());
                    }
                    RestartState::Restarting => {
                        request.state = RestartState::ReconciliationRequired;
                        request.reason = Some(
                            "重启过程中 Lab 中断；如出现恢复提示请先核对原会话，旧输入不会重发。"
                                .into(),
                        );
                    }
                    _ => {}
                }
            }
            Ok(())
        },
    )?;
    Ok(())
}

impl ProjectController {
    /// Launching a process without input needs authorization but not an active
    /// Lab or turn budget: no turn and no model call follow from it.
    fn launch_blocker(&self, state: &LabState) -> Option<&'static str> {
        if self.shutdown_requested {
            Some("Lab 正在退出，不再启动 Agent 进程。")
        } else if state.pending_handoff.is_some() {
            Some("主控交接尚未完成；完成后才能启动主控进程。")
        } else if !state.authorization.native_config || !state.authorization.model_calls {
            Some("尚未授权沿用原生配置与调用模型；授权后发送消息或重新打开项目时启动。")
        } else {
            None
        }
    }

    /// The registered private root of a session serves every version of its
    /// instance with the same runtime and confirmed profile: a model edit
    /// resumes the same native session in the same root. Roots of sessions
    /// registered before the profile-keyed layout stay recognized.
    pub(crate) fn session_root_compatible(
        &self,
        state: &LabState,
        registered: &Path,
        instance: &AgentInstance,
    ) -> bool {
        let owns = |version: &AgentInstance| {
            version.runtime == instance.runtime
                && version.profile == instance.profile
                && (profile_directory(&self.runtime_registration(), version) == registered
                    || legacy_profile_directory(&self.runtime_registration(), version)
                        == registered)
        };
        owns(instance)
            || state
                .instance_versions
                .get(&instance.instance_id)
                .is_some_and(|versions| versions.values().any(owns))
    }

    /// No native identity and no input turn ever: no history can be lost.
    pub(super) fn never_initialized(&self, session: &str) -> Result<bool, E> {
        let record = self.application.session(session).map_err(app_error)?;
        Ok(record.native_session_id.is_none()
            && !self.channels.get(session).is_some_and(|c| c.confirmed)
            && !self.conversation.session_has_turns(session)?)
    }

    fn session_busy(&self, session: &str) -> Result<bool, E> {
        Ok(self
            .channels
            .get(session)
            .is_some_and(|c| c.turn.is_some() || !c.pending.is_empty() || !c.retained.is_empty())
            || self
                .conversation
                .active_turns()?
                .iter()
                .any(|turn| turn.session_id == session))
    }

    fn live_coordinator<'a>(&'a self, state: &LabState) -> Option<(&'a String, &'a ActiveChannel)> {
        let session = state.coordinator.as_ref()?.session_id.as_ref()?;
        self.channels
            .get_key_value(session)
            .filter(|(_, channel)| !channel.closed)
    }

    /// Live processes of an instance that would keep an older configuration.
    pub(crate) fn live_targets(
        &self,
        instance: &str,
        coordinator_only: bool,
    ) -> Vec<RestartTarget> {
        self.channels
            .iter()
            .filter(|(_, c)| {
                !c.closed
                    && c.context.instance.instance_id == instance
                    && (!coordinator_only || c.role == MessageAuthor::Coordinator)
            })
            .map(|(session, c)| RestartTarget {
                session_id: session.clone(),
                attempt_id: c.context.attempt_id.clone(),
                role: c.role,
            })
            .collect()
    }

    fn target_live(&self, target: &RestartTarget) -> bool {
        self.channels
            .get(&target.session_id)
            .is_some_and(|c| !c.closed && c.context.attempt_id == target.attempt_id)
    }

    /// Starts a fresh native process for the coordinator: inside `existing`,
    /// a session that never had a native identity or input, or else inside a
    /// new Lab session bound to the coordinator before the launch. A failed
    /// launch closes only its own attempt (no input was ever written) and
    /// leaves the session for the next fresh start, never an orphan record.
    pub(super) fn launch_coordinator_creation(
        &mut self,
        existing: Option<String>,
        summary_only: bool,
    ) -> Result<String, E> {
        let state = self.state()?;
        let coordinator = state.coordinator.clone().ok_or(E::InvalidTransition)?;
        let (instance, mode, restricted_builtin_tools, frozen_tools) =
            self.worker_configuration(&coordinator.instance_id, None)?;
        if self.prepare_process_capacity(&instance, false)?.is_some() {
            return Err(E::Busy);
        }
        self.take_startup_permit()?;
        let launch =
            self.factory
                .launch_observation_in(&instance, false, &self.registration.workspace);
        let attempt = fresh_id("attempt-")?;
        let permit = self.admissions.reserve(
            format!(
                "{}:{}:{attempt}",
                self.registration.project_id, self.conversation_registration.conversation_id
            ),
            &self.registration.project_id,
            &instance,
            false,
        )?;
        let checked_version = self.factory.runtime_version_checked(&instance);
        let runtime_version = checked_version
            .as_ref()
            .cloned()
            .unwrap_or_else(|_| "unprobed".into());
        let (session, private_state) = match existing {
            Some(session) => {
                let record = self.application.session(&session).map_err(app_error)?;
                if record.intent.instance != instance.instance_id
                    || !self.never_initialized(&session)?
                    || !self.session_root_compatible(
                        &state,
                        &record.intent.private_state_dir,
                        &instance,
                    )
                {
                    return Err(E::InvalidTransition);
                }
                self.session_command(
                    format!("{attempt}-retry-creation"),
                    &session,
                    SessionCommand::RetryCreation {
                        attempt: attempt.clone(),
                        runtime_version: runtime_version.clone(),
                    },
                    true,
                )?;
                (session, record.intent.private_state_dir)
            }
            None => {
                let session = fresh_id("session-")?;
                let private = profile_directory(&self.runtime_registration(), &instance);
                self.session_command(
                    format!("{attempt}-prepare"),
                    &session,
                    SessionCommand::Prepare(SessionIntent {
                        project: self.registration.project_id.clone(),
                        instance: instance.instance_id.clone(),
                        runtime: instance.runtime.as_str().into(),
                        runtime_version: runtime_version.clone(),
                        private_state_dir: private.clone(),
                        creation_attempt: attempt.clone(),
                        run_binding: None,
                    }),
                    true,
                )?;
                self.session_command(
                    format!("{attempt}-begin"),
                    &session,
                    SessionCommand::BeginCreation,
                    true,
                )?;
                self.conversation
                    .decide(&format!("{session}-bind"), None, &session, |state| {
                        bind_coordinator_session(state, &session, &instance.instance_id)
                    })?;
                (session, private)
            }
        };
        self.add_principal(
            format!("session-{attempt}"),
            Role::SessionRuntime {
                session: session.clone(),
                attempt: attempt.clone(),
                instance: instance.instance_id.clone(),
            },
        )?;
        let context = ChannelContext {
            project: self.runtime_registration(),
            instance,
            session_id: session.clone(),
            attempt_id: attempt.clone(),
            private_state,
            resume_native: None,
            bridge_url: self.bridge_url.clone(),
            bridge_token: self.mint_bridge_token()?,
            mode,
            summary_only,
            runtime_version,
            restricted_builtin_tools,
            frozen_tools,
            launch,
        };
        let started = checked_version
            .and_then(|_| self.observe_launch(&context, None))
            .and_then(|()| self.factory.start(&context));
        match started {
            Ok(channel) => {
                let mut active =
                    ActiveChannel::new(channel, context, MessageAuthor::Coordinator, None);
                active.admission = Some(permit);
                self.channels.insert(session.clone(), active);
                self.observe_tool_projection(&session)?;
                Ok(session)
            }
            Err(error) => {
                if let E::StartupClosureUnconfirmed(id) = error {
                    self.retain_unconfirmed_startup(&context, None, permit, id)?;
                    return Err(error);
                }
                self.session_command(
                    format!("{attempt}-not-started"),
                    &session,
                    SessionCommand::CloseAttempt {
                        attempt,
                        evidence: "Native launch returned an error before a channel existed; no Lab input was written. The session is kept for a later fresh start.".into(),
                    },
                    false,
                )?;
                Err(error)
            }
        }
    }

    // ----- Opening a Project: the coordinator process becomes ready -----

    /// Starts the selected coordinator's native process when a Project is
    /// opened: resumes its registered native session; a session without any
    /// conversation, or none at all, gets a fresh process. Sends no input.
    /// A blocked or failed start is reported by `coordinator_process`.
    pub fn autostart_coordinator(&mut self) -> Result<(), E> {
        let state = self.state()?;
        let Some(coordinator) = state.coordinator.clone() else {
            return Ok(());
        };
        // Re-entering the Project does not repeat a failed launch until
        // configuration or authorization change.
        if self.live_coordinator(&state).is_some()
            || self
                .lifecycle
                .autostart_failure
                .as_ref()
                .is_some_and(|(version, _)| *version == state.version)
            || self.autostart_blocker(&state)?.is_some()
        {
            return Ok(());
        }
        match self.start_coordinator_process(&state, &coordinator) {
            Ok(()) => {
                self.lifecycle.autostart_failure = None;
                Ok(())
            }
            Err(error @ (E::Storage | E::CorruptStore)) => Err(error),
            Err(error) => {
                self.lifecycle.autostart_failure = Some((
                    self.state()?.version,
                    format!(
                        "自动启动主控未成功：{error}修正配置或授权后重新打开项目，或发送消息时再试。"
                    ),
                ));
                Ok(())
            }
        }
    }

    fn start_coordinator_process(
        &mut self,
        state: &LabState,
        coordinator: &Coordinator,
    ) -> Result<(), E> {
        let instance = state
            .instances
            .get(&coordinator.instance_id)
            .ok_or(E::NotFound)?;
        // A Fine coordinator whose next batch is returned material starts as
        // SummaryOnly, as the scheduler would; an unconfirmed launch keeps it.
        let (summary, pending) =
            self.coordinator_batch(&coordinator.instance_id, state.mode, None)?;
        let summary_only =
            summary && !pending.is_empty() && self.factory.supports_summary_only(instance);
        if let Some(session) = &coordinator.session_id
            && self
                .application
                .session(session)
                .map_err(app_error)?
                .native_session_id
                .is_some()
        {
            return self.relaunch_channel(session, None, summary_only);
        }
        // The blocker admitted only a session without any conversation.
        self.launch_coordinator_creation(coordinator.session_id.clone(), summary_only)
            .map(|_| ())
    }

    fn autostart_blocker(&self, state: &LabState) -> Result<Option<String>, E> {
        let Some(coordinator) = &state.coordinator else {
            return Ok(None);
        };
        if let Some(session) = &coordinator.session_id
            && let Some(retry) = self.session_resume_retry_views()?.get(session)
        {
            return Ok(Some(format!(
                "登记会话正在自动恢复（第 {}/3 次），等待原因：{}。",
                retry["attempt"],
                retry["held"].as_str().unwrap_or("退避或原生握手")
            )));
        }
        if let Some(reason) = self.launch_blocker(state) {
            return Ok(Some(reason.into()));
        }
        let Some(instance) = state.instances.get(&coordinator.instance_id) else {
            return Ok(Some("主控实例记录不存在，请重新选择主控。".into()));
        };
        let availability = self.factory.availability(instance);
        if availability.availability != "available" {
            return Ok(Some(availability.detail.unwrap_or_else(|| {
                "主控实例当前不可启动，请核对实例配置。".into()
            })));
        }
        if !self.factory.supports_mode(instance, state.mode) {
            return Ok(Some(
                "此运行时尚不支持所选控制模式；不会降级为其他模式启动。".into(),
            ));
        }
        let Some(session) = &coordinator.session_id else {
            return Ok(None);
        };
        let record = self.application.session(session).map_err(app_error)?;
        if let Some(failure) = state.session_startup_failures.get(session)
            && failure.attempt_id == record.current_attempt().id
        {
            return Ok(Some(format!(
                "{}请按恢复提示重试原会话，或确认新建会话并附交接材料。",
                crate::diagnostics::startup_failure_message(&failure.code)
            )));
        }
        // Without exact restoration a registered conversation is not resumed
        // in place, and no replacement session starts without the user.
        if record.native_session_id.is_some() && !self.factory.exact_resume(instance) {
            return Ok(Some(NO_EXACT_RESUME.into()));
        }
        if record.current_attempt().state == SessionAttemptState::Closed
            && let Some(native) = &record.native_session_id
            && let Err(error) = self.factory.check_resume_model(
                instance,
                &record.intent.private_state_dir,
                session,
                native,
                &self.registration.workspace,
            )
        {
            return Ok(Some(error.to_string()));
        }
        if self.recovery()?.is_some()
            || self
                .recovery_items()?
                .iter()
                .any(|item| &item.session_id == session)
        {
            return Ok(Some(
                "上次主控进程或输入处理结果尚未核对；请先按恢复提示处理，旧输入不会重发。".into(),
            ));
        }
        if record.native_session_id.is_none()
            && (record.current_attempt().state != SessionAttemptState::Closed
                || !self.never_initialized(session)?)
        {
            return Ok(Some(UNCONFIRMED.into()));
        }
        let (current, _, _, _) = self.worker_configuration(&coordinator.instance_id, None)?;
        if !self.session_root_compatible(state, &record.intent.private_state_dir, &current) {
            return Ok(Some(SOURCE_CHANGED.into()));
        }
        Ok(None)
    }

    /// Process state of the selected coordinator, or `None` without one.
    pub fn coordinator_process(&self) -> Result<Option<CoordinatorProcess>, E> {
        let state = self.state()?;
        let Some(coordinator) = &state.coordinator else {
            return Ok(None);
        };
        if let Some(session) = &coordinator.session_id
            && !self
                .channels
                .get(session)
                .is_some_and(|channel| channel.failed && !channel.closed && !channel.stopping())
            && let Some(retry) = self.session_resume_retry_views()?.get(session)
        {
            return Ok(Some(CoordinatorProcess {
                state: CoordinatorProcessState::Restarting,
                reason: Some(format!(
                    "登记会话正在自动恢复（第 {}/3 次），等待原因：{}。",
                    retry["attempt"],
                    retry["held"].as_str().unwrap_or("退避或原生握手")
                )),
                session_id: Some(session.clone()),
                native_confirmed: false,
            }));
        }
        if let Some((session, channel)) = self.live_coordinator(&state) {
            let restarting = state
                .restarts
                .get(&coordinator.instance_id)
                .is_some_and(|r| {
                    r.state == RestartState::Restarting
                        && r.new_attempt_id.as_ref() == Some(&channel.context.attempt_id)
                });
            let (process, reason) = if channel.failed {
                (
                    CoordinatorProcessState::NeedsAttention,
                    Some(
                        state
                            .session_startup_failures
                            .get(session)
                            .filter(|failure| failure.attempt_id == channel.context.attempt_id)
                            .map(|failure| {
                                format!(
                                    "{}请先停止当前进程，再按恢复提示处理。",
                                    crate::diagnostics::startup_failure_message(&failure.code)
                                )
                            })
                            .unwrap_or_else(|| {
                                "主控进程状态待核对；请使用停止并按恢复提示处理。".to_owned()
                            }),
                    ),
                )
            } else if channel.closing {
                (CoordinatorProcessState::Stopping, None)
            } else if !channel.ready {
                if restarting {
                    (CoordinatorProcessState::Restarting, None)
                } else {
                    (CoordinatorProcessState::Starting, None)
                }
            } else if channel.turn.is_some() {
                (CoordinatorProcessState::Running, None)
            } else if state.control == LabControl::Paused {
                (
                    CoordinatorProcessState::Ready,
                    Some("项目已暂停，排队输入不会自动处理。".to_owned()),
                )
            } else {
                (CoordinatorProcessState::Ready, None)
            };
            return Ok(Some(CoordinatorProcess {
                state: process,
                reason,
                session_id: Some(session.clone()),
                native_confirmed: channel.confirmed,
            }));
        }
        let reason = self
            .autostart_blocker(&state)?
            .or_else(|| {
                self.lifecycle
                    .autostart_failure
                    .as_ref()
                    .filter(|(version, _)| *version == state.version)
                    .map(|(_, reason)| reason.clone())
            })
            .unwrap_or_else(|| "主控进程未运行；重新打开项目或发送消息时启动。".into());
        Ok(Some(CoordinatorProcess {
            state: CoordinatorProcessState::NotStarted,
            reason: Some(reason),
            session_id: coordinator.session_id.clone(),
            native_confirmed: false,
        }))
    }

    // ----- Configuration changes: pending restart and RestartInstance -----

    /// Entry point for a confirmed native configuration write. Running
    /// instances of that runtime whose process reads the written configuration
    /// (`ChannelFactory::reads_native_config`) are marked; others run on Lab
    /// private copies and are only reported. Idle instances use the new
    /// configuration at their next start. Duplicate notices are no-ops.
    pub fn native_config_changed(
        &mut self,
        change: &NativeConfigChange,
    ) -> Result<NativeConfigImpact, E> {
        let categories = change
            .categories
            .iter()
            .map(|category| sanitize_category(category))
            .collect::<BTreeSet<_>>();
        let state = self.state()?;
        let mut impact = NativeConfigImpact::default();
        let mut affected = vec![];
        for instance in state
            .instances
            .values()
            .filter(|instance| instance.runtime == change.runtime)
        {
            let targets = self.live_targets(&instance.instance_id, false);
            if targets.is_empty() {
                continue;
            }
            if self
                .factory
                .reads_native_config_in(instance, change, &self.registration.workspace)
                && !self.factory.native_config_reloads(
                    instance,
                    change,
                    &self.registration.workspace,
                )
            {
                impact.marked.push(instance.instance_id.clone());
                affected.push((instance.instance_id.clone(), targets));
            } else {
                impact.unaffected.push(instance.instance_id.clone());
            }
        }
        if affected.is_empty() {
            return Ok(impact);
        }
        let runtime = change.runtime.as_str();
        self.conversation.decide(
            &format!("native-config-{runtime}-{}", change.applied_version),
            None,
            &(
                "native_config_changed",
                runtime,
                change.applied_version,
                &categories,
            ),
            |state| {
                for (instance, targets) in &affected {
                    mark_restart(
                        state,
                        instance,
                        targets.clone(),
                        categories.iter().cloned(),
                        Some(change.applied_version),
                    );
                }
                Ok(())
            },
        )?;
        Ok(impact)
    }

    fn restart_target(&self, state: &LabState, marker: &RestartMarker) -> Option<RestartTarget> {
        let session = state
            .coordinator
            .as_ref()
            .filter(|c| c.instance_id == marker.instance_id)?
            .session_id
            .as_ref()?;
        marker
            .targets
            .iter()
            .find(|t| {
                t.role == MessageAuthor::Coordinator
                    && &t.session_id == session
                    && self.target_live(t)
            })
            .cloned()
    }

    /// RestartInstance: a safe shutdown of the coordinator process followed by a
    /// cold resume of the same registered native session (or, for a session
    /// without any conversation, a fresh process in it). The marker revision
    /// and instance version form the CAS; a replay returns that command's record.
    pub fn restart_instance(
        &mut self,
        command: &str,
        instance: &str,
        input: RestartInput,
    ) -> Result<RestartRequest, E> {
        valid_id(command)?;
        valid_id(instance)?;
        let request = ("restart_instance", instance, &input);
        if self.conversation.decision_replay(command, None, &request)? {
            let state = self.state()?;
            return state
                .restarts
                .values()
                .chain(&state.restart_history)
                .find(|record| record.command_id == command)
                .cloned()
                .ok_or(E::NotFound);
        }
        self.ensure_handoff_idle()?;
        let state = self.state()?;
        let current = state.instances.get(instance).ok_or(E::NotFound)?;
        let marker = state
            .restart_markers
            .get(instance)
            .ok_or(E::VersionConflict)?;
        if current.version != input.expected_instance_version
            || marker.revision != input.target_revision
        {
            return Err(E::VersionConflict);
        }
        if state
            .restarts
            .get(instance)
            .is_some_and(|r| r.state == RestartState::Restarting)
        {
            // A restart past its safe shutdown keeps its real state.
            return Err(E::InvalidTransition);
        }
        let target = self.restart_target(&state, marker);
        if input.when != RestartWhen::Later && target.is_some() {
            if self.shutdown_requested {
                return Err(E::InvalidTransition);
            }
            if !state.authorization.native_config || !state.authorization.model_calls {
                return Err(E::AuthorizationRequired);
            }
            if input.when == RestartWhen::Now
                && let Some(target) = &target
                && self.session_busy(&target.session_id)?
            {
                return Err(E::TurnActive);
            }
        }
        let (status, reason) = match (input.when, &target) {
            (_, None) => (
                RestartState::Deferred,
                Some("此实例当前没有运行中的主控进程，下次启动即使用新配置；执行者运行中不重启，下一次获准运行使用新配置。".into()),
            ),
            (RestartWhen::Later, Some(_)) => (
                RestartState::Deferred,
                Some("已选择稍后重启；提示保留，原进程继续使用旧配置。".into()),
            ),
            _ => (RestartState::Scheduled, None),
        };
        let record = RestartRequest {
            command_id: command.into(),
            instance_id: instance.into(),
            when: input.when,
            target_revision: input.target_revision,
            instance_version: input.expected_instance_version,
            state: status,
            reason,
            session_id: target.as_ref().map(|t| t.session_id.clone()),
            old_attempt_id: target.map(|t| t.attempt_id),
            new_attempt_id: None,
            fresh_process: false,
            native_session_id: None,
        };
        self.conversation.decide(command, None, &request, |state| {
            if state.pending_handoff.is_some() {
                return Err(E::CoordinatorLocked);
            }
            if state.restart_markers.get(instance).map(|m| m.revision)
                != Some(input.target_revision)
                || state.instances.get(instance).map(|i| i.version)
                    != Some(input.expected_instance_version)
            {
                return Err(E::VersionConflict);
            }
            record_request(state, record.clone());
            Ok(())
        })?;
        if record.state == RestartState::Scheduled {
            self.process_restarts()?;
        }
        self.state()?
            .restarts
            .remove(instance)
            .ok_or(E::CorruptStore)
    }

    /// Restart prompts and results for the chat page. Executor processes are
    /// listed for information; only the coordinator process restarts here.
    pub fn instance_restarts(&self) -> Result<Vec<InstanceRestartView>, E> {
        let state = self.state()?;
        let live_attempt = self
            .live_coordinator(&state)
            .map(|(_, channel)| channel.context.attempt_id.clone());
        let launch_blocked = self.launch_blocker(&state);
        let ids = state
            .restart_markers
            .keys()
            .chain(state.restarts.keys())
            .cloned()
            .collect::<BTreeSet<_>>();
        let mut views = vec![];
        for id in ids {
            let marker = state
                .restart_markers
                .get(&id)
                .filter(|m| m.targets.iter().any(|t| self.target_live(t)));
            let pending = match marker {
                Some(marker) => {
                    let target = self.restart_target(&state, marker);
                    let (turn_active, fresh_process) = match &target {
                        Some(target) => (
                            self.session_busy(&target.session_id)?,
                            self.never_initialized(&target.session_id)?,
                        ),
                        None => (false, false),
                    };
                    // DESIGN §8: without exact restoration a restart would lose
                    // the conversation, so it is never started from here.
                    let exact_resume = state
                        .instances
                        .get(&id)
                        .is_none_or(|instance| self.factory.exact_resume(instance));
                    let model_blocked = match (&target, state.instances.get(&id)) {
                        (Some(target), Some(instance)) if !fresh_process => {
                            self.model_restart_blocker(instance, &target.session_id)?
                        }
                        _ => None,
                    };
                    let launch_blocked = launch_blocked
                        .or((target.is_some() && !fresh_process && !exact_resume)
                            .then_some(NOT_LOSSLESS))
                        .or(model_blocked);
                    let categories: Vec<String> = marker.categories.iter().cloned().collect();
                    let hot_reload = state.instances.get(&id).map_or("unknown", |instance| {
                        self.factory
                            .hot_reload_state(instance, &categories, marker.native_config)
                    });
                    Some(PendingRestartView {
                        revision: marker.revision.to_string(),
                        instance_version: state
                            .instances
                            .get(&id)
                            .map(|i| i.version.to_string())
                            .unwrap_or_default(),
                        categories,
                        reason: reason(&marker.categories),
                        native_config: marker.native_config,
                        hot_reload,
                        restartable: target.is_some(),
                        turn_active,
                        launch_blocked,
                        fresh_process,
                        exact_resume,
                        executor_runs: marker
                            .targets
                            .iter()
                            .filter(|t| t.role == MessageAuthor::Executor && self.target_live(t))
                            .filter_map(|t| self.channels.get(&t.session_id)?.worker.as_ref())
                            .map(|worker| RestartRunView {
                                task_id: worker.task_id.clone(),
                                run_id: worker.run_id.clone(),
                            })
                            .collect(),
                        terminal_hint: marker.native_config.then_some(TERMINAL_HINT),
                    })
                }
                None => None,
            };
            let request = state
                .restarts
                .get(&id)
                .filter(|request| match (&pending, marker) {
                    // The choice made for the latest change, or a restart
                    // still in flight while a newer change waits.
                    (Some(_), Some(marker)) => {
                        request.target_revision == marker.revision
                            || request.state == RestartState::Restarting
                    }
                    // No pending change: an unfinished or unsuccessful result,
                    // or a completed one with a note, while it is current.
                    _ => match request.state {
                        RestartState::Scheduled | RestartState::Restarting => true,
                        RestartState::Blocked
                        | RestartState::Failed
                        | RestartState::ReconciliationRequired => {
                            live_attempt.is_none()
                                || live_attempt == request.old_attempt_id
                                || live_attempt == request.new_attempt_id
                        }
                        RestartState::Resumed => {
                            request.reason.is_some() && live_attempt == request.new_attempt_id
                        }
                        RestartState::Deferred => false,
                    },
                })
                .map(RestartRequestView::from);
            if pending.is_some() || request.is_some() {
                views.push(InstanceRestartView {
                    instance_id: id,
                    pending,
                    request,
                });
            }
        }
        Ok(views)
    }

    /// The after-turn barrier: no turn starts on a session whose restart is due.
    pub(crate) fn restart_barrier(&self, session: &str) -> Result<bool, E> {
        Ok(self.state()?.restarts.values().any(|request| {
            request.state == RestartState::Scheduled
                && request.session_id.as_deref() == Some(session)
        }))
    }

    fn update_restart(
        &mut self,
        instance: &str,
        command: &str,
        status: RestartState,
        reason: Option<String>,
        apply: impl FnOnce(&mut RestartRequest),
    ) -> Result<(), E> {
        self.conversation.decide(
            &fresh_id("restart-progress-")?,
            None,
            &(instance, command, status),
            |state| {
                if let Some(request) = state
                    .restarts
                    .get_mut(instance)
                    .filter(|request| request.command_id == command)
                {
                    request.state = status;
                    request.reason = reason;
                    apply(request);
                }
                Ok(())
            },
        )?;
        Ok(())
    }

    /// Advances scheduled and in-flight restarts and drops marker targets
    /// whose process has ended. Runs before scheduling in every tick.
    pub(crate) fn process_restarts(&mut self) -> Result<(), E> {
        let state = self.state()?;
        let dead = state
            .restart_markers
            .values()
            .flat_map(|m| &m.targets)
            .filter(|t| !self.target_live(t))
            .cloned()
            .collect::<Vec<_>>();
        if !dead.is_empty() {
            self.conversation
                .decide(&fresh_id("restart-markers-")?, None, &dead, |state| {
                    for marker in state.restart_markers.values_mut() {
                        marker.targets.retain(|t| !dead.contains(t));
                    }
                    state.restart_markers.retain(|_, m| !m.targets.is_empty());
                    Ok(())
                })?;
        }
        for request in state.restarts.into_values() {
            match request.state {
                RestartState::Scheduled => self.advance_restart(request)?,
                RestartState::Restarting => self.check_restarting(request)?,
                _ => {}
            }
        }
        Ok(())
    }

    fn restart_blocker(
        &self,
        request: &RestartRequest,
        session: &str,
    ) -> Result<Option<&'static str>, E> {
        let state = self.state()?;
        if let Some(reason) = self.launch_blocker(&state) {
            return Ok(Some(reason));
        }
        if state
            .restart_markers
            .get(&request.instance_id)
            .is_some_and(|m| m.revision > request.target_revision)
        {
            return Ok(Some(STALE));
        }
        if state.coordinator.as_ref().is_none_or(|c| {
            c.instance_id != request.instance_id || c.session_id.as_deref() != Some(session)
        }) {
            return Ok(Some("此会话已不是当前主控会话；未重启。"));
        }
        let record = self.application.session(session).map_err(app_error)?;
        if record.native_session_id.is_none() && !self.never_initialized(session)? {
            return Ok(Some(UNCONFIRMED));
        }
        let (current, _, _, _) = self.worker_configuration(&request.instance_id, None)?;
        if !self.session_root_compatible(&state, &record.intent.private_state_dir, &current) {
            return Ok(Some(SOURCE_CHANGED));
        }
        if !self.never_initialized(session)? && !self.factory.exact_resume(&current) {
            return Ok(Some(NOT_LOSSLESS));
        }
        self.model_restart_blocker(&current, session)
    }

    fn model_restart_blocker(
        &self,
        current: &AgentInstance,
        session: &str,
    ) -> Result<Option<&'static str>, E> {
        let record = self.application.session(session).map_err(app_error)?;
        if let Some(native) = &record.native_session_id {
            match self.factory.check_resume_model(
                current,
                &record.intent.private_state_dir,
                session,
                native,
                &self.registration.workspace,
            ) {
                Err(E::ResumeModelChanged) => {
                    return Ok(Some(
                        "此 Agent 的原会话保留原模型，重启不能应用新模型。请恢复原选择，或停止当前会话后在恢复入口确认新建会话并附交接材料。",
                    ));
                }
                Err(E::ResumeModelUnregistered) => {
                    return Ok(Some(
                        "无法核对原会话的模型登记，暂不能重启。请核对 Lab 私有登记，或停止后在恢复入口确认新建会话并附交接材料。",
                    ));
                }
                Err(error) => return Err(error),
                Ok(()) => {}
            }
        }
        Ok(None)
    }

    fn advance_restart(&mut self, request: RestartRequest) -> Result<(), E> {
        let (instance, command) = (request.instance_id.clone(), request.command_id.clone());
        let session = request.session_id.clone().unwrap_or_default();
        let Some((failed, closing)) = self
            .channels
            .get(&session)
            .filter(|c| !c.closed && Some(&c.context.attempt_id) == request.old_attempt_id.as_ref())
            .map(|c| (c.failed, c.closing))
        else {
            return self.update_restart(
                &instance,
                &command,
                RestartState::Deferred,
                Some(ENDED.into()),
                |_| {},
            );
        };
        if failed {
            return self.update_restart(
                &instance,
                &command,
                RestartState::ReconciliationRequired,
                Some("原进程状态待核对；未启动第二个进程。请使用停止并按恢复提示核对。".into()),
                |_| {},
            );
        }
        // Decided before waiting: a barrier that cannot end in a restart must
        // not hold back the next input, which may be what confirms the session.
        if let Some(reason) = self.restart_blocker(&request, &session)? {
            return self.update_restart(
                &instance,
                &command,
                RestartState::Blocked,
                Some(reason.into()),
                |_| {},
            );
        }
        // Pause outranks a restart chosen for after the turn; it stays due,
        // and its barrier holds, until the Project resumes. An explicit `now`
        // may still restart the process: that sends no input.
        if closing
            || self.session_busy(&session)?
            || request.when == RestartWhen::AfterTurn && self.state()?.control == LabControl::Paused
        {
            return Ok(());
        }
        // The intent is durable before the shutdown it causes.
        self.update_restart(&instance, &command, RestartState::Restarting, None, |_| {})?;
        self.close_for_restart(&request, &session)
    }

    /// One bounded close step of the old process. The close may span several
    /// ticks (the request stays `restarting`, the process `stopping`); the
    /// relaunch follows only a confirmed closure, never overlapping the old
    /// process. An exhausted or failed close starts no second process.
    fn close_for_restart(&mut self, request: &RestartRequest, session: &str) -> Result<(), E> {
        match self.close_channel(session) {
            Ok(Closure::Stopping) => Ok(()),
            Ok(Closure::Closed) => self.relaunch_after_close(request, session),
            Err(error) => self.update_restart(
                &request.instance_id,
                &request.command_id,
                RestartState::ReconciliationRequired,
                Some(format!(
                    "未能确认原进程已完全关闭（{error}）；未启动第二个进程。请使用停止并核对原进程。"
                )),
                |_| {},
            ),
        }
    }

    /// After a confirmed closure of the old process: the same Lab session
    /// resumes, or, without any conversation, starts fresh in the same record.
    fn relaunch_after_close(&mut self, request: &RestartRequest, session: &str) -> Result<(), E> {
        let (instance, command) = (request.instance_id.as_str(), request.command_id.as_str());
        let Some((summary_only, old_model, runtime)) = self
            .channels
            .get(session)
            .filter(|c| c.closed && Some(&c.context.attempt_id) == request.old_attempt_id.as_ref())
            .map(|c| {
                (
                    c.context.summary_only,
                    c.context.instance.model.clone(),
                    c.context.instance.runtime.clone(),
                )
            })
        else {
            return Ok(());
        };
        if self
            .conversation
            .active_turns()?
            .iter()
            .any(|turn| turn.session_id == session)
        {
            return self.update_restart(
                instance,
                command,
                RestartState::ReconciliationRequired,
                Some("关闭时仍有轮次结果未知；未启动新进程，请按恢复提示核对。".into()),
                |_| {},
            );
        }
        // Checked again after the close: a newer change, another coordinator
        // or Lab exit while the old process was stopping ends the old intent.
        if let Some(reason) = self.restart_blocker(request, session)? {
            return self.update_restart(
                instance,
                command,
                RestartState::Blocked,
                Some(format!("{reason}原进程已安全关闭，下次启动将使用新配置。")),
                |_| {},
            );
        }
        let fresh = self.never_initialized(session)?;
        let started = if fresh {
            self.launch_coordinator_creation(Some(session.to_owned()), summary_only)
                .map(|_| ())
        } else {
            self.relaunch_channel(session, None, summary_only)
        };
        match started {
            Ok(()) => {
                let attempt = self
                    .channels
                    .get(session)
                    .map(|c| c.context.attempt_id.clone());
                // Codex resumes its thread without a model override when the
                // model was cleared, so the thread keeps its creation model,
                // unless the launch named the Lab channel's provider and model
                // explicitly (CONFIG DESIGN §6.3).
                let explicit = self
                    .channels
                    .get(session)
                    .is_some_and(|c| c.context.launch.requested_provider.is_some());
                let cleared = !fresh
                    && !explicit
                    && runtime == AgentRuntime::Codex
                    && old_model.is_some()
                    && self.worker_configuration(instance, None)?.0.model.is_none();
                let note = if fresh {
                    Some(FRESH.into())
                } else {
                    cleared.then(|| CLEARED_MODEL.into())
                };
                self.update_restart(instance, command, RestartState::Restarting, note, |r| {
                    r.new_attempt_id = attempt;
                    r.fresh_process = fresh;
                })?;
                // An InputReady queued before this record existed is settled here.
                self.check_restarting(
                    self.state()?
                        .restarts
                        .remove(instance)
                        .ok_or(E::CorruptStore)?,
                )
            }
            Err(E::Busy) => Ok(()),
            Err(error) => self.update_restart(
                instance,
                command,
                RestartState::Failed,
                Some(if fresh {
                    format!(
                        "原进程已安全关闭，但以新进程启动未成功：{error}同一 Lab 会话已保留，下次启动会再以新进程开始；不会另建会话或更换主控。"
                    )
                } else {
                    format!(
                        "原进程已安全关闭，但恢复同一 Lab 会话未成功：{error}会话与材料已保留；不会另建会话或更换主控。"
                    )
                }),
                |r| r.fresh_process = fresh,
            ),
        }
    }

    fn check_restarting(&mut self, request: RestartRequest) -> Result<(), E> {
        let session = request.session_id.clone().unwrap_or_default();
        if self
            .state()?
            .session_resume_retries
            .get(&session)
            .is_some_and(|retry| {
                retry.instance_id == request.instance_id
                    && (request.new_attempt_id.as_ref() == Some(&retry.failed_attempt_id)
                        || request.new_attempt_id.as_ref().is_some_and(|attempt| {
                            retry.started_attempt_id.as_ref() == Some(attempt)
                        }))
            })
        {
            return Ok(());
        }
        if request.new_attempt_id.is_none() {
            // Past the durable intent, before the relaunch: the close of the
            // old process may still be in progress.
            let old = self
                .channels
                .get(&session)
                .filter(|c| Some(&c.context.attempt_id) == request.old_attempt_id.as_ref())
                .map(|c| (c.closed, c.failed && !c.stopping()));
            return match old {
                Some((true, _)) => self.relaunch_after_close(&request, &session),
                Some((false, true)) => self.update_restart(
                    &request.instance_id,
                    &request.command_id,
                    RestartState::ReconciliationRequired,
                    Some("原进程状态待核对；未启动第二个进程。请使用停止并按恢复提示核对。".into()),
                    |_| {},
                ),
                Some((false, false)) => self.close_for_restart(&request, &session),
                // Interrupted between the durable intent and its launch.
                None => Ok(()),
            };
        }
        let Some(channel) = self.channels.get(&session).filter(|c| {
            !c.closed && Some(&c.context.attempt_id) == request.new_attempt_id.as_ref()
        }) else {
            return self.update_restart(
                &request.instance_id,
                &request.command_id,
                RestartState::Failed,
                Some("新进程在就绪前已结束；会话已保留，请按恢复提示核对后再启动。".into()),
                |_| {},
            );
        };
        if channel.failed {
            return self.update_restart(
                &request.instance_id,
                &request.command_id,
                RestartState::ReconciliationRequired,
                Some("新进程状态待核对；未启动其他进程，请按恢复提示处理。".into()),
                |_| {},
            );
        }
        if channel.ready {
            self.restart_input_ready(&session)?;
        }
        Ok(())
    }

    /// The new process accepts input: the restart is complete. Its native
    /// identity is the registered one (or, for a fresh process, confirmed with
    /// its first input); nothing is claimed about provider or model until an
    /// actual turn reports them.
    pub(crate) fn restart_input_ready(&mut self, session: &str) -> Result<(), E> {
        let Some(attempt) = self
            .channels
            .get(session)
            .map(|c| c.context.attempt_id.clone())
        else {
            return Ok(());
        };
        let Some(request) = self.state()?.restarts.into_values().find(|r| {
            r.state == RestartState::Restarting
                && r.new_attempt_id.as_ref() == Some(&attempt)
                && r.session_id.as_deref() == Some(session)
        }) else {
            return Ok(());
        };
        let native = self
            .application
            .session(session)
            .map_err(app_error)?
            .native_session_id;
        let reason = request.reason.clone();
        self.update_restart(
            &request.instance_id,
            &request.command_id,
            RestartState::Resumed,
            reason,
            |r| r.native_session_id = native,
        )
    }
}
