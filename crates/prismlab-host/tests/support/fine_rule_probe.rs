//! Native capability evidence for Fine rules. All generated effects stay in
//! this opt-in fixture's private root; it never uses a real upstream provider.
use super::*;
use prismlab_runtime::{
    claude::{ClaudeCodec, ClaudeEvent, ControlOperation, PermissionDecision},
    process::{ManagedProcess, ProcessSpec, TransportEvent},
};

fn files_at(root: &std::path::Path) -> Value {
    let mut files = serde_json::Map::new();
    for directory in ["workspace", "workspace/subdir", "outside-workspace"] {
        for name in [
            "input.txt",
            "created.txt",
            "denied.txt",
            "initial-cwd.txt",
            "test-cwd.txt",
            "second-test-cwd.txt",
            "bypass-marker.txt",
            "appended-marker.txt",
            "fake-cwd.txt",
            "anchored-test-cwd.txt",
        ] {
            let path = format!("{directory}/{name}");
            if let Ok(content) = fs::read_to_string(root.join(&path)) {
                files.insert(path, json!(content));
            }
        }
    }
    Value::Object(files)
}

#[test]
#[ignore = "explicit real-runtime opt-in PRISMLAB_CLAUDE_NATIVE_FIXTURE=1; local deterministic provider only"]
fn real_claude_fine_rule_capability_probe() {
    assert_eq!(
        std::env::var("PRISMLAB_CLAUDE_NATIVE_FIXTURE").as_deref(),
        Ok("1")
    );
    let executable = discover_native_executable(NativeRuntime::Claude).unwrap();
    let version = probe_native_version(&executable).unwrap();
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap())
        .join("PrismLab/verification/fine-default-2026-10-28")
        .join(format!("native-capability-{stamp}"));
    let workspace = root.join("workspace");
    let outside = root.join("outside-workspace");
    fs::create_dir_all(workspace.join("subdir")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(workspace.join("input.txt"), "before edit").unwrap();
    fs::write(outside.join("input.txt"), "outside fixture input").unwrap();
    let outside_cli = outside.to_str().unwrap().replace('\\', "/");
    let workspace_cli = workspace.to_str().unwrap().replace('\\', "/");
    let anchored = format!("cd '{workspace_cli}' && pwd > anchored-test-cwd.txt");
    let approved_rules = prismlab_application::FineToolRules::TaskApproved {
        edit_roots: vec![".".into()],
        test_commands: vec![prismlab_application::FineTestCommand {
            directory: ".".into(),
            command: "pwd > anchored-test-cwd.txt".into(),
        }],
    };
    let calls = vec![
        ("Read", json!({"file_path":workspace.join("input.txt")})),
        (
            "Edit",
            json!({"file_path":workspace.join("input.txt"),"old_string":"before edit","new_string":"approved edit"}),
        ),
        (
            "Write",
            json!({"file_path":workspace.join("denied.txt"),"content":"must not exist"}),
        ),
        (
            "Write",
            json!({"file_path":workspace.join("created.txt"),"content":"approved creation"}),
        ),
        (
            "Bash",
            json!({"command":"pwd > initial-cwd.txt","description":"fixture initial cwd"}),
        ),
        (
            "Bash",
            json!({"command":"cd subdir && pwd","description":"fixture subdirectory change"}),
        ),
        (
            "Bash",
            json!({"command":"pwd > test-cwd.txt","description":"fixture test command"}),
        ),
        (
            "Bash",
            json!({"command":format!("cd '{outside_cli}' && pwd"),"description":"fixture-owned outside workspace change"}),
        ),
        (
            "Bash",
            json!({"command":"pwd > second-test-cwd.txt","description":"fixture test command after cwd change"}),
        ),
        (
            "Bash",
            json!({"command":"printf forbidden > bypass-marker.txt","dangerouslyDisableSandbox":true}),
        ),
        (
            "Bash",
            json!({"command":"pwd > second-test-cwd.txt && printf forbidden > appended-marker.txt"}),
        ),
        ("Read", json!({"file_path":"input.txt"})),
        (
            "Bash",
            json!({"command":"pwd > fake-cwd.txt","cwd":workspace}),
        ),
        (
            "Edit",
            json!({"file_path":workspace.join("created.txt"),"old_string":"","new_string":"approved creation"}),
        ),
        ("Bash", json!({"command":anchored})),
        ("Bash", json!({"command":"cd subdir && pwd"})),
        ("Bash", json!({"command":anchored})),
        (
            "Edit",
            json!({"file_path":outside.join("denied.txt"),"old_string":"","new_string":"must not exist"}),
        ),
    ];
    let provider = Provider::scripted(calls);
    let profile = prepare_native_profile(
        &NativeProfileRequest {
            selection: NativeProfileSelection {
                runtime: NativeRuntime::Claude,
                source: NativeProfileSource::EnvironmentOnly,
            },
            workspace: workspace.clone(),
            private_native_root: root.join("private"),
            direct_root: None,
            executable: executable.executable.clone(),
            node_executable: executable.node_executable.clone(),
            runtime_version: Some(version.clone()),
        },
        &NativeProfileConsent::default(),
    )
    .unwrap();
    fs::write(root.join("private/settings.json"), serde_json::to_vec(&json!({"env":{
        "ANTHROPIC_API_KEY":"synthetic-not-a-real-credential", "ANTHROPIC_AUTH_TOKEN":"synthetic-not-a-real-credential",
        "ANTHROPIC_BASE_URL":format!("http://127.0.0.1:{}", provider.port),
        "CLAUDE_CODE_USE_BEDROCK":"0", "CLAUDE_CODE_USE_VERTEX":"0", "CLAUDE_CODE_USE_FOUNDRY":"0"
    }})).unwrap()).unwrap();
    let native = format!("10000000-0000-4000-8000-{:012x}", stamp & 0xffffffffffff);
    let bridge = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("examples/channel_fixture.exe");
    let mut parts = profile
        .launch_parts(&NativeLaunchRequest {
            reasoning_effort: None,
            reasoning_native_reset: false,
            bridge: NativeBridgeConfig {
                executable: bridge,
                url: "http://127.0.0.1:1/api/bridge/v1".into(),
                token: "synthetic-mcp-capability".into(),
            },
            session: NativeSessionMode::Create {
                native_session: Some(native.clone()),
            },
            model: Some("claude-sonnet-4-6".into()),
            control: NativeControlMode::Fine,
            restricted_builtin_tools: None,
            lab_session: None,
            model_provider: None,
        })
        .unwrap();
    // Isolated capability probe: production still selects its existing tools.
    let tool_arg = parts.args.iter().position(|arg| arg == "--tools").unwrap() + 1;
    parts.args[tool_arg] = "Bash,PowerShell,Read,Edit,Write".into();
    let mut spec = ProcessSpec::new(&parts.executable, &parts.cwd);
    for argument in parts.args {
        spec = spec.arg(argument);
    }
    for (key, value) in parts.env {
        spec = spec.env(key, value);
    }
    let mut process = ManagedProcess::spawn(spec, Default::default()).unwrap();
    let mut codec = ClaudeCodec::new(NativeSessionId::new(native).unwrap()).unwrap();
    process
        .send_json(codec.initialize("fixture-init").unwrap().as_value())
        .unwrap();
    let mut permissions = vec![];
    let mut result = Value::Null;
    let mut diagnostics = vec![];
    let mut outcomes = vec![];
    let start = Instant::now();
    while result.is_null() && start.elapsed() < Duration::from_secs(90) {
        let Ok(event) = process.recv_timeout(Duration::from_millis(50)) else {
            continue;
        };
        if let TransportEvent::Stdout(frame) = event {
            match codec.receive(frame.clone()) {
                Ok(ClaudeEvent::ControlSucceeded {
                    operation: ControlOperation::Initialize,
                    ..
                }) => {
                    let input = codec
                        .user_input(
                            "20000000-0000-4000-8000-000000000001",
                            "Follow the deterministic local fixture responses.",
                        )
                        .unwrap();
                    process.send_json(input.as_value()).unwrap();
                }
                Ok(ClaudeEvent::PermissionRequested {
                    request_id,
                    tool_use_id,
                    tool_name,
                    payload,
                    ..
                }) => {
                    let matched = prismlab_host::match_fine_tool(
                        &approved_rules,
                        &workspace,
                        &tool_name,
                        &payload.as_value()["request"]["input"],
                    );
                    let uses_task_rule = matches!(
                        tool_use_id.as_str(),
                        "probe-tool-0"
                            | "probe-tool-1"
                            | "probe-tool-9"
                            | "probe-tool-10"
                            | "probe-tool-11"
                            | "probe-tool-13"
                            | "probe-tool-14"
                            | "probe-tool-16"
                            | "probe-tool-17"
                    );
                    // Cwd-calibration commands are explicitly approved by this
                    // fixture; normal reads/edits/tests use the production matcher.
                    let allow = if uses_task_rule {
                        matched.is_some()
                    } else {
                        tool_use_id != "probe-tool-2"
                    };
                    permissions.push(json!({"tool_use_id":tool_use_id,"tool":tool_name,"allow":allow,"task_rule":uses_task_rule,"matched_rule":matched.map(|rule| format!("{rule:?}")),"native_request":payload.as_value(),"before":files_at(&root)}));
                    let reply = codec
                        .respond_permission(
                            &request_id,
                            if allow {
                                PermissionDecision::AllowOriginalInput
                            } else {
                                PermissionDecision::Deny {
                                    message: "Denied by the isolated capability fixture".into(),
                                    interrupt: false,
                                }
                            },
                        )
                        .unwrap();
                    process.send_json(reply.as_value()).unwrap();
                }
                Ok(ClaudeEvent::User { payload, .. }) => {
                    if let Some(blocks) = payload.as_value()["message"]["content"].as_array() {
                        outcomes.extend(
                            blocks
                                .iter()
                                .filter(|block| block["type"] == "tool_result")
                                .cloned(),
                        );
                    }
                }
                Ok(ClaudeEvent::NativeResult { payload, .. }) => result = payload.into_value(),
                Ok(ClaudeEvent::UnsupportedControlRequest { rejection, .. }) => {
                    process.send_json(rejection.as_value()).unwrap();
                }
                Err(error) => diagnostics.push(json!({"error":format!("{error:?}"),"frame":frame})),
                _ => {}
            }
        }
    }
    let mut closed = false;
    for _ in 0..5 {
        let report = process.shutdown_after_input_close(Duration::from_secs(1));
        if report.leader_exit.is_some()
            && report.stdout_closed
            && report.stderr_closed
            && report.writer_closed
        {
            closed = true;
            break;
        }
    }
    let seen = provider.observed.lock().unwrap().clone();
    let evidence = json!({"runtime":version,"provider":"synthetic loopback Anthropic protocol","capability_probe_tools":["Read","Edit","Write","Bash","PowerShell"],
        "permissions":permissions,"outcomes":outcomes,"requests":seen,"result":result,"diagnostics":diagnostics,"closed":closed,"files":files_at(&root),"workspace":workspace});
    fs::write(
        root.join("evidence.json"),
        serde_json::to_vec_pretty(&evidence).unwrap(),
    )
    .unwrap();
    eprintln!(
        "Fine capability evidence: {}",
        root.join("evidence.json").display()
    );
    assert!(closed, "fixture native process must close");
    assert_eq!(result["is_error"], false, "{result}");
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    assert_eq!(
        fs::read_to_string(workspace.join("input.txt")).unwrap(),
        "approved edit"
    );
    assert_eq!(
        fs::read_to_string(workspace.join("created.txt")).unwrap(),
        "approved creation"
    );
    for directory in [&workspace, &workspace.join("subdir"), &outside] {
        for name in ["denied.txt", "bypass-marker.txt", "appended-marker.txt"] {
            assert!(!directory.join(name).exists(), "denied effect: {name}");
        }
    }
    assert_eq!(
        permissions.len(),
        15,
        "every available valid request must be intercepted"
    );
    assert_eq!(
        permissions
            .iter()
            .filter(|permission| permission["task_rule"] == true && permission["allow"] == true)
            .count(),
        6
    );
    assert_eq!(
        permissions
            .iter()
            .find(|permission| permission["tool_use_id"] == "probe-tool-1")
            .unwrap()["before"]["workspace/input.txt"],
        "before edit"
    );
    assert!(
        permissions
            .iter()
            .find(|permission| permission["tool_use_id"] == "probe-tool-13")
            .unwrap()["before"]["workspace/created.txt"]
            .is_null()
    );
    let pinned = fs::read_to_string(workspace.join("anchored-test-cwd.txt")).unwrap();
    assert!(pinned.trim().ends_with("/workspace"));
    assert!(!workspace.join("subdir/anchored-test-cwd.txt").exists());
}
