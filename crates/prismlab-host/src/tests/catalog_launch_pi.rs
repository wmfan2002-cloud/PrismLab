//! pi-rpc catalog resolution, policy and private session registration. The
//! "Agent" is an empty file that nothing ever runs; no user directory is read.
use super::*;
use crate::{PiRpcLaunch, agent_config::builtin_catalog};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

static NEXT: AtomicU64 = AtomicU64::new(0);
const TOKEN: &str = "pi-bridge-capability-token-0001";
const UUID: &str = "10000000-0000-4000-8000-0000000000aa";

struct Space {
    root: PathBuf,
    bin: PathBuf,
    work: PathBuf,
    private: PathBuf,
}

impl Space {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-catalog-pi-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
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

    fn authorization(&self, entry: &AgentEntry) -> CatalogLaunchAuthorization {
        let program = self
            .bin
            .join(format!("pi{}", if cfg!(windows) { ".exe" } else { "" }));
        fs::write(&program, b"").unwrap();
        let program = fs::canonicalize(program).unwrap();
        CatalogLaunchAuthorization::new(
            entry,
            &DiscoveredExecutable {
                discovered_path: program.clone(),
                executable: program,
                node_executable: None,
                package_name: None,
                package_version: None,
            },
        )
        .unwrap()
    }

    fn session(&self, name: &str) -> PiCatalogSession {
        PiCatalogSession {
            native_session: NativeSessionId::new(UUID).unwrap(),
            extension_file: self.private.join(name),
            resume_record: None,
        }
    }
}

impl Drop for Space {
    fn drop(&mut self) {
        assert_eq!(self.root.parent(), Some(std::env::temp_dir().as_path()));
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn pi_entry() -> AgentEntry {
    builtin_catalog().unwrap().get("pi").unwrap().clone()
}

struct Request<'a> {
    space: &'a Space,
    entry: &'a AgentEntry,
    authorization: &'a CatalogLaunchAuthorization,
    environment: DiscoveryEnvironment,
    bridge: NativeBridgeConfig,
    model: Option<&'a str>,
    resume: Option<&'a str>,
    pi: Option<PiCatalogSession>,
}

impl<'a> Request<'a> {
    fn new(
        space: &'a Space,
        entry: &'a AgentEntry,
        authorization: &'a CatalogLaunchAuthorization,
    ) -> Self {
        Self {
            space,
            entry,
            authorization,
            environment: space.environment(),
            bridge: space.bridge(),
            model: None,
            resume: None,
            pi: Some(space.session("pi-extension-1.ts")),
        }
    }

    fn resolve(&self) -> Result<ChannelLaunch, CatalogLaunchError> {
        resolve_catalog_launch(&CatalogLaunchRequest {
            entry: self.entry,
            authorization: self.authorization,
            environment: &self.environment,
            lab_session: SessionId::new("lab-session").unwrap(),
            attempt: "attempt-1".into(),
            instance: InstanceId::new("instance-1").unwrap(),
            runtime_version: "synthetic".into(),
            cwd: self.space.work.clone(),
            private_state: self.space.private.clone(),
            model: self.model,
            antigravity_auth: None,
            resume_native: self.resume.map(|id| NativeSessionId::new(id).unwrap()),
            bridge: &self.bridge,
            pi: self.pi.clone(),
        })
    }

    fn policy(&self) -> CatalogLaunchPolicy {
        CatalogLaunchPolicy::new(
            self.authorization.clone(),
            self.space.work.clone(),
            self.space.private.clone(),
            "lab-session".into(),
            self.bridge.executable.clone(),
        )
    }
}

fn session(launch: &ChannelLaunch) -> &PiRpcLaunch {
    match &launch.runtime {
        ChannelRuntime::PiRpc(session) => session,
        other => panic!("unexpected runtime {other:?}"),
    }
}

fn texts(arguments: &[OsString]) -> Vec<String> {
    arguments
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect()
}

#[test]
fn pi_is_launchable_automatic_only_and_step_stays_blocked_without_extension_evidence() {
    let pi = pi_entry();
    assert_eq!(
        catalog_launch_support(&pi),
        CatalogLaunchSupport::Launchable { verified: true }
    );
    let modes = catalog_capabilities(&pi);
    assert!(modes.automatic && modes.fine && !modes.summary_only);
    assert!(modes.reason.contains("Pi RPC 没有原生工具审批"));
    assert!(modes.reason.contains("--no-tools --no-mcp"));
    assert!(modes.reason.contains("纯总结同样阻断"));
    assert!(catalog_can_coordinate(&pi));
    assert!(catalog_exact_resume(&pi));
    assert_eq!(check_catalog_model(&pi, Some("provider/model")), Ok(()));
    let mut attested = pi.clone();
    attested.capabilities.disable_all_tools.status = CapabilityStatus::Supported;
    let attested = catalog_capabilities(&attested);
    assert!(!attested.summary_only);
    assert!(attested.reason.contains("尚未以 --no-tools --no-mcp 启动"));
    let mut step = pi_entry();
    step.id = "unverified-pi".into();
    step.control.as_mut().unwrap().lab_tools = LabToolsStrategy::None;
    step.control.as_mut().unwrap().bridge_conflicts = None;
    assert_eq!(
        catalog_launch_support(&step),
        CatalogLaunchSupport::Blocked(CatalogLaunchError::PiExtensionUnverified)
    );
    assert!(!catalog_capabilities(&step).automatic);
    assert!(!catalog_can_coordinate(&step) && !catalog_exact_resume(&step));
    // The documented user-level and project-level files, with source evidence.
    let check = pi
        .control
        .as_ref()
        .unwrap()
        .bridge_conflicts
        .clone()
        .unwrap();
    assert_eq!(
        check.user.alternatives,
        [
            "{env:PI_CODING_AGENT_DIR}/mcp.json",
            "{home}/.pi/agent/mcp.json"
        ]
    );
    assert_eq!(check.project, [".pi", "mcp.json"]);
    assert!(check.evidence[0].reference.contains("config.ts:146-150"));
}

#[test]
fn pi_recipes_outside_the_driver_rules_are_refused_with_stable_codes() {
    type Edit = fn(&mut AgentControl);
    let invalid: [Edit; 13] = [
        |control| {
            control
                .command
                .retain(|arg| arg != "--mode" && arg != "rpc")
        },
        |control| {
            control.command = vec![
                "{exe}".into(),
                "--mode=rpc".into(),
                "--session-id".into(),
                "{session_id}".into(),
            ]
        },
        |control| control.command.push("--session-id".into()),
        |control| control.command.push("--continue".into()),
        |control| control.command.push("--no-mcp".into()),
        |control| control.command.push("-e".into()),
        |control| control.command.push("--session=x".into()),
        |control| control.command[0] = "pi".into(),
        |control| control.command.swap(3, 4),
        |control| control.command.push("{model}".into()),
        |control| control.model_args = vec!["--model={model}".into()],
        |control| control.model_args = vec!["-m".into(), "{model}".into()],
        |control| control.resume = ResumeStrategy::AcpLoad,
    ];
    for (index, edit) in invalid.iter().enumerate() {
        let mut entry = pi_entry();
        edit(entry.control.as_mut().unwrap());
        assert_eq!(
            catalog_launch_support(&entry),
            CatalogLaunchSupport::Blocked(CatalogLaunchError::ControlInvalid),
            "edit {index}"
        );
    }
    let unverified: [Edit; 2] = [
        |control| control.lab_tools = LabToolsStrategy::None,
        |control| control.bridge_conflicts = None,
    ];
    for edit in unverified {
        let mut entry = pi_entry();
        edit(entry.control.as_mut().unwrap());
        assert_eq!(
            catalog_launch_support(&entry),
            CatalogLaunchSupport::Blocked(CatalogLaunchError::PiExtensionUnverified)
        );
    }
    // Further plain literals and a recipe without restoration stay usable.
    let mut entry = pi_entry();
    let control = entry.control.as_mut().unwrap();
    control
        .command
        .extend(["--thinking", "high"].map(String::from));
    control.resume = ResumeStrategy::None;
    control.model_args.clear();
    assert!(catalog_launch_support(&entry).launchable());
    assert!(!catalog_exact_resume(&entry));
    let mut long = pi_entry();
    long.id = "p".repeat(65);
    assert_eq!(
        catalog_launch_support(&long),
        CatalogLaunchSupport::Blocked(CatalogLaunchError::AgentIdInvalid)
    );
    // The catalog accepts conflict files only with the Pi extension strategy.
    let mut document = serde_json::to_value(builtin_catalog().unwrap()).unwrap();
    let index = document["agents"]
        .as_array()
        .unwrap()
        .iter()
        .position(|agent| agent["id"] == "pi")
        .unwrap();
    document["agents"][index]["control"]["lab_tools"] = "none".into();
    assert!(crate::agent_config::AgentCatalog::from_json(&document.to_string()).is_err());
    let mut bad = pi_entry();
    bad.control
        .as_mut()
        .unwrap()
        .bridge_conflicts
        .as_mut()
        .unwrap()
        .project = vec!["..".into()];
    assert!(bad.validate().is_err());
}

#[test]
fn pi_resolution_builds_separated_argv_a_private_extension_and_the_bridge_environment() {
    let space = Space::new();
    let entry = pi_entry();
    let authorization = space.authorization(&entry);
    let mut request = Request::new(&space, &entry, &authorization);
    let launch = request.resolve().unwrap();
    let extension = space.private.join("pi-extension-1.ts");
    assert_eq!(launch.executable, authorization.executable);
    assert_eq!(
        texts(&launch.arguments),
        [
            "--mode".to_owned(),
            "rpc".into(),
            "--session-id".into(),
            UUID.into(),
            "-e".into(),
            ordinary_directory(&space.private)
                .join("pi-extension-1.ts")
                .to_string_lossy()
                .into_owned(),
        ]
    );
    // The token is in the Agent's environment only: never argv or Debug.
    assert_eq!(
        launch.environment,
        [
            (
                OsString::from(BRIDGE_URL),
                OsString::from(space.bridge().url)
            ),
            (OsString::from(BRIDGE_TOKEN), OsString::from(TOKEN)),
        ]
    );
    assert!(
        !texts(&launch.arguments)
            .iter()
            .any(|arg| arg.contains(TOKEN))
    );
    let debug = format!("{launch:?}{:?}{:?}", request.pi, request.policy());
    assert!(!debug.contains(TOKEN) && !debug.contains(UUID));
    let pi = session(&launch);
    assert_eq!(pi.native_session.as_str(), UUID);
    assert_eq!(pi.handshake_timeout, Duration::from_secs(30));
    assert!(pi.model.is_none() && pi.resume_record.is_none() && !pi.summary_only);
    assert_eq!(
        pi.mcp_config_paths,
        [
            space
                .root
                .join("home")
                .join(".pi")
                .join("agent")
                .join("mcp.json"),
            launch.cwd.join(".pi").join("mcp.json"),
        ]
    );
    // Resolution writes nothing; preparing creates the extension once.
    assert!(!extension.exists());
    assert_eq!(
        request.policy().authorize_channel(&launch),
        Err(ChannelLaunchDenied)
    );
    let prepared = prepare_catalog_launch(&launch, &space.bridge().executable)
        .unwrap()
        .unwrap();
    assert_eq!(
        fs::canonicalize(&prepared).unwrap(),
        fs::canonicalize(&extension).unwrap()
    );
    let text = fs::read_to_string(&extension).unwrap();
    assert!(text.contains("${PRISMLAB_BRIDGE_TOKEN}") && !text.contains(TOKEN));
    assert_eq!(request.policy().authorize_channel(&launch), Ok(()));
    assert_eq!(
        prepare_catalog_launch(&launch, &space.bridge().executable),
        Err(CatalogLaunchError::PrivateStateUnavailable)
    );
    // A chosen model is passed as the separated recipe arguments.
    request.model = Some("provider/model-1");
    let modelled = request.resolve().unwrap();
    assert_eq!(
        texts(&modelled.arguments[6..]),
        ["--model", "provider/model-1"]
    );
    assert_eq!(
        session(&modelled).model.as_deref(),
        Some("provider/model-1")
    );
    assert_eq!(request.policy().authorize_channel(&modelled), Ok(()));
    request.model = Some("-x");
    assert_eq!(
        request.resolve().err(),
        Some(CatalogLaunchError::ModelInvalid)
    );
    request.model = None;
    // An explicit agent directory wins; an unusable one is not guessed around.
    let agent_dir = space.root.join("pi-agent");
    request
        .environment
        .variables
        .insert("PI_CODING_AGENT_DIR".into(), agent_dir.clone());
    assert_eq!(
        session(&request.resolve().unwrap()).mcp_config_paths[0],
        agent_dir.join("mcp.json")
    );
    for unusable in ["relative/agent", "~/agent"] {
        request
            .environment
            .variables
            .insert("PI_CODING_AGENT_DIR".into(), unusable.into());
        assert_eq!(
            request.resolve().err(),
            Some(CatalogLaunchError::BridgeConfigUnavailable),
            "{unusable}"
        );
    }
    request
        .environment
        .variables
        .insert("PI_CODING_AGENT_DIR".into(), PathBuf::new());
    assert!(request.resolve().is_ok());
    request.environment.variables.clear();
    request.environment.home = None;
    assert_eq!(
        request.resolve().err(),
        Some(CatalogLaunchError::BridgeConfigUnavailable)
    );
    request.environment = space.environment();
    // The bridge, the extension location and the Lab session are checked.
    request.bridge.token.clear();
    assert_eq!(
        request.resolve().err(),
        Some(CatalogLaunchError::LabToolsUnavailable)
    );
    request.bridge = space.bridge();
    for file in [
        space.root.join("outside.ts"),
        space.private.join("nested").join("x.ts"),
        space.private.join("not-typescript.js"),
        space.private.join(".ts"),
        space.private.join("bad name.ts"),
    ] {
        request.pi = Some(PiCatalogSession {
            extension_file: file.clone(),
            ..space.session("unused.ts")
        });
        assert_eq!(
            request.resolve().err(),
            Some(CatalogLaunchError::InvalidLaunch),
            "{file:?}"
        );
    }
    request.pi = None;
    assert_eq!(
        request.resolve().err(),
        Some(CatalogLaunchError::InvalidLaunch)
    );
    request.pi = Some(PiCatalogSession {
        native_session: NativeSessionId::new("Not-A-UUID").unwrap(),
        ..space.session("pi-extension-1.ts")
    });
    assert_eq!(
        request.resolve().err(),
        Some(CatalogLaunchError::InvalidLaunch)
    );
    // An ACP launch needs no private file.
    let mut acp = launch.clone();
    acp.runtime = ChannelRuntime::Acp(AcpLaunch::new("opencode"));
    assert_eq!(
        prepare_catalog_launch(&acp, &space.bridge().executable),
        Ok(None)
    );
}

#[test]
fn pi_handshake_budget_is_per_entry_and_does_not_reauthorize_the_same_command() {
    let space = Space::new();
    let mut entry = pi_entry();
    let authorization = space.authorization(&entry);
    for seconds in [None, Some(5), Some(30), Some(120), Some(300)] {
        entry.control.as_mut().unwrap().handshake_timeout_secs = seconds;
        assert!(authorization.matches(&entry));
        assert_eq!(space.authorization(&entry), authorization);
        let request = Request::new(&space, &entry, &authorization);
        let launch = request.resolve().unwrap();
        assert_eq!(
            session(&launch).handshake_timeout,
            Duration::from_secs(seconds.unwrap_or(30))
        );
        assert_eq!(
            texts(&launch.arguments)[..4],
            ["--mode", "rpc", "--session-id", UUID]
        );
    }
}

#[test]
fn a_pi_resume_needs_the_registered_record_and_never_starts_fresh_instead() {
    let space = Space::new();
    let entry = pi_entry();
    let authorization = space.authorization(&entry);
    let mut request = Request::new(&space, &entry, &authorization);
    request.resume = Some(UUID);
    assert_eq!(
        request.resolve().err(),
        Some(CatalogLaunchError::ResumeRecordUnavailable)
    );
    let record = space.root.join("sessions").join(format!("x_{UUID}.jsonl"));
    request.pi = Some(PiCatalogSession {
        resume_record: Some(record.clone()),
        ..space.session("pi-extension-2.ts")
    });
    assert_eq!(
        request.resolve().err(),
        Some(CatalogLaunchError::ResumeRecordMissing)
    );
    fs::create_dir_all(record.parent().unwrap()).unwrap();
    fs::write(&record, b"{}\n").unwrap();
    let launch = request.resolve().unwrap();
    assert_eq!(
        launch.resume_native.as_ref().map(NativeSessionId::as_str),
        Some(UUID)
    );
    assert_eq!(session(&launch).resume_record.as_ref(), Some(&record));
    assert_eq!(texts(&launch.arguments)[3], UUID);
    prepare_catalog_launch(&launch, &space.bridge().executable).unwrap();
    assert_eq!(request.policy().authorize_channel(&launch), Ok(()));
    // A record without a resume, or for another UUID, is not a resume.
    request.resume = None;
    assert_eq!(
        request.resolve().err(),
        Some(CatalogLaunchError::InvalidLaunch)
    );
    request.resume = Some("20000000-0000-4000-8000-000000000000");
    assert_eq!(
        request.resolve().err(),
        Some(CatalogLaunchError::InvalidLaunch)
    );
    // A recipe without exact restoration refuses before any record check.
    let mut fresh_only = pi_entry();
    fresh_only.control.as_mut().unwrap().resume = ResumeStrategy::None;
    let fresh_authorization = space.authorization(&fresh_only);
    let mut request = Request::new(&space, &fresh_only, &fresh_authorization);
    request.resume = Some(UUID);
    assert_eq!(
        request.resolve().err(),
        Some(CatalogLaunchError::ResumeUnsupported)
    );
}

#[test]
fn the_pi_policy_admits_only_the_recorded_recipe_extension_and_environment() {
    let space = Space::new();
    let entry = pi_entry();
    let authorization = space.authorization(&entry);
    let mut request = Request::new(&space, &entry, &authorization);
    request.model = Some("m1");
    let launch = request.resolve().unwrap();
    prepare_catalog_launch(&launch, &space.bridge().executable).unwrap();
    let policy = request.policy();
    assert_eq!(policy.authorize_channel(&launch), Ok(()));
    type Change = fn(&mut ChannelLaunch, &Space);
    let changes: [Change; 12] = [
        |launch, space| launch.executable = space.bin.join("other.exe"),
        |launch, _| launch.arguments.push("--extra".into()),
        |launch, _| launch.arguments[3] = "20000000-0000-4000-8000-000000000000".into(),
        |launch, _| launch.arguments[4] = "--extension".into(),
        |launch, _| launch.arguments.truncate(6),
        |launch, _| *launch.arguments.last_mut().unwrap() = "m2".into(),
        |launch, _| {
            launch.environment.pop();
        },
        |launch, _| launch.environment.push(("X".into(), "1".into())),
        |launch, _| launch.environment[1].1 = OsString::new(),
        |launch, space| launch.cwd = space.root.clone(),
        |launch, _| launch.lab_session = SessionId::new("other-session").unwrap(),
        |launch, _| {
            launch
                .codex_thread_options
                .insert("model".into(), "x".into());
        },
    ];
    for (index, change) in changes.iter().enumerate() {
        let mut changed = launch.clone();
        change(&mut changed, &space);
        assert_eq!(
            policy.authorize_channel(&changed),
            Err(ChannelLaunchDenied),
            "change {index}"
        );
    }
    let session_changes: [fn(&mut PiRpcLaunch); 4] = [
        |session| session.summary_only = true,
        |session| session.mcp_config_paths.clear(),
        |session| session.model = Some("m2".into()),
        |session| session.model = None,
    ];
    for (index, change) in session_changes.into_iter().enumerate() {
        let mut changed = launch.clone();
        if let ChannelRuntime::PiRpc(session) = &mut changed.runtime {
            change(session);
        }
        assert_eq!(
            policy.authorize_channel(&changed),
            Err(ChannelLaunchDenied),
            "session change {index}"
        );
    }
    // The extension must be this bridge's registration inside the private root.
    let mut moved = launch.clone();
    let outside = space.root.join("outside.ts");
    fs::copy(&session(&launch).extension_file, &outside).unwrap();
    if let ChannelRuntime::PiRpc(session) = &mut moved.runtime {
        session.extension_file = outside.clone();
    }
    let position = moved.arguments.len() - 3;
    moved.arguments[position] = outside.clone().into_os_string();
    assert_eq!(policy.authorize_channel(&moved), Err(ChannelLaunchDenied));
    let other_bridge = CatalogLaunchPolicy::new(
        authorization.clone(),
        space.work.clone(),
        space.private.clone(),
        "lab-session".into(),
        space.root.join("other-bridge"),
    );
    assert_eq!(
        other_bridge.authorize_channel(&launch),
        Err(ChannelLaunchDenied)
    );
    fs::write(
        &session(&launch).extension_file,
        b"export default () => {}\n",
    )
    .unwrap();
    assert_eq!(policy.authorize_channel(&launch), Err(ChannelLaunchDenied));
    // An ACP authorization never admits a Pi launch, nor the reverse.
    let acp_entry = builtin_catalog().unwrap().get("opencode").unwrap().clone();
    let program = space.bin.join(format!(
        "opencode{}",
        if cfg!(windows) { ".exe" } else { "" }
    ));
    fs::write(&program, b"").unwrap();
    let acp_authorization = CatalogLaunchAuthorization::new(
        &acp_entry,
        &DiscoveredExecutable {
            discovered_path: program.clone(),
            executable: fs::canonicalize(&program).unwrap(),
            node_executable: None,
            package_name: None,
            package_version: None,
        },
    )
    .unwrap();
    let acp_policy = CatalogLaunchPolicy::new(
        acp_authorization,
        space.work.clone(),
        space.private.clone(),
        "lab-session".into(),
        space.bridge().executable,
    );
    assert_eq!(
        acp_policy.authorize_channel(&launch),
        Err(ChannelLaunchDenied)
    );
}

#[test]
fn pi_session_records_are_private_exact_and_never_replaced() {
    let space = Space::new();
    let lab = SessionId::new("lab-session").unwrap();
    let native = NativeSessionId::new(UUID).unwrap();
    let record = space.root.join("home").join("sessions").join("a.jsonl");
    assert_eq!(
        load_pi_session_record(&space.private, &lab, &native),
        Err(CatalogLaunchError::ResumeRecordUnavailable)
    );
    save_pi_session_record(&space.private, &lab, &native, &record).unwrap();
    let stored = space
        .private
        .join("pi-sessions")
        .join(format!("{UUID}.json"));
    assert!(stored.is_file());
    assert_eq!(
        load_pi_session_record(&space.private, &lab, &native),
        Ok(record.clone())
    );
    // The same facts again are a no-op; different facts are refused.
    save_pi_session_record(&space.private, &lab, &native, &record).unwrap();
    assert_eq!(
        save_pi_session_record(&space.private, &lab, &native, &space.root.join("b.jsonl")),
        Err(CatalogLaunchError::PrivateStateUnavailable)
    );
    // Only this Lab session's registration of this UUID is read back.
    assert_eq!(
        load_pi_session_record(&space.private, &SessionId::new("other").unwrap(), &native),
        Err(CatalogLaunchError::ResumeRecordUnavailable)
    );
    let other = NativeSessionId::new("20000000-0000-4000-8000-000000000000").unwrap();
    assert_eq!(
        load_pi_session_record(&space.private, &lab, &other),
        Err(CatalogLaunchError::ResumeRecordUnavailable)
    );
    // Unsafe identities and paths never become files.
    let unsafe_id = NativeSessionId::new("../escape").unwrap();
    assert_eq!(
        save_pi_session_record(&space.private, &lab, &unsafe_id, &record),
        Err(CatalogLaunchError::InvalidLaunch)
    );
    assert_eq!(
        save_pi_session_record(Path::new("relative"), &lab, &native, &record),
        Err(CatalogLaunchError::InvalidLaunch)
    );
    assert_eq!(
        save_pi_session_record(&space.private, &lab, &other, Path::new("relative.jsonl")),
        Err(CatalogLaunchError::ResumeRecordUnavailable)
    );
    assert_eq!(
        save_pi_session_record(
            &space.private,
            &lab,
            &other,
            &space.root.join("..").join("x")
        ),
        Err(CatalogLaunchError::ResumeRecordUnavailable)
    );
    // A corrupt, oversized or directory registration is unavailable.
    fs::write(&stored, b"{ not json").unwrap();
    assert_eq!(
        load_pi_session_record(&space.private, &lab, &native),
        Err(CatalogLaunchError::ResumeRecordUnavailable)
    );
    fs::write(&stored, vec![b' '; 70 * 1024]).unwrap();
    assert_eq!(
        load_pi_session_record(&space.private, &lab, &native),
        Err(CatalogLaunchError::ResumeRecordUnavailable)
    );
    fs::remove_file(&stored).unwrap();
    fs::create_dir(&stored).unwrap();
    assert_eq!(
        load_pi_session_record(&space.private, &lab, &native),
        Err(CatalogLaunchError::ResumeRecordUnavailable)
    );
    assert_eq!(
        save_pi_session_record(&space.private, &lab, &native, &record),
        Err(CatalogLaunchError::PrivateStateUnavailable)
    );
    // A file where the registration directory belongs is not followed.
    let blocked = space.root.join("blocked");
    fs::create_dir_all(&blocked).unwrap();
    fs::write(blocked.join("pi-sessions"), b"").unwrap();
    assert_eq!(
        save_pi_session_record(&blocked, &lab, &native, &record),
        Err(CatalogLaunchError::PrivateStateUnavailable)
    );
    let debug = format!("{:?}", space.session("x.ts"));
    assert!(!debug.contains(UUID) && !debug.contains("x.ts"));
}

#[test]
fn pi_empty_v2_sessions_can_restart_but_a_prompt_attempt_or_v1_requires_the_record() {
    let space = Space::new();
    let entry = pi_entry();
    let authorization = space.authorization(&entry);
    let mut request = Request::new(&space, &entry, &authorization);
    let lab = SessionId::new("lab-session").unwrap();
    let native = NativeSessionId::new(UUID).unwrap();
    let record = space.root.join("native.jsonl");
    save_empty_pi_session_record(&space.private, &lab, &native, &record).unwrap();
    let registration = space
        .private
        .join("pi-sessions")
        .join(format!("{UUID}.json"));
    let read =
        || serde_json::from_slice::<serde_json::Value>(&fs::read(&registration).unwrap()).unwrap();
    assert_eq!(read()["format"], 2);
    assert_eq!(read()["prompt_attempted"], false);
    request.resume = Some(UUID);
    request.pi.as_mut().unwrap().resume_record = Some(record.clone());
    let empty = request.resolve().unwrap();
    assert!(empty.resume_native.is_none());
    assert!(session(&empty).resume_record.is_none());
    assert_eq!(session(&empty).native_session, native);
    assert_eq!(texts(&empty.arguments)[3], UUID);
    mark_pi_session_prompt(&space.private, &lab, &native, &record).unwrap();
    assert_eq!(read()["prompt_attempted"], true);
    // Readiness retries never reset the monotonic prompt marker.
    save_empty_pi_session_record(&space.private, &lab, &native, &record).unwrap();
    assert_eq!(read()["prompt_attempted"], true);
    assert_eq!(
        request.resolve().err(),
        Some(CatalogLaunchError::ResumeRecordMissing)
    );
    fs::write(&record, "{}\n").unwrap();
    let exact = request.resolve().unwrap();
    assert_eq!(exact.resume_native, Some(native.clone()));
    assert_eq!(session(&exact).resume_record.as_ref(), Some(&record));
    for flag in [None, Some(false)] {
        let mut old = read();
        old["format"] = serde_json::json!(1);
        if let Some(flag) = flag {
            old["prompt_attempted"] = serde_json::json!(flag);
        } else {
            old.as_object_mut().unwrap().remove("prompt_attempted");
        }
        fs::write(&registration, serde_json::to_vec(&old).unwrap()).unwrap();
        assert_eq!(
            load_pi_session_record(&space.private, &lab, &native).unwrap(),
            record
        );
        assert!(request.resolve().unwrap().resume_native.is_some());
        fs::remove_file(&record).unwrap();
        assert_eq!(
            request.resolve().err(),
            Some(CatalogLaunchError::ResumeRecordMissing)
        );
        mark_pi_session_prompt(&space.private, &lab, &native, &record).unwrap();
        assert_eq!(read()["format"], 2);
        assert_eq!(read()["prompt_attempted"], true);
        fs::write(&record, "{}\n").unwrap();
    }
    fs::remove_file(&record).unwrap();
    fs::create_dir(&record).unwrap();
    assert_eq!(
        request.resolve().err(),
        Some(CatalogLaunchError::ResumeRecordUnavailable)
    );
    assert!(
        fs::read_dir(registration.parent().unwrap())
            .unwrap()
            .all(|entry| !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp"))
    );
}

#[test]
fn established_pi_record_saves_are_conservative_and_only_the_gated_api_proves_empty() {
    let space = Space::new();
    let entry = pi_entry();
    let authorization = space.authorization(&entry);
    let lab = SessionId::new("lab-session").unwrap();
    let native = NativeSessionId::new(UUID).unwrap();
    let record = space.root.join("missing.jsonl");
    let registration = space
        .private
        .join("pi-sessions")
        .join(format!("{UUID}.json"));
    let read =
        || serde_json::from_slice::<serde_json::Value>(&fs::read(&registration).unwrap()).unwrap();
    let mut request = Request::new(&space, &entry, &authorization);
    request.resume = Some(UUID);
    request.pi.as_mut().unwrap().resume_record = Some(record.clone());

    // Existing callers never promised to mark before sending a prompt.
    save_pi_session_record(&space.private, &lab, &native, &record).unwrap();
    assert_eq!(read()["format"], 2);
    assert_eq!(read()["prompt_attempted"], true);
    assert_eq!(
        request.resolve().err(),
        Some(CatalogLaunchError::ResumeRecordMissing)
    );
    save_empty_pi_session_record(&space.private, &lab, &native, &record).unwrap();
    assert_eq!(
        read()["prompt_attempted"],
        true,
        "an empty initializer cannot weaken earlier evidence"
    );

    fs::remove_file(&registration).unwrap();
    save_empty_pi_session_record(&space.private, &lab, &native, &record).unwrap();
    assert_eq!(read()["prompt_attempted"], false);
    assert!(request.resolve().unwrap().resume_native.is_none());
    // Handing the session to an ordinary public caller withdraws the proof.
    save_pi_session_record(&space.private, &lab, &native, &record).unwrap();
    assert_eq!(read()["prompt_attempted"], true);
    assert_eq!(
        request.resolve().err(),
        Some(CatalogLaunchError::ResumeRecordMissing)
    );
    let old = serde_json::json!({"format":1,"lab_session":"lab-session","native_session":UUID,"record":record});
    fs::write(&registration, serde_json::to_vec(&old).unwrap()).unwrap();
    save_empty_pi_session_record(&space.private, &lab, &native, &record).unwrap();
    assert_eq!(read(), old, "v1 must stay unknown rather than become false");
    assert_eq!(
        request.resolve().err(),
        Some(CatalogLaunchError::ResumeRecordMissing)
    );
    save_pi_session_record(&space.private, &lab, &native, &record).unwrap();
    assert_eq!(read()["format"], 2);
    assert_eq!(read()["prompt_attempted"], true);
}

#[test]
fn pi_record_rebinding_requires_an_empty_session_and_preserves_both_identities() {
    let space = Space::new();
    let lab = SessionId::new("lab-session").unwrap();
    let native = NativeSessionId::new(UUID).unwrap();
    let old = space.root.join("old.jsonl");
    let new = space.root.join("new.jsonl");
    save_empty_pi_session_record(&space.private, &lab, &native, &old).unwrap();
    rebind_empty_pi_session_record(&space.private, &lab, &native, &old, &new).unwrap();
    assert_eq!(
        load_pi_session_record(&space.private, &lab, &native).unwrap(),
        new
    );
    assert_eq!(
        mark_pi_session_prompt(&space.private, &lab, &native, &old),
        Err(CatalogLaunchError::PrivateStateUnavailable)
    );
    assert_eq!(
        mark_pi_session_prompt(
            &space.private,
            &SessionId::new("other").unwrap(),
            &native,
            &new
        ),
        Err(CatalogLaunchError::PrivateStateUnavailable)
    );
    fs::write(&new, "{}\n").unwrap();
    assert_eq!(
        rebind_empty_pi_session_record(&space.private, &lab, &native, &new, &old),
        Err(CatalogLaunchError::PrivateStateUnavailable)
    );
    fs::remove_file(&new).unwrap();
    mark_pi_session_prompt(&space.private, &lab, &native, &new).unwrap();
    assert_eq!(
        rebind_empty_pi_session_record(&space.private, &lab, &native, &new, &old),
        Err(CatalogLaunchError::PrivateStateUnavailable)
    );
    let registration = space
        .private
        .join("pi-sessions")
        .join(format!("{UUID}.json"));
    fs::write(&registration, b"{ unreadable registration").unwrap();
    assert_eq!(
        mark_pi_session_prompt(&space.private, &lab, &native, &new),
        Err(CatalogLaunchError::PrivateStateUnavailable)
    );
    assert_eq!(
        CatalogLaunchError::BridgeNameConflict.code(),
        "catalog_bridge_name_conflict"
    );
    assert_eq!(
        CatalogLaunchError::BridgeNameConflict.reason(),
        "Agent 的 MCP 配置里已有名为 prismlab 的服务（即使已停用），会与 Lab 工具桥冲突；请在 Agent 配置中改名或移除后重试。"
    );
}
