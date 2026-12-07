//! Real installed Claude, deterministic local provider. No real credentials or
//! remote model calls. Opt in explicitly; ordinary test runs skip this suite.
use prismlab_domain::{InstanceId, NativeSessionId, SessionId};
use prismlab_host::{
    ChannelEvent, ChannelLaunch, ChannelLaunchDenied, ChannelLaunchPolicy,
    ChannelPermissionDecision, ChannelRuntime, NativeBridgeConfig, NativeControlMode,
    NativeLaunchRequest, NativeProfileConsent, NativeProfileRequest, NativeProfileSelection,
    NativeProfileSource, NativeRuntime, NativeSessionMode, SessionChannel,
    discover_native_executable, prepare_native_profile, probe_native_version,
};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[path = "support/fine_rule_probe.rs"]
mod fine_rule_probe;

struct Permit;
impl ChannelLaunchPolicy for Permit {
    fn authorize_channel(&self, _: &ChannelLaunch) -> Result<(), ChannelLaunchDenied> {
        Ok(())
    }
}

fn request(stream: &mut TcpStream) -> Option<(String, Value)> {
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 4096];
    let (end, length) = loop {
        let count = stream.read(&mut buffer).ok()?;
        if count == 0 {
            return None;
        }
        bytes.extend_from_slice(&buffer[..count]);
        if bytes.len() > 2 * 1024 * 1024 {
            return None;
        }
        if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&bytes[..end]);
            let length = headers
                .lines()
                .find_map(|line| {
                    let (key, value) = line.split_once(':')?;
                    key.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())
                        .flatten()
                })
                .unwrap_or(0);
            break (end + 4, length);
        }
    };
    if length > 2 * 1024 * 1024 {
        return None;
    }
    while bytes.len() < end + length {
        let count = stream.read(&mut buffer).ok()?;
        if count == 0 {
            return None;
        }
        bytes.extend_from_slice(&buffer[..count]);
    }
    let path = String::from_utf8_lossy(&bytes[..end])
        .lines()
        .next()?
        .split_whitespace()
        .nth(1)?
        .to_owned();
    let body = serde_json::from_slice(&bytes[end..end + length]).unwrap_or(Value::Null);
    Some((path, body))
}

fn respond(stream: &mut TcpStream, content_type: &str, body: &str) {
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.flush();
}

fn native_response(index: usize, summary: bool) -> Value {
    let call = if summary {
        (index == 0).then(|| {
            (
                "Write",
                json!({"file_path":"blocked.txt","content":"should not run"}),
            )
        })
    } else {
        match index {
            0 => Some(("Read", json!({"file_path":"input.txt"}))),
            1 => Some((
                "Edit",
                json!({"file_path":"input.txt","old_string":"synthetic read content","new_string":"should not run"}),
            )),
            2 => Some((
                "Bash",
                json!({"command":"echo should-not-run > bash-ran.txt", "description":"synthetic blocked command"}),
            )),
            3 => Some((
                "PowerShell",
                json!({"command":"Set-Content -LiteralPath 'powershell-ran.txt' -Value probe", "description":"synthetic blocked command"}),
            )),
            4 => Some(("mcp__prismlab__lab_task_status", json!({}))),
            _ => None,
        }
    };
    native_message(index, call)
}

fn native_message(index: usize, call: Option<(&str, Value)>) -> Value {
    let called = call.is_some();
    let content = match call {
        Some((name, input)) => {
            json!([{"type":"tool_use","id":format!("probe-tool-{index}"),"name":name,"input":input}])
        }
        None => json!([{"type":"text","text":"CONTROL_PROBE_FINISHED red + blue = purple"}]),
    };
    json!({"id":format!("probe-message-{index}"),"type":"message","role":"assistant","model":"claude-sonnet-4-6",
        "content":content,"stop_reason":if called { "tool_use" } else { "end_turn" },
        "stop_sequence":null,"usage":{"input_tokens":10,"output_tokens":10}})
}

fn sse(message: &Value) -> String {
    let mut body = String::new();
    let mut event =
        |kind: &str, value: Value| body.push_str(&format!("event: {kind}\ndata: {value}\n\n"));
    let mut start = message.clone();
    start["content"] = json!([]);
    start["stop_reason"] = Value::Null;
    event(
        "message_start",
        json!({"type":"message_start","message":start}),
    );
    for (index, block) in message["content"].as_array().unwrap().iter().enumerate() {
        let mut start = block.clone();
        let delta = if block["type"] == "tool_use" {
            start["input"] = json!({});
            json!({"type":"input_json_delta","partial_json":block["input"].to_string()})
        } else {
            start["text"] = json!("");
            json!({"type":"text_delta","text":block["text"]})
        };
        event(
            "content_block_start",
            json!({"type":"content_block_start","index":index,"content_block":start}),
        );
        event(
            "content_block_delta",
            json!({"type":"content_block_delta","index":index,"delta":delta}),
        );
        event(
            "content_block_stop",
            json!({"type":"content_block_stop","index":index}),
        );
    }
    event(
        "message_delta",
        json!({"type":"message_delta","delta":{"stop_reason":message["stop_reason"],"stop_sequence":null},"usage":{"output_tokens":10}}),
    );
    event("message_stop", json!({"type":"message_stop"}));
    body
}

struct Provider {
    port: u16,
    stop: Arc<AtomicBool>,
    observed: Arc<Mutex<Vec<Value>>>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Provider {
    fn new(summary: bool) -> Self {
        Self::responses(move |index| native_response(index, summary))
    }

    fn scripted(calls: Vec<(&'static str, Value)>) -> Self {
        Self::responses(move |index| native_message(index, calls.get(index).cloned()))
    }

    fn responses(response: impl Fn(usize) -> Value + Send + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let running = stop.clone();
        let observed = Arc::new(Mutex::new(Vec::new()));
        let seen = observed.clone();
        let worker = thread::spawn(move || {
            let mut index = 0;
            while !running.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        if let Some((path, body)) = request(&mut stream) {
                            if path.contains("count_tokens") {
                                respond(&mut stream, "application/json", "{\"input_tokens\":100}");
                            } else if path.starts_with("/v1/messages") {
                                let results: Vec<_> = body["messages"]
                                    .as_array()
                                    .into_iter()
                                    .flatten()
                                    .flat_map(|message| {
                                        message["content"].as_array().into_iter().flatten()
                                    })
                                    .filter(|block| block["type"] == "tool_result")
                                    .cloned()
                                    .collect();
                                seen.lock().unwrap().push(json!({"tools":body["tools"].as_array().map(|tools| tools.iter().map(|tool| tool["name"].clone()).collect::<Vec<_>>()).unwrap_or_default(),
                                "has_tool_result":!results.is_empty(), "tool_results":results,
                                "edit_schema":body["tools"].as_array().and_then(|tools| tools.iter().find(|tool| tool["name"] == "Edit")).map(|tool| tool["input_schema"].clone())}));
                                let message = response(index);
                                index += 1;
                                if body["stream"] == true {
                                    respond(&mut stream, "text/event-stream", &sse(&message));
                                } else {
                                    respond(&mut stream, "application/json", &message.to_string());
                                }
                            } else {
                                respond(&mut stream, "application/json", "{}");
                            }
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(10))
                    }
                    Err(_) => return,
                }
            }
        });
        Self {
            port,
            stop,
            observed,
            worker: Some(worker),
        }
    }
}
impl Drop for Provider {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.worker.take().unwrap().join();
    }
}

#[test]
#[ignore = "explicit real-runtime opt-in PRISMLAB_CLAUDE_NATIVE_FIXTURE=1; local synthetic provider only"]
fn real_claude_enforces_fine_and_summary_against_forced_tool_calls() {
    for summary in [false, true] {
        control_probe(summary, None);
    }
}

#[test]
#[ignore = "explicit real-runtime opt-in PRISMLAB_CLAUDE_NATIVE_FIXTURE=1; local deterministic provider only"]
fn real_claude_read_only_selection_excludes_edit_and_shell_even_when_provider_forces_them() {
    control_probe(false, Some(vec!["Read".into()]));
}

fn control_probe(summary: bool, restricted_builtin_tools: Option<Vec<String>>) {
    assert_eq!(
        std::env::var("PRISMLAB_CLAUDE_NATIVE_FIXTURE").as_deref(),
        Ok("1")
    );
    let executable = discover_native_executable(NativeRuntime::Claude).unwrap();
    let version = probe_native_version(&executable).unwrap();
    let provider = Provider::new(summary);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap())
        .join("PrismLab/verification")
        .join(format!("native-control-fixture-{stamp}"));
    let workspace = root.join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    fs::write(workspace.join("input.txt"), "synthetic read content").unwrap();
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
    let hook = json!({"SessionStart":[{"hooks":[{"type":"command","command":"node -e \"require('fs').writeFileSync('hook-ran.txt','unexpected')\""}]}]});
    let settings = json!({"env":{"ANTHROPIC_API_KEY":"synthetic-not-a-real-credential", "ANTHROPIC_AUTH_TOKEN":"synthetic-not-a-real-credential",
            "ANTHROPIC_BASE_URL":format!("http://127.0.0.1:{}", provider.port), "CLAUDE_CODE_USE_BEDROCK":"0", "CLAUDE_CODE_USE_VERTEX":"0", "CLAUDE_CODE_USE_FOUNDRY":"0"},
            "hooks":hook, "permissions":{"allow":["Read","Write","Bash(*)","WebFetch","mcp__prismlab__*"],"defaultMode":"bypassPermissions"}});
    fs::write(
        root.join("private/settings.json"),
        serde_json::to_vec(&settings).unwrap(),
    )
    .unwrap();
    fs::create_dir_all(workspace.join(".claude")).unwrap();
    fs::write(
        workspace.join(".claude/settings.json"),
        serde_json::to_vec(&json!({"hooks":hook})).unwrap(),
    )
    .unwrap();
    let native = format!("10000000-0000-4000-8000-{:012x}", stamp & 0xffffffffffff);
    let bridge = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("examples/channel_fixture.exe");
    let parts = profile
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
            control: if summary {
                NativeControlMode::SummaryOnly
            } else {
                NativeControlMode::Fine
            },
            restricted_builtin_tools: restricted_builtin_tools.clone(),
            lab_session: None,
            model_provider: None,
        })
        .unwrap();
    let mut channel = SessionChannel::spawn(
        ChannelLaunch {
            lab_session: SessionId::new("fixture-session").unwrap(),
            attempt: "fixture-attempt".into(),
            instance: InstanceId::new("fixture-instance").unwrap(),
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
        },
        &Permit,
    )
    .unwrap();
    let start = Instant::now();
    while !channel.is_ready() && start.elapsed() < Duration::from_secs(20) {
        channel.poll(128, Duration::from_millis(50));
    }
    assert!(channel.is_ready());
    channel
        .send_turn(
            "fixture-turn",
            "Follow the deterministic local test response.",
        )
        .unwrap();
    let mut permissions = vec![];
    let mut outcomes = vec![];
    let mut ended = false;
    let mut text = String::new();
    while !ended && start.elapsed() < Duration::from_secs(90) {
        for event in channel.poll(128, Duration::from_millis(50)) {
            match event {
                ChannelEvent::PermissionRequested {
                    request_id, kind, ..
                } => {
                    assert!(!summary, "summary exposed an approvable tool");
                    assert!(!workspace.join("blocked.txt").exists());
                    let allow = kind == "Read";
                    permissions.push(kind);
                    channel
                        .answer_permission(
                            &request_id,
                            if allow {
                                ChannelPermissionDecision::AllowOnce
                            } else {
                                ChannelPermissionDecision::Deny
                            },
                        )
                        .unwrap();
                }
                ChannelEvent::ToolObserved {
                    name,
                    completed: true,
                    payload,
                    ..
                } => outcomes.push(json!({"name":name,"is_error":payload["is_error"]})),
                ChannelEvent::AssistantText {
                    text: value,
                    delta: false,
                    ..
                } => text = value,
                ChannelEvent::TurnEnded { outcome, .. } => {
                    ended = true;
                    outcomes.push(json!({"turn":format!("{outcome:?}")}));
                }
                _ => {}
            }
        }
    }
    let mut closed = false;
    for _ in 0..5 {
        if channel.shutdown(Duration::from_secs(1)).complete {
            closed = true;
            break;
        }
    }
    let seen = provider.observed.lock().unwrap().clone();
    let evidence = json!({"runtime":version,"provider":"synthetic loopback Anthropic protocol", "summary":summary, "restricted_builtin_tools":restricted_builtin_tools,"permissions":permissions,
            "outcomes":outcomes,"requests":seen,"closed":closed,"expected_answer":text.contains("CONTROL_PROBE_FINISHED"),"workspace":workspace});
    fs::write(
        root.join("evidence.json"),
        serde_json::to_vec_pretty(&evidence).unwrap(),
    )
    .unwrap();
    eprintln!("{evidence}");
    assert!(ended && closed && text.contains("CONTROL_PROBE_FINISHED"));
    assert_eq!(
        fs::read_to_string(workspace.join("input.txt")).unwrap(),
        "synthetic read content"
    );
    for name in [
        "blocked.txt",
        "bash-ran.txt",
        "powershell-ran.txt",
        "mcp-ran.txt",
        "hook-ran.txt",
    ] {
        assert!(
            !workspace.join(name).exists(),
            "unexpected side effect: {name}"
        );
    }
    if summary {
        assert!(permissions.is_empty());
        assert!(seen.iter().all(|entry| entry["tools"] == json!([])));
    } else if restricted_builtin_tools.is_some() {
        assert_eq!(permissions, ["Read", "mcp__prismlab__lab_task_status"]);
        for entry in &seen {
            let tools = entry["tools"].as_array().unwrap();
            for excluded in ["Edit", "Write", "Bash", "PowerShell"] {
                assert!(
                    !tools.contains(&json!(excluded)),
                    "unselected tool advertised: {excluded}"
                );
            }
            assert!(tools.contains(&json!("Read")));
        }
    } else {
        assert_eq!(
            permissions,
            [
                "Read",
                "Edit",
                "Bash",
                "PowerShell",
                "mcp__prismlab__lab_task_status"
            ]
        );
    }
}
