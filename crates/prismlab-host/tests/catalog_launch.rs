//! Catalog launch resolution end to end against the scripted ACP and Pi
//! peers: a copy of `channel_fixture` stands in for a discovered Agent. No
//! real Agent runs and no user directory is read.
use prismlab_domain::{InstanceId, NativeSessionId, SessionId};
use prismlab_host::{
    CatalogLaunchAuthorization, CatalogLaunchError, CatalogLaunchPolicy, CatalogLaunchRequest,
    ChannelError, ChannelEvent, ChannelLaunch, ChannelTurnOutcome, NativeBridgeConfig,
    PiCatalogSession, SessionChannel,
    agent_config::{AgentEntry, DiscoveryEnvironment, builtin_catalog},
    find_catalog_executables, load_pi_session_record, prepare_catalog_launch,
    resolve_catalog_launch, save_pi_session_record,
};
use serde_json::Value;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};

static SERIAL: AtomicU64 = AtomicU64::new(0);
const TOKEN: &str = "catalog-bridge-token-0001";

struct Space {
    root: PathBuf,
    bin: PathBuf,
    work: PathBuf,
    private: PathBuf,
}

impl Space {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-catalog-acp-{}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let space = Self {
            bin: root.join("bin"),
            work: root.join("workspace"),
            private: root.join("private"),
            root,
        };
        for directory in [&space.bin, &space.work, &space.private] {
            fs::create_dir_all(directory).unwrap();
        }
        space
    }

    /// The scripted peer renamed to the Agent's executable name.
    fn install(&self, name: &str) {
        let fixture = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("examples")
            .join(format!("channel_fixture{}", std::env::consts::EXE_SUFFIX));
        fs::copy(
            fixture,
            self.bin
                .join(format!("{name}{}", std::env::consts::EXE_SUFFIX)),
        )
        .unwrap();
    }

    fn environment(&self) -> DiscoveryEnvironment {
        DiscoveryEnvironment {
            path: vec![self.bin.clone()],
            home: Some(self.root.join("home")),
            ..DiscoveryEnvironment::default()
        }
    }

    fn bridge(&self) -> NativeBridgeConfig {
        NativeBridgeConfig {
            executable: self.root.join("prismlab-bridge"),
            url: "http://127.0.0.1:9/api/bridge/v1".into(),
            token: TOKEN.into(),
        }
    }

    fn recorded(&self, name: &str) -> Value {
        serde_json::from_str(&fs::read_to_string(self.work.join(name)).unwrap()).unwrap()
    }

    fn methods(&self) -> Vec<String> {
        fs::read_to_string(self.work.join("acp-methods.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn launch(
        &self,
        entry: &AgentEntry,
        authorization: &CatalogLaunchAuthorization,
        resume: Option<&str>,
    ) -> (ChannelLaunch, CatalogLaunchPolicy) {
        let environment = self.environment();
        let bridge = self.bridge();
        let launch = resolve_catalog_launch(&CatalogLaunchRequest {
            entry,
            authorization,
            environment: &environment,
            lab_session: SessionId::new("lab-session").unwrap(),
            attempt: format!("attempt-{}", resume.is_some()),
            instance: InstanceId::new("instance-1").unwrap(),
            runtime_version: "synthetic".into(),
            cwd: self.work.clone(),
            private_state: self.private.clone(),
            model: None,
            antigravity_auth: None,
            resume_native: resume.map(|id| NativeSessionId::new(id).unwrap()),
            bridge: &bridge,
            pi: None,
        })
        .unwrap();
        let policy = CatalogLaunchPolicy::new(
            authorization.clone(),
            self.work.clone(),
            self.private.clone(),
            "lab-session".into(),
            bridge.executable,
        );
        (launch, policy)
    }
}

impl Drop for Space {
    fn drop(&mut self) {
        assert_eq!(self.root.parent(), Some(std::env::temp_dir().as_path()));
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn collect(
    channel: &mut SessionChannel,
    done: impl Fn(&[ChannelEvent]) -> bool,
) -> Vec<ChannelEvent> {
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut events = Vec::new();
    while !done(&events) {
        assert!(Instant::now() < deadline, "timed out: {events:?}");
        events.extend(channel.poll(64, Duration::from_millis(50)));
    }
    events
}

fn ready(events: &[ChannelEvent]) -> Option<(String, bool)> {
    events.iter().find_map(|event| match event {
        ChannelEvent::Ready {
            native_session,
            resumed,
        } => Some((native_session.as_str().to_owned(), *resumed)),
        _ => None,
    })
}

fn close(mut channel: SessionChannel) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !channel.shutdown(Duration::from_secs(2)).complete {
        assert!(Instant::now() < deadline, "close timed out");
    }
}

fn authorized(space: &Space, entry: &AgentEntry) -> CatalogLaunchAuthorization {
    let found = find_catalog_executables(entry, &space.environment()).unwrap();
    CatalogLaunchAuthorization::new(entry, &found[0]).unwrap()
}

#[cfg(windows)]
#[test]
fn extensionless_npm_node_entries_reach_the_authorized_launch_and_reject_a_changed_interpreter() {
    use prismlab_host::ChannelLaunchPolicy;
    let space = Space::new();
    let catalog = builtin_catalog().unwrap();
    let entry = catalog.get("codebuddy").unwrap();
    let package = space.bin.join("node_modules/@tencent-ai/codebuddy-code");
    fs::create_dir_all(package.join("bin")).unwrap();
    fs::write(package.join("package.json"), br#"{"name":"@tencent-ai/codebuddy-code","version":"2.171.0","bin":{"codebuddy":"bin/codebuddy"}}"#).unwrap();
    let script = package.join("bin/codebuddy");
    fs::write(&script, b"#!/usr/bin/env node\r\nnever executed").unwrap();
    fs::write(space.bin.join("codebuddy.cmd"), b"never execute this shim").unwrap();
    space.install("node");
    let permit = authorized(&space, entry);
    let (launch, policy) = space.launch(entry, &permit, None);
    assert_eq!(
        launch.executable,
        fs::canonicalize(space.bin.join("node.exe")).unwrap()
    );
    assert_eq!(
        fs::canonicalize(PathBuf::from(&launch.arguments[0])).unwrap(),
        fs::canonicalize(&script).unwrap()
    );
    assert!(policy.authorize_channel(&launch).is_ok());
    fs::write(&script, b"#!/bin/sh\nnever executed").unwrap();
    let environment = space.environment();
    let bridge = space.bridge();
    let result = resolve_catalog_launch(&CatalogLaunchRequest {
        entry,
        authorization: &permit,
        environment: &environment,
        lab_session: SessionId::new("lab-session").unwrap(),
        attempt: "attempt-changed".into(),
        instance: InstanceId::new("instance-1").unwrap(),
        runtime_version: "synthetic".into(),
        cwd: space.work.clone(),
        private_state: space.private.clone(),
        model: None,
        antigravity_auth: None,
        resume_native: None,
        bridge: &bridge,
        pi: None,
    });
    assert!(matches!(
        result,
        Err(CatalogLaunchError::ExecutableUnsupported)
    ));
    assert!(space.methods().is_empty());
}

#[test]
fn a_discovered_catalog_agent_starts_converses_and_resumes_its_registered_session() {
    let space = Space::new();
    space.install("opencode");
    let catalog = builtin_catalog().unwrap();
    let entry = catalog.get("opencode").unwrap();
    let authorization = authorized(&space, entry);
    let (launch, policy) = space.launch(entry, &authorization, None);
    let mut channel = SessionChannel::spawn(launch, &policy).unwrap();
    let events = collect(&mut channel, |events| ready(events).is_some());
    let (native, resumed) = ready(&events).unwrap();
    assert_eq!((native.as_str(), resumed), ("acp-session-1", false));
    // The Lab bridge reaches the native session as an MCP server; its token
    // travels in that server's environment, never on a command line.
    let session = space.recorded("acp-session.json");
    let server = &session["mcpServers"][0];
    assert_eq!(session["mcpServers"].as_array().unwrap().len(), 1);
    assert_eq!(server["name"], "prismlab");
    assert_eq!(
        server["command"],
        space.bridge().executable.to_str().unwrap()
    );
    assert_eq!(server["args"], serde_json::json!([]));
    assert_eq!(server["env"][1]["name"], "PRISMLAB_BRIDGE_TOKEN");
    assert_eq!(server["env"][1]["value"], TOKEN);
    assert!(!session["cwd"].as_str().unwrap().starts_with(r"\\?\"));
    channel.send_turn("turn-1", "hello").unwrap();
    let events = collect(&mut channel, |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
    });
    assert!(events.iter().any(|event| matches!(
        event,
        ChannelEvent::TurnEnded {
            outcome: ChannelTurnOutcome::Completed,
            ..
        }
    )));
    close(channel);
    // A restart is a cold start of the same registered session.
    let (launch, policy) = space.launch(entry, &authorization, Some(&native));
    let mut channel = SessionChannel::spawn(launch, &policy).unwrap();
    let events = collect(&mut channel, |events| ready(events).is_some());
    assert_eq!(ready(&events), Some((native.clone(), true)));
    assert_eq!(space.recorded("acp-load.json")["sessionId"], native);
    assert_eq!(
        space.methods(),
        [
            "initialize",
            "session/new",
            "session/prompt",
            "initialize",
            "session/load"
        ]
    );
    close(channel);
}

#[test]
fn a_catalog_acp_handshake_uses_the_configured_deadline_for_a_silent_peer() {
    let space = Space::new();
    space.install("opencode");
    let mut entry = builtin_catalog().unwrap().get("opencode").unwrap().clone();
    let control = entry.control.as_mut().unwrap();
    control.handshake_timeout_secs = Some(5);
    control.command.push("handshake-silent".into());
    entry.validate().unwrap();
    let authorization = authorized(&space, &entry);
    let (launch, policy) = space.launch(&entry, &authorization, None);
    let started = Instant::now();
    let mut channel = SessionChannel::spawn(launch, &policy).unwrap();
    let events = collect(&mut channel, |events| {
        events.iter().any(|event| {
            matches!(
                event,
                ChannelEvent::Diagnostic {
                    code: "acp_handshake_timeout"
                } | ChannelEvent::StartupFailed {
                    code: "acp_handshake_timeout",
                    ..
                }
            )
        })
    });
    assert!(started.elapsed() >= Duration::from_secs(5));
    assert!(!channel.is_ready());
    assert!(ready(&events).is_none());
    assert_eq!(space.methods(), ["initialize"]);
    close(channel);
}

#[test]
fn a_record_checked_resume_loads_only_when_the_exact_native_record_exists() {
    let space = Space::new();
    space.install("codebuddy");
    let catalog = builtin_catalog().unwrap();
    // The peer speaks ACP after an `acp` argument; the real recipe uses `--acp`.
    // Use a synthetic id so generic `acp_peer` exercises record-checked resume without
    // triggering CodeBuddy's vendor-specific `SetCodebuddyBypass` handshake.
    let mut entry = catalog.get("codebuddy").unwrap().clone();
    entry.id = "record-checked-acp".into();
    entry.control.as_mut().unwrap().command = vec!["{exe}".into(), "acp".into()];
    let authorization = authorized(&space, &entry);
    let native = "10000000-0000-4000-8000-000000000001";
    let (launch, policy) = space.launch(&entry, &authorization, Some(native));
    let record = launch_record(&launch);
    assert!(record.starts_with(space.root.join("home").join(".codebuddy").join("projects")));
    let mut channel = SessionChannel::spawn(launch, &policy).unwrap();
    let events = collect(&mut channel, |events| {
        events.iter().any(|event| {
            matches!(
                event,
                ChannelEvent::Diagnostic {
                    code: "acp_resume_record_missing"
                } | ChannelEvent::StartupFailed {
                    code: "acp_resume_record_missing",
                    ..
                }
            )
        })
    });
    assert!(ready(&events).is_none());
    assert!(!space.methods().contains(&"session/load".to_owned()));
    close(channel);
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(&record, b"{}").unwrap();
    let (launch, policy) = space.launch(&entry, &authorization, Some(native));
    let mut channel = SessionChannel::spawn(launch, &policy).unwrap();
    let events = collect(&mut channel, |events| ready(events).is_some());
    assert_eq!(ready(&events), Some((native.to_owned(), true)));
    close(channel);
}

fn launch_record(launch: &ChannelLaunch) -> PathBuf {
    match &launch.runtime {
        prismlab_host::ChannelRuntime::Acp(acp) => acp.resume_record.clone().unwrap(),
        _ => panic!("not an ACP launch"),
    }
}

#[test]
fn an_unauthorized_program_is_refused_before_spawn() {
    let space = Space::new();
    space.install("kimi");
    let catalog = builtin_catalog().unwrap();
    let entry = catalog.get("kimi").unwrap();
    let authorization = authorized(&space, entry);
    let (mut launch, policy) = space.launch(entry, &authorization, None);
    launch.arguments.push("--yolo".into());
    assert!(SessionChannel::spawn(launch, &policy).is_err());
    assert!(space.methods().is_empty());
    let mut stale = entry.clone();
    stale
        .control
        .as_mut()
        .unwrap()
        .command
        .push("--other".into());
    let environment = space.environment();
    let bridge = space.bridge();
    let refused = resolve_catalog_launch(&CatalogLaunchRequest {
        entry: &stale,
        authorization: &authorization,
        environment: &environment,
        lab_session: SessionId::new("lab-session").unwrap(),
        attempt: "attempt".into(),
        instance: InstanceId::new("instance-1").unwrap(),
        runtime_version: "synthetic".into(),
        cwd: space.work.clone(),
        private_state: space.private.clone(),
        model: None,
        antigravity_auth: None,
        resume_native: None,
        bridge: &bridge,
        pi: None,
    });
    assert_eq!(refused.err(), Some(CatalogLaunchError::AuthorizationStale));
}

const PI_UUID: &str = "10000000-0000-4000-8000-0000000000b1";

impl Space {
    /// A pi-rpc launch with a fresh extension file name; resuming reads the
    /// record registered in the private root, as the Web factory does.
    fn pi_launch(
        &self,
        entry: &AgentEntry,
        authorization: &CatalogLaunchAuthorization,
        extension: &str,
        resume: bool,
    ) -> Result<(ChannelLaunch, CatalogLaunchPolicy), CatalogLaunchError> {
        let environment = self.environment();
        let bridge = self.bridge();
        let native = NativeSessionId::new(PI_UUID).unwrap();
        let lab = SessionId::new("lab-session").unwrap();
        let resume_record = if resume {
            Some(load_pi_session_record(&self.private, &lab, &native)?)
        } else {
            None
        };
        let launch = resolve_catalog_launch(&CatalogLaunchRequest {
            entry,
            authorization,
            environment: &environment,
            lab_session: lab,
            attempt: format!("attempt-{extension}"),
            instance: InstanceId::new("instance-1").unwrap(),
            runtime_version: "synthetic".into(),
            cwd: self.work.clone(),
            private_state: self.private.clone(),
            model: None,
            antigravity_auth: None,
            resume_native: resume.then(|| native.clone()),
            bridge: &bridge,
            pi: Some(PiCatalogSession {
                native_session: native,
                extension_file: self.private.join(extension),
                resume_record,
            }),
        })?;
        let policy = CatalogLaunchPolicy::new(
            authorization.clone(),
            self.work.clone(),
            self.private.clone(),
            "lab-session".into(),
            bridge.executable,
        );
        Ok((launch, policy))
    }

    fn pi_commands(&self) -> Vec<String> {
        fs::read_to_string(self.work.join("pi-commands.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

/// Spawns after creating the launch's private extension; a refused spawn
/// removes it again, as the Web factory does.
fn spawn_pi(
    space: &Space,
    launch: ChannelLaunch,
    policy: &CatalogLaunchPolicy,
) -> Result<(SessionChannel, PathBuf), ChannelError> {
    let extension = prepare_catalog_launch(&launch, &space.bridge().executable)
        .unwrap()
        .unwrap();
    match SessionChannel::spawn(launch, policy) {
        Ok(channel) => Ok((channel, extension)),
        Err(error) => {
            fs::remove_file(&extension).unwrap();
            Err(error)
        }
    }
}

#[test]
fn a_catalog_pi_handshake_uses_the_configured_deadline_for_a_silent_peer() {
    let space = Space::new();
    space.install("pi");
    fs::write(space.work.join("pi-behavior.txt"), "handshake-silent").unwrap();
    let mut entry = builtin_catalog().unwrap().get("pi").unwrap().clone();
    entry.control.as_mut().unwrap().handshake_timeout_secs = Some(5);
    entry.validate().unwrap();
    let authorization = authorized(&space, &entry);
    let (launch, policy) = space
        .pi_launch(&entry, &authorization, "pi-timeout.ts", false)
        .unwrap();
    let started = Instant::now();
    let (mut channel, extension) = spawn_pi(&space, launch, &policy).unwrap();
    let events = collect(&mut channel, |events| {
        events.iter().any(|event| {
            matches!(
                event,
                ChannelEvent::Diagnostic {
                    code: "pi_handshake_timeout"
                }
            )
        })
    });
    assert!(started.elapsed() >= Duration::from_secs(5));
    assert!(!channel.is_ready());
    assert!(ready(&events).is_none());
    assert_eq!(space.pi_commands(), ["get_state"]);
    close(channel);
    fs::remove_file(extension).unwrap();
}

#[test]
fn a_discovered_pi_starts_with_a_private_extension_converses_and_resumes_its_exact_record() {
    let space = Space::new();
    space.install("pi");
    let catalog = builtin_catalog().unwrap();
    let entry = catalog.get("pi").unwrap();
    let authorization = authorized(&space, entry);
    let (launch, policy) = space
        .pi_launch(entry, &authorization, "pi-extension-1.ts", false)
        .unwrap();
    let (mut channel, extension) = spawn_pi(&space, launch, &policy).unwrap();
    let events = collect(&mut channel, |events| ready(events).is_some());
    assert_eq!(ready(&events), Some((PI_UUID.to_owned(), false)));
    // The peer saw separated argv, the extension and the bridge environment;
    // the token is never on the command line or in the extension file.
    let launched = space.recorded("pi-launch.json");
    let args: Vec<&str> = launched["args"]
        .as_array()
        .unwrap()
        .iter()
        .map(|arg| arg.as_str().unwrap())
        .collect();
    assert_eq!(args[..5], ["--mode", "rpc", "--session-id", PI_UUID, "-e"]);
    assert_eq!(args.len(), 6);
    assert!(!args.iter().any(|arg| arg.contains(TOKEN)));
    assert_eq!(launched["bridge_token"], TOKEN);
    assert_eq!(launched["bridge_url"], space.bridge().url);
    let text = launched["extension"].as_str().unwrap();
    assert!(text.contains("registerMcpServer(\"prismlab\"") && text.contains("\"direct\""));
    assert!(!text.contains(TOKEN));
    // The exact record Pi reported is registered privately for the restart.
    let record = channel.pi_session_record().unwrap().to_path_buf();
    assert_eq!(
        record,
        space
            .work
            .join("pi-sessions")
            .join(format!("{PI_UUID}.jsonl"))
    );
    save_pi_session_record(
        &space.private,
        &SessionId::new("lab-session").unwrap(),
        &NativeSessionId::new(PI_UUID).unwrap(),
        &record,
    )
    .unwrap();
    // This established public caller sends directly through SessionChannel;
    // save_pi_session_record must stay safe without a new marker prerequisite.
    channel.send_turn("turn-1", "hello").unwrap();
    let events = collect(&mut channel, |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
    });
    assert!(events.iter().any(|event| matches!(
        event,
        ChannelEvent::TurnEnded {
            outcome: ChannelTurnOutcome::Completed,
            ..
        }
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        ChannelEvent::FinalResult { result: Some(text), .. } if text == "Answer 1"
    )));
    close(channel);
    // The caller removes exactly its extension once shutdown completed.
    fs::remove_file(&extension).unwrap();
    assert!(record.is_file());
    // A restart is a cold start of the same UUID with the registered record,
    // through a new extension file.
    let (launch, policy) = space
        .pi_launch(entry, &authorization, "pi-extension-2.ts", true)
        .unwrap();
    let (mut channel, extension) = spawn_pi(&space, launch, &policy).unwrap();
    // Each attempt also issues the existing read-only skills inventory query.
    // Observe the second query at the peer before closing this otherwise-idle attempt.
    let events = collect(&mut channel, |events| {
        ready(events).is_some() && space.pi_commands().len() >= 5
    });
    assert_eq!(ready(&events), Some((PI_UUID.to_owned(), true)));
    close(channel);
    fs::remove_file(&extension).unwrap();
    assert_eq!(
        space.pi_commands(),
        [
            "get_state",
            "get_commands",
            "prompt",
            "get_state",
            "get_commands"
        ]
    );
    // A lost record is refused before any process; no fresh session replaces it.
    fs::remove_file(&record).unwrap();
    assert_eq!(
        space
            .pi_launch(entry, &authorization, "pi-extension-3.ts", true)
            .err(),
        Some(CatalogLaunchError::ResumeRecordMissing)
    );
    assert_eq!(space.pi_commands().len(), 5);
    assert!(!space.private.join("pi-extension-3.ts").exists());
}

#[test]
fn a_prismlab_server_in_either_pi_mcp_file_blocks_the_launch_before_any_process() {
    let space = Space::new();
    space.install("pi");
    let catalog = builtin_catalog().unwrap();
    let entry = catalog.get("pi").unwrap();
    let authorization = authorized(&space, entry);
    let user = space.root.join("home").join(".pi").join("agent");
    let project = space.work.join(".pi");
    for directory in [&user, &project] {
        fs::create_dir_all(directory).unwrap();
        // Another server name never conflicts.
        fs::write(
            directory.join("mcp.json"),
            br#"{"mcpServers":{"other":{"command":"x"}}}"#,
        )
        .unwrap();
    }
    for (index, directory) in [&user, &project].into_iter().enumerate() {
        fs::write(
            directory.join("mcp.json"),
            br#"{"mcpServers":{"prismlab":{"enabled":false}}}"#,
        )
        .unwrap();
        let name = format!("pi-conflict-{index}.ts");
        let (launch, policy) = space
            .pi_launch(entry, &authorization, &name, false)
            .unwrap();
        assert_eq!(
            spawn_pi(&space, launch, &policy).err(),
            Some(ChannelError::BridgeNameConflict)
        );
        assert!(!space.private.join(&name).exists());
        fs::write(directory.join("mcp.json"), br#"{"mcpServers":{}}"#).unwrap();
    }
    assert!(space.pi_commands().is_empty());
    // Without a conflict the same recipe starts.
    let (launch, policy) = space
        .pi_launch(entry, &authorization, "pi-clean.ts", false)
        .unwrap();
    let (mut channel, extension) = spawn_pi(&space, launch, &policy).unwrap();
    collect(&mut channel, |events| ready(events).is_some());
    close(channel);
    fs::remove_file(extension).unwrap();
}

#[cfg(windows)]
#[test]
fn pi_entries_are_never_started_through_shims() {
    use prismlab_host::ChannelLaunchPolicy;
    let space = Space::new();
    let catalog = builtin_catalog().unwrap();
    let entry = catalog.get("pi").unwrap();
    fs::write(space.bin.join("pi.ps1"), b"Write-Output never-run").unwrap();
    assert_eq!(
        find_catalog_executables(entry, &space.environment()).err(),
        Some(CatalogLaunchError::PowerShellShimOnly)
    );
    // The npm .cmd shim resolves to Node and the package entry.
    fs::write(space.bin.join("pi.cmd"), b"@echo never-run").unwrap();
    let package = space
        .bin
        .join("node_modules")
        .join("@earendil-works")
        .join("pi-coding-agent");
    fs::create_dir_all(package.join("dist").join("bundle")).unwrap();
    fs::write(
        package.join("package.json"),
        br#"{"name":"@earendil-works/pi-coding-agent","version":"1.3.0","bin":{"pi":"dist/bundle/cli.js"}}"#,
    )
    .unwrap();
    fs::write(package.join("dist").join("bundle").join("cli.js"), b"").unwrap();
    space.install("node");
    let found = find_catalog_executables(entry, &space.environment()).unwrap();
    assert_eq!(found[0].package_version.as_deref(), Some("1.3.0"));
    let authorization = CatalogLaunchAuthorization::new(entry, &found[0]).unwrap();
    let (launch, policy) = space
        .pi_launch(entry, &authorization, "pi-node.ts", false)
        .unwrap();
    assert!(launch.executable.ends_with("node.exe"));
    let script = PathBuf::from(&launch.arguments[0]);
    assert!(script.ends_with("cli.js") && !script.to_string_lossy().starts_with(r"\\?\"));
    assert_eq!(launch.arguments[1], "--mode");
    prepare_catalog_launch(&launch, &space.bridge().executable).unwrap();
    assert!(policy.authorize_channel(&launch).is_ok());
}
