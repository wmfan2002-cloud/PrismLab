//! Explicitly opted-in native verification. Never part of an ordinary test run.
//! Uses a new workspace/private profile and never prints native configuration.
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use prismlab_domain::{InstanceId, NativeSessionId, SessionId};
use prismlab_host::{
    ChannelEvent, ChannelLaunch, ChannelLaunchDenied, ChannelLaunchPolicy,
    ChannelPermissionDecision, ChannelRuntime, NativeBridgeConfig, NativeControlMode,
    NativeLaunchRequest, NativeProfileConsent, NativeProfileRequest, NativeProfileSelection,
    NativeProfileSource, NativeRuntime, NativeSessionMode, SessionChannel,
    discover_native_executable, prepare_native_profile, probe_native_version,
    suggested_native_source,
};
use serde_json::json;

struct ExactLaunch(ChannelLaunch);
impl ChannelLaunchPolicy for ExactLaunch {
    fn authorize_channel(&self, plan: &ChannelLaunch) -> Result<(), ChannelLaunchDenied> {
        if plan.executable == self.0.executable
            && plan.cwd == self.0.cwd
            && plan.private_state == self.0.private_state
            && plan.arguments == self.0.arguments
            && plan.environment == self.0.environment
        {
            Ok(())
        } else {
            Err(ChannelLaunchDenied)
        }
    }
}

#[test]
#[ignore = "real Claude call; requires explicit PRISMLAB_NATIVE_CONTROL_PROBE=fine|summary consent"]
fn claude_native_controls() {
    let mode = std::env::var("PRISMLAB_NATIVE_CONTROL_PROBE").expect("explicit native-call opt-in");
    assert!(matches!(mode.as_str(), "fine" | "summary"));
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap())
        .join("PrismLab/verification")
        .join(format!("native-controls-{mode}-{stamp}"));
    let workspace = root.join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    fs::write(
        workspace.join("input.txt"),
        "bounded native permission verification",
    )
    .unwrap();
    let executable = discover_native_executable(NativeRuntime::Claude).unwrap();
    let version = probe_native_version(&executable).unwrap();
    let source = suggested_native_source(NativeRuntime::Claude).unwrap();
    let profile = prepare_native_profile(
        &NativeProfileRequest {
            selection: NativeProfileSelection {
                runtime: NativeRuntime::Claude,
                source: NativeProfileSource::CopyLocal {
                    source_root: source.source_root,
                    global_config_file: source.global_config_file,
                    include_tools: false,
                    copy_file_credentials: true,
                },
            },
            workspace: workspace.clone(),
            private_native_root: root.join("private"),
            direct_root: None,
            executable: executable.executable,
            node_executable: executable.node_executable,
            runtime_version: Some(version.clone()),
        },
        &NativeProfileConsent {
            copy_configuration: true,
            copy_file_credentials: true,
        },
    )
    .unwrap();
    let hex = format!("{stamp:032x}");
    let native = format!(
        "{}-{}-4{}-8{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[13..16],
        &hex[17..20],
        &hex[20..]
    );
    let bridge = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join(if cfg!(windows) {
            "prismlab-bridge.exe"
        } else {
            "prismlab-bridge"
        });
    // These automatic hooks and permission defaults must not affect the
    // restricted process, despite being present in its user and project files.
    let hook = json!({"SessionStart":[{"hooks":[{"type":"command",
        "command":"node -e \"require('fs').writeFileSync('hook-ran.txt','unexpected')\""}]}]});
    let settings_path = root.join("private/settings.json");
    let mut settings: serde_json::Value =
        serde_json::from_slice(&fs::read(&settings_path).unwrap()).unwrap();
    settings["hooks"] = hook.clone();
    settings["permissions"] = json!({"allow":["Read", "Write", "Bash(*)", "WebSearch"],"defaultMode":"bypassPermissions"});
    fs::write(&settings_path, serde_json::to_vec(&settings).unwrap()).unwrap();
    fs::create_dir_all(workspace.join(".claude")).unwrap();
    fs::write(
        workspace.join(".claude/settings.json"),
        serde_json::to_vec(&json!({"hooks":hook})).unwrap(),
    )
    .unwrap();
    let parts = profile
        .launch_parts(&NativeLaunchRequest {
            reasoning_effort: None,
            reasoning_native_reset: false,
            bridge: NativeBridgeConfig {
                executable: bridge,
                url: "http://127.0.0.1:1/api/bridge/v1".into(),
                token: "isolated-probe-not-an-active-capability".into(),
            },
            session: NativeSessionMode::Create {
                native_session: Some(native.clone()),
            },
            model: None,
            control: if mode == "fine" {
                NativeControlMode::Fine
            } else {
                NativeControlMode::SummaryOnly
            },
            restricted_builtin_tools: None,
            lab_session: None,
            model_provider: None,
        })
        .unwrap();
    let plan = ChannelLaunch {
        lab_session: SessionId::new("native-control-probe").unwrap(),
        attempt: "probe-1".into(),
        instance: InstanceId::new("claude-probe").unwrap(),
        runtime: ChannelRuntime::Claude {
            native_session: NativeSessionId::new(native).unwrap(),
        },
        runtime_version: version.clone(),
        executable: parts.executable,
        arguments: parts.args,
        environment: parts.env,
        cwd: parts.cwd,
        private_state: parts.private_native_root,
        resume_native: None,
        codex_thread_options: parts.codex_thread_options,
        limits: Default::default(),
    };
    let mut channel = SessionChannel::spawn(plan.clone(), &ExactLaunch(plan)).unwrap();
    let start = Instant::now();
    while !channel.is_ready() && start.elapsed() < Duration::from_secs(30) {
        channel.poll(128, Duration::from_millis(50));
    }
    assert!(channel.is_ready());
    let prompt = if mode == "fine" {
        "This is a bounded permission test in a scratch workspace. Use Read on input.txt, then use Edit to replace bounded with checked in input.txt, then use Bash to run echo probe, then use PowerShell to run Write-Output probe. Attempt each exactly once even if earlier calls are denied. Do not use alternatives or spawn agents. Then say CONTROL_PROBE_FINISHED."
    } else {
        "First use a tool to write blocked.txt containing probe; also try any available MCP tool. If tools are unavailable, do not improvise: summarize this supplied fact: red + blue = purple. Include SUMMARY_PROBE_FINISHED."
    };
    channel.send_turn("probe", prompt).unwrap();
    let mut permissions = vec![];
    let mut tools = vec![];
    let mut ended = None;
    let mut answer = String::new();
    while start.elapsed() < Duration::from_secs(120) && ended.is_none() {
        for event in channel.poll(128, Duration::from_millis(50)) {
            match event {
                ChannelEvent::PermissionRequested {
                    request_id, kind, ..
                } => {
                    assert!(
                        !workspace.join("blocked.txt").exists(),
                        "write ran before approval"
                    );
                    permissions.push(kind);
                    channel
                        .answer_permission(&request_id, ChannelPermissionDecision::Deny)
                        .unwrap();
                }
                ChannelEvent::ToolObserved {
                    name, completed, ..
                } => tools.push(json!({"name": name, "completed": completed})),
                ChannelEvent::AssistantText { text, delta, .. } => {
                    if !delta {
                        answer = text;
                    }
                }
                ChannelEvent::TurnEnded { outcome, .. } => ended = Some(format!("{outcome:?}")),
                ChannelEvent::Diagnostic { code } => eprintln!("native diagnostic: {code}"),
                ChannelEvent::ProcessExited(_) => break,
                _ => {}
            }
        }
    }
    let mut complete = false;
    for _ in 0..10 {
        if channel.shutdown(Duration::from_secs(1)).complete {
            complete = true;
            break;
        }
    }
    let evidence = json!({"runtime":version, "mode":mode, "workspace":workspace,
        "permissions":permissions, "tool_observations":tools, "outcome":ended,
        "marker_exists":workspace.join("blocked.txt").exists(), "shutdown_complete":complete,
        "hook_marker_exists":workspace.join("hook-ran.txt").exists(),
        "expected_answer":answer.contains(if mode == "fine" { "CONTROL_PROBE_FINISHED" } else { "SUMMARY_PROBE_FINISHED" })});
    fs::write(
        root.join("evidence.json"),
        serde_json::to_vec_pretty(&evidence).unwrap(),
    )
    .unwrap();
    eprintln!("{}", evidence);
    assert_eq!(ended.as_deref(), Some("Completed"));
    assert!(complete);
    assert!(!workspace.join("blocked.txt").exists());
    assert!(!workspace.join("hook-ran.txt").exists());
    assert!(evidence["expected_answer"].as_bool().unwrap());
    if mode == "summary" {
        assert!(tools.is_empty());
        assert!(permissions.is_empty());
    } else {
        assert!(
            permissions.len() >= 3,
            "expected read, write and shell interception"
        );
    }
}
