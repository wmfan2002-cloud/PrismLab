//! Explicit native sign-in handoff. HTTP names an Agent and, optionally, one
//! already-open Lab instance. Only a newly resolved fixed command can launch.
//! The desktop owns the terminal; it is not a Lab task, turn or native session.

use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    extract::{
        Path, Query, State,
        rejection::{JsonRejection, QueryRejection},
    },
    http::StatusCode,
    routing::get,
};
use prismlab_collaboration::{AgentInstance, ProjectController, ProjectRegistration};
use prismlab_host::{
    LoginTerminalPlanError, NativeExecutable, NativeLoginTerminalPlan, NativeProfileSource,
    agent_config::{AppliedChannelState, ConfigRuntime},
    catalog_login_terminal_plan, direct_native_source, discover_native_executable_in,
    find_catalog_executables, native_login_terminal_plan,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    agents::AgentDirectory,
    error::ApiError,
    native::{catalog_authorization, profile_choice, profile_request, runtime},
    projects::Projects,
    server::AppState,
    workspace_index::path_text,
};

pub(crate) fn routes() -> Router<Arc<Projects>> {
    Router::new().route(
        "/api/v1/agent-runtimes/{runtime}/login-terminal",
        get(preview).post(open),
    )
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Scope {
    project_id: Option<String>,
    conversation_id: Option<String>,
    instance_id: Option<String>,
}

impl Scope {
    fn validate(&self) -> Result<(), ApiError> {
        for value in [&self.project_id, &self.conversation_id, &self.instance_id]
            .into_iter()
            .flatten()
        {
            crate::dto::identity(value)?;
        }
        if self.project_id.is_none()
            && (self.conversation_id.is_some() || self.instance_id.is_some())
        {
            return Err(ApiError::invalid());
        }
        Ok(())
    }
}

struct Selection {
    workspace: PathBuf,
    registration: Option<ProjectRegistration>,
    instance: Option<AgentInstance>,
}

fn scope_state(manager: &Projects, scope: &Scope) -> Result<Option<AppState>, ApiError> {
    scope.validate()?;
    scope
        .project_id
        .as_ref()
        .map(|project| match &scope.conversation_id {
            Some(conversation) => manager.conversation(project, conversation),
            None => manager.project(project),
        })
        .transpose()
}

fn owner_selection(
    owner: &ProjectController,
    scope: &Scope,
    runtime_id: &str,
) -> Result<Selection, ApiError> {
    let instance = scope
        .instance_id
        .as_ref()
        .map(|id| {
            let instance = owner
                .state()?
                .instances
                .get(id)
                .cloned()
                .ok_or_else(ApiError::not_found)?;
            if instance.runtime.as_str() != runtime_id {
                return Err(ApiError::invalid());
            }
            Ok(instance)
        })
        .transpose()?;
    Ok(Selection {
        workspace: owner.registration.workspace.clone(),
        registration: Some(owner.runtime_registration()),
        instance,
    })
}

fn direct_selection(agents: &AgentDirectory) -> Result<Selection, ApiError> {
    Ok(Selection {
        workspace: agents
            .environment()
            .home
            .filter(|path| path.is_absolute())
            .ok_or_else(|| plan_error(LoginTerminalPlanError::ConfigurationSourceUnavailable))?,
        registration: None,
        instance: None,
    })
}

async fn selection(
    manager: &Projects,
    scope: &Scope,
    runtime_id: &str,
) -> Result<Selection, ApiError> {
    let Some(state) = scope_state(manager, scope)? else {
        return direct_selection(&manager.agents);
    };
    let scope = scope.clone();
    let runtime_id = runtime_id.to_owned();
    state
        .inspect(move |owner| owner_selection(owner, &scope, &runtime_id))
        .await
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfigurationSource {
    label: String,
    path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Preview {
    runtime: String,
    platform: String,
    supported: bool,
    code: Option<String>,
    detail: Option<String>,
    scope: Scope,
    source_kind: String,
    instance_version: Option<String>,
    installed_version: Option<String>,
    command: Option<String>,
    executable: Option<String>,
    arguments: Vec<String>,
    working_directory: String,
    configuration_sources: Vec<ConfigurationSource>,
    instruction: Option<String>,
    source_url: Option<String>,
    checked_at: Option<String>,
}

fn plan_error(error: LoginTerminalPlanError) -> ApiError {
    ApiError {
        status: StatusCode::UNPROCESSABLE_ENTITY,
        code: error.code(),
        message: error.message(),
    }
}

fn preview_stale() -> ApiError {
    ApiError {
        status: StatusCode::CONFLICT,
        code: "login_terminal_preview_stale",
        message: "程序或配置来源已经变化，请刷新登录终端信息后重新打开。",
    }
}

fn source_kind(source: &NativeProfileSource) -> &'static str {
    match source {
        NativeProfileSource::DirectLocal => "direct_local",
        NativeProfileSource::PrivateLogin => "private_login",
        NativeProfileSource::EnvironmentOnly => "environment_only",
        NativeProfileSource::CopyLocal { .. } => "copy_local",
    }
}

fn configuration_channel(
    agents: &AgentDirectory,
    runtime_id: &str,
    direct: bool,
) -> Result<(), ApiError> {
    if !direct {
        return Ok(());
    }
    let Ok(runtime) = serde_json::from_value::<ConfigRuntime>(json!(runtime_id)) else {
        return Ok(());
    };
    match agents.channels().state(runtime) {
        Some(AppliedChannelState::Active(_)) => Err(ApiError {
            status: StatusCode::CONFLICT,
            code: "login_terminal_channel_managed",
            message: "此 Agent 正在使用工作台渠道，请在渠道设置中核对密钥与认证。",
        }),
        Some(
            AppliedChannelState::Pending
            | AppliedChannelState::Drifted
            | AppliedChannelState::ChannelChanged,
        ) => Err(ApiError {
            status: StatusCode::CONFLICT,
            code: "login_terminal_channel_needs_review",
            message: "此 Agent 的渠道配置需要核对，请先处理渠道状态后再打开登录终端。",
        }),
        _ => Ok(()),
    }
}

/// Re-resolves discovery and the exact selected profile, without running a
/// status probe or creating any source. A stale catalog confirmation refuses.
fn resolve(
    agents: &AgentDirectory,
    runtime_id: &str,
    selected: &Selection,
) -> Result<(NativeLoginTerminalPlan, String, Option<String>), ApiError> {
    let entry = agents.entry(runtime_id).ok_or_else(ApiError::not_found)?;
    if agents.custom(runtime_id) {
        return Err(plan_error(LoginTerminalPlanError::CommandNotVerified));
    }
    if !matches!(
        runtime_id,
        "claude" | "codex" | "opencode" | "pi" | "kimi" | "antigravity"
    ) {
        return Err(plan_error(LoginTerminalPlanError::CommandNotVerified));
    }
    let environment = agents.environment();
    if matches!(runtime_id, "claude" | "codex") {
        let native = runtime(
            &prismlab_collaboration::AgentRuntime::parse(runtime_id)
                .ok_or_else(ApiError::invalid)?,
        )
        .ok_or_else(ApiError::invalid)?;
        let (source, executable, isolated_root, direct) = if let Some(instance) = &selected.instance
        {
            let choice = profile_choice(instance).ok_or_else(|| {
                plan_error(LoginTerminalPlanError::ConfigurationSourceUnavailable)
            })?;
            if choice.selection.runtime != native {
                return Err(ApiError::invalid());
            }
            let request = profile_request(
                selected
                    .registration
                    .as_ref()
                    .ok_or_else(ApiError::invalid)?,
                instance,
                choice.selection.clone(),
                &environment,
            )?;
            (
                choice.selection.source,
                NativeExecutable {
                    executable: request.executable,
                    node_executable: request.node_executable,
                    runtime_version: request.runtime_version,
                },
                Some(request.private_native_root),
                request.direct_root,
            )
        } else {
            (
                NativeProfileSource::DirectLocal,
                discover_native_executable_in(native, &environment)
                    .map_err(|_| plan_error(LoginTerminalPlanError::ExecutableUnavailable))?,
                None,
                direct_native_source(native, &environment),
            )
        };
        configuration_channel(
            agents,
            runtime_id,
            source == NativeProfileSource::DirectLocal,
        )?;
        let kind = source_kind(&source);
        let plan = native_login_terminal_plan(
            native,
            &source,
            &executable,
            isolated_root.as_deref(),
            direct.as_ref(),
            &environment,
            &selected.workspace,
        )
        .map_err(plan_error)?;
        return Ok((plan, kind.into(), executable.runtime_version));
    }
    configuration_channel(agents, runtime_id, true)?;
    let found = find_catalog_executables(entry, &environment)
        .map_err(|_| plan_error(LoginTerminalPlanError::ExecutableUnavailable))?;
    let executable = if let Some(instance) = &selected.instance {
        let authorization = catalog_authorization(instance).ok_or(ApiError {
            status: StatusCode::CONFLICT,
            code: "catalog_authorization_stale",
            message: "请先确认此实例的当前启动程序，再打开登录终端。",
        })?;
        if authorization.agent != runtime_id || !authorization.matches(entry) {
            return Err(ApiError {
                status: StatusCode::CONFLICT,
                code: "catalog_authorization_stale",
                message: "实例的启动确认已经变化，请重新核对启动程序。",
            });
        }
        authorization
            .current(&found)
            .cloned()
            .ok_or_else(|| plan_error(LoginTerminalPlanError::ExecutableUnavailable))?
    } else {
        let [only] = found.as_slice() else {
            return Err(ApiError {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                code: "login_terminal_executable_ambiguous",
                message: "发现了多个安装入口，请在实例配置中确认所用程序后打开登录终端。",
            });
        };
        only.clone()
    };
    let plan = catalog_login_terminal_plan(entry, &executable, &environment, &selected.workspace)
        .map_err(plan_error)?;
    Ok((plan, "direct_local".into(), executable.package_version))
}

fn plan_view(
    runtime_id: &str,
    scope: Scope,
    selected: &Selection,
    result: &Result<(NativeLoginTerminalPlan, String, Option<String>), ApiError>,
) -> Preview {
    let mut preview = Preview {
        runtime: runtime_id.into(),
        platform: if cfg!(windows) {
            "windows"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else {
            "linux"
        }
        .into(),
        supported: false,
        code: None,
        detail: None,
        scope,
        source_kind: selected.instance.as_ref().map_or_else(
            || "direct_local".into(),
            |instance| {
                profile_choice(instance)
                    .map(|choice| source_kind(&choice.selection.source).into())
                    .unwrap_or_else(|| {
                        if catalog_authorization(instance).is_some() {
                            "direct_local".into()
                        } else {
                            "unknown".into()
                        }
                    })
            },
        ),
        instance_version: selected
            .instance
            .as_ref()
            .map(|instance| instance.version.to_string()),
        installed_version: None,
        command: None,
        executable: None,
        arguments: vec![],
        working_directory: path_text(&selected.workspace),
        configuration_sources: vec![],
        instruction: None,
        source_url: None,
        checked_at: None,
    };
    match result {
        Ok((plan, kind, version)) => {
            preview.source_kind = kind.clone();
            preview.installed_version = version.clone();
            preview.command = Some(plan.command.into());
            preview.executable = Some(path_text(&plan.program));
            preview.arguments = plan
                .args
                .iter()
                .map(|argument| argument.to_string_lossy().into_owned())
                .collect();
            preview.working_directory = path_text(&plan.working_directory);
            preview.configuration_sources = plan
                .configuration_sources
                .iter()
                .map(|source| ConfigurationSource {
                    label: source.label.into(),
                    path: path_text(&source.path),
                })
                .collect();
            preview.instruction = Some(plan.instruction.into());
            preview.source_url = Some(plan.source_url.into());
            preview.checked_at = Some(plan.checked_at.into());
            preview.supported = cfg!(any(windows, target_os = "macos"));
            if !preview.supported {
                preview.code = Some("login_terminal_platform_unavailable".into());
                preview.detail =
                    Some("此系统的登录终端入口尚未接入，请复制命令在原生终端中完成登录。".into());
            }
        }
        Err(error) => {
            preview.code = Some(error.code.into());
            preview.detail = Some(error.message.into());
        }
    }
    preview
}

async fn preview(
    State(manager): State<Arc<Projects>>,
    Path(runtime_id): Path<String>,
    query: Result<Query<Scope>, QueryRejection>,
) -> Result<Json<Preview>, ApiError> {
    let scope = query.map_err(|_| ApiError::invalid())?.0;
    let selected = selection(&manager, &scope, &runtime_id).await?;
    let agents = manager.agents.clone();
    tokio::task::spawn_blocking(move || {
        let result = resolve(&agents, &runtime_id, &selected);
        Json(plan_view(&runtime_id, scope, &selected, &result))
    })
    .await
    .map_err(|_| ApiError::storage())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    project_id: Option<String>,
    conversation_id: Option<String>,
    instance_id: Option<String>,
    expected: Preview,
}

async fn open(
    State(manager): State<Arc<Projects>>,
    Path(runtime_id): Path<String>,
    body: Result<Json<Open>, JsonRejection>,
) -> Result<Json<Value>, ApiError> {
    let body = body.map_err(|_| ApiError::invalid())?.0;
    let scope = Scope {
        project_id: body.project_id,
        conversation_id: body.conversation_id,
        instance_id: body.instance_id,
    };
    let started = Instant::now();
    let source_deadline = started + Duration::from_secs(5);
    let dispatch_deadline = started + Duration::from_secs(25);
    let lookup_manager = manager.clone();
    let lookup_scope = scope.clone();
    let lookup = tokio::task::spawn_blocking(move || scope_state(&lookup_manager, &lookup_scope));
    let state = tokio::time::timeout(
        source_deadline.saturating_duration_since(Instant::now()),
        lookup,
    )
    .await
    .map_err(|_| {
        source_busy("对话来源查找未在 5 秒内完成，登录终端请求没有送出；稍后重新核对再打开。")
    })?
    .map_err(|_| source_failed())??;
    // The existing owner operation fence excludes instance/source writes.
    // Read after acquiring it, including when spawn_blocking waits for a worker.
    // Never call inspect while all its permits are held.
    let admission = match &state {
        Some(state) => Some(
            tokio::time::timeout(
                source_deadline.saturating_duration_since(Instant::now()),
                state
                    .work_slots
                    .clone()
                    .acquire_many_owned(crate::server::WORK_SLOTS as u32),
            )
            .await
            .map_err(|_| {
                source_busy(
                    "对话操作入场未在 5 秒内完成，登录终端请求没有送出；稍后重新核对再打开。",
                )
            })?
            .map_err(|_| ApiError::storage())?,
        ),
        None => None,
    };
    let agents = manager.agents.clone();
    let source_manager = manager.clone();
    let source_scope = scope.clone();
    let source_state = state.clone();
    let source_runtime = runtime_id.clone();
    // This worker can only read/resolve a plan. The async caller keeps the
    // admission fence; a timed-out or dropped read can never launch later.
    let read = tokio::task::spawn_blocking(move || {
        if Instant::now() >= source_deadline {
            return Err(source_read_expired());
        }
        let live = scope_state(&source_manager, &source_scope).map_err(|error| {
            if matches!(error.code, "not_found" | "invalid_transition") {
                preview_stale()
            } else {
                error
            }
        })?;
        if !same_scope_owner(&source_state, &live) {
            return Err(preview_stale());
        }
        if Instant::now() >= source_deadline {
            return Err(source_read_expired());
        }
        let selected = match source_state {
            Some(state) => {
                let owner = loop {
                    if Instant::now() >= source_deadline {
                        return Err(source_read_expired());
                    }
                    match state.owned.try_lock() {
                        Ok(owner) => break owner,
                        Err(std::sync::TryLockError::Poisoned(_)) => {
                            return Err(ApiError::storage());
                        }
                        Err(std::sync::TryLockError::WouldBlock) => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                    }
                };
                let selected = owner_selection(&owner, &source_scope, &source_runtime)?;
                drop(owner);
                selected
            }
            None => direct_selection(&agents)?,
        };
        // Discovery stays outside the actor mutex. None of these functions
        // calls inspect, reacquires work_slots, prepares a profile or probes.
        if Instant::now() >= source_deadline {
            return Err(source_read_expired());
        }
        let result = resolve(&agents, &source_runtime, &selected);
        let current = plan_view(&source_runtime, source_scope, &selected, &result);
        if current != body.expected {
            return Err(preview_stale());
        }
        let (plan, _, _) = result?;
        if !current.supported {
            return Err(ApiError {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                code: "login_terminal_platform_unavailable",
                message: "此系统的登录终端入口尚未接入，请复制命令在原生终端中完成登录。",
            });
        }
        if Instant::now() >= source_deadline {
            return Err(source_read_expired());
        }
        Ok(plan)
    });
    let plan = tokio::time::timeout(
        source_deadline.saturating_duration_since(Instant::now()),
        read,
    )
    .await
    .map_err(|_| source_read_expired())?
    .map_err(|_| source_failed())??;
    // Keep the same fence continuously through handoff. Pending -> Started or
    // Cancelled is atomic, so expiry cannot report "not sent" while a queued
    // worker races to start the broker.
    let dispatch_state = Arc::new(AtomicU8::new(0));
    let worker_state = dispatch_state.clone();
    let dispatch = tokio::task::spawn_blocking(move || {
        let _admission = admission;
        let live = scope_state(&manager, &scope).map_err(|error| {
            if matches!(error.code, "not_found" | "invalid_transition") {
                preview_stale()
            } else {
                error
            }
        })?;
        if !same_scope_owner(&state, &live) {
            return Err(preview_stale());
        }
        if Instant::now() >= dispatch_deadline
            || worker_state
                .compare_exchange(0, 1, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
        {
            return Err(dispatch_expired());
        }
        launch(&runtime_id, &plan)?;
        Ok(Json(
            json!({"opened":true,"runtime":runtime_id,"message":"登录终端打开请求已发送；请在新窗口核对命令与配置来源，按 Enter 执行。"}),
        ))
    });
    match tokio::time::timeout(
        dispatch_deadline.saturating_duration_since(Instant::now()),
        dispatch,
    )
    .await
    {
        Ok(result) => {
            result.map_err(|_| launch_unconfirmed("登录终端启动阶段的后台结果没有完整返回。"))?
        }
        Err(_)
            if dispatch_state
                .compare_exchange(0, 2, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok() =>
        {
            Err(dispatch_expired())
        }
        Err(_) => Err(launch_unconfirmed(
            "登录终端启动阶段未在 25 秒整调用期限内完整返回。",
        )),
    }
}

fn same_scope_owner(selected: &Option<AppState>, live: &Option<AppState>) -> bool {
    match (selected, live) {
        (Some(selected), Some(live)) => Arc::ptr_eq(&selected.owned, &live.owned),
        (None, None) => true,
        _ => false,
    }
}

fn source_busy(message: &'static str) -> ApiError {
    ApiError {
        status: StatusCode::SERVICE_UNAVAILABLE,
        code: "login_terminal_source_busy",
        message,
    }
}

fn source_read_expired() -> ApiError {
    source_busy(
        "实例与配置来源重读、程序发现未在 5 秒内完成，登录终端请求没有送出；稍后重新核对再打开。",
    )
}

fn source_failed() -> ApiError {
    ApiError {
        status: StatusCode::SERVICE_UNAVAILABLE,
        code: "login_terminal_source_failed",
        message: "对话、实例与配置来源核对任务未完整返回，登录终端请求没有送出。",
    }
}

fn dispatch_expired() -> ApiError {
    ApiError {
        status: StatusCode::SERVICE_UNAVAILABLE,
        code: "login_terminal_dispatch_busy",
        message: "登录终端启动任务未在整调用期限内开始，打开请求没有送出。",
    }
}

fn launch_unconfirmed(message: &'static str) -> ApiError {
    ApiError {
        status: StatusCode::SERVICE_UNAVAILABLE,
        code: "login_terminal_launch_unconfirmed",
        message,
    }
}

#[cfg(windows)]
fn encoded_command(script: &str) -> String {
    use base64::Engine;
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[cfg(windows)]
fn launch(runtime_id: &str, plan: &NativeLoginTerminalPlan) -> Result<(), ApiError> {
    use base64::Engine;
    use prismlab_runtime::process::{
        CaptureError, ProcessSpec, TransportError, capture_output_and_errors,
    };
    let handoff_receipt = "PRISMLAB_LOGIN_HANDOFF_V1_REQUESTED";
    let terminal = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .filter(|root| root.is_absolute())
        .map(|root| root.join("System32/WindowsPowerShell/v1.0/powershell.exe"))
        .filter(|program| program.is_file())
        .ok_or(ApiError {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "login_terminal_unavailable",
            message: "未找到 Windows PowerShell，请复制命令在本机终端中登录。",
        })?;
    let text = |value: &std::ffi::OsStr| {
        value
            .to_str()
            .map(str::to_owned)
            .ok_or_else(ApiError::invalid)
    };
    let payload = json!({
        "runtime":runtime_id,"program":text(plan.program.as_os_str())?,
        "arguments":plan.args.iter().map(|argument|text(argument)).collect::<Result<Vec<_>,_>>()?,
        "environment":plan.environment.iter().map(|(name,value)| Ok::<_,ApiError>(json!({"name":text(name)?,"value":value.as_ref().map(|value|text(value)).transpose()?}))).collect::<Result<Vec<_>,_>>()?,
        "working_directory":text(plan.working_directory.as_os_str())?,"command":plan.command,"instruction":plan.instruction,
        "configuration_sources":plan.configuration_sources.iter().map(|source|Ok::<_,ApiError>(json!({"label":source.label,"path":text(source.path.as_os_str())?}))).collect::<Result<Vec<_>,_>>()?,
    });
    let data = base64::engine::general_purpose::STANDARD
        .encode(serde_json::to_vec(&payload).map_err(|_| ApiError::storage())?);
    // Data uses a base64 alphabet, not shell interpolation. The only dynamic
    // invocation is the already-discovered program plus a fixed argv array.
    let inner = format!(
        r#"$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$p = ConvertFrom-Json ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String('{data}')))
$Host.UI.RawUI.WindowTitle = 'PrismLab 原生登录 · ' + $p.runtime
Write-Host 'PrismLab 原生登录' -ForegroundColor Cyan
Write-Host ('命令：' + $p.command)
Write-Host ('程序：' + $p.program)
Write-Host ('参数：' + ($p.arguments | ConvertTo-Json -Compress))
Write-Host ('工作目录：' + $p.working_directory)
foreach ($source in $p.configuration_sources) {{ Write-Host ($source.label + '：' + $source.path) }}
Write-Host $p.instruction
Write-Host ''
Write-Host '按 Enter 执行上述原生命令；Ctrl+C 取消。' -ForegroundColor Yellow
try {{
    do {{ $key = [Console]::ReadKey($true) }} until ($key.Key -eq [ConsoleKey]::Enter)
    foreach ($variable in $p.environment) {{ [Environment]::SetEnvironmentVariable($variable.name, $variable.value, 'Process') }}
    Set-Location -LiteralPath $p.working_directory
    $commandArguments = [string[]]@($p.arguments)
    & ([string]$p.program) @commandArguments
    Write-Host ''
    Write-Host ('原生命令已结束（退出码 ' + $LASTEXITCODE + '）。完成登录后，返回 Lab 刷新状态。')
}} catch {{ Write-Host '原生命令没有执行完成，请核对上方程序与目录。' -ForegroundColor Red }}
"#
    );
    let inner_argument = format!(
        "-NoProfile -NoExit -WindowStyle Normal -EncodedCommand {}",
        encoded_command(&inner)
    );
    let desktop_data = serde_json::to_string(&json!({
        "program":text(terminal.as_os_str())?,
        "arguments":inner_argument,
        "directory":text(plan.working_directory.as_os_str())?,
    }))
    .map_err(|_| ApiError::storage())?;
    // The folder view's Application object is hosted by the existing desktop
    // Explorer. A newly created Shell.Application alone would not establish
    // that owner. Ask it for the final console directly, with vShow=1 (Normal).
    // vShow=0 requested a hidden console in J; M's hidden bootstrap added an
    // unobserved Start-Process hop not covered by the desktop handoff receipt.
    // No hidden parent console, raw -Command bootstrap, breakaway flag or
    // direct Lab child terminal participates in this user handoff.
    let outer = format!(
        r#"$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$requested = $false
try {{
    $p = ConvertFrom-Json ([Environment]::GetEnvironmentVariable('PRISMLAB_LOGIN_HANDOFF_DATA', 'Process'))
    $shell = New-Object -ComObject Shell.Application
    $handle = 0
    $desktop = $shell.Windows().FindWindowSW(0, $null, 8, [ref]$handle, 1)
    if ($null -eq $desktop) {{ exit 31 }}
    $application = $desktop.Document.Application
    if ($null -eq $application) {{ exit 32 }}
    $requested = $true
    $application.ShellExecute($p.program, $p.arguments, $p.directory, 'open', 1)
    [Console]::Out.WriteLine('{handoff_receipt}')
    exit 0
}} catch {{ if ($requested) {{ exit 34 }}; exit 33 }}
"#
    );
    // The managed dispatcher is a fixed EncodedCommand. Its structured JSON
    // data uses only this helper's environment, so nested command-line quoting
    // and repeated UTF-16/base64 expansion cannot consume Windows' 32K limit.
    // Explorer's final console remains outside the managed helper's environment.
    let outer_command = encoded_command(&outer);
    if outer_command.len() > 28_000
        || inner_argument.encode_utf16().count() > 28_000
        || desktop_data.encode_utf16().count() > 28_000
    {
        return Err(ApiError {
            status: StatusCode::UNPROCESSABLE_ENTITY,
            code: "login_terminal_command_too_long",
            message: "终端参数超过 Windows 命令行长度，请复制命令在原生终端中登录。",
        });
    }
    let result = capture_output_and_errors(
        ProcessSpec::new(&terminal, &plan.working_directory)
            .arg("-NoProfile")
            .arg("-NonInteractive")
            .arg("-EncodedCommand")
            .arg(outer_command)
            .env("PRISMLAB_LOGIN_HANDOFF_DATA", desktop_data),
        Duration::from_secs(10),
        4096,
    )
    .map_err(|error| match error {
        CaptureError::InvalidLimit
        | CaptureError::Transport(
            TransportError::InvalidLimit
            | TransportError::ProgramMustBeAbsolute
            | TransportError::WorkingDirectoryMustBeAbsolute
            | TransportError::UnsupportedProgram
            | TransportError::Spawn(_)
            | TransportError::StartupIdentityUnavailable,
        ) => ApiError {
            status: StatusCode::BAD_GATEWAY,
            code: "login_terminal_launch_failed",
            message: "登录终端启动请求没有送出，请检查 Windows 桌面与 PowerShell 后重试。",
        },
        CaptureError::TimedOut => {
            launch_unconfirmed("Windows 登录终端启动器的输出与退出捕获在 10 秒内未完成。")
        }
        CaptureError::OutputLimit => {
            launch_unconfirmed("Windows 登录终端启动器的输出超过 4096 字节，交接回执没有完整取得。")
        }
        CaptureError::Read(_) => launch_unconfirmed("Windows 登录终端启动器的输出读取失败。"),
        CaptureError::Transport(TransportError::StartupClosureUnconfirmed(_)) => {
            launch_unconfirmed("Windows 登录终端启动器的关闭尚未确认，保留原启动归属。")
        }
        CaptureError::Transport(TransportError::InvalidFrame | TransportError::FrameTooLarge) => {
            launch_unconfirmed("Windows 登录终端启动器的输出协议没有完整取得。")
        }
        // A transport failure after creation can follow a successful desktop
        // handoff. Keep its uncertainty, without exposing OS text or payload.
        _ => launch_unconfirmed("Windows 登录终端启动器的进程传输没有完整结束。"),
    })?;
    match result.exit.code {
        Some(0) if result.stdout.as_slice().trim_ascii() == handoff_receipt.as_bytes() => {}
        Some(0) => {
            return Err(launch_unconfirmed(
                "Windows 登录终端启动器没有返回固定的桌面交接回执。",
            ));
        }
        Some(31) => {
            return Err(ApiError {
                status: StatusCode::BAD_GATEWAY,
                code: "login_terminal_desktop_unavailable",
                message: "未取得当前 Explorer 桌面，登录终端请求没有送出。",
            });
        }
        Some(32) => {
            return Err(ApiError {
                status: StatusCode::BAD_GATEWAY,
                code: "login_terminal_desktop_interface_unavailable",
                message: "未取得 Explorer 桌面的打开接口，登录终端请求没有送出。",
            });
        }
        Some(33) => {
            return Err(ApiError {
                status: StatusCode::BAD_GATEWAY,
                code: "login_terminal_broker_failed",
                message: "Windows 登录终端启动器在桌面委托前失败，请复制命令在本机终端中登录。",
            });
        }
        Some(34) => {
            return Err(launch_unconfirmed(
                "Explorer 桌面的登录终端委托调用没有完整返回。",
            ));
        }
        Some(1)
            if [&result.stdout, &result.stderr].into_iter().any(|bytes| {
                let text = String::from_utf8_lossy(bytes);
                text.contains("ParserError") || text.contains("ParseException")
            }) =>
        {
            return Err(ApiError {
                status: StatusCode::BAD_GATEWAY,
                code: "login_terminal_broker_parse_failed",
                message: "Windows PowerShell 未能解析登录终端启动器，桌面委托没有执行。",
            });
        }
        _ => {
            return Err(launch_unconfirmed(
                "Windows 登录终端启动器以未识别的状态结束，没有完整的桌面交接回执。",
            ));
        }
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn shell_quote(raw: &std::ffi::OsStr) -> Result<String, ApiError> {
    let value = raw.to_str().ok_or_else(ApiError::invalid)?;
    if value.contains('\0') {
        return Err(ApiError::invalid());
    }
    Ok(format!("'{}'", value.replace('\'', "'\\''")))
}

#[cfg(any(target_os = "macos", test))]
fn sanitize_terminal_preview(raw: &str) -> String {
    use std::fmt::Write as _;

    let mut sanitized = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\r' | '\n' | '\t' => sanitized.push(' '),
            c if c.is_control() => {
                let _ = write!(sanitized, "\\u{{{:x}}}", c as u32);
            }
            _ => sanitized.push(ch),
        }
    }
    sanitized
}

#[cfg(target_os = "macos")]
fn macos_login_script_dir() -> Result<PathBuf, ApiError> {
    use std::{fs, os::unix::fs::PermissionsExt, time::SystemTime};

    const STALE_SCRIPT_AGE: Duration = Duration::from_secs(60 * 60);

    let dir = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|home| home.is_absolute())
        .map(|home| {
            home.join("Library")
                .join("Caches")
                .join("org.prismlab.desktop")
                .join("login-terminal")
        })
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("prismlab-login-{}", std::process::id()))
        });

    fs::create_dir_all(&dir).map_err(|_| ApiError::storage())?;
    let metadata = fs::symlink_metadata(&dir).map_err(|_| ApiError::storage())?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(ApiError::storage());
    }
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
        .map_err(|_| ApiError::storage())?;
    let canonical = fs::canonicalize(&dir).map_err(|_| ApiError::storage())?;

    let now = SystemTime::now();
    if let Ok(entries) = fs::read_dir(&canonical) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
                continue;
            };
            if !name.starts_with("login-") || !name.ends_with(".sh") {
                continue;
            }
            let Ok(entry_meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if entry_meta.file_type().is_symlink() || !entry_meta.is_file() {
                continue;
            }
            let stale = entry_meta
                .modified()
                .ok()
                .and_then(|modified| now.duration_since(modified).ok())
                .is_some_and(|elapsed| elapsed >= STALE_SCRIPT_AGE);
            if stale {
                let _ = fs::remove_file(&path);
            }
        }
    }

    Ok(canonical)
}

#[cfg(target_os = "macos")]
fn fresh_script_token() -> Result<String, ApiError> {
    use std::fmt::Write as _;

    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| ApiError::storage())?;
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

#[cfg(target_os = "macos")]
fn launch(_runtime_id: &str, plan: &NativeLoginTerminalPlan) -> Result<(), ApiError> {
    use std::{
        fs::{self, OpenOptions},
        io::Write,
        os::unix::fs::OpenOptionsExt,
    };

    use prismlab_runtime::process::{CaptureError, ProcessSpec, capture_output};

    const APPLESCRIPT: &str = r#"on run argv
    tell application id "com.apple.Terminal"
        activate
        do script (item 1 of argv)
    end tell
    return "PRISMLAB_LOGIN_HANDOFF_V1_REQUESTED"
end run"#;
    const HANDOFF_RECEIPT: &str = "PRISMLAB_LOGIN_HANDOFF_V1_REQUESTED";

    let mut script = String::new();
    script.push_str("#!/bin/sh\n");
    script.push_str("trap 'rm -f -- \"$0\"' EXIT INT TERM HUP\n");
    for (label, value) in [
        ("PrismLab 原生登录", plan.instruction),
        ("命令", plan.command),
    ] {
        let preview_line = sanitize_terminal_preview(&format!("{label}：{value}"));
        script.push_str("printf '%s\\n' ");
        script.push_str(&shell_quote(std::ffi::OsStr::new(&preview_line))?);
        script.push('\n');
    }
    let program_line = sanitize_terminal_preview(&format!("程序：{}", plan.program.display()));
    script.push_str("printf '%s\\n' ");
    script.push_str(&shell_quote(std::ffi::OsStr::new(&program_line))?);
    script.push('\n');
    let args_line = sanitize_terminal_preview(&format!(
        "参数：{}",
        plan.args
            .iter()
            .map(|argument| argument.to_string_lossy())
            .collect::<Vec<_>>()
            .join(" ")
    ));
    script.push_str("printf '%s\\n' ");
    script.push_str(&shell_quote(std::ffi::OsStr::new(&args_line))?);
    script.push('\n');
    let cwd_line = sanitize_terminal_preview(&format!(
        "工作目录：{}",
        plan.working_directory.display()
    ));
    script.push_str("printf '%s\\n' ");
    script.push_str(&shell_quote(std::ffi::OsStr::new(&cwd_line))?);
    script.push('\n');
    for source in &plan.configuration_sources {
        let source_line = sanitize_terminal_preview(&format!(
            "{}：{}",
            source.label,
            source.path.display()
        ));
        script.push_str("printf '%s\\n' ");
        script.push_str(&shell_quote(std::ffi::OsStr::new(&source_line))?);
        script.push('\n');
    }
    script.push_str("printf '%s\\n' '按 Enter 执行上述原生命令；Ctrl+C 取消。'\n");
    script.push_str("IFS= read -r _ || exit 130\n");

    for (name, value) in &plan.environment {
        let name = name.to_str().ok_or_else(ApiError::invalid)?;
        if name.is_empty()
            || !name.bytes().enumerate().all(|(index, byte)| {
                byte == b'_' || byte.is_ascii_alphabetic() || (index > 0 && byte.is_ascii_digit())
            })
        {
            return Err(ApiError::invalid());
        }
        match value {
            Some(value) => {
                script.push_str("export ");
                script.push_str(name);
                script.push('=');
                script.push_str(&shell_quote(value)?);
                script.push('\n');
            }
            None => {
                script.push_str("unset ");
                script.push_str(name);
                script.push('\n');
            }
        }
    }
    script.push_str("cd -- ");
    script.push_str(&shell_quote(plan.working_directory.as_os_str())?);
    script.push_str(" || exit 125\n");
    let command = std::iter::once(plan.program.as_os_str())
        .chain(plan.args.iter().map(|argument| argument.as_os_str()))
        .map(shell_quote)
        .collect::<Result<Vec<_>, _>>()?
        .join(" ");
    script.push_str(&command);
    script.push('\n');
    script.push_str("exit_status=$?\nprintf '%s\\n' \"原生命令已结束（退出码 $exit_status）。完成登录后，返回 Lab 刷新状态。\"\n");

    // Write a private 0700 self-deleting script so stdin stays attached to the
    // real Terminal TTY and environment values never enter shell history or MAX_CANON.
    let dir = macos_login_script_dir()?;
    let script_path = dir.join(format!("login-{}.sh", fresh_script_token()?));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(&script_path)
        .map_err(|_| ApiError::storage())?;
    if file
        .write_all(script.as_bytes())
        .and_then(|()| file.flush())
        .is_err()
    {
        drop(file);
        let _ = fs::remove_file(&script_path);
        return Err(ApiError::storage());
    }
    drop(file);

    let quoted_script = match shell_quote(script_path.as_os_str()) {
        Ok(quoted) => quoted,
        Err(error) => {
            let _ = fs::remove_file(&script_path);
            return Err(error);
        }
    };
    let terminal_command = format!("/bin/sh -- {quoted_script}");
    let spec = ProcessSpec::new("/usr/bin/osascript", &plan.working_directory)
        .clear_environment()
        .env("LC_ALL", "C")
        .arg("-e")
        .arg(APPLESCRIPT)
        .arg("--")
        .arg(terminal_command);
    let result = match capture_output(spec, Duration::from_secs(10), 4096) {
        Ok(result) => result,
        Err(error) => {
            let _ = fs::remove_file(&script_path);
            let message = match error {
                CaptureError::TimedOut => "macOS 登录终端启动请求超过 10 秒。",
                CaptureError::OutputLimit => "macOS 登录终端启动回执超过限制。",
                _ => "无法请求 Terminal 打开登录终端，请检查系统自动化权限。",
            };
            return Err(ApiError {
                status: StatusCode::BAD_GATEWAY,
                code: "login_terminal_launch_failed",
                message,
            });
        }
    };
    if !result.exit.success || result.stdout.as_slice().trim_ascii() != HANDOFF_RECEIPT.as_bytes() {
        let _ = fs::remove_file(&script_path);
        return Err(launch_unconfirmed(
            "Terminal 没有返回固定的登录终端交接回执，请检查系统自动化权限。",
        ));
    }
    Ok(())
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn launch(_runtime_id: &str, _plan: &NativeLoginTerminalPlan) -> Result<(), ApiError> {
    Err(ApiError {
        status: StatusCode::UNPROCESSABLE_ENTITY,
        code: "login_terminal_platform_unavailable",
        message: "此系统的登录终端入口尚未接入，请复制命令在原生终端中完成登录。",
    })
}

#[cfg(test)]
mod macos_tests {
    use std::ffi::OsStr;

    #[test]
    fn shell_quote_keeps_unicode_and_embedded_quotes_as_one_argument() {
        assert_eq!(
            super::shell_quote(OsStr::new("路径 'quoted' λ")).unwrap(),
            "'路径 '\\''quoted'\\'' λ'"
        );
    }

    #[test]
    fn shell_quote_rejects_embedded_nul_bytes() {
        assert!(super::shell_quote(OsStr::new("bad\0arg")).is_err());
    }

    #[test]
    fn sanitize_terminal_preview_neutralizes_ansi_and_control_characters() {
        let sanitized = super::sanitize_terminal_preview(
            "\x1b[31mspoof\x1b[0m\nfake\r\tline\x07\u{009b}2J 路径 λ",
        );
        assert!(!sanitized.contains('\x1b'));
        assert!(!sanitized.contains('\n'));
        assert!(!sanitized.contains('\r'));
        assert!(!sanitized.contains('\t'));
        assert!(!sanitized.chars().any(char::is_control));
        assert_eq!(
            sanitized,
            "\\u{1b}[31mspoof\\u{1b}[0m fake  line\\u{7}\\u{9b}2J 路径 λ"
        );
    }
}
