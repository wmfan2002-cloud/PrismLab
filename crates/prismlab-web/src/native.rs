use prismlab_collaboration::{
    AgentInstance, AgentRuntime, Availability, ChannelContext, ChannelFactory, ChatMessage,
    ChatTurn, CollaborationError as E, ContextManifest, ControlMode, LaunchObservation,
    ManifestMaterial, ManifestMember, ManifestSkill, MessageAuthor, MessageKind, NativeChannel,
    NativeConfigChange, ProjectRegistration, ResolvedMessageReferences,
    output_spill::{
        PruneConfig, PruneEntry, PruneEntryKind, SpillLimits, SpillStore, redact_observed_output,
    },
    prepare_compaction_with_spill, profile_directory,
};
use prismlab_domain::{InstanceId, NativeSessionId, SessionId};
use prismlab_host::{
    agent_config::{
        AgentConfigService, AgentEntry, AntigravityAuthMode, ControlDriver, DiscoveredExecutable,
        DiscoveryEnvironment,
    },
    *,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use crate::agents::AgentDirectory;
use crate::context_audit::{
    AuditSpill, CompactionAudit, CompactionCoverage, CompactionStatus, CompactionTrigger,
    ContextAuditStore, DeliveryInputKind, DeliveryStatus, ManifestDelivery, ReferenceDelivery,
    ResourceKind, ResourceReference, SourceGap, SourceGapCode,
};
#[path = "native_header_redaction.rs"]
mod header_redaction;

/// Shown wherever a DirectLocal instance can be resumed (DESIGN §6.2).
pub(crate) const DIRECT_HISTORY_HINT: &str =
    "此会话也在终端历史中；若已在终端打开，请先退出该会话再由 Lab 恢复。";

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProfileChoice {
    pub selection: NativeProfileSelection,
    pub consent: NativeProfileConsent,
}

/// The native profile an instance confirmed, if it has a readable one.
pub(crate) fn profile_choice(instance: &AgentInstance) -> Option<ProfileChoice> {
    instance
        .profile
        .clone()
        .and_then(|profile| serde_json::from_value(profile).ok())
}

/// The adapter's control range for an instance's confirmed source; without a
/// confirmed source, the runtime's general range.
fn native_capabilities(instance: &AgentInstance) -> Option<NativeCapabilities> {
    let native = runtime(&instance.runtime)?;
    Some(match profile_choice(instance) {
        Some(choice) => NativeCapabilities::for_source(native, &choice.selection.source),
        None => NativeCapabilities::for_runtime(native),
    })
}

/// Whether this instance's native process reads the user configuration file
/// `target`: a confirmed source using the launcher's ordinary native paths.
/// Claude/Codex private profiles remain independent of user configuration.
pub(crate) fn reads_user_config(
    environment: &DiscoveryEnvironment,
    instance: &AgentInstance,
    target: &Path,
) -> bool {
    reads_user_config_in(environment, instance, target, None)
}

pub(crate) fn reads_user_config_in(
    environment: &DiscoveryEnvironment,
    instance: &AgentInstance,
    target: &Path,
    workspace: Option<&Path>,
) -> bool {
    if let AgentRuntime::Catalog(id) = &instance.runtime {
        let Some(choice) = catalog_authorization(instance).filter(|choice| choice.agent == *id)
        else {
            return false;
        };
        if matches!(id.as_str(), "codebuddy" | "copilot") {
            let Some(workspace) = workspace else {
                return false;
            };
            let runtime = if id == "codebuddy" {
                agent_config::ConfigRuntime::Codebuddy
            } else {
                agent_config::ConfigRuntime::Copilot
            };
            if agent_config::paired_project_override(runtime, environment, workspace) {
                return false;
            }
            if choice.command.iter().chain(&choice.model_args).any(|arg| {
                ["--config-dir", "--setting-sources", "--settings"]
                    .iter()
                    .any(|flag| arg == *flag || arg.starts_with(&format!("{flag}=")))
            }) {
                return false;
            }
            if id == "codebuddy" && agent_config::codebuddy_custom_layout(&choice.executable) {
                return false;
            }
        }
        if id == "droid" {
            let Some(workspace) = workspace else {
                return false;
            };
            if agent_config::droid_project_override(environment, workspace)
                || choice
                    .command
                    .iter()
                    .chain(&choice.model_args)
                    .any(|arg| arg == "--settings" || arg.starts_with("--settings="))
            {
                return false;
            }
        }
        return crate::agent_config::additional_config_targets(environment)
            .into_iter()
            .find(|(runtime, _)| runtime.id() == id)
            .is_some_and(|(_, expected)| {
                expected == target
                    || matches!((expected.canonicalize(), target.canonicalize()),
                        (Ok(expected), Ok(target)) if expected == target)
            });
    }
    let (Some(native), Some(choice)) = (runtime(&instance.runtime), profile_choice(instance))
    else {
        return false;
    };
    if choice.selection.source != NativeProfileSource::DirectLocal
        || choice.selection.runtime != native
    {
        return false;
    }
    let (Some(location), Some(directory)) =
        (direct_native_source(native, environment), target.parent())
    else {
        return false;
    };
    location.source_root == directory
        || matches!(
            (location.source_root.canonicalize(), directory.canonicalize()),
            (Ok(root), Ok(directory)) if root == directory
        )
}

/// The dedicated adapter of a runtime; `None` for a catalog (ACP/pi-rpc) Agent.
pub(crate) fn runtime(value: &AgentRuntime) -> Option<NativeRuntime> {
    match value {
        AgentRuntime::Codex => Some(NativeRuntime::Codex),
        AgentRuntime::Claude => Some(NativeRuntime::Claude),
        AgentRuntime::Catalog(_) => None,
    }
}

/// Setup version facts use the dedicated adapter's exact file-only entry resolver.
/// Its labelled npm metadata is not a native version-command observation.
pub(crate) fn native_executable_view_in(
    native: NativeRuntime,
    environment: &DiscoveryEnvironment,
) -> serde_json::Value {
    match discover_native_executable_in(native, environment) {
        Ok(executable) => {
            let package_version = executable.runtime_version.as_deref().and_then(|version| {
                version
                    .strip_prefix("npm package ")
                    .and_then(|version| version.strip_suffix(" (native version unprobed)"))
            });
            serde_json::json!({"availability": "available", "detail": null, "package_version": package_version})
        }
        Err(error) => {
            let availability = native_executable_error(error);
            serde_json::json!({"availability": availability.availability, "detail": availability.detail, "package_version": null})
        }
    }
}

fn native_executable_error(error: NativeProfileError) -> Availability {
    let (availability, detail) = match error {
        NativeProfileError::ExecutableMissing => (
            "missing",
            "未找到此原生 Agent 的受支持可执行文件，请按官方指引安装后重新检测。",
        ),
        NativeProfileError::NodeMissing => (
            "unsupported",
            "已找到 Agent 安装文件，但未找到 Node.js。请补齐 Node.js 运行环境后重新检测。",
        ),
        NativeProfileError::UnsupportedExecutable => (
            "unsupported",
            "检测到的安装入口暂不受支持，请按官方指引核对安装方式后重新检测。",
        ),
        _ => (
            "needs_check",
            "本机 Agent 发现检查未能完成，状态未知。请重新检测；若持续失败，请检查安装目录的读取权限。",
        ),
    };
    Availability {
        availability,
        detail: Some(detail.into()),
    }
}

/// `environment` is the launcher's discovery environment: DirectLocal names
/// the user's ordinary configuration root from it, never from an HTTP input.
pub(crate) fn profile_request(
    project: &ProjectRegistration,
    instance: &AgentInstance,
    selection: NativeProfileSelection,
    environment: &DiscoveryEnvironment,
) -> Result<NativeProfileRequest, E> {
    if Some(selection.runtime) != runtime(&instance.runtime) {
        return Err(E::InvalidInput);
    }
    let executable = discover_native_executable_in(selection.runtime, environment)
        .map_err(native_profile_error)?;
    let direct_root = match selection.source {
        NativeProfileSource::DirectLocal => Some(
            direct_native_source(selection.runtime, environment)
                .ok_or(E::UnsupportedConfiguration)?,
        ),
        _ => None,
    };
    Ok(NativeProfileRequest {
        selection,
        workspace: project.workspace.clone(),
        private_native_root: profile_directory(project, instance),
        direct_root,
        executable: executable.executable,
        node_executable: executable.node_executable,
        runtime_version: executable.runtime_version,
    })
}

/// The recorded executable confirmation of a catalog instance, if readable.
pub(crate) fn catalog_authorization(
    instance: &AgentInstance,
) -> Option<CatalogLaunchAuthorization> {
    instance
        .profile
        .clone()
        .and_then(|profile| serde_json::from_value(profile).ok())
}

pub(crate) struct NativeFactory {
    pub bridge_executable: PathBuf,
    pub agents: Arc<AgentDirectory>,
}

impl NativeFactory {
    /// Whether Lab sessions start without the Agent's own MCP servers
    /// (`ResourceRouting::native_mcp_on_demand`): they do unless the user
    /// chose to load what each Agent has configured. The choice is read at
    /// each launch; while it cannot be read the default applies, and the
    /// launch's tool record says what was done.
    fn native_mcp_on_demand(&self) -> bool {
        let Some(resources) = self.agents.resources() else {
            return true;
        };
        (0..5)
            .find_map(|attempt| {
                if attempt > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(60));
                }
                resources.resource_routing().ok()
            })
            .is_none_or(|choices| choices.native_mcp_on_demand)
    }

    fn entry(&self, instance: &AgentInstance) -> Option<&AgentEntry> {
        instance
            .runtime
            .catalog_id()
            .and_then(|id| self.agents.entry(id))
    }

    /// The authorized executable when it is still the entry's current recipe
    /// and still among the discovered entries.
    fn current_executable(&self, instance: &AgentInstance) -> Option<DiscoveredExecutable> {
        let entry = self.entry(instance)?;
        let authorization = catalog_authorization(instance)?;
        let found = find_catalog_executables(entry, &self.agents.environment()).ok()?;
        authorization
            .matches(entry)
            .then(|| authorization.current(&found).cloned())
            .flatten()
    }

    /// The instance's login status command on the program and configuration
    /// root its launch uses (`login_status`), in the Project workspace its
    /// runs start in. `project` is the conversation's runtime registration,
    /// whose private state holds the roots runs use. Nothing is prepared or
    /// copied: a private root not created yet answers `Unknown`.
    pub(crate) fn login_plan(
        &self,
        project: &ProjectRegistration,
        instance: &AgentInstance,
    ) -> LoginPlan {
        let Some(native) = runtime(&instance.runtime) else {
            return catalog_login_plan(
                instance.runtime.as_str(),
                self.current_executable(instance).as_ref(),
                instance.model.as_deref(),
                &self.agents.environment(),
                Some(project.workspace.as_path()),
            );
        };
        let Some(choice) = profile_choice(instance) else {
            return LoginPlan::Known(LoginStatus::UNKNOWN);
        };
        let Ok(request) = profile_request(
            project,
            instance,
            choice.selection.clone(),
            &self.agents.environment(),
        ) else {
            return LoginPlan::Known(LoginStatus::UNKNOWN);
        };
        let direct = choice.selection.source == NativeProfileSource::DirectLocal;
        native_login_plan(
            native,
            &choice.selection.source,
            &NativeExecutable {
                executable: request.executable,
                node_executable: request.node_executable,
                runtime_version: None,
            },
            (!direct).then_some(request.private_native_root.as_path()),
            request.direct_root.as_ref(),
            Some(request.workspace.as_path()),
        )
    }

    fn catalog_availability(&self, instance: &AgentInstance) -> Availability {
        let Some(entry) = self.entry(instance) else {
            return Availability {
                availability: "unsupported",
                detail: Some(format!(
                    "目录中已没有 Agent「{}」：自定义条目可能已删除或未能加载。实例保留，不会改用其他运行时。",
                    instance.runtime
                )),
            };
        };
        let support = catalog_launch_support(entry);
        if let CatalogLaunchSupport::Blocked(error) = support {
            return Availability {
                availability: "unsupported",
                detail: Some(error.reason().into()),
            };
        }
        let found = match self.agents.catalog_executables_cached(entry) {
            Ok(found) => found,
            Err(error) => {
                return Availability {
                    availability: match error {
                        CatalogLaunchError::ExecutableMissing => "missing",
                        CatalogLaunchError::NodeMissing
                        | CatalogLaunchError::PowerShellShimOnly
                        | CatalogLaunchError::ExecutableUnsupported => "unsupported",
                        _ => "needs_check",
                    },
                    detail: Some(error.reason().into()),
                };
            }
        };
        let detail = match catalog_authorization(instance) {
            None if instance.profile.is_some() => {
                "已登记的启动确认无法识别，请重新确认可执行文件。"
            }
            None => "首次启动前请确认要启动的可执行文件与参数；尚未启动任何程序。",
            Some(authorization) if !authorization.matches(entry) => {
                CatalogLaunchError::AuthorizationStale.reason()
            }
            Some(authorization) if authorization.current(&found).is_none() => {
                "已确认的可执行文件不在当前发现结果中（可能已移动或卸载），请重新确认。"
            }
            Some(_) => {
                return Availability {
                    availability: "available",
                    detail: Some(
                        if matches!(support, CatalogLaunchSupport::Launchable { verified: true }) {
                            "可执行文件已确认；登录与模型是否可用须在获准启动后确认。".into()
                        } else {
                            "可执行文件已确认；此 Agent 未实测，登录、模型与 Lab 工具是否可用须在获准启动后确认。".into()
                        },
                    ),
                };
            }
        };
        Availability {
            availability: "requires_authorization",
            detail: Some(detail.into()),
        }
    }

    /// Availability of a located Claude/Codex executable by its confirmed
    /// source. DirectLocal names the user's root from the launcher's
    /// environment and reminds that its sessions are in the terminal history.
    fn profile_availability(
        &self,
        native: NativeRuntime,
        instance: &AgentInstance,
    ) -> Availability {
        if instance.profile.is_none() {
            return Availability {
                availability: "requires_authorization",
                detail: Some(
                    "请选择原生配置来源并明确确认（默认“直接沿用本机配置”）；尚未读取普通终端的配置或认证。".into(),
                ),
            };
        }
        if profile_choice(instance)
            .is_some_and(|choice| choice.selection.source == NativeProfileSource::DirectLocal)
        {
            if direct_native_source(native, &self.agents.environment()).is_none() {
                return Availability {
                    availability: "unsupported",
                    detail: Some(
                        "无法确定本机配置目录（缺少用户目录，或 CLAUDE_CONFIG_DIR/CODEX_HOME 不是绝对路径），不能直接沿用本机配置；请改选其他来源。".into(),
                    ),
                };
            }
            return Availability {
                availability: "available",
                detail: Some(format!(
                    "直接沿用本机配置（登录、模型、MCP/Skills 与会话记录），支持自动与精细模式。{DIRECT_HISTORY_HINT}"
                )),
            };
        }
        Availability {
            availability: "available",
            detail: Some("原生程序已定位；配置/认证是否可用须在获准启动后验证。".into()),
        }
    }

    fn start_catalog(
        &self,
        context: &ChannelContext,
        readiness: bool,
    ) -> Result<Box<dyn NativeChannel>, E> {
        let entry = self
            .entry(&context.instance)
            .ok_or(E::UnsupportedConfiguration)?;
        // Catalog Agents can run under Fine with their normal native permission
        // behavior. They have no verified tool-free fork for `/btw`.
        if context.summary_only {
            return Err(E::UnsupportedConfiguration);
        }
        let authorization = catalog_authorization(&context.instance).ok_or(
            if context.instance.profile.is_none() {
                E::AuthorizationRequired
            } else {
                E::InvalidInput
            },
        )?;
        let environment = self.agents.environment();
        let antigravity_auth = if entry.id == "antigravity" {
            let mode = match self.agents.channels().resources() {
                Some(channels) => channels
                    .antigravity_auth(&environment)
                    .map_err(|_| E::Storage)?
                    .resolved
                    .into(),
                None => AgentConfigService::resolve_antigravity_auth_mode(
                    AntigravityAuthMode::Auto,
                    &environment,
                )
                .into(),
            };
            Some(mode)
        } else {
            None
        };
        let found =
            find_catalog_executables(entry, &environment).map_err(|_| E::ExecutorUnavailable)?;
        if !authorization.matches(entry) || authorization.current(&found).is_none() {
            return Err(E::AuthorizationRequired);
        }
        let lab_session =
            SessionId::new(context.session_id.clone()).map_err(|_| E::InvalidInput)?;
        let resume_native = context
            .resume_native
            .clone()
            .map(NativeSessionId::new)
            .transpose()
            .map_err(|_| E::InvalidInput)?;
        std::fs::create_dir_all(&context.private_state).map_err(|_| E::Storage)?;
        let pi = match entry.control.as_ref().map(|control| control.driver) {
            Some(ControlDriver::PiRpc) => Some(pi_session(
                &context.private_state,
                &lab_session,
                resume_native.as_ref(),
            )?),
            _ => None,
        };
        let bridge = NativeBridgeConfig {
            executable: self.bridge_executable.clone(),
            url: context.bridge_url.clone(),
            token: context.bridge_token.clone(),
        };
        let launch = resolve_catalog_launch_with_reasoning_mode(
            &CatalogLaunchRequest {
                entry,
                authorization: &authorization,
                environment: &environment,
                lab_session: lab_session.clone(),
                attempt: context.attempt_id.clone(),
                instance: InstanceId::new(context.instance.instance_id.clone())
                    .map_err(|_| E::InvalidInput)?,
                runtime_version: context.runtime_version.clone(),
                cwd: context.project.workspace.clone(),
                private_state: context.private_state.clone(),
                model: context.instance.model.as_deref(),
                antigravity_auth,
                resume_native: resume_native.clone(),
                bridge: &bridge,
                pi: pi.clone(),
            },
            context.instance.reasoning_effort.as_deref(),
            context.mode == ControlMode::Automatic,
        )
        .map_err(catalog_error)?;
        let mut launch = launch;
        let acp_mode_restarts = matches!(&launch.runtime, ChannelRuntime::Acp(_)).then(|| {
            !authorization.auto_bypass_args.is_empty()
                || !authorization.auto_bypass_env.is_empty()
                || authorization.auto_bypass_adapter.is_some()
        });
        let acp_resume_contract = matches!(&launch.runtime, ChannelRuntime::Acp(_))
            .then(|| self.exact_resume(&context.instance));
        // On-demand loading, where the runtime can be told at launch: OpenCode
        // starts without the MCP servers of its own configuration. The Lab
        // bridge is passed in the session and is not one of them.
        let mut external_mcp = None;
        if let ChannelRuntime::Acp(acp) = &mut launch.runtime
            && acp.opencode_permission_overlay
            && context.frozen_tools.is_none()
            && self.native_mcp_on_demand()
        {
            acp.disabled_mcp = prismlab_host::agent_config::native_mcp::opencode_mcp_names(
                entry,
                &environment,
                &context.project.workspace,
            );
            external_mcp = Some(prismlab_host::NativeToolProjection::Disabled);
        }
        if let ChannelRuntime::Acp(acp) = &mut launch.runtime
            && entry.id == "grok-build"
            && context.frozen_tools.is_none()
            && self.native_mcp_on_demand()
        {
            // Keep Grok Build's Claude/Cursor/Codex compat MCP auto-import off
            // under on-demand MCP routing so broken external MCP entries cannot
            // starve the `prismlab` bridge or stall `search_tool`.
            acp.grok_disable_foreign_mcp = true;
        }
        if readiness
            && let ChannelRuntime::Acp(acp) = &mut launch.runtime
            && !acp.amp_session_options
        {
            // Readiness checks have no registered bridge token; omitting the
            // Lab MCP server avoids spurious session/new failures on strict
            // ACP peers (such as omp) while guaranteeing zero Lab tool access.
            acp.mcp_servers.clear();
        }
        let policy = CatalogLaunchPolicy::new_for_mode(
            authorization,
            context.project.workspace.clone(),
            context.private_state.clone(),
            context.session_id.clone(),
            self.bridge_executable.clone(),
            context.mode == ControlMode::Automatic,
        );
        // A Pi launch gets a new private extension; it is removed again when
        // the spawn is refused, and otherwise once shutdown has completed.
        let extension =
            prepare_catalog_launch(&launch, &self.bridge_executable).map_err(catalog_error)?;
        let control_file = match &launch.runtime {
            ChannelRuntime::Acp(acp) => acp.permission_patch.clone(),
            _ => None,
        };
        // Facts from the actual resolved session configuration/extension,
        // never inferred from a catalog Agent's name or advertised ability.
        let lab_bridge = match &launch.runtime {
            ChannelRuntime::Acp(acp) => Some(
                if acp.lab_shell_cli || acp.mcp_servers.iter().any(|s| s.name == "prismlab") {
                    prismlab_host::LabBridgeProjection::Configured
                } else {
                    prismlab_host::LabBridgeProjection::Disabled
                },
            ),
            ChannelRuntime::PiRpc(_) if extension.is_some() => {
                Some(prismlab_host::LabBridgeProjection::Configured)
            }
            _ => None,
        };
        let tool_projection = Some(prismlab_host::LaunchToolProjection {
            lab_bridge,
            // A catalog recipe may alter native discovery; its inheritance
            // semantics are not established by the bridge configuration.
            // Only the on-demand overlay above states what happened to the
            // servers of the Agent's own local configuration.
            external_mcp,
            skills: None,
        });
        let recreated_record = pi.as_ref().and_then(|pi| {
            (resume_native.is_some() && launch.resume_native.is_none())
                .then(|| pi.resume_record.clone())
                .flatten()
        });
        let header_capture = if let Some((runtime, target)) =
            crate::agent_config::additional_config_targets(&environment)
                .into_iter()
                .find(|(runtime, _)| runtime.id() == context.instance.runtime.as_str())
        {
            let target = if target.is_absolute() {
                target
            } else {
                launch.cwd.join(target)
            };
            let secondary = runtime
                .secondary_file()
                .map(|name| target.with_file_name(name));
            let model = match &launch.runtime {
                ChannelRuntime::Acp(acp) => acp
                    .requested_model
                    .as_deref()
                    .or(context.instance.model.as_deref()),
                ChannelRuntime::PiRpc(pi) => pi.model.as_deref(),
                _ => context.instance.model.as_deref(),
            };
            header_redaction::capture(
                &self.agents,
                context,
                runtime,
                &target,
                secondary.as_deref(),
                &launch.cwd,
                model,
                (runtime == agent_config::ConfigRuntime::Codex)
                    .then_some(context.launch.registered_resume_provider.as_deref())
                    .flatten(),
            )
        } else {
            header_redaction::missing_target(&self.agents, context)
        };
        let header_secrets = match header_capture {
            Ok(secrets) => secrets,
            Err(error) => {
                if let Some(path) = &extension {
                    let _ = std::fs::remove_file(path);
                }
                if let Some(path) = &control_file {
                    let _ = std::fs::remove_file(path);
                }
                return Err(error);
            }
        };
        let channel =
            match SessionChannel::spawn_with_header_secrets(launch, &policy, None, header_secrets)
                .and_then(SessionWorker::new)
            {
                Ok(channel) => channel,
                Err(error) => {
                    if let Some(path) = &extension {
                        let _ = std::fs::remove_file(path);
                    }
                    if let Some(path) = &control_file {
                        let _ = std::fs::remove_file(path);
                    }
                    return Err(channel_start_error(error));
                }
            };
        Ok(Box::new(AuditedNativeChannel::new(
            context,
            NativeAdapter {
                channel,
                summary_only: context.summary_only,
                mode: context.mode,
                acp_mode_restarts,
                acp_resume_contract,
                pending_mode_update: None,
                restart_after_idle: false,
                tool_projection,
                bridge_file: extension,
                control_file,
                pi_record: pi.map(|pi| PiRecordRegistration {
                    private_state: context.private_state.clone(),
                    lab_session,
                    native: pi.native_session,
                    expected_record: pi.resume_record,
                    recreated_record,
                }),
            },
        )))
    }
}

/// A new Pi session gets a Lab-generated UUID. A resume keeps the registered
/// UUID and path; only the resolver may prove that a missing zero-prompt record
/// can be recreated empty under that same identity.
fn pi_session(
    private_state: &std::path::Path,
    lab_session: &SessionId,
    resume: Option<&NativeSessionId>,
) -> Result<PiCatalogSession, E> {
    let name = prismlab_collaboration::fresh_id("pi-extension-")?;
    let extension_file = private_state.join(format!("{name}.ts"));
    Ok(match resume {
        None => PiCatalogSession {
            native_session: NativeSessionId::new(uuid()?).map_err(|_| E::InvalidInput)?,
            extension_file,
            resume_record: None,
        },
        Some(native) => PiCatalogSession {
            native_session: native.clone(),
            extension_file,
            resume_record: Some(
                load_pi_session_record(private_state, lab_session, native)
                    .map_err(catalog_error)?,
            ),
        },
    })
}

/// Refusals before any process: a stale confirmation needs the user again,
/// an invalid model is a correctable input, an unknown MCP configuration
/// location cannot honour the Lab bridge, private files are storage, the
/// rest are capability limits.
fn catalog_error(error: CatalogLaunchError) -> E {
    match error {
        CatalogLaunchError::StartupClosureUnconfirmed(id) => E::StartupClosureUnconfirmed(id),
        CatalogLaunchError::AuthorizationStale => E::AuthorizationRequired,
        CatalogLaunchError::ModelInvalid => E::InvalidInput,
        CatalogLaunchError::ResumeModelChanged => E::ResumeModelChanged,
        CatalogLaunchError::ResumeModelUnregistered => E::ResumeModelUnregistered,
        CatalogLaunchError::BridgeConfigUnavailable => E::UnsupportedConfiguration,
        CatalogLaunchError::BridgeNameConflict => E::BridgeNameConflict,
        CatalogLaunchError::PrivateStateUnavailable => E::Storage,
        _ => E::UnsupportedConfiguration,
    }
}

/// Resolves per-model native controls (`fast_mode_supported`, `ultracode_supported`,
/// `service_tiers`) combining the local native catalog with saved/applied `ChannelModel`
/// metadata. On modern Claude Code (`>= 2.1.284`), third-party/relay/channel models
/// not listed in `catalog.items` inherit `ultracode_supported: Some(true)` unless
/// explicitly marked `reasoning_disabled`.
pub(crate) fn resolved_controls_with_channels(
    agents: &AgentDirectory,
    runtime: &str,
    catalog: &prismlab_host::agent_config::native_models::NativeModelChoices,
    model: Option<&str>,
) -> Option<prismlab_host::agent_config::native_models::NativeModelControls> {
    use prismlab_host::agent_config::native_models::{
        NativeModelControls, NativeServiceTier, codex_service_tier,
    };
    let normalize = |id: &str| {
        let trimmed = id.trim();
        trimmed
            .split('[')
            .next()
            .unwrap_or(trimmed)
            .trim()
            .to_ascii_lowercase()
    };
    let mut controls = match model {
        Some(model_id) => catalog
            .items
            .iter()
            .find(|item| item.id == model_id)
            .or_else(|| {
                let target = normalize(model_id);
                catalog
                    .items
                    .iter()
                    .find(|item| normalize(&item.id) == target)
            })
            .and_then(|item| item.controls.clone()),
        None => catalog.controls.clone(),
    };
    let modern_claude_ultracode = runtime == "claude"
        && (catalog.items.iter().any(|item| {
            item.controls
                .as_ref()
                .is_some_and(|c| c.ultracode_supported == Some(true))
        }) || catalog
            .controls
            .as_ref()
            .is_some_and(|c| c.ultracode_supported == Some(true)));
    if runtime == "claude" && modern_claude_ultracode {
        let target = controls.get_or_insert_with(|| NativeModelControls {
            default_ultracode: catalog.controls.as_ref().and_then(|c| c.default_ultracode),
            ..Default::default()
        });
        if target.ultracode_supported.is_none() {
            target.ultracode_supported = Some(true);
        }
    }
    if let Some(model_id) = model
        && let Some(channel_model) = lookup_channel_model(agents, runtime, model_id)
    {
        match runtime {
            "claude" => {
                let target = controls.get_or_insert_with(NativeModelControls::default);
                if channel_model.reasoning_disabled == Some(true) {
                    target.ultracode_supported = Some(false);
                } else if target.ultracode_supported.is_none() && modern_claude_ultracode {
                    target.ultracode_supported = Some(true);
                }
                if let Some(fast) = channel_model.effective_fast_mode() {
                    target.fast_mode_supported = Some(fast);
                }
            }
            "codex" => {
                let mut extra_tiers: Vec<String> = Vec::new();
                if let Some(tiers) = &channel_model.service_tiers {
                    for raw in tiers {
                        if let Some(canonical) = codex_service_tier(raw.trim()) {
                            let tier = canonical.to_owned();
                            if !extra_tiers.contains(&tier) {
                                extra_tiers.push(tier);
                            }
                        }
                    }
                }
                if channel_model.effective_fast_mode() == Some(true)
                    && !extra_tiers.iter().any(|tier| tier == "priority")
                {
                    extra_tiers.push("priority".into());
                }
                if !extra_tiers.is_empty() {
                    let target = controls.get_or_insert_with(NativeModelControls::default);
                    if !target
                        .service_tiers
                        .iter()
                        .any(|option| option.value == "default")
                    {
                        target.service_tiers.insert(
                            0,
                            NativeServiceTier {
                                value: "default".into(),
                                label: "标准".into(),
                                description: "按模型默认速度执行。".into(),
                            },
                        );
                    }
                    for tier in extra_tiers {
                        if !target
                            .service_tiers
                            .iter()
                            .any(|option| option.value == tier)
                        {
                            let (label, description) = match tier.as_str() {
                                "priority" => {
                                    ("快速（priority）".to_owned(), "渠道声明支持快速档位。")
                                }
                                "ultrafast" => {
                                    ("极速（ultrafast）".to_owned(), "渠道声明支持极速档位。")
                                }
                                "flex" => ("弹性（flex）".to_owned(), "渠道声明支持弹性档位。"),
                                _ => (tier.clone(), "渠道声明支持该服务档位。"),
                            };
                            target.service_tiers.push(NativeServiceTier {
                                value: tier,
                                label,
                                description: description.into(),
                            });
                        }
                    }
                }
            }
            _ => {}
        }
    }
    controls
}

fn lookup_channel_model(
    agents: &AgentDirectory,
    runtime: &str,
    model: &str,
) -> Option<prismlab_host::agent_config::ChannelModel> {
    use prismlab_host::agent_config::{ApiProtocol, AppliedChannelState, ConfigRuntime};
    let config_runtime = match runtime {
        "claude" => ConfigRuntime::Claude,
        "codex" => ConfigRuntime::Codex,
        _ => return None,
    };
    let service = agents.channels().resources()?;
    let channels = service.channels().ok()?;
    let normalize = |id: &str| {
        let trimmed = id.trim();
        trimmed
            .split('[')
            .next()
            .unwrap_or(trimmed)
            .trim()
            .to_ascii_lowercase()
    };
    let target = normalize(model);
    let matches_model = |item: &prismlab_host::agent_config::ChannelModel| {
        item.id == model || normalize(&item.id) == target
    };
    if let Some(AppliedChannelState::Active(facts)) = agents.channels().state(config_runtime)
        && let Some(channel) = channels.iter().find(|ch| ch.id == facts.channel_id)
        && let Some(found) = channel.models.iter().find(|item| matches_model(item))
    {
        return Some(found.clone());
    }
    let protocol_compatible = |protocol: ApiProtocol| match config_runtime {
        ConfigRuntime::Claude => protocol == ApiProtocol::AnthropicMessages,
        ConfigRuntime::Codex => protocol == ApiProtocol::OpenaiResponses,
        _ => true,
    };
    channels
        .iter()
        .filter(|ch| protocol_compatible(ch.protocol))
        .find_map(|ch| ch.models.iter().find(|item| matches_model(item)).cloned())
}

fn channel_start_error(error: ChannelError) -> E {
    match error {
        ChannelError::StartupClosureUnconfirmed(id) => E::StartupClosureUnconfirmed(id),
        ChannelError::BridgeNameConflict => E::BridgeNameConflict,
        ChannelError::OpenCodeConfigurationInvalid => E::OpenCodeConfigurationInvalid,
        ChannelError::LaunchDenied => E::Forbidden,
        ChannelError::InvalidInput | ChannelError::InvalidLaunch => E::InvalidInput,
        ChannelError::Unsupported => E::UnsupportedConfiguration,
        ChannelError::Transport(_) => E::ExecutorUnavailable,
        _ => E::UnsupportedConfiguration,
    }
}

#[cfg(test)]
fn catalog_channel_error(error: ChannelError) -> E {
    channel_start_error(error)
}

impl ChannelFactory for NativeFactory {
    fn detached_availability(
        &self,
    ) -> Option<Arc<dyn Fn(&AgentInstance) -> Availability + Send + Sync>> {
        let factory = Self {
            bridge_executable: self.bridge_executable.clone(),
            agents: self.agents.clone(),
        };
        Some(Arc::new(move |instance| factory.availability(instance)))
    }

    fn reconcile_startup_closure(
        &mut self,
        id: StartupClosureId,
        timeout: Duration,
    ) -> Result<StartupClosureReport, E> {
        prismlab_host::reconcile_startup_closure(id, timeout).map_err(|error| match error {
            StartupClosureError::NotRegistered => E::NotFound,
        })
    }
    fn check_resume_model(
        &self,
        instance: &AgentInstance,
        private: &Path,
        session: &str,
        native: &str,
        cwd: &Path,
    ) -> Result<(), E> {
        if self
            .entry(instance)
            .and_then(|entry| entry.control.as_ref())
            .and_then(|control| control.model_resume)
            .is_none()
        {
            return Ok(());
        }
        check_catalog_resume_model(
            private,
            &SessionId::new(session).map_err(|_| E::InvalidInput)?,
            &NativeSessionId::new(native).map_err(|_| E::InvalidInput)?,
            instance.runtime.as_str(),
            cwd,
            instance.model.as_deref(),
        )
        .map_err(catalog_error)
    }
    fn pinned_supported(&self, instance: &AgentInstance, mode: ControlMode) -> bool {
        instance.runtime == AgentRuntime::Codex
            && mode == ControlMode::Automatic
            && profile_choice(instance).is_some_and(|choice| {
                choice.selection.runtime == NativeRuntime::Codex
                    && choice.selection.source != NativeProfileSource::DirectLocal
            })
            && self.agents.resources().is_some()
    }
    fn preview_resources(
        &self,
        scope: &prismlab_application::ToolResourceScope,
        request: &[prismlab_application::ToolResourceRef],
    ) -> Result<Vec<prismlab_application::FrozenToolResource>, E> {
        self.agents
            .resources()
            .ok_or(E::UnsupportedConfiguration)?
            .preview_resources(scope, request)
            .map_err(resource_error)
    }
    fn freeze_resources(
        &self,
        scope: &prismlab_application::ToolResourceScope,
        command: &str,
        expected: &[prismlab_application::FrozenToolResource],
    ) -> Result<prismlab_application::FrozenToolSet, E> {
        let request = expected
            .iter()
            .map(|item| item.reference.clone())
            .collect::<Vec<_>>();
        let frozen = self
            .agents
            .resources()
            .ok_or(E::UnsupportedConfiguration)?
            .freeze_resources(scope, command, &request)
            .map_err(resource_error)?;
        if frozen.resources != expected {
            return Err(E::ConfigurationChanged);
        }
        Ok(frozen)
    }
    fn restore_resources(
        &self,
        scope: &prismlab_application::ToolResourceScope,
        set: &prismlab_application::FrozenToolSet,
    ) -> Result<(), E> {
        self.agents
            .resources()
            .ok_or(E::UnsupportedConfiguration)?
            .restore_frozen_resources(scope, set)
            .map(|_| ())
            .map_err(resource_error)
    }
    /// CONFIG DESIGN §6.2: which channel (if any) the launch reads, and the
    /// models it requests; recorded before `start` acts on the same facts.
    fn launch_observation(&self, instance: &AgentInstance, resume: bool) -> LaunchObservation {
        crate::launch_observation::observe(&self.agents, instance, resume)
    }
    fn launch_observation_in(
        &self,
        instance: &AgentInstance,
        resume: bool,
        workspace: &Path,
    ) -> LaunchObservation {
        crate::launch_observation::observe_in(&self.agents, instance, resume, Some(workspace))
    }
    fn supports_summary_only(&self, instance: &AgentInstance) -> bool {
        native_capabilities(instance).is_some_and(|capabilities| capabilities.summary_only)
    }
    fn compaction_support(
        &self,
        instance: &AgentInstance,
        mode: ControlMode,
        summary_only: bool,
    ) -> prismlab_host::CompactionSupport {
        use prismlab_host::agent_config::ControlDriver;
        let driver = match runtime(&instance.runtime) {
            Some(NativeRuntime::Claude) => ControlDriver::ClaudeStreamJson,
            Some(NativeRuntime::Codex) => ControlDriver::CodexAppServer,
            None => self
                .entry(instance)
                .and_then(|entry| entry.control.as_ref())
                .map(|control| control.driver)
                .unwrap_or(ControlDriver::Acp),
        };
        let mode = if summary_only {
            NativeControlMode::SummaryOnly
        } else {
            match mode {
                ControlMode::Automatic => NativeControlMode::Automatic,
                ControlMode::Fine => NativeControlMode::Fine,
            }
        };
        prismlab_host::compaction_support(driver, mode)
    }
    fn resolved_default_model(&self, instance: &AgentInstance, workspace: &Path) -> Option<String> {
        // An isolated source must use its own copied/private configuration.
        if profile_choice(instance)
            .is_some_and(|choice| choice.selection.source != NativeProfileSource::DirectLocal)
        {
            return None;
        }
        let entry = self.agents.entry(instance.runtime.as_str())?;
        crate::models::configured_models(&self.agents, entry, workspace, None).default_model
    }
    fn resolved_default_model_in(
        &self,
        instance: &AgentInstance,
        project: &ProjectRegistration,
    ) -> Option<String> {
        let entry = self.agents.entry(instance.runtime.as_str())?;
        let root = crate::models::catalog_root(project, instance).ok()?;
        crate::models::configured_models(&self.agents, entry, &project.workspace, root)
            .default_model
    }
    fn resolved_native_controls_in(
        &self,
        instance: &AgentInstance,
        project: &ProjectRegistration,
    ) -> Option<prismlab_host::agent_config::native_models::NativeModelControls> {
        let entry = self.agents.entry(instance.runtime.as_str())?;
        let root = crate::models::catalog_root(project, instance).ok()?;
        let catalog =
            crate::models::configured_models(&self.agents, entry, &project.workspace, root);
        let model = instance
            .model
            .as_deref()
            .or(catalog.default_model.as_deref());
        resolved_controls_with_channels(&self.agents, instance.runtime.as_str(), &catalog, model)
    }
    /// The isolated sources run the native process on its Lab private root
    /// (copied files, a private login or the environment only), so a write to
    /// the runtime's own user configuration does not reach them. DirectLocal
    /// reads that configuration: it answers for `change.target_path`.
    /// Catalog instances use the explicitly configured ordinary native targets.
    fn reads_native_config(&self, instance: &AgentInstance, change: &NativeConfigChange) -> bool {
        reads_user_config(&self.agents.environment(), instance, &change.target_path)
    }
    fn reads_native_config_in(
        &self,
        instance: &AgentInstance,
        change: &NativeConfigChange,
        workspace: &Path,
    ) -> bool {
        reads_user_config_in(
            &self.agents.environment(),
            instance,
            &change.target_path,
            Some(workspace),
        )
    }
    fn native_config_reloads(
        &self,
        instance: &AgentInstance,
        change: &NativeConfigChange,
        workspace: &Path,
    ) -> bool {
        if !reads_user_config_in(
            &self.agents.environment(),
            instance,
            &change.target_path,
            Some(workspace),
        ) {
            return false;
        }
        // Magpie distinguishes file watchers from live RPC and gateway settings.
        // CodeBuddy reloads models.json definitions, not settings.json defaults.
        if instance.runtime.as_str() == "codebuddy"
            && change
                .target_path
                .file_name()
                .and_then(|name| name.to_str())
                == Some("models.json")
        {
            return self
                .agents
                .catalog()
                .hot_reload_state("codebuddy", &change.categories)
                == prismlab_host::agent_config::HotReloadState::Live;
        }
        // Kimi Code 2.x (~/.kimi-code/config.toml) reloads new models; legacy
        // ~/.kimi and active provider-client changes are not covered by that evidence.
        let is_kimi_code_toml = instance.runtime.as_str() == "kimi"
            && change.target_path.file_name().and_then(|n| n.to_str()) == Some("config.toml")
            && change
                .target_path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                != Some(".kimi");
        if !is_kimi_code_toml {
            return false;
        }
        self.agents
            .catalog()
            .hot_reload_state("kimi", &change.categories)
            == prismlab_host::agent_config::HotReloadState::Live
    }
    fn hot_reload_state(
        &self,
        instance: &AgentInstance,
        categories: &[String],
        native_config: bool,
    ) -> &'static str {
        if !native_config {
            return "unsupported";
        }
        match self
            .agents
            .catalog()
            .hot_reload_state(instance.runtime.as_str(), categories)
        {
            prismlab_host::agent_config::HotReloadState::RequiresRestart => "requires_restart",
            prismlab_host::agent_config::HotReloadState::Unknown => "unknown",
            prismlab_host::agent_config::HotReloadState::Live => "requires_restart",
        }
    }
    fn supports_mode(&self, instance: &AgentInstance, mode: ControlMode) -> bool {
        let capabilities = match native_capabilities(instance) {
            Some(capabilities) => capabilities,
            None => match self.entry(instance) {
                Some(entry) => catalog_capabilities(entry),
                None => return false,
            },
        };
        match mode {
            ControlMode::Automatic => capabilities.automatic,
            ControlMode::Fine => capabilities.fine,
        }
    }
    fn can_coordinate(&self, instance: &AgentInstance) -> bool {
        runtime(&instance.runtime).is_some()
            || self.entry(instance).is_some_and(catalog_can_coordinate)
    }
    fn exact_resume(&self, instance: &AgentInstance) -> bool {
        runtime(&instance.runtime).is_some()
            || self.entry(instance).is_some_and(catalog_exact_resume)
    }
    fn parks_idle(&self, instance: &AgentInstance) -> bool {
        runtime(&instance.runtime).is_some()
            || self.entry(instance).is_some_and(|entry| {
                matches!(
                    catalog_launch_support(entry),
                    CatalogLaunchSupport::Launchable { verified: true }
                ) && catalog_exact_resume(entry)
            })
    }
    /// `model_choice`: a Run's own model reaches the launch where the entry
    /// names models on the command line (Claude Code, Codex, Pi and catalog
    /// entries with model arguments) or as an ACP session option; its own
    /// thinking level where the adapter sets one (`reasoning_selection`).
    /// The models are the model picker's local catalog of this instance.
    fn model_offer(
        &self,
        instance: &AgentInstance,
        project: &ProjectRegistration,
    ) -> prismlab_collaboration::ModelOffer {
        let Some(entry) = self.agents.entry(instance.runtime.as_str()) else {
            return prismlab_collaboration::ModelOffer::default();
        };
        let (default_model, models) = crate::models::catalog_root(project, instance)
            .ok()
            .map(|root| {
                let configured =
                    crate::models::configured_models(&self.agents, entry, &project.workspace, root);
                let items = configured
                    .items
                    .into_iter()
                    .map(|item| prismlab_collaboration::OfferedModel {
                        wire_model: item.wire_model,
                        context_tokens: item
                            .metadata
                            .as_ref()
                            .and_then(|metadata| metadata.context_tokens),
                        thinking: item.thinking.map(|thinking| {
                            if thinking.selectable {
                                thinking
                                    .options
                                    .into_iter()
                                    .map(|option| option.value)
                                    .collect()
                            } else {
                                Vec::new()
                            }
                        }),
                        id: item.id,
                    })
                    .collect();
                (configured.default_model, items)
            })
            .unwrap_or_default();
        prismlab_collaboration::ModelOffer {
            model: crate::agents::model_selection(entry) != "none",
            thinking: crate::agents::reasoning_selection(entry) != "not_integrated",
            default_model,
            models,
        }
    }
    fn library(&self) -> Vec<prismlab_collaboration::LibraryEntry> {
        crate::library::index(self.agents.resources().as_deref())
    }
    fn library_checked(&self) -> Result<Vec<prismlab_collaboration::LibraryEntry>, E> {
        crate::library::checked_index(self.agents.resources().as_deref())
    }
    fn skill_text(
        &self,
        id: &str,
        file: Option<&str>,
    ) -> Result<prismlab_collaboration::SkillText, E> {
        crate::library::skill_text(
            self.agents.resources().as_deref(),
            self.agents.skills_root(),
            id,
            file,
        )
    }
    fn availability(&self, instance: &AgentInstance) -> Availability {
        let Some(native) = runtime(&instance.runtime) else {
            return self.catalog_availability(instance);
        };
        let executable = match self.agents.native_executable_cached(native) {
            Ok(_) => Availability {
                availability: "available",
                detail: None,
            },
            Err(error) => native_executable_error(error),
        };
        if executable.availability != "available" {
            return executable;
        }
        self.profile_availability(native, instance)
    }
    fn runtime_version(&self, instance: &AgentInstance) -> String {
        self.runtime_version_checked(instance)
            .unwrap_or_else(|_| "native version unprobed".into())
    }
    fn runtime_version_checked(&self, instance: &AgentInstance) -> Result<String, E> {
        let unprobed = || "native version unprobed".to_owned();
        match runtime(&instance.runtime) {
            Some(native) => {
                let Ok(executable) =
                    discover_native_executable_in(native, &self.agents.environment())
                else {
                    return Ok(unprobed());
                };
                match probe_native_version(&executable) {
                    Ok(version) => Ok(version),
                    Err(NativeProfileError::StartupClosureUnconfirmed(id)) => {
                        Err(E::StartupClosureUnconfirmed(id))
                    }
                    Err(_) => Ok(unprobed()),
                }
            }
            None => {
                let Some(executable) = self.current_executable(instance) else {
                    return Ok(unprobed());
                };
                match probe_catalog_version(&executable) {
                    Ok(version) => Ok(version),
                    Err(prismlab_host::agent_config::ExecutableSearchError::StartupClosureUnconfirmed(id)) => Err(E::StartupClosureUnconfirmed(id)),
                    Err(_) => Ok(unprobed()),
                }
            }
        }
    }
    fn start(&mut self, context: &ChannelContext) -> Result<Box<dyn NativeChannel>, E> {
        self.start_configured(context, None, None)
    }
    fn start_side_question(
        &mut self,
        context: &ChannelContext,
        source_native_session: &str,
    ) -> Result<Box<dyn NativeChannel>, E> {
        self.start_configured(context, None, Some(source_native_session))
    }
}

impl NativeFactory {
    pub(crate) fn start_readiness(
        &mut self,
        context: &ChannelContext,
        configuration: &ReadinessProjectConfiguration,
    ) -> Result<Box<dyn NativeChannel>, E> {
        if !configuration.complete {
            return Err(E::UnsupportedConfiguration);
        }
        self.start_configured(context, Some(configuration), None)
    }

    fn start_configured(
        &mut self,
        context: &ChannelContext,
        readiness: Option<&ReadinessProjectConfiguration>,
        fork_source: Option<&str>,
    ) -> Result<Box<dyn NativeChannel>, E> {
        let Some(native) = runtime(&context.instance.runtime) else {
            if fork_source.is_some() {
                return Err(E::UnsupportedConfiguration);
            }
            return self.start_catalog(context, readiness.is_some());
        };
        if fork_source.is_some() && native != NativeRuntime::Claude {
            return Err(E::UnsupportedConfiguration);
        }
        let choice: ProfileChoice = serde_json::from_value(
            context
                .instance
                .profile
                .clone()
                .ok_or(E::AuthorizationRequired)?,
        )
        .map_err(|_| E::InvalidInput)?;
        let control = if context.summary_only {
            NativeControlMode::SummaryOnly
        } else {
            match context.mode {
                ControlMode::Automatic => NativeControlMode::Automatic,
                ControlMode::Fine => NativeControlMode::Fine,
            }
        };
        // Summary-only is Claude-only and keeps tools disabled for either a
        // new session, a resume, or a fork. Fine keeps the selected runtime's
        // normal approval behavior, including DirectLocal.
        if control == NativeControlMode::SummaryOnly && native != NativeRuntime::Claude {
            return Err(E::UnsupportedConfiguration);
        }
        let mut request = profile_request(
            &context.project,
            &context.instance,
            choice.selection,
            &self.agents.environment(),
        )?;
        request.runtime_version = Some(context.runtime_version.clone());
        // The collaboration layer owns the session's private root: a resume
        // after a model edit stays in the registered root of that session.
        if context.frozen_tools.is_none() {
            request.private_native_root = context.private_state.clone();
        }
        let prepared =
            prepare_native_profile(&request, &choice.consent).map_err(native_profile_error)?;
        let prepared = if context.frozen_tools.is_some() {
            prepared
                .for_pinned_run(&context.private_state)
                .map_err(native_profile_error)?
        } else if self.native_mcp_on_demand() {
            prepared.with_native_mcp_on_demand()
        } else {
            prepared
        };
        let pinned = if let Some(set) = &context.frozen_tools {
            if !self.pinned_supported(&context.instance, context.mode) || context.summary_only {
                return Err(E::UnsupportedConfiguration);
            }
            let captured = self
                .agents
                .resources()
                .ok_or(E::UnsupportedConfiguration)?
                .captured_resources(&set.scope, set)
                .map_err(resource_error)?;
            Some(
                prepared
                    .project_pinned_resources(&captured)
                    .map_err(native_profile_error)?,
            )
        } else {
            None
        };
        let native_session = match native {
            NativeRuntime::Claude => Some(uuid()?),
            NativeRuntime::Codex => None,
        };
        // A Codex cold resume on an attributed Lab channel names its provider
        // and approved model explicitly (CONFIG DESIGN §6.3); no key or URL
        // enters argv, environment or thread options.
        let (model, model_provider) = crate::launch_observation::launch_model(native, context);
        let mut parts = if let Some(source_native_session) = fork_source {
            prepared.claude_fork_launch_parts(
                source_native_session.to_owned(),
                native_session.clone().ok_or(E::Unsupported)?,
                model,
                context.instance.reasoning_effort.clone(),
                Some(context.session_id.clone()),
            )
        } else {
            prepared.launch_parts(&NativeLaunchRequest {
                bridge: NativeBridgeConfig {
                    executable: self.bridge_executable.clone(),
                    url: context.bridge_url.clone(),
                    token: context.bridge_token.clone(),
                },
                session: match &context.resume_native {
                    Some(native) => NativeSessionMode::Resume {
                        native_session: native.clone(),
                    },
                    None => NativeSessionMode::Create {
                        native_session: native_session.clone(),
                    },
                },
                model,
                reasoning_effort: context.instance.reasoning_effort.clone(),
                reasoning_native_reset: context.instance.reasoning_native_reset,
                restricted_builtin_tools: context.restricted_builtin_tools.clone(),
                control,
                lab_session: Some(context.session_id.clone()),
                model_provider,
            })
        }
        .map_err(native_profile_error)?;
        // Explicit null on resume clears the old thread override; omission would
        // preserve it. A configured native tier is restored instead when present.
        let tier = context.instance.service_tier.clone().or_else(|| {
            self.resolved_native_controls_in(&context.instance, &context.project)
                .and_then(|controls| controls.default_service_tier)
        });
        parts
            .apply_model_controls(
                (native == NativeRuntime::Codex).then_some(tier.as_deref()),
                context.instance.fast_mode,
                context.instance.ultracode,
            )
            .map_err(native_profile_error)?;
        if let Some(configuration) = readiness {
            configuration
                .apply_native_parts(&mut parts)
                .map_err(native_profile_error)?;
        }
        if let Some(set) = &context.frozen_tools {
            if set
                .resources
                .iter()
                .any(|item| item.reference.kind == prismlab_application::ToolResourceKind::Mcp)
            {
                parts.tool_projection.external_mcp =
                    Some(NativeToolProjection::InheritedPlusPinned);
            }
            if set
                .resources
                .iter()
                .any(|item| item.reference.kind == prismlab_application::ToolResourceKind::Skill)
            {
                parts.tool_projection.skills = Some(NativeToolProjection::InheritedPlusPinned);
            }
        }
        let header_target = parts.native_config_root.join(match native {
            NativeRuntime::Claude => "settings.json",
            NativeRuntime::Codex => "config.toml",
        });
        let header_model = parts
            .codex_thread_options
            .get("model")
            .and_then(serde_json::Value::as_str)
            .or(context.instance.model.as_deref());
        let header_provider = parts
            .codex_thread_options
            .get("modelProvider")
            .and_then(serde_json::Value::as_str)
            .or(context.launch.registered_resume_provider.as_deref());
        let header_secrets = match header_redaction::capture(
            &self.agents,
            context,
            native.into(),
            &header_target,
            None,
            &parts.cwd,
            header_model,
            header_provider,
        ) {
            Ok(secrets) => secrets,
            Err(error) => {
                if let Some(path) = &parts.bridge_config_file {
                    let _ = std::fs::remove_file(path);
                }
                if let Some(path) = &parts.control_config_file {
                    let _ = std::fs::remove_file(path);
                }
                return Err(error);
            }
        };
        let launch = ChannelLaunch {
            lab_session: SessionId::new(context.session_id.clone()).map_err(|_| E::InvalidInput)?,
            attempt: context.attempt_id.clone(),
            instance: InstanceId::new(context.instance.instance_id.clone())
                .map_err(|_| E::InvalidInput)?,
            runtime: match native {
                NativeRuntime::Codex => ChannelRuntime::Codex,
                NativeRuntime::Claude => ChannelRuntime::Claude {
                    native_session: NativeSessionId::new(
                        context
                            .resume_native
                            .clone()
                            .or(native_session)
                            .ok_or(E::InvalidInput)?,
                    )
                    .map_err(|_| E::InvalidInput)?,
                },
            },
            runtime_version: context.runtime_version.clone(),
            executable: parts.executable,
            arguments: parts.args,
            environment: parts.env,
            cwd: parts.cwd,
            private_state: parts.private_native_root,
            resume_native: if fork_source.is_some() {
                None
            } else {
                context.resume_native.clone()
            }
            .map(NativeSessionId::new)
            .transpose()
            .map_err(|_| E::InvalidInput)?,
            codex_thread_options: parts.codex_thread_options,
            limits: Default::default(),
        };
        let policy = ExactLaunch {
            executable: launch.executable.clone(),
            workspace: context.project.workspace.clone(),
            private: context.private_state.clone(),
            session: context.session_id.clone(),
        };
        let channel =
            SessionChannel::spawn_with_header_secrets(launch, &policy, pinned, header_secrets)
                .and_then(SessionWorker::new)
                .map_err(channel_start_error)?;
        Ok(Box::new(AuditedNativeChannel::new(
            context,
            NativeAdapter {
                channel,
                summary_only: context.summary_only,
                mode: context.mode,
                acp_mode_restarts: None,
                acp_resume_contract: None,
                pending_mode_update: None,
                restart_after_idle: false,
                tool_projection: Some(parts.tool_projection),
                bridge_file: parts.bridge_config_file,
                control_file: parts.control_config_file,
                pi_record: None,
            },
        )))
    }
}

fn resource_error(error: prismlab_host::agent_config::AgentConfigError) -> E {
    match error {
        prismlab_host::agent_config::AgentConfigError::VersionConflict
        | prismlab_host::agent_config::AgentConfigError::CommandConflict => E::ConfigurationChanged,
        prismlab_host::agent_config::AgentConfigError::Busy => E::Busy,
        _ => E::UnsupportedConfiguration,
    }
}

/// A policy lookup that did not finish in time is not a capability gap: the
/// launch was refused without starting anything and may be retried. A
/// DirectLocal session created on another configuration root cannot be
/// resumed exactly here; nothing is started in its place.
fn native_profile_error(error: NativeProfileError) -> E {
    match error {
        NativeProfileError::StartupClosureUnconfirmed(id) => E::StartupClosureUnconfirmed(id),
        NativeProfileError::ControlPolicyCheckTimedOut => E::Busy,
        NativeProfileError::DirectRootChanged => E::ConfigurationChanged,
        NativeProfileError::BridgeNameConflict => E::BridgeNameConflict,
        NativeProfileError::InvalidSession
        | NativeProfileError::InvalidModel
        | NativeProfileError::InvalidBridge => E::InvalidInput,
        NativeProfileError::ConfigurationConsentRequired
        | NativeProfileError::CredentialConsentRequired => E::AuthorizationRequired,
        NativeProfileError::ExecutableMissing
        | NativeProfileError::UnsupportedExecutable
        | NativeProfileError::NodeMissing => E::ExecutorUnavailable,
        NativeProfileError::Io(_) => E::UnsupportedConfiguration,
        _ => E::UnsupportedConfiguration,
    }
}

#[cfg(test)]
fn launch_error(error: NativeProfileError) -> E {
    native_profile_error(error)
}

struct ExactLaunch {
    executable: PathBuf,
    workspace: PathBuf,
    private: PathBuf,
    session: String,
}
impl ChannelLaunchPolicy for ExactLaunch {
    fn authorize_channel(&self, launch: &ChannelLaunch) -> Result<(), ChannelLaunchDenied> {
        if launch.executable == self.executable
            && launch.cwd == self.workspace
            && launch.private_state == self.private
            && launch.lab_session.as_str() == self.session
        {
            Ok(())
        } else {
            Err(ChannelLaunchDenied)
        }
    }
}

struct NativeAdapter {
    channel: SessionWorker,
    summary_only: bool,
    mode: ControlMode,
    /// ACP modes with catalogued launch-time bypass flags/config need a fresh
    /// process; peers with identical Fine/Automatic launch profiles only need
    /// the coordinator's mode context updated.
    acp_mode_restarts: Option<bool>,
    /// Catalog permission to resume plus the live ACP peer capability are both
    /// required before a launch-profile change may close this session.
    acp_resume_contract: Option<bool>,
    /// A restart-sensitive change requested during a turn/compaction is applied
    /// as soon as that native work settles, without interrupting it.
    pending_mode_update: Option<ControlMode>,
    restart_after_idle: bool,
    tool_projection: Option<prismlab_host::LaunchToolProjection>,
    bridge_file: Option<PathBuf>,
    control_file: Option<PathBuf>,
    /// Pi registration identity retained for readiness and prompt barriers.
    pi_record: Option<PiRecordRegistration>,
}

/// Where the exact record of a new Pi session is registered: only the Lab
/// private root, never a snapshot, diagnostic, feed or export.
struct PiRecordRegistration {
    private_state: PathBuf,
    lab_session: SessionId,
    native: NativeSessionId,
    /// An existing registration is checked, never recreated on readiness.
    expected_record: Option<PathBuf>,
    /// The old path of a proven empty session recreated under the same UUID.
    recreated_record: Option<PathBuf>,
}

impl NativeAdapter {
    fn apply_pending_mode_update(&mut self) {
        let Some(mode) = self.pending_mode_update else {
            return;
        };
        if self.channel.active_turn_key().is_some() || self.channel.is_compacting() {
            return;
        }
        self.pending_mode_update = None;
        let outcome = if let Some(restart) = self.acp_mode_restarts {
            Ok(restart)
        } else {
            let native_mode = match mode {
                ControlMode::Automatic => NativeControlMode::Automatic,
                ControlMode::Fine => NativeControlMode::Fine,
            };
            self.channel.update_control_mode(native_mode)
        };
        match outcome {
            Ok(true) | Err(_) => self.restart_after_idle = true,
            Ok(false) => {}
        }
    }

    /// Registers the record Pi reported at readiness before the engine sees
    /// the Ready event. Failed registration also blocks every prompt write.
    fn register_pi_record(&mut self, events: &mut Vec<ChannelEvent>) {
        let Some(position) = events
            .iter()
            .position(|event| matches!(event, ChannelEvent::Ready { .. }))
        else {
            return;
        };
        let Some(registration) = self.pi_record.as_ref() else {
            return;
        };
        let saved = self.channel.pi_session_record().is_some_and(|record| {
            match &registration.recreated_record {
                Some(previous) => rebind_empty_pi_session_record(
                    &registration.private_state,
                    &registration.lab_session,
                    &registration.native,
                    previous,
                    &record,
                ),
                None if registration.expected_record.is_some() => load_pi_session_record(
                    &registration.private_state,
                    &registration.lab_session,
                    &registration.native,
                )
                .and_then(|expected| {
                    (Some(&expected) == registration.expected_record.as_ref() && expected == record)
                        .then_some(())
                        .ok_or(CatalogLaunchError::ResumeRecordUnavailable)
                }),
                None => save_empty_pi_session_record(
                    &registration.private_state,
                    &registration.lab_session,
                    &registration.native,
                    &record,
                ),
            }
            .is_ok()
        });
        if !saved {
            events.insert(
                position,
                ChannelEvent::Diagnostic {
                    code: "pi_session_record_unregistered",
                },
            );
        }
    }
}
impl NativeChannel for NativeAdapter {
    fn owned_process(&self) -> Option<prismlab_runtime::process::OwnedProcessView> {
        self.channel.owned_process()
    }
    fn pinned_report(&self) -> Option<PinnedResourceReport> {
        self.channel.pinned_report()
    }
    fn ready(&self) -> bool {
        self.channel.is_ready() && !self.restart_after_idle
    }
    fn steering_target(&self) -> Option<ChannelSteeringTarget> {
        self.channel.steering_target()
    }
    fn steer(&mut self, id: &str, target: &ChannelSteeringTarget, text: &str) -> Result<u64, E> {
        self.channel
            .steer(id, target, text)
            .map_err(|error| match error {
                ChannelError::NeedsReconciliation | ChannelError::Protocol => {
                    E::CurrentInputUncertain
                }
                ChannelError::Transport(prismlab_runtime::process::TransportError::QueueFull) => {
                    E::Busy
                }
                _ => E::InvalidTransition,
            })
    }
    fn send_turn(&mut self, id: &str, text: &str) -> Result<u64, E> {
        if self.restart_after_idle || self.pending_mode_update.is_some() {
            return Err(E::InvalidTransition);
        }
        if let Some(registration) = &self.pi_record {
            if !self.channel.is_ready() || self.channel.active_turn_key().is_some() {
                return Err(E::InvalidTransition);
            }
            let record = self.channel.pi_session_record().ok_or(E::Storage)?;
            mark_pi_session_prompt(
                &registration.private_state,
                &registration.lab_session,
                &registration.native,
                &record,
            )
            .map_err(catalog_error)?;
        }
        self.channel
            .send_turn(id, text)
            .map_err(|error| match error {
                ChannelError::Transport(prismlab_runtime::process::TransportError::QueueFull) => {
                    E::Busy
                }
                ChannelError::NotReady
                | ChannelError::TurnActive
                | ChannelError::InvalidInput
                | ChannelError::DuplicateTurn
                | ChannelError::EntropyUnavailable
                | ChannelError::Unsupported
                | ChannelError::Transport(
                    prismlab_runtime::process::TransportError::InputClosed
                    | prismlab_runtime::process::TransportError::InvalidFrame
                    | prismlab_runtime::process::TransportError::FrameTooLarge
                    | prismlab_runtime::process::TransportError::SequenceExhausted,
                ) => E::InvalidTransition,
                // NeedsReconciliation / Protocol / any other transport error may have
                // already enqueued or written bytes; never classify as NotWritten.
                _ => E::CurrentInputUncertain,
            })
    }
    fn compact(&mut self) -> Result<u64, E> {
        self.channel.compact().map_err(|error| match error {
            ChannelError::Unsupported => E::Unsupported,
            ChannelError::TurnActive
            | ChannelError::Transport(prismlab_runtime::process::TransportError::QueueFull) => {
                E::Busy
            }
            // Non-transient / poisoned / closed states (`NotReady`, `NeedsReconciliation`,
            // `Protocol`, `Transport(_)`, etc.) map to `ExecutorUnavailable` so `engine.rs`
            // settles `pending_compactions` fail-soft instead of retrying forever.
            _ => E::ExecutorUnavailable,
        })
    }
    fn supports_compaction(&self) -> bool {
        self.channel.supports_compaction()
    }
    fn interrupt(&mut self, id: &str) -> Result<u64, E> {
        self.channel.interrupt(id).map_err(|error| match error {
            ChannelError::Transport(prismlab_runtime::process::TransportError::QueueFull) => {
                E::Busy
            }
            _ => E::InvalidTransition,
        })
    }
    fn permission(&mut self, id: &str, decision: ChannelPermissionDecision) -> Result<u64, E> {
        self.channel
            .answer_permission(id, decision)
            .map_err(|_| E::InvalidTransition)
    }
    fn permission_with_reason(
        &mut self,
        id: &str,
        decision: ChannelPermissionDecision,
        reason: Option<&str>,
    ) -> Result<u64, E> {
        self.channel
            .permission_with_reason(id, decision, reason)
            .map_err(|_| E::InvalidTransition)
    }
    fn question(
        &mut self,
        id: &str,
        answer: prismlab_host::ChannelQuestionAnswer,
    ) -> Result<u64, E> {
        self.channel
            .answer_question(id, answer)
            .map_err(|error| match error {
                ChannelError::Transport(prismlab_runtime::process::TransportError::QueueFull) => {
                    E::Busy
                }
                _ => E::InvalidTransition,
            })
    }
    fn poll(&mut self, limit: usize) -> Result<Vec<ChannelEvent>, E> {
        let mut events = self.channel.poll(limit, Duration::ZERO);
        self.apply_pending_mode_update();
        if self.pi_record.is_some() {
            self.register_pi_record(&mut events);
        }
        Ok(events)
    }
    fn last_output(&self) -> Option<std::time::Instant> {
        self.channel.last_frame()
    }
    fn last_retry(&self) -> Option<std::time::Instant> {
        self.channel.last_retry()
    }
    fn retry_progress(&self) -> Option<NativeRetryProgress> {
        self.channel.retry_progress()
    }
    fn background_work(&self) -> Option<bool> {
        if self.summary_only {
            Some(false)
        } else {
            self.channel.background_work()
        }
    }
    fn native_model_options(&self) -> Option<NativeModelOptions> {
        self.channel.native_model_options()
    }
    fn acp_agent(&self) -> Option<AcpAgentInfo> {
        self.channel.acp_agent()
    }
    fn native_model(&self) -> Option<NativeModelReport> {
        self.channel.native_model()
    }
    fn reasoning_options(&self) -> Option<prismlab_host::NativeReasoningOptions> {
        self.channel.reasoning_options()
    }
    fn tool_projection(&self) -> Option<prismlab_host::LaunchToolProjection> {
        self.tool_projection
    }
    fn header_observation(&self) -> Option<prismlab_host::NativeHeaderObservation> {
        self.channel.header_observation()
    }
    fn apply_runtime_settings(
        &mut self,
        update: &prismlab_host::RuntimeSettingsUpdate,
    ) -> Result<prismlab_host::LiveSettingsOutcome, E> {
        self.channel
            .apply_runtime_settings(update.clone())
            .map_err(|error| match error {
                ChannelError::NotReady | ChannelError::NeedsReconciliation => E::InvalidTransition,
                ChannelError::Transport(prismlab_runtime::process::TransportError::QueueFull) => {
                    E::Busy
                }
                _ => E::Unsupported,
            })
    }
    fn update_control_mode(&mut self, mode: ControlMode) -> Result<bool, E> {
        if self.mode == mode {
            return Ok(false);
        }
        if self.summary_only {
            self.mode = mode;
            return Ok(false);
        }
        if let Some(restart) = self.acp_mode_restarts {
            self.mode = mode;
            if restart && (self.channel.active_turn_key().is_some() || self.channel.is_compacting())
            {
                self.pending_mode_update = Some(mode);
                return Ok(false);
            }
            return Ok(restart);
        }
        let native_mode = match mode {
            ControlMode::Automatic => NativeControlMode::Automatic,
            ControlMode::Fine => NativeControlMode::Fine,
        };
        match self.channel.update_control_mode(native_mode) {
            Ok(restart) => {
                self.mode = mode;
                Ok(restart)
            }
            Err(ChannelError::TurnActive) => {
                self.mode = mode;
                self.pending_mode_update = Some(mode);
                Ok(false)
            }
            Err(error) => Err(match error {
                ChannelError::Transport(prismlab_runtime::process::TransportError::QueueFull) => {
                    E::Busy
                }
                _ => E::InvalidTransition,
            }),
        }
    }
    fn validate_control_mode(&self, mode: ControlMode) -> Result<(), E> {
        if self.mode != mode
            && self.acp_mode_restarts == Some(true)
            && (!self.acp_resume_contract.unwrap_or(false)
                || !self
                    .channel
                    .acp_agent()
                    .is_some_and(|agent| agent.load_session || agent.resume_session))
        {
            return Err(E::Unsupported);
        }
        Ok(())
    }
    fn needs_mode_restart(&self) -> bool {
        self.restart_after_idle
    }
    fn shutdown(&mut self) -> Result<ChannelShutdown, E> {
        self.shutdown_step(Duration::from_secs(2))
    }
    fn shutdown_step(&mut self, timeout: Duration) -> Result<ChannelShutdown, E> {
        let report = self.channel.shutdown(timeout.min(Duration::from_secs(2)));
        if report.complete
            && let Some(path) = self.bridge_file.take()
        {
            let _ = std::fs::remove_file(path);
        }
        if report.complete
            && let Some(path) = self.control_file.take()
        {
            let _ = std::fs::remove_file(path);
        }
        Ok(report)
    }
}

/// Observes the real adapter without changing its lifecycle, permissions or
/// native maintenance protocol. A receipt failure never consumes native events.
struct AuditedNativeChannel {
    inner: NativeAdapter,
    root: PathBuf,
    workspace: PathBuf,
    session: String,
    attempt: String,
    instance: String,
    resumed: bool,
    store: Option<ContextAuditStore>,
    pending_manifests: BTreeMap<String, ManifestDelivery>,
    receipts: BTreeMap<String, DeliveryStatus>,
    turns: BTreeMap<String, ChatTurn>,
    input_writes: BTreeMap<u64, String>,
    steering_inputs: BTreeMap<String, (String, Option<u64>)>,
    turn_indices: BTreeMap<String, u64>,
    tools: BTreeMap<(String, String), ObservedToolOutput>,
    spills: Option<SpillStore>,
    projection_incomplete: bool,
    compaction: Option<CompactionAudit>,
    summary_inputs: BTreeMap<String, Vec<String>>,
    summary_receipts: BTreeMap<String, String>,
    compaction_receipts: BTreeMap<String, CompactionStatus>,
    diagnostic: bool,
    diagnostic_reported: bool,
}

#[derive(Default)]
struct ObservedToolOutput {
    saw_call: bool,
    completed: bool,
    output_observed: bool,
    output: String,
    withheld: bool,
    spilled: bool,
}

impl AuditedNativeChannel {
    fn new(context: &ChannelContext, inner: NativeAdapter) -> Self {
        Self {
            inner,
            root: context.project.private_state.clone(),
            workspace: context.project.workspace.clone(),
            session: context.session_id.clone(),
            attempt: context.attempt_id.clone(),
            instance: context.instance.instance_id.clone(),
            resumed: context.resume_native.is_some(),
            store: None,
            pending_manifests: BTreeMap::new(),
            receipts: BTreeMap::new(),
            turns: BTreeMap::new(),
            input_writes: BTreeMap::new(),
            steering_inputs: BTreeMap::new(),
            turn_indices: BTreeMap::new(),
            tools: BTreeMap::new(),
            spills: None,
            projection_incomplete: false,
            compaction: None,
            summary_inputs: BTreeMap::new(),
            summary_receipts: BTreeMap::new(),
            compaction_receipts: BTreeMap::new(),
            diagnostic: false,
            diagnostic_reported: false,
        }
    }

    fn store(&mut self) -> Result<&ContextAuditStore, E> {
        if self.store.is_none() {
            self.store = Some(ContextAuditStore::open_writer(&self.root, &self.workspace)?);
        }
        self.store.as_ref().ok_or(E::Storage)
    }

    fn read_turn(&self, id: &str) -> Result<Option<ChatTurn>, E> {
        // Readiness sessions have no durable chat turn. Do not create a
        // collaboration database or manufacture a Run for them.
        let Some(db) = audit_read_database(&self.root.join("collaboration.sqlite"))? else {
            return Ok(None);
        };
        let turn: Option<ChatTurn> =
            audit_read_json(&db, "SELECT record FROM turns WHERE id=?1", [id])?;
        if let Some(turn) = &turn
            && (turn.session_id != self.session
                || turn.attempt_id != self.attempt
                || turn.instance_id != self.instance
                || turn.id != id)
        {
            return Err(E::CorruptStore);
        }
        db.verify_paths()?;
        Ok(turn)
    }

    fn freeze(&self, turn: &ChatTurn, text: &str) -> Result<Option<ManifestDelivery>, E> {
        let (Some(task), Some(run), Some(revision)) = (&turn.task_id, &turn.run_id, turn.revision)
        else {
            return Ok(None);
        };
        let db = audit_read_database(&self.root.join("collaboration.sqlite"))?.ok_or(E::Storage)?;
        let mut gaps = Vec::new();
        let mut references = Vec::new();
        let mut skills = Vec::new();
        let mut materials = Vec::new();

        // The renderer always sends the ID-only roster to executor turns.
        // Accept only one identity-matching context block, never a user-authored
        // duplicate, and never infer the roster from current availability.
        let contexts = text
            .lines()
            .filter_map(|line| {
                serde_json::from_str::<Value>(line.strip_prefix("Current PrismLab turn context: ")?)
                    .ok()
            })
            .filter(|value| {
                value["instance"] == turn.instance_id
                    && value["task"] == *task
                    && value["run"] == *run
                    && value["revision"].as_u64() == Some(u64::from(revision))
            })
            .collect::<Vec<_>>();
        let (coordinator, team) = if contexts.len() == 1 {
            let value = &contexts[0];
            let coordinator = value["coordinator_instance"].as_str().map(str::to_owned);
            let team = value["approved_executors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|id| ManifestMember {
                    instance_id: id.into(),
                    role: "approved_executor".into(),
                    ..Default::default()
                })
                .collect();
            (coordinator, team)
        } else {
            audit_gap(&mut gaps, SourceGapCode::HistoricalInputUnavailable, None);
            (None, Vec::new())
        };

        let mut routed = false;
        for id in &turn.messages {
            let Some(message) = audit_read_json::<ChatMessage, _>(
                &db,
                "SELECT record FROM messages WHERE id=?1",
                [id],
            )?
            else {
                audit_gap(&mut gaps, SourceGapCode::HistoricalInputUnavailable, None);
                continue;
            };
            if message.author == MessageAuthor::Lab
                && message.kind == MessageKind::Status
                && message.task_id.as_deref() == Some(task)
                && message.run_id.as_deref() == Some(run)
                && message.recipient.as_deref() == Some(&turn.instance_id)
                && message
                    .target_run
                    .as_deref()
                    .is_none_or(|target| target == run)
                && let Ok(routing) = serde_json::from_str::<Value>(&message.text)
                && routing["kind"] == "resource_routing"
                && routing["task_id"] == *task
                && routing["run_id"] == *run
                && routing["instance_id"] == turn.instance_id
            {
                if text.contains(&format!("\nContent:\n{}", message.text)) {
                    routed = true;
                    freeze_routed_resources(&routing, &mut skills, &mut references, &mut gaps)?;
                } else {
                    audit_gap(&mut gaps, SourceGapCode::ResourceInputNotDelivered, None);
                }
            }
            if let Some(attached) = audit_read_json::<ResolvedMessageReferences, _>(
                &db,
                "SELECT record FROM message_references WHERE message_id=?1",
                [id],
            )? {
                attached.validate()?;
                for (reference, excerpt) in attached
                    .references
                    .evidence_refs
                    .iter()
                    .zip(&attached.excerpts)
                {
                    let encoded = json!({"reference":reference,"text":excerpt}).to_string();
                    if text.contains(&encoded) {
                        references.push(ResourceReference {
                            kind: ResourceKind::Material,
                            resource_id: reference.material.material_id.clone(),
                            version: Some(reference.material.version.clone()),
                            delivery: ReferenceDelivery::Excerpt,
                            observed_bytes: excerpt.len() as u64,
                            content_sha256: Some(reference.content_digest.as_str().into()),
                            evidence: Some(reference.clone()),
                        });
                    }
                }
            }
        }
        if !routed {
            // A continuation need not re-inject the original selection. The
            // earlier delivery row remains the source for those frozen inputs.
            let snapshot: bool = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM tool_calls WHERE id=?1 AND result IS NOT NULL)",
                [format!("resource-routing-{run}")],
                |row| row.get(0),
            )?;
            audit_gap(
                &mut gaps,
                if snapshot {
                    SourceGapCode::ResourceInputNotDelivered
                } else {
                    SourceGapCode::ResourceSnapshotMissing
                },
                None,
            );
        }
        if !turn.summary_only {
            freeze_material_input(
                &self.root,
                &db,
                turn,
                text,
                &mut materials,
                &mut references,
                &mut gaps,
            )?;
        }
        audit_gap(&mut gaps, SourceGapCode::NativeMcpInventoryUnobserved, None);
        audit_gap(
            &mut gaps,
            SourceGapCode::NativeSkillDeliveryUnobserved,
            None,
        );
        db.verify_paths()?;
        let manifest = ContextManifest::new(
            run,
            task,
            revision,
            audit_now()?,
            coordinator,
            &turn.instance_id,
            team,
            materials,
            skills,
            Vec::new(),
            false,
        )
        .map_err(|_| E::InvalidInput)?;
        Ok(Some(ManifestDelivery {
            input_id: turn.id.clone(),
            input_kind: DeliveryInputKind::Turn,
            session_id: self.session.clone(),
            attempt_id: self.attempt.clone(),
            turn_id: turn.id.clone(),
            manifest,
            input_bytes: text.len() as u64,
            source_gaps: gaps,
            references,
            compaction_ids: Vec::new(),
        }))
    }

    fn receipt(&mut self, turn: &str, status: DeliveryStatus) {
        if self
            .turns
            .get(turn)
            .is_some_and(|turn| turn.run_id.is_some())
            || self.steering_inputs.contains_key(turn)
        {
            // A late pipe receipt cannot undo an observed native acceptance.
            let current = self.receipts.entry(turn.into()).or_insert(status);
            if *current != DeliveryStatus::Accepted
                && (*current != DeliveryStatus::Failed || status == DeliveryStatus::Accepted)
                && (*current != DeliveryStatus::Uncertain || status != DeliveryStatus::Written)
            {
                *current = status;
            }
        }
    }

    fn flush_receipts(&mut self) {
        for (turn, record) in self.pending_manifests.clone() {
            match self.store().and_then(|store| store.stage(&record)) {
                Ok(()) => {
                    self.pending_manifests.remove(&turn);
                }
                Err(_) => self.diagnostic = true,
            }
        }
        let pending = self.receipts.clone();
        for (turn, status) in pending {
            match self
                .store()
                .and_then(|store| store.mark_delivery(&turn, status))
            {
                Ok(()) => {
                    self.receipts.remove(&turn);
                }
                Err(_) => self.diagnostic = true,
            }
        }
        for (id, turn) in self.summary_receipts.clone() {
            match self
                .store()
                .and_then(|store| store.mark_compaction_summary(&id, &turn))
            {
                Ok(()) => {
                    self.summary_receipts.remove(&id);
                }
                Err(_) => self.diagnostic = true,
            }
        }
        for (id, status) in self.compaction_receipts.clone() {
            match self
                .store()
                .and_then(|store| store.mark_compaction(&id, status))
            {
                Ok(()) => {
                    self.compaction_receipts.remove(&id);
                }
                Err(_) => self.diagnostic = true,
            }
        }
    }

    fn observe(&mut self, event: &ChannelEvent) {
        use prismlab_runtime::process::WriteOutcome;
        match event {
            ChannelEvent::InputAccepted { turn_key, .. } => {
                self.receipt(turn_key, DeliveryStatus::Accepted);
                if let Some(ids) = self.summary_inputs.remove(turn_key) {
                    for id in ids {
                        self.summary_receipts.insert(id, turn_key.clone());
                    }
                }
            }
            ChannelEvent::WriteCompleted {
                write_id,
                turn_key: Some(turn),
                outcome,
            } if self.input_writes.get(write_id) == Some(turn) => {
                self.input_writes.remove(write_id);
                self.receipt(
                    turn,
                    match outcome {
                        WriteOutcome::Written { .. } => DeliveryStatus::Written,
                        WriteOutcome::NotWritten => DeliveryStatus::Failed,
                        WriteOutcome::Indeterminate { .. } => DeliveryStatus::Uncertain,
                    },
                );
            }
            ChannelEvent::SteeringWriteCompleted {
                write_id,
                input_id,
                target,
                outcome,
            } if self.steering_inputs.get(input_id)
                == Some(&(target.turn_key.clone(), Some(*write_id))) =>
            {
                self.receipt(
                    input_id,
                    match outcome {
                        WriteOutcome::Written { .. } => DeliveryStatus::Written,
                        WriteOutcome::NotWritten => DeliveryStatus::Failed,
                        WriteOutcome::Indeterminate { .. } => DeliveryStatus::Uncertain,
                    },
                );
            }
            ChannelEvent::SteeringAccepted { input_id, target }
                if self
                    .steering_inputs
                    .get(input_id)
                    .is_some_and(|(turn, _)| turn == &target.turn_key) =>
            {
                self.receipt(input_id, DeliveryStatus::Accepted);
            }
            ChannelEvent::SteeringRejected {
                input_id, target, ..
            } if self
                .steering_inputs
                .get(input_id)
                .is_some_and(|(turn, _)| turn == &target.turn_key) =>
            {
                self.receipt(input_id, DeliveryStatus::Failed);
            }
            ChannelEvent::TurnEnded { turn_key, .. } => {
                // Only InputAccepted is a delivery acknowledgement. Preserve
                // an unacknowledged attempt as uncertain on native termination.
                self.receipt(turn_key, DeliveryStatus::Uncertain);
                for (id, _) in self
                    .steering_inputs
                    .iter()
                    .filter(|(_, (turn, _))| turn == turn_key)
                    .map(|(id, target)| (id.clone(), target.clone()))
                    .collect::<Vec<_>>()
                {
                    self.receipt(&id, DeliveryStatus::Uncertain);
                }
            }
            ChannelEvent::ToolObserved {
                turn_key,
                item_id,
                completed,
                payload,
                ..
            } => {
                if self.tool_slot(turn_key, item_id).is_none() {
                    return;
                }
                let output = native_result_text(payload);
                let item = self
                    .tools
                    .get_mut(&(turn_key.clone(), item_id.clone()))
                    .expect("tool slot");
                if item.completed {
                    return;
                }
                if !completed {
                    item.saw_call = true;
                }
                if let Some(output) = output {
                    item.replace(&output, false);
                }
                item.completed = *completed;
                if *completed && !item.output_observed {
                    item.withheld = true;
                }
                if *completed && self.spill_completed_output(turn_key, item_id).is_err() {
                    self.diagnostic = true;
                }
            }
            ChannelEvent::ToolOutput {
                turn_key,
                item_id,
                text,
                delta,
                ..
            } => {
                if let Some(item) = self.tool_slot(turn_key, item_id)
                    && !item.completed
                {
                    item.replace(text, *delta);
                }
            }
            ChannelEvent::ContextCompacted { turn_key } => {
                self.observed_compaction(CompactionStatus::Succeeded, turn_key.as_deref())
            }
            ChannelEvent::CompactionFailed { .. } => {
                self.observed_compaction(CompactionStatus::Failed, None)
            }
            ChannelEvent::ProcessExited(_) => {
                for id in self.turns.keys().cloned().collect::<Vec<_>>() {
                    self.receipt(&id, DeliveryStatus::Uncertain);
                }
                for id in self.steering_inputs.keys().cloned().collect::<Vec<_>>() {
                    self.receipt(&id, DeliveryStatus::Uncertain);
                }
                self.finish_compaction(CompactionStatus::Failed);
            }
            _ => {}
        }
        let mut retained = self
            .tools
            .values()
            .map(|tool| tool.output.len())
            .sum::<usize>();
        if retained > 32 * 1024 * 1024 {
            self.projection_incomplete = true;
            for tool in self.tools.values_mut().filter(|tool| !tool.spilled) {
                retained = retained.saturating_sub(tool.output.len());
                tool.output.clear();
                tool.withheld = true;
                if retained <= 32 * 1024 * 1024 {
                    break;
                }
            }
        }
    }

    fn tool_slot(&mut self, turn: &str, item: &str) -> Option<&mut ObservedToolOutput> {
        if !self.turn_indices.contains_key(turn) {
            return None;
        }
        let key = (turn.to_owned(), item.to_owned());
        if !self.tools.contains_key(&key) && self.tools.len() >= 1_024 {
            self.projection_incomplete = true;
            return None;
        }
        Some(self.tools.entry(key).or_default())
    }

    fn spill_store(&mut self) -> Result<SpillStore, E> {
        if self.spills.is_none() {
            self.spills = Some(
                SpillStore::for_session(
                    &self.root,
                    &self.workspace,
                    &self.session,
                    SpillLimits {
                        preview_bytes: 0,
                        ..Default::default()
                    },
                )
                .map_err(|_| E::Storage)?,
            );
        }
        self.spills.clone().ok_or(E::Storage)
    }

    fn spill_completed_output(&mut self, turn_id: &str, item_id: &str) -> Result<(), E> {
        let key = (turn_id.to_owned(), item_id.to_owned());
        let Some(output) = self.tools.get(&key).filter(|output| {
            output.saw_call
                && output.completed
                && !output.spilled
                && !output.withheld
                && output.output.len() >= 64 * 1024
        }) else {
            return Ok(());
        };
        let redacted = redact_observed_output(&output.output);
        if redacted.len() < 64 * 1024 {
            if let Some(output) = self.tools.get_mut(&key) {
                output.output = redacted;
            }
            return Ok(());
        }
        let locator = self
            .spill_store()?
            .store_text(&redacted)
            .map_err(|_| E::Storage)?;
        let replacement = format!(
            "[Lab redacted output spilled: {}; stored_bytes={}; sha256={}]",
            locator.spill_id, locator.byte_len, locator.sha256
        );
        let turn = self.turns.get(turn_id).ok_or(E::CorruptStore)?;
        let record = CompactionAudit {
            compaction_id: prismlab_collaboration::fresh_id("output-spill-")?,
            session_id: self.session.clone(),
            attempt_id: self.attempt.clone(),
            run_id: turn.run_id.clone(),
            turn_id: Some(turn_id.into()),
            captured_at_ms: audit_now()?,
            item_id: Some(item_id.into()),
            trigger: CompactionTrigger::OutputThreshold,
            coverage: CompactionCoverage::LabObservedProjection,
            before_bytes: redacted.len() as u64,
            after_bytes: replacement.len() as u64,
            pruned_entries: 1,
            spills: vec![AuditSpill {
                spill_id: locator.spill_id,
                byte_len: locator.byte_len,
                sha256: locator.sha256,
            }],
        };
        self.store()?.save_compaction(&record)?;
        self.compaction_receipts
            .insert(record.compaction_id, CompactionStatus::OutputSpilled);
        if let Some(output) = self.tools.get_mut(&key) {
            output.output = replacement;
            output.spilled = true;
        }
        Ok(())
    }

    fn prepare_compaction(
        &mut self,
        trigger: CompactionTrigger,
        reported_turn: Option<&str>,
    ) -> Result<CompactionAudit, E> {
        let mut entries = Vec::new();
        for (id, index) in &self.turn_indices {
            // Turn markers preserve the most recent user exchange even when
            // it contained no tool calls; no prompt bodies are retained.
            entries.push(PruneEntry {
                turn_index: *index,
                kind: PruneEntryKind::User,
                content: String::new(),
            });
            for ((turn, item), observed) in &self.tools {
                if turn == id
                    && observed.saw_call
                    && observed.completed
                    && !observed.withheld
                    && !observed.spilled
                {
                    let call_id = format!("{turn}:{item}");
                    entries.push(PruneEntry {
                        turn_index: *index,
                        kind: PruneEntryKind::ToolCall {
                            call_id: call_id.clone(),
                        },
                        content: String::new(),
                    });
                    entries.push(PruneEntry {
                        turn_index: *index,
                        kind: PruneEntryKind::ToolResult { call_id },
                        content: redact_observed_output(&observed.output),
                    });
                }
            }
        }
        let before_bytes = entries.iter().map(|item| item.content.len() as u64).sum();
        let spills = self.spill_store()?;
        let prepared = prepare_compaction_with_spill(
            entries,
            PruneConfig {
                target_context_bytes: 64 * 1024,
                preserve_recent_turns: 1,
            },
            &spills,
        )
        .map_err(|_| E::Storage)?;
        let latest = if trigger == CompactionTrigger::NativeReported {
            reported_turn.and_then(|id| self.turns.get(id))
        } else {
            self.turn_indices
                .iter()
                .max_by_key(|(_, index)| *index)
                .and_then(|(id, _)| self.turns.get(id))
        };
        let record = CompactionAudit {
            compaction_id: prismlab_collaboration::fresh_id("compaction-")?,
            session_id: self.session.clone(),
            attempt_id: self.attempt.clone(),
            run_id: latest.and_then(|turn| turn.run_id.clone()),
            turn_id: latest.map(|turn| turn.id.clone()),
            captured_at_ms: audit_now()?,
            item_id: None,
            trigger,
            coverage: if self.projection_incomplete
                || self
                    .tools
                    .values()
                    .any(|item| item.withheld || !item.saw_call || !item.completed)
            {
                CompactionCoverage::LabObservedProjectionPartial
            } else if self.resumed {
                CompactionCoverage::LabObservedProjectionSinceResume
            } else {
                CompactionCoverage::LabObservedProjection
            },
            before_bytes,
            after_bytes: prepared
                .remaining_entries
                .iter()
                .map(|item| item.content.len() as u64)
                .sum(),
            pruned_entries: prepared.prune_report.pruned_entries as u64,
            spills: prepared
                .spill_locators
                .iter()
                .map(|locator| AuditSpill {
                    spill_id: locator.spill_id.clone(),
                    byte_len: locator.byte_len,
                    sha256: locator.sha256.clone(),
                })
                .collect(),
        };
        self.store()?.save_compaction(&record)?;
        // Replace only the observed mirror, never claim to replace native
        // history. New output cannot append to completed tool records.
        for entry in &prepared.remaining_entries {
            if let PruneEntryKind::ToolResult { call_id } = &entry.kind {
                for ((turn, item), observed) in &mut self.tools {
                    if *call_id == format!("{turn}:{item}") {
                        observed.spilled |= entry.content.starts_with("[Tool output spilled: ");
                        observed.output.clone_from(&entry.content);
                    }
                }
            }
        }
        Ok(record)
    }

    fn finish_compaction(&mut self, status: CompactionStatus) {
        if let Some(record) = self.compaction.take() {
            self.compaction_receipts
                .insert(record.compaction_id, status);
        }
    }

    fn observed_compaction(&mut self, status: CompactionStatus, turn: Option<&str>) {
        if self.compaction.is_none() {
            match self.prepare_compaction(CompactionTrigger::NativeReported, turn) {
                Ok(record) => self.compaction = Some(record),
                Err(_) => self.diagnostic = true,
            }
        }
        self.finish_compaction(status);
    }

    fn recovery_input(&mut self, text: &str) -> Result<(String, Vec<String>), E> {
        let session = self.session.clone();
        let records = self.store()?.pending_compactions(&session)?;
        let mut input = text.to_owned();
        let mut ids = Vec::new();
        for record in records {
            let mut summary = String::from(
                "\nLab observed-output spill references (redacted_tool_output; native history remains runtime-owned):\n",
            );
            for spill in record.spills.iter().take(32) {
                summary.push_str(&format!(
                    "spill_id={}; stored_bytes={}; sha256={}\n",
                    spill.spill_id, spill.byte_len, spill.sha256
                ));
            }
            if record.spills.len() > 32 {
                summary.push_str(&format!(
                    "{} further locators are recorded in the Lab compaction audit.\n",
                    record.spills.len() - 32
                ));
            }
            summary.push_str("Private spill retention can expire older outputs.\n");
            if let (Some(run), Some(turn)) = (&record.run_id, &record.turn_id)
                && let Some(known) = self.read_turn_for_recovery(turn)?
                && known.run_id.as_deref() == Some(run)
            {
                summary.push_str(&format!("For bounded, redacted activity (not the complete spill), use lab_task_status: {}\n",
                    json!({"view":"activity","task_id":known.task_id,"run_id":run,"turn_id":turn})));
            }
            // Do not turn optional recovery metadata into an oversized native
            // input. Deferred records remain pending for a later real turn.
            if input.len().saturating_sub(text.len()) + summary.len() > 16 * 1024
                || input.len() + summary.len() > 768 * 1024
            {
                break;
            }
            input.push_str(&summary);
            ids.push(record.compaction_id);
        }
        Ok((input, ids))
    }

    fn read_turn_for_recovery(&self, id: &str) -> Result<Option<ChatTurn>, E> {
        let Some(db) = audit_read_database(&self.root.join("collaboration.sqlite"))? else {
            return Ok(None);
        };
        let turn: Option<ChatTurn> =
            audit_read_json(&db, "SELECT record FROM turns WHERE id=?1", [id])?;
        db.verify_paths()?;
        Ok(turn.filter(|turn| turn.session_id == self.session))
    }

    fn freeze_steering(
        &self,
        id: &str,
        target: &ChannelSteeringTarget,
        text: &str,
    ) -> Result<Option<ManifestDelivery>, E> {
        let Some(turn) = self.read_turn(&target.turn_key)? else {
            return Ok(None);
        };
        let (Some(task), Some(run), Some(revision)) = (&turn.task_id, &turn.run_id, turn.revision)
        else {
            return Ok(None);
        };
        let db = audit_read_database(&self.root.join("collaboration.sqlite"))?.ok_or(E::Storage)?;
        let saved: Value = audit_read_json(
            &db,
            "SELECT record FROM execution_control_records WHERE kind='current_input' AND id=?1",
            [id],
        )?
        .ok_or(E::CorruptStore)?;
        let binding = &saved["view"]["target"];
        if saved["message_id"] != id
            || binding["turn_id"] != turn.id
            || binding["attempt_id"] != self.attempt
            || binding["session_id"] != self.session
            || binding["task_id"] != *task
            || binding["run_id"] != *run
            || binding["native_turn_id"] != target.native_turn
            || binding["native_session_id"] != target.native_session.as_str()
        {
            return Err(E::CorruptStore);
        }
        let mut references = Vec::new();
        if let Some(attached) = audit_read_json::<ResolvedMessageReferences, _>(
            &db,
            "SELECT record FROM message_references WHERE message_id=?1",
            [id],
        )? {
            attached.validate()?;
            for (reference, excerpt) in attached
                .references
                .evidence_refs
                .iter()
                .zip(&attached.excerpts)
            {
                if text.contains(&json!({"reference":reference,"text":excerpt}).to_string()) {
                    references.push(ResourceReference {
                        kind: ResourceKind::Material,
                        resource_id: reference.material.material_id.clone(),
                        version: Some(reference.material.version.clone()),
                        delivery: ReferenceDelivery::Excerpt,
                        observed_bytes: excerpt.len() as u64,
                        content_sha256: Some(reference.content_digest.as_str().into()),
                        evidence: Some(reference.clone()),
                    });
                }
            }
        }
        db.verify_paths()?;
        let manifest = ContextManifest::new(
            run,
            task,
            revision,
            audit_now()?,
            None,
            &turn.instance_id,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            false,
        )
        .map_err(|_| E::InvalidInput)?;
        Ok(Some(ManifestDelivery {
            input_id: id.into(),
            input_kind: DeliveryInputKind::Steering,
            session_id: self.session.clone(),
            attempt_id: self.attempt.clone(),
            turn_id: turn.id,
            manifest,
            input_bytes: text.len() as u64,
            source_gaps: Vec::new(),
            references,
            compaction_ids: Vec::new(),
        }))
    }
}

impl NativeChannel for AuditedNativeChannel {
    fn send_turn(&mut self, id: &str, text: &str) -> Result<u64, E> {
        let turn = match self.read_turn(id) {
            Ok(Some(turn)) => turn,
            Ok(None) => return self.inner.send_turn(id, text),
            Err(_) => {
                self.diagnostic = true;
                return self.inner.send_turn(id, text);
            }
        };
        let (input, summary_ids) = match self.recovery_input(text) {
            Ok(input) => input,
            Err(_) => {
                self.diagnostic = true;
                (text.to_owned(), Vec::new())
            }
        };
        match self.freeze(&turn, &input) {
            Ok(Some(mut record)) => {
                record.compaction_ids.clone_from(&summary_ids);
                if self.store().and_then(|store| store.stage(&record)).is_err() {
                    self.pending_manifests.insert(id.into(), record);
                    self.diagnostic = true;
                }
            }
            Ok(None) => {}
            Err(_) => {
                self.diagnostic = true;
                // Missing historical source data does not erase the Run or
                // change its launch contract. Persist an explicit source gap.
                if let (Some(task), Some(run), Some(revision)) =
                    (&turn.task_id, &turn.run_id, turn.revision)
                    && let Ok(manifest) = ContextManifest::new(
                        run,
                        task,
                        revision,
                        audit_now()?,
                        None,
                        &turn.instance_id,
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                        false,
                    )
                {
                    let record = ManifestDelivery {
                        input_id: id.into(),
                        input_kind: DeliveryInputKind::Turn,
                        session_id: self.session.clone(),
                        attempt_id: self.attempt.clone(),
                        turn_id: id.into(),
                        manifest,
                        input_bytes: input.len() as u64,
                        source_gaps: vec![SourceGap {
                            code: SourceGapCode::HistoricalInputUnavailable,
                            resource_id: None,
                        }],
                        references: Vec::new(),
                        compaction_ids: summary_ids.clone(),
                    };
                    if self.store().and_then(|store| store.stage(&record)).is_err() {
                        self.pending_manifests.insert(id.into(), record);
                    }
                }
            }
        }
        let index = self.turn_indices.values().max().copied().unwrap_or(0) + 1;
        self.turn_indices.insert(id.into(), index);
        self.turns.insert(id.into(), turn);
        self.summary_inputs.insert(id.into(), summary_ids);
        match self.inner.send_turn(id, &input) {
            Ok(write) => {
                self.input_writes.insert(write, id.into());
                Ok(write)
            }
            Err(error) => {
                // NativeAdapter intentionally maps several transport failures
                // to InvalidTransition; it does not prove no bytes were sent.
                self.receipt(id, DeliveryStatus::Uncertain);
                self.flush_receipts();
                Err(error)
            }
        }
    }
    fn compact(&mut self) -> Result<u64, E> {
        // Preserve the native idle/unsupported contract. A busy retry must not
        // create another preparation or another spill of the same output.
        if !self.inner.supports_compaction() {
            return self.inner.compact();
        }
        if self.inner.channel.active_turn_key().is_some()
            || self.inner.channel.is_compacting()
            || !self.inner.ready()
        {
            return self.inner.compact();
        }
        match self.prepare_compaction(CompactionTrigger::LabRequested, None) {
            Ok(record) => self.compaction = Some(record),
            Err(_) => self.diagnostic = true,
        }
        match self.inner.compact() {
            Ok(write) => {
                if let Some(record) = &self.compaction {
                    self.compaction_receipts
                        .insert(record.compaction_id.clone(), CompactionStatus::Requested);
                }
                self.flush_receipts();
                Ok(write)
            }
            Err(error) => {
                self.finish_compaction(if matches!(error, E::Unsupported) {
                    CompactionStatus::Unsupported
                } else {
                    CompactionStatus::Failed
                });
                self.flush_receipts();
                Err(error)
            }
        }
    }
    fn poll(&mut self, limit: usize) -> Result<Vec<ChannelEvent>, E> {
        let mut events = self.inner.poll(limit)?;
        for event in &events {
            self.observe(event);
        }
        self.flush_receipts();
        if std::mem::take(&mut self.diagnostic) {
            if !self.diagnostic_reported {
                eprintln!(
                    "PrismLab context audit incomplete: delivery continues; inspect the persisted audit coverage and private-state storage."
                );
                self.diagnostic_reported = true;
            }
            events.push(ChannelEvent::Diagnostic {
                code: "context_audit_incomplete",
            });
        }
        Ok(events)
    }
    fn ready(&self) -> bool {
        self.inner.ready()
    }
    fn owned_process(&self) -> Option<prismlab_runtime::process::OwnedProcessView> {
        self.inner.owned_process()
    }
    fn supports_compaction(&self) -> bool {
        self.inner.supports_compaction()
    }
    fn steering_target(&self) -> Option<ChannelSteeringTarget> {
        self.inner.steering_target()
    }
    fn steer(&mut self, id: &str, target: &ChannelSteeringTarget, text: &str) -> Result<u64, E> {
        match self.freeze_steering(id, target, text) {
            Ok(Some(record)) => {
                if self.store().and_then(|store| store.stage(&record)).is_err() {
                    self.pending_manifests.insert(id.into(), record);
                    self.diagnostic = true;
                }
                self.steering_inputs
                    .insert(id.into(), (target.turn_key.clone(), None));
            }
            Ok(None) => {}
            Err(_) => self.diagnostic = true,
        }
        match self.inner.steer(id, target, text) {
            Ok(write) => {
                if let Some((_, saved)) = self.steering_inputs.get_mut(id) {
                    *saved = Some(write);
                }
                Ok(write)
            }
            Err(error) => {
                self.receipt(
                    id,
                    if matches!(error, E::CurrentInputUncertain) {
                        DeliveryStatus::Uncertain
                    } else {
                        DeliveryStatus::Failed
                    },
                );
                self.flush_receipts();
                Err(error)
            }
        }
    }
    fn interrupt(&mut self, id: &str) -> Result<u64, E> {
        self.inner.interrupt(id)
    }
    fn permission(&mut self, id: &str, decision: ChannelPermissionDecision) -> Result<u64, E> {
        self.inner.permission(id, decision)
    }
    fn permission_with_reason(
        &mut self,
        id: &str,
        decision: ChannelPermissionDecision,
        reason: Option<&str>,
    ) -> Result<u64, E> {
        self.inner.permission_with_reason(id, decision, reason)
    }
    fn question(&mut self, id: &str, answer: ChannelQuestionAnswer) -> Result<u64, E> {
        self.inner.question(id, answer)
    }
    fn last_output(&self) -> Option<std::time::Instant> {
        self.inner.last_output()
    }
    fn last_retry(&self) -> Option<std::time::Instant> {
        self.inner.last_retry()
    }
    fn retry_progress(&self) -> Option<NativeRetryProgress> {
        self.inner.retry_progress()
    }
    fn background_work(&self) -> Option<bool> {
        self.inner.background_work()
    }
    fn native_model_options(&self) -> Option<NativeModelOptions> {
        self.inner.native_model_options()
    }
    fn acp_agent(&self) -> Option<AcpAgentInfo> {
        self.inner.acp_agent()
    }
    fn native_model(&self) -> Option<NativeModelReport> {
        self.inner.native_model()
    }
    fn reasoning_options(&self) -> Option<NativeReasoningOptions> {
        self.inner.reasoning_options()
    }
    fn tool_projection(&self) -> Option<LaunchToolProjection> {
        self.inner.tool_projection()
    }
    fn header_observation(&self) -> Option<NativeHeaderObservation> {
        self.inner.header_observation()
    }
    fn pinned_report(&self) -> Option<PinnedResourceReport> {
        self.inner.pinned_report()
    }
    fn apply_runtime_settings(
        &mut self,
        update: &RuntimeSettingsUpdate,
    ) -> Result<LiveSettingsOutcome, E> {
        self.inner.apply_runtime_settings(update)
    }
    fn update_control_mode(&mut self, mode: ControlMode) -> Result<bool, E> {
        self.inner.update_control_mode(mode)
    }
    fn validate_control_mode(&self, mode: ControlMode) -> Result<(), E> {
        self.inner.validate_control_mode(mode)
    }
    fn needs_mode_restart(&self) -> bool {
        self.inner.needs_mode_restart()
    }
    fn shutdown(&mut self) -> Result<ChannelShutdown, E> {
        self.shutdown_step(Duration::from_secs(2))
    }
    fn shutdown_step(&mut self, timeout: Duration) -> Result<ChannelShutdown, E> {
        let report = self.inner.shutdown_step(timeout)?;
        for event in &report.events {
            self.observe(event);
        }
        if report.complete {
            for turn in self.turns.keys().cloned().collect::<Vec<_>>() {
                self.receipt(&turn, DeliveryStatus::Uncertain);
            }
            for id in self.steering_inputs.keys().cloned().collect::<Vec<_>>() {
                self.receipt(&id, DeliveryStatus::Uncertain);
            }
            self.finish_compaction(CompactionStatus::Failed);
        }
        self.flush_receipts();
        Ok(report)
    }
}

impl ObservedToolOutput {
    fn replace(&mut self, text: &str, delta: bool) {
        // Bounded observation, not a prefix falsely advertised as a complete
        // result. A final native snapshot can restore full coverage.
        const MAX_OUTPUT: usize = 16 * 1024 * 1024;
        self.output_observed = true;
        if !delta {
            self.output.clear();
            self.withheld = false;
        }
        if self.withheld {
            return;
        }
        if self.output.len().saturating_add(text.len()) > MAX_OUTPUT {
            self.output.clear();
            self.withheld = true;
        } else {
            self.output.push_str(text);
        }
    }
}

fn audit_now() -> Result<u64, E> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|time| u64::try_from(time.as_millis()).ok())
        .ok_or(E::Storage)
}

fn audit_read_database(
    path: &Path,
) -> Result<Option<prismlab_collaboration::ReadOnlyPrivateDatabase>, E> {
    prismlab_collaboration::read_private_database(
        path.parent().ok_or(E::InvalidInput)?,
        path.file_name()
            .and_then(|name| name.to_str())
            .ok_or(E::InvalidInput)?,
    )
}

fn audit_read_json<T: serde::de::DeserializeOwned, P: rusqlite::Params>(
    db: &Connection,
    sql: &str,
    params: P,
) -> Result<Option<T>, E> {
    db.query_row(sql, params, |row| row.get::<_, String>(0))
        .optional()?
        .map(|value| serde_json::from_str(&value).map_err(|_| E::CorruptStore))
        .transpose()
}

fn audit_gap(gaps: &mut Vec<SourceGap>, code: SourceGapCode, id: Option<&str>) {
    let gap = SourceGap {
        code,
        resource_id: id.map(str::to_owned),
    };
    if !gaps.contains(&gap) {
        gaps.push(gap);
    }
}

fn audit_sha256(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn freeze_routed_resources(
    routing: &Value,
    skills: &mut Vec<ManifestSkill>,
    references: &mut Vec<ResourceReference>,
    gaps: &mut Vec<SourceGap>,
) -> Result<(), E> {
    for resource in routing["resources"].as_array().into_iter().flatten() {
        let id = resource["id"].as_str().ok_or(E::CorruptStore)?;
        if resource["status"] == "skipped" {
            continue;
        }
        let version = resource["version"].as_str().map(str::to_owned);
        let kind = match resource["kind"].as_str() {
            Some("skill") => ResourceKind::Skill,
            Some("mcp") => ResourceKind::Mcp,
            _ => continue,
        };
        let injection = routing["injections"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|item| item["id"] == id && item["version"] == resource["version"]);
        if kind == ResourceKind::Skill {
            let body = injection.and_then(|item| item["body"].as_str());
            let injected = injection.and_then(|item| {
                let body = item["body"].as_str()?;
                let count = usize::try_from(item["content_bytes"].as_u64()?).ok()?;
                let start = body.len().checked_sub(count)?;
                let core = body.get(start..).filter(|value| !value.is_empty())?;
                let expected = item["content_digest"].as_str()?;
                let skill =
                    ManifestSkill::full_injected(id, version.clone(), "SKILL.md", core).ok()?;
                (skill.core_sha256.as_deref() == Some(expected)).then_some(skill)
            });
            if let Some(skill) = injected {
                skills.push(skill);
                continue;
            }
            if body.is_some() {
                audit_gap(
                    gaps,
                    if injection.is_some_and(|item| {
                        item["content_digest"].is_string() && item["content_bytes"].is_u64()
                    }) {
                        SourceGapCode::SkillCoreDigestMismatch
                    } else {
                        SourceGapCode::SkillCoreDigestMissing
                    },
                    Some(id),
                );
            }
            // A selected Skill with no usable on-demand channel is still only
            // a selected reference; it is not advertised as readable.
            if body.is_none() && resource["on_demand_available"] == true {
                skills.push(ManifestSkill::on_demand_reference(
                    id,
                    version.clone(),
                    "SKILL.md",
                ));
            }
            references.push(ResourceReference {
                kind,
                resource_id: id.into(),
                version,
                delivery: if body.is_some() {
                    ReferenceDelivery::ObservedText
                } else if resource["on_demand_available"] == true {
                    ReferenceDelivery::OnDemand
                } else {
                    ReferenceDelivery::Selected
                },
                observed_bytes: body.map_or(0, |body| body.len() as u64),
                content_sha256: None,
                evidence: None,
            });
        } else {
            references.push(ResourceReference {
                kind,
                resource_id: id.into(),
                version,
                delivery: if resource["status"] == "selected" {
                    ReferenceDelivery::Selected
                } else {
                    ReferenceDelivery::Index
                },
                observed_bytes: resource.to_string().len() as u64,
                content_sha256: None,
                evidence: None,
            });
            audit_gap(gaps, SourceGapCode::McpToolsNotDelivered, Some(id));
        }
    }
    Ok(())
}

fn freeze_material_input(
    root: &Path,
    db: &Connection,
    turn: &ChatTurn,
    text: &str,
    materials: &mut Vec<ManifestMaterial>,
    references: &mut Vec<ResourceReference>,
    gaps: &mut Vec<SourceGap>,
) -> Result<(), E> {
    let Some(app) = audit_read_database(&root.join("lab.sqlite"))? else {
        audit_gap(gaps, SourceGapCode::HistoricalInputUnavailable, None);
        return Ok(());
    };
    if let Some(group) = audit_read_json::<prismlab_application::MaterialInputGroup, _>(
        &app,
        "SELECT record FROM run_material_input_groups WHERE task_id=?1 AND run_id=?2 AND revision=?3",
        params![turn.task_id, turn.run_id, turn.revision],
    )? {
        let items = group.inputs.iter().map(|v| json!({"material_id":v.material_id,"version":v.version,"title":v.title,"kind":v.kind,"adopted":v.adopted_turn_id.is_some()})).collect::<Vec<_>>();
        let marker = format!(
            "Frozen input materials for requirement revision r{} of this Run (versions do not change with later edits):\n{}",
            group.revision,
            json!(items)
        );
        if text.contains(&marker) {
            for (input, index_item) in group.inputs.iter().zip(&items) {
                let source: Option<Value> = audit_read_json(
                    &app,
                    "SELECT record FROM material_versions WHERE material_id=?1 AND version=?2",
                    params![input.material_id, input.version],
                )?;
                let digest = source
                    .as_ref()
                    .and_then(|source| source["captured_digest"].as_str())
                    .map(str::to_owned);
                if digest.is_none() {
                    audit_gap(
                        gaps,
                        SourceGapCode::MaterialDigestMissing,
                        Some(&input.material_id),
                    );
                }
                audit_gap(
                    gaps,
                    SourceGapCode::MaterialContentNotDelivered,
                    Some(&input.material_id),
                );
                references.push(ResourceReference {
                    kind: ResourceKind::Material,
                    resource_id: input.material_id.clone(),
                    version: Some(input.version.clone()),
                    delivery: ReferenceDelivery::Index,
                    observed_bytes: index_item.to_string().len() as u64,
                    content_sha256: digest,
                    evidence: None,
                });
            }
        } else if !group.inputs.is_empty() {
            audit_gap(gaps, SourceGapCode::ResourceInputNotDelivered, None);
        }
    }
    let mut statement = db.prepare("SELECT record FROM execution_control_records WHERE kind='project_convention_adoption' ORDER BY id")?;
    for row in statement.query_map([], |row| row.get::<_, String>(0))? {
        let adoption: Value = serde_json::from_str(&row?).map_err(|_| E::CorruptStore)?;
        if adoption.is_null() {
            continue;
        }
        let id = adoption["material"]["material_id"]
            .as_str()
            .ok_or(E::CorruptStore)?;
        let version = adoption["material"]["version"]
            .as_str()
            .ok_or(E::CorruptStore)?;
        let title = adoption["title"].as_str().ok_or(E::CorruptStore)?;
        let source: Option<Value> = audit_read_json(
            &app,
            "SELECT record FROM material_versions WHERE material_id=?1 AND version=?2",
            params![id, version],
        )?;
        if let Some(body) = source
            .as_ref()
            .and_then(|source| source["view"]["content"]["text"].as_str())
            && text.contains(&format!("\n--- {title} · {id}@{version} ---\n{body}\n"))
        {
            materials.push(ManifestMaterial {
                material_id: id.into(),
                version: version.parse().map_err(|_| E::CorruptStore)?,
                display_name: id.into(),
                content_sha256: audit_sha256(body.as_bytes()),
                injected_bytes: body.len() as u64,
            });
        } else {
            audit_gap(gaps, SourceGapCode::ResourceInputNotDelivered, Some(id));
        }
    }
    app.verify_paths()?;
    Ok(())
}

/// Only output-bearing protocol fields, never tool arguments/configuration.
fn native_result_text(payload: &Value) -> Option<String> {
    fn content(value: &Value) -> Option<String> {
        if let Some(text) = value.as_str() {
            return Some(text.into());
        }
        let blocks = value.as_array()?;
        let texts = blocks
            .iter()
            .map(|block| {
                block["text"]
                    .as_str()
                    .or_else(|| block["content"]["text"].as_str())
            })
            .collect::<Option<Vec<_>>>()?;
        Some(texts.join("\n"))
    }
    match payload["type"].as_str()? {
        "tool_result" => content(&payload["content"]),
        "commandExecution" => payload["aggregatedOutput"].as_str().map(str::to_owned),
        "mcpToolCall" | "dynamicToolCall" => content(&payload["result"]["content"])
            .or_else(|| content(&payload["result"]))
            .or_else(|| content(&payload["error"]["message"])),
        "acp_tool_call" => content(&payload["content"]),
        _ => None,
    }
}

fn uuid() -> Result<String, E> {
    let id = prismlab_collaboration::fresh_id("")?;
    Ok(format!(
        "{}-{}-4{}-8{}-{}",
        &id[..8],
        &id[8..12],
        &id[13..16],
        &id[17..20],
        &id[20..]
    ))
}

#[cfg(test)]
#[path = "tests/native.rs"]
mod tests;
