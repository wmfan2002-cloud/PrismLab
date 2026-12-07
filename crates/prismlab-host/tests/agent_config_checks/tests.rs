use super::super::{
    AclBackend, AgentConfigPaths, ChannelInput, ModelOrigin, NativeActionKind, NativeConfigAction,
    NativePreviewRequest, SecretUpdate,
};
use super::ConfigRuntime as NativeRuntime;
use super::*;
use serde_json::json;
use std::{
    fs,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
const KEY: &str = "synthetic-state-check-key";

static COMPLETION_OBSERVERS: Mutex<BTreeMap<PathBuf, std::sync::mpsc::SyncSender<()>>> =
    Mutex::new(BTreeMap::new());

// Observe an actual failed OS lock attempt, keyed by this test's private root.
// Tests release their held mutex only after this event, not after a guessed
// sleep. Separate test roots cannot signal or delay each other's operation.
pub(super) fn observe_completion_busy(root: &Path) {
    if let Some(sender) = COMPLETION_OBSERVERS.lock().unwrap().get(root) {
        let _ = sender.try_send(());
    }
}

struct CompletionObserver {
    root: PathBuf,
    receiver: std::sync::mpsc::Receiver<()>,
}

impl CompletionObserver {
    fn new(root: &Path) -> Self {
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        COMPLETION_OBSERVERS
            .lock()
            .unwrap()
            .insert(root.into(), sender);
        Self {
            root: root.into(),
            receiver,
        }
    }

    fn wait(&self) {
        self.receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    }
}

impl Drop for CompletionObserver {
    fn drop(&mut self) {
        COMPLETION_OBSERVERS.lock().unwrap().remove(&self.root);
    }
}

struct FakeAcl;
impl AclBackend for FakeAcl {
    fn secure_private_directory(&self, _: &Path) -> Result<(), AgentConfigError> {
        Ok(())
    }
    fn copy_acl(&self, _: &Path, _: &Path) -> Result<(), AgentConfigError> {
        Ok(())
    }
}

struct Fixture {
    root: PathBuf,
    config: Arc<AgentConfigService>,
    checks: AgentCheckService,
}

impl Fixture {
    fn new() -> Self {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "prismlab-checks-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let config = Arc::new(
            AgentConfigService::open_with_acl(
                AgentConfigPaths {
                    private_root: root.join("private"),
                    claude_settings: root.join("claude/settings.json"),
                    codex_config: root.join("codex/config.toml"),
                    forbidden_roots: vec![root.join("project")],
                },
                Arc::new(FakeAcl),
            )
            .unwrap(),
        );
        config.put_channel("save", "alpha", 0, input()).unwrap();
        let checks = AgentCheckService::open(config.clone()).unwrap();
        Self {
            root,
            config,
            checks,
        }
    }

    fn request(&self, kind: CheckKind) -> CheckRequest {
        CheckRequest {
            channel_id: "alpha".into(),
            channel_version: 1,
            kind,
            runtime: None,
            source: None,
            model: None,
        }
    }

    fn authorized(&self, command: &str, kind: CheckKind) -> CheckStart {
        let request = self.request(kind);
        let preview = self.checks.preview(request.clone()).unwrap();
        self.checks
            .begin_check(
                command,
                1,
                request,
                CheckConfirmation {
                    preview_id: Some(preview.preview_id),
                    confirm_network: true,
                    confirm_possible_charge: true,
                },
            )
            .unwrap()
    }

    fn local(&self, command: &str) -> CheckStart {
        self.checks
            .begin_check(
                command,
                1,
                self.request(CheckKind::LocalConditions),
                CheckConfirmation::default(),
            )
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn input() -> ChannelInput {
    ChannelInput {
        name: "Synthetic".into(),
        preset_id: None,
        provider_label: "Local fake".into(),
        protocol: ApiProtocol::AnthropicMessages,
        base_url: "http://127.0.0.1:9".into(),
        auth: ApiAuthentication::XApiKey,
        key: SecretUpdate::Set { value: KEY.into() },
        headers: Default::default(),
        http_proxy: None,
        models: vec![],
        default_model: Some("m".into()),
        allow_loopback_http: true,
    }
}

#[test]
fn preview_has_exact_non_sensitive_target_and_separate_cost_flags() {
    let f = Fixture::new();
    for (kind, network, charge, path) in [
        (CheckKind::LocalConditions, false, false, "/v1/"),
        (CheckKind::Models, true, false, "/v1/models"),
        (CheckKind::MinimalRequest, true, true, "/v1/messages"),
    ] {
        let preview = f.checks.preview(f.request(kind)).unwrap();
        assert_eq!(
            (preview.requires_network, preview.possible_charge),
            (network, charge)
        );
        assert_eq!(preview.target_path, path);
        assert_eq!(preview.target_origin, "http://127.0.0.1:9");
        assert_eq!(
            preview.request.model.as_deref(),
            (kind == CheckKind::MinimalRequest).then_some("m")
        );
        assert!(!format!("{preview:?}").contains(KEY));
        assert!(!serde_json::to_string(&preview).unwrap().contains(KEY));
    }
    assert!(!format!("{:?}", f.checks).contains(KEY));
}

#[test]
fn network_and_charge_confirmations_are_independent_and_preview_is_single_use() {
    let f = Fixture::new();
    let request = f.request(CheckKind::MinimalRequest);
    assert_eq!(
        f.checks
            .begin_check("run", 1, request.clone(), CheckConfirmation::default())
            .unwrap_err(),
        AgentConfigError::ConfirmationRequired
    );
    let preview = f.checks.preview(request.clone()).unwrap();
    let mut consent = CheckConfirmation {
        preview_id: Some(preview.preview_id.clone()),
        confirm_network: false,
        confirm_possible_charge: true,
    };
    assert_eq!(
        f.checks
            .begin_check("run", 1, request.clone(), consent.clone())
            .unwrap_err(),
        AgentConfigError::ConfirmationRequired
    );
    consent.confirm_network = true;
    consent.confirm_possible_charge = false;
    assert_eq!(
        f.checks
            .begin_check("run", 1, request.clone(), consent.clone())
            .unwrap_err(),
        AgentConfigError::ConfirmationRequired
    );
    consent.confirm_possible_charge = true;
    let start = f
        .checks
        .begin_check("run", 1, request.clone(), consent.clone())
        .unwrap();
    assert_eq!(
        f.checks
            .begin_check("second", 1, request, consent)
            .unwrap_err(),
        AgentConfigError::PreviewExpired
    );
    assert!(!format!("{:?}", start.execution).contains(KEY));
    drop(start);
}

#[test]
fn only_minimal_requests_select_and_bind_a_model() {
    let f = Fixture::new();
    for kind in [
        CheckKind::LocalConditions,
        CheckKind::Models,
        CheckKind::MinimalRequest,
    ] {
        for (suffix, model) in [("default", None), ("explicit", Some("chosen-model"))] {
            let command = format!("{kind:?}-{suffix}");
            let request = CheckRequest {
                model: model.map(str::to_owned),
                ..f.request(kind)
            };
            let expected = (kind == CheckKind::MinimalRequest).then_some(model.unwrap_or("m"));
            let preview = f.checks.preview(request.clone()).unwrap();
            assert_eq!(preview.request.model.as_deref(), expected);
            let start = f
                .checks
                .begin_check(
                    &command,
                    1,
                    request.clone(),
                    CheckConfirmation {
                        preview_id: Some(preview.preview_id),
                        confirm_network: true,
                        confirm_possible_charge: true,
                    },
                )
                .unwrap();
            assert_eq!(start.view.request.model.as_deref(), expected);
            assert_eq!(start.view.model.as_deref(), expected);
            let mut changed = request;
            changed.model = Some("another-model".into());
            let replay = f
                .checks
                .begin_check(&command, 1, changed, CheckConfirmation::default());
            if kind == CheckKind::MinimalRequest {
                assert_eq!(replay.unwrap_err(), AgentConfigError::CommandConflict);
            } else {
                let replay = replay.unwrap();
                assert_eq!(replay.view, start.view);
                assert!(replay.execution.is_none());
                let json = serde_json::to_value(&replay.view).unwrap();
                assert_eq!(json["request"]["model"], Value::Null);
                assert_eq!(json["model"], Value::Null);
            }
            drop(start);
            let saved = f.checks.by_command(&command).unwrap();
            assert_eq!(saved.request.model.as_deref(), expected);
            assert_eq!(saved.model.as_deref(), expected);
        }
    }
}

#[test]
fn historical_non_inference_results_hide_unused_models_without_reexecuting() {
    for kind in [CheckKind::LocalConditions, CheckKind::Models] {
        let f = Fixture::new();
        let start = f.authorized("historical", kind);
        let mut execution = start.execution.unwrap();
        let root = f.config.check_root();
        let mut journal = Journal::load(root).unwrap();
        let Operation::Check(view) = journal.operations.get_mut("historical").unwrap() else {
            panic!()
        };
        view.request.model = Some("old-default".into());
        view.model = Some("old-default".into());
        view.state = CheckState::Succeeded;
        persist_result(root, &view.check_id, view).unwrap();
        journal.save(root).unwrap();
        execution.ticket.complete();
        drop(execution);

        let reopened = AgentCheckService::open(f.config.clone()).unwrap();
        let result = reopened.by_command("historical").unwrap();
        assert_eq!(result.request.model, None);
        assert_eq!(result.model, None);
        assert_eq!(reopened.get(&result.check_id).unwrap(), result);
        assert!(matches!(f.config.operation("historical").unwrap(),
            AgentConfigOperation::Check(view) if view == result));
        for model in [None, Some("old-default"), Some("irrelevant-model")] {
            let replay = reopened
                .begin_check(
                    "historical",
                    1,
                    CheckRequest {
                        model: model.map(str::to_owned),
                        ..f.request(kind)
                    },
                    CheckConfirmation::default(),
                )
                .unwrap();
            assert_eq!(replay.view, result);
            assert!(replay.execution.is_none());
        }
    }
}

#[test]
fn previews_expire_bind_all_choices_and_recheck_channel_cas() {
    let mut f = Fixture::new();
    f.checks.preview_lifetime = Duration::ZERO;
    let preview = f.checks.preview(f.request(CheckKind::Models)).unwrap();
    let confirm = CheckConfirmation {
        preview_id: Some(preview.preview_id),
        confirm_network: true,
        confirm_possible_charge: false,
    };
    assert_eq!(
        f.checks
            .begin_check("expired", 1, f.request(CheckKind::Models), confirm)
            .unwrap_err(),
        AgentConfigError::PreviewExpired
    );
    f.checks.preview_lifetime = Duration::from_secs(120);
    let preview = f.checks.preview(f.request(CheckKind::Models)).unwrap();
    let mut changed = f.request(CheckKind::Models);
    changed.runtime = Some(NativeRuntime::Claude);
    let confirm = CheckConfirmation {
        preview_id: Some(preview.preview_id),
        confirm_network: true,
        confirm_possible_charge: false,
    };
    assert_eq!(
        f.checks
            .begin_check("changed", 1, changed, confirm.clone())
            .unwrap_err(),
        AgentConfigError::PreviewStale
    );
    assert_eq!(
        f.checks
            .begin_check("bad-cas", 2, f.request(CheckKind::Models), confirm.clone())
            .unwrap_err(),
        AgentConfigError::VersionConflict
    );
    let mut updated = input();
    updated.name = "Updated channel".into();
    f.config.put_channel("update", "alpha", 1, updated).unwrap();
    assert_eq!(
        f.checks
            .begin_check("changed-channel", 1, f.request(CheckKind::Models), confirm)
            .unwrap_err(),
        AgentConfigError::VersionConflict
    );
}

#[test]
fn request_validation_prevents_bad_ids_models_and_secret_reflection() {
    let f = Fixture::new();
    for request in [
        CheckRequest {
            channel_id: "../bad".into(),
            ..f.request(CheckKind::Models)
        },
        CheckRequest {
            channel_version: 0,
            ..f.request(CheckKind::Models)
        },
        CheckRequest {
            model: Some(" ".into()),
            ..f.request(CheckKind::Models)
        },
        CheckRequest {
            model: Some(KEY.into()),
            ..f.request(CheckKind::Models)
        },
    ] {
        assert!(f.checks.preview(request).is_err());
    }
    assert!(f.checks.get("../outside").is_err());
    assert!(f.checks.by_command("bad/id").is_err());
    assert!(f.checks.scan_by_command("bad/id").is_err());
    assert!(f.checks.begin_scan("bad/id", false).is_err());
    assert!(f.config.operation("bad/id").is_err());
    let mut input = input();
    input.default_model = None;
    f.config.put_channel("no-model", "alpha", 1, input).unwrap();
    let request = CheckRequest {
        channel_version: 2,
        ..f.request(CheckKind::MinimalRequest)
    };
    assert!(f.checks.preview(request).is_err());
}

#[test]
fn local_check_does_not_claim_agent_or_authentication_success() {
    let f = Fixture::new();
    let start = f.local("local");
    let id = start.view.check_id.clone();
    let result = f.checks.execute(start.execution.unwrap()).unwrap();
    assert_eq!(result.request.model, None);
    assert_eq!(result.model, None);
    assert_eq!(result.state, CheckState::Failed);
    assert_eq!(result.code, Some(CheckFailure::ConditionsUnknown));
    assert!(
        result
            .local_conditions
            .iter()
            .any(|condition| condition.code == "channel_fields"
                && condition.status == LocalConditionStatus::Passed)
    );
    assert!(
        result
            .local_conditions
            .iter()
            .any(|condition| condition.code == "authentication_validity"
                && condition.status == LocalConditionStatus::Unknown)
    );
    assert_eq!(f.checks.get(&id).unwrap(), result);
    assert_eq!(f.checks.by_command("local").unwrap(), result);
    assert!(
        matches!(f.config.operation("local").unwrap(), AgentConfigOperation::Check(view) if view == result)
    );
    assert!(!serde_json::to_string(&result).unwrap().contains(KEY));
}

#[test]
fn local_native_validation_checks_protocol_format_and_drift_without_writing() {
    let f = Fixture::new();
    let mut request = f.request(CheckKind::LocalConditions);
    request.runtime = Some(NativeRuntime::Claude);
    request.source = Some(CheckSource::DirectLocal);
    let run = f
        .checks
        .begin_check("native", 1, request.clone(), CheckConfirmation::default())
        .unwrap();
    let view = f.checks.execute(run.execution.unwrap()).unwrap();
    assert!(view.local_conditions.iter().any(|condition| condition.code
        == "native_configuration_and_drift"
        && condition.status == LocalConditionStatus::Passed));
    assert!(!f.root.join("claude/settings.json").exists());
    fs::create_dir(f.root.join("claude")).unwrap();
    fs::write(f.root.join("claude/settings.json"), b"broken-json").unwrap();
    let run = f
        .checks
        .begin_check("broken", 1, request.clone(), CheckConfirmation::default())
        .unwrap();
    assert_eq!(
        f.checks.execute(run.execution.unwrap()).unwrap().code,
        Some(CheckFailure::NativeConfigurationInvalid)
    );
    request.runtime = Some(NativeRuntime::Codex);
    let run = f
        .checks
        .begin_check("protocol", 1, request.clone(), CheckConfirmation::default())
        .unwrap();
    assert_eq!(
        f.checks.execute(run.execution.unwrap()).unwrap().code,
        Some(CheckFailure::UnsupportedProtocol)
    );
    request.runtime = Some(NativeRuntime::Claude);
    request.source = Some(CheckSource::PrivateLogin);
    let run = f
        .checks
        .begin_check("other-source", 1, request, CheckConfirmation::default())
        .unwrap();
    assert!(
        f.checks
            .execute(run.execution.unwrap())
            .unwrap()
            .local_conditions
            .iter()
            .any(
                |condition| condition.code == "selected_source_configuration"
                    && condition.status == LocalConditionStatus::Unknown
            )
    );
}

#[test]
fn replay_has_no_ticket_and_changed_requests_or_operation_types_conflict() {
    let f = Fixture::new();
    let start = f.authorized("network", CheckKind::Models);
    let replay = f
        .checks
        .begin_check(
            "network",
            99,
            f.request(CheckKind::Models),
            CheckConfirmation::default(),
        )
        .unwrap();
    assert_eq!(start.view, replay.view);
    assert!(replay.execution.is_none());
    let changed = CheckRequest {
        kind: CheckKind::MinimalRequest,
        ..f.request(CheckKind::Models)
    };
    assert_eq!(
        f.checks
            .begin_check("network", 1, changed, CheckConfirmation::default())
            .unwrap_err(),
        AgentConfigError::CommandConflict
    );
    assert_eq!(
        f.checks.begin_scan("network", false).unwrap_err(),
        AgentConfigError::CommandConflict
    );
    drop(start);
    let replay = f
        .checks
        .begin_check(
            "network",
            1,
            f.request(CheckKind::Models),
            CheckConfirmation::default(),
        )
        .unwrap();
    assert_eq!(replay.view.state, CheckState::OutcomeUnknown);
    assert!(replay.execution.is_none());
}

#[test]
fn live_cross_service_lease_is_not_reclassified_as_a_crash() {
    let f = Fixture::new();
    let start = f.authorized("live", CheckKind::Models);
    let second = AgentCheckService::open(f.config.clone()).unwrap();
    assert_eq!(
        second.get(&start.view.check_id).unwrap().state,
        CheckState::Sending
    );
    assert_eq!(
        second.by_command("live").unwrap().state,
        CheckState::Sending
    );
    // Simulate process death: release OS lease without running Drop's journal
    // finalizer. Reopening must record uncertainty, not create a second send.
    let mut execution = start.execution.unwrap();
    execution.ticket.armed = false;
    drop(execution);
    let third = AgentCheckService::open(f.config.clone()).unwrap();
    assert_eq!(
        third.by_command("live").unwrap().state,
        CheckState::OutcomeUnknown
    );
    assert!(
        third
            .begin_check(
                "live",
                1,
                f.request(CheckKind::Models),
                CheckConfirmation::default()
            )
            .unwrap()
            .execution
            .is_none()
    );
}

#[test]
fn scans_are_durable_single_dispatch_and_share_namespace_with_checks_and_writes() {
    let f = Fixture::new();
    assert_eq!(f.checks.latest_scan().unwrap(), None);
    let scan = f.checks.begin_scan("scan", false).unwrap();
    assert_eq!(
        f.checks.begin_scan("scan", true).unwrap_err(),
        AgentConfigError::CommandConflict
    );
    assert!(
        f.checks
            .begin_scan("scan", false)
            .unwrap()
            .execution
            .is_none()
    );
    assert_eq!(
        f.config
            .put_channel("scan", "other", 0, input())
            .unwrap_err(),
        AgentConfigError::CommandConflict
    );
    assert_eq!(
        f.config.delete_channel("scan", "alpha", 1).unwrap_err(),
        AgentConfigError::CommandConflict
    );
    assert_eq!(
        f.config
            .release("scan", NativeRuntime::Claude, 0, true)
            .unwrap_err(),
        AgentConfigError::CommandConflict
    );
    assert_eq!(
        f.config
            .confirm("scan", "not-a-preview", 0, true)
            .unwrap_err(),
        AgentConfigError::CommandConflict
    );
    assert_eq!(
        f.checks
            .begin_check(
                "scan",
                1,
                f.request(CheckKind::LocalConditions),
                CheckConfirmation::default()
            )
            .unwrap_err(),
        AgentConfigError::CommandConflict
    );
    assert_eq!(
        f.checks.begin_scan("save", false).unwrap_err(),
        AgentConfigError::CommandConflict
    );
    assert_eq!(
        f.checks
            .begin_check(
                "save",
                1,
                f.request(CheckKind::LocalConditions),
                CheckConfirmation::default()
            )
            .unwrap_err(),
        AgentConfigError::CommandConflict
    );
    let done = f
        .checks
        .finish_scan(
            scan.execution.unwrap(),
            json!({"agents":[],"status":"complete"}),
        )
        .unwrap();
    assert_eq!(done.state, CheckState::Succeeded);
    assert_eq!(f.checks.latest_scan().unwrap(), Some(done.clone()));
    assert_eq!(f.checks.scan_by_command("scan").unwrap(), done);
    assert!(
        matches!(f.config.operation("scan").unwrap(), AgentConfigOperation::Scan(view) if view == done)
    );
    let reopened = AgentCheckService::open(f.config.clone()).unwrap();
    assert_eq!(reopened.latest_scan().unwrap(), Some(done));
    assert!(
        reopened
            .begin_scan("scan", false)
            .unwrap()
            .execution
            .is_none()
    );
}

#[test]
fn abandoned_and_oversized_scans_preserve_uncertainty_and_never_repeat() {
    let f = Fixture::new();
    let scan = f.checks.begin_scan("drop-scan", true).unwrap();
    drop(scan);
    assert_eq!(
        f.checks.scan_by_command("drop-scan").unwrap().state,
        CheckState::OutcomeUnknown
    );
    let scan = f.checks.begin_scan("big-scan", false).unwrap();
    assert!(
        f.checks
            .finish_scan(scan.execution.unwrap(), json!("x".repeat(MAX_SCAN_BYTES)))
            .is_err()
    );
    assert_eq!(
        f.checks.scan_by_command("big-scan").unwrap().state,
        CheckState::OutcomeUnknown
    );
    assert!(f.checks.scan_by_command("missing").is_err());
    assert!(f.checks.get("missing").is_err());
    assert!(f.checks.by_command("missing").is_err());
    assert!(f.config.operation("missing").is_err());
}

#[test]
fn active_admission_does_not_hold_global_lock_during_dispatch() {
    let f = Fixture::new();
    let mut active = Vec::new();
    for index in 0..MAX_ACTIVE {
        active.push(f.local(&format!("active-{index}")));
    }
    assert_eq!(
        f.checks.begin_scan("over-limit", false).unwrap_err(),
        AgentConfigError::Busy
    );
    // The in-flight leases do not lock the channels or prevent later saves.
    f.config
        .put_channel("edit-while-checking", "alpha", 1, input())
        .unwrap();
    drop(active);
    assert!(f.checks.begin_scan("after-drop", false).is_ok());
}

#[test]
fn tickets_cannot_execute_in_another_user_root() {
    let first = Fixture::new();
    let second = Fixture::new();
    let check = first.local("cross-check");
    assert!(second.checks.execute(check.execution.unwrap()).is_err());
    assert_eq!(
        first.checks.by_command("cross-check").unwrap().state,
        CheckState::OutcomeUnknown
    );
    let scan = first.checks.begin_scan("cross-scan", false).unwrap();
    assert!(
        second
            .checks
            .finish_scan(scan.execution.unwrap(), json!({}))
            .is_err()
    );
    assert_eq!(
        first.checks.scan_by_command("cross-scan").unwrap().state,
        CheckState::OutcomeUnknown
    );
}

#[test]
fn native_route_binding_precedes_writes_and_replays_and_operations_are_masked() {
    let f = Fixture::new();
    let preview = f
        .config
        .preview(NativePreviewRequest {
            runtime: NativeRuntime::Claude,
            expected_version: 0,
            action: NativeConfigAction::Apply {
                channel_id: "alpha".into(),
                channel_version: 1,
            },
        })
        .unwrap();
    assert!(
        f.config
            .confirm_for(
                "apply",
                &preview.preview_id,
                0,
                true,
                NativeRuntime::Codex,
                NativeActionKind::Apply
            )
            .is_err()
    );
    assert!(
        f.config
            .confirm_for(
                "apply",
                &preview.preview_id,
                0,
                true,
                NativeRuntime::Claude,
                NativeActionKind::Restore
            )
            .is_err()
    );
    assert!(!f.root.join("claude/settings.json").exists());
    let receipt = f
        .config
        .confirm_for(
            "apply",
            &preview.preview_id,
            0,
            true,
            NativeRuntime::Claude,
            NativeActionKind::Apply,
        )
        .unwrap();
    assert_eq!(
        f.config
            .confirm_for(
                "apply",
                &preview.preview_id,
                0,
                false,
                NativeRuntime::Claude,
                NativeActionKind::Apply
            )
            .unwrap(),
        receipt
    );
    assert_eq!(
        f.config
            .confirm_for(
                "apply",
                &preview.preview_id,
                0,
                true,
                NativeRuntime::Codex,
                NativeActionKind::Apply
            )
            .unwrap_err(),
        AgentConfigError::CommandConflict
    );
    assert_eq!(
        f.config
            .confirm_for(
                "apply",
                &preview.preview_id,
                0,
                true,
                NativeRuntime::Claude,
                NativeActionKind::Restore
            )
            .unwrap_err(),
        AgentConfigError::CommandConflict
    );
    assert!(
        matches!(f.config.operation("apply").unwrap(), AgentConfigOperation::NativeWrite(view) if view == receipt)
    );
    assert!(matches!(
        f.config.operation("save").unwrap(),
        AgentConfigOperation::ChannelWrite(_)
    ));
    assert!(
        !serde_json::to_string(&f.config.operation("save").unwrap())
            .unwrap()
            .contains(KEY)
    );
    assert_eq!(
        f.checks.begin_scan("apply", false).unwrap_err(),
        AgentConfigError::CommandConflict
    );
    fs::write(
        f.root.join("claude/settings.json"),
        b"{\"model\":\"outside\"}",
    )
    .unwrap();
    let request = CheckRequest {
        runtime: Some(NativeRuntime::Claude),
        source: Some(CheckSource::DirectLocal),
        ..f.request(CheckKind::LocalConditions)
    };
    let start = f
        .checks
        .begin_check("drift", 1, request, CheckConfirmation::default())
        .unwrap();
    assert_eq!(
        f.checks.execute(start.execution.unwrap()).unwrap().code,
        Some(CheckFailure::ConfigDrift)
    );
}

#[test]
fn result_files_are_isolated_and_the_journal_does_not_duplicate_model_catalogs() {
    let f = Fixture::new();
    let start = f.local("result");
    let mut ticket = start.execution.unwrap();
    let root = f.config.check_root();
    let mut journal = Journal::load(root).unwrap();
    let Operation::Check(view) = journal.operations.get_mut("result").unwrap() else {
        panic!()
    };
    view.state = CheckState::Succeeded;
    let mut result = view.clone();
    result.models.push(ChannelModel {
        id: "remote-model".into(),
        label: None,
        origin: ModelOrigin::Remote,
        observed_at: None,
        ..Default::default()
    });
    persist_result(root, &view.check_id, &result).unwrap();
    journal.save(root).unwrap();
    ticket.ticket.complete();
    drop(ticket);
    assert_eq!(f.checks.get(&result.check_id).unwrap(), result);
    assert!(
        !String::from_utf8(fs::read(root.join("checks.json")).unwrap())
            .unwrap()
            .contains("remote-model")
    );
    let mut corrupt = result.clone();
    corrupt.command_id = "mismatch".into();
    persist_result(root, &result.check_id, &corrupt).unwrap();
    assert_eq!(
        f.checks.get(&result.check_id).unwrap_err(),
        AgentConfigError::StorageUnavailable
    );
    fs::remove_file(result_path(root, &result.check_id)).unwrap();
    assert_eq!(
        f.checks.get(&result.check_id).unwrap_err(),
        AgentConfigError::StorageUnavailable
    );
}

#[test]
fn corrupt_journals_and_unsafe_result_paths_fail_closed() {
    let f = Fixture::new();
    let root = f.config.check_root();
    fs::write(root.join("checks.json"), b"broken").unwrap();
    assert_eq!(
        f.checks.latest_scan().unwrap_err(),
        AgentConfigError::StorageUnavailable
    );
    fs::write(
        root.join("checks.json"),
        br#"{"schema_version":9,"operations":{},"latest_scan":null}"#,
    )
    .unwrap();
    assert_eq!(
        f.checks.latest_scan().unwrap_err(),
        AgentConfigError::UnsupportedSchema
    );
    fs::remove_file(root.join("checks.json")).unwrap();
    let scan = f.checks.begin_scan("invalid-id", false).unwrap();
    let mut journal = Journal::load(root).unwrap();
    let Operation::Scan(view) = journal.operations.get_mut("invalid-id").unwrap() else {
        panic!()
    };
    view.operation_id = "../outside".into();
    journal.save(root).unwrap();
    assert_eq!(
        f.checks.latest_scan().unwrap_err(),
        AgentConfigError::StorageUnavailable
    );
    drop(scan);
}

#[test]
fn network_results_persist_only_metadata_and_lost_completions_are_not_resent() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };
    for (kind, status, body, expected_state, expected_code) in [
        (
            CheckKind::Models,
            200,
            json!({"data":[{"id":"remote-model"}],"has_more":false}),
            CheckState::Succeeded,
            None,
        ),
        (
            CheckKind::MinimalRequest,
            200,
            json!({"error":{"message":KEY}}),
            CheckState::OutcomeUnknown,
            Some(CheckFailure::InvalidResponse),
        ),
        (
            CheckKind::MinimalRequest,
            401,
            json!({"error":{"message":KEY}}),
            CheckState::Failed,
            Some(CheckFailure::Unauthorized),
        ),
    ] {
        let f = Fixture::new();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let response = serde_json::to_vec(&body).unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut chunk = [0_u8; 4096];
            loop {
                let count = stream.read(&mut chunk).unwrap();
                if count == 0 {
                    break;
                }
                bytes.extend_from_slice(&chunk[..count]);
                if let Some(end) = bytes.windows(4).position(|value| value == b"\r\n\r\n") {
                    let header = String::from_utf8_lossy(&bytes[..end]).to_ascii_lowercase();
                    let length = header
                        .lines()
                        .find_map(|line| {
                            line.strip_prefix("content-length:")
                                .and_then(|length| length.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if bytes.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            write!(stream, "HTTP/1.1 {status} Result\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", response.len()).unwrap();
            stream.write_all(&response).unwrap();
            assert!(!bytes.is_empty());
        });
        let mut channel = input();
        channel.base_url = format!("http://{address}");
        f.config
            .put_channel("local-server", "alpha", 1, channel)
            .unwrap();
        let request = CheckRequest {
            channel_version: 2,
            ..f.request(kind)
        };
        let preview = f.checks.preview(request.clone()).unwrap();
        let start = f
            .checks
            .begin_check(
                "network-result",
                2,
                request.clone(),
                CheckConfirmation {
                    preview_id: Some(preview.preview_id),
                    confirm_network: true,
                    confirm_possible_charge: true,
                },
            )
            .unwrap();
        let result = f.checks.execute(start.execution.unwrap()).unwrap();
        server.join().unwrap();
        assert_eq!(result.state, expected_state);
        assert_eq!(result.code, expected_code);
        let expected_model = (kind == CheckKind::MinimalRequest).then_some("m");
        assert_eq!(result.request.model.as_deref(), expected_model);
        assert_eq!(result.model.as_deref(), expected_model);
        assert_eq!(f.checks.get(&result.check_id).unwrap(), result);
        assert!(!serde_json::to_string(&result).unwrap().contains(KEY));
        assert!(
            !String::from_utf8(fs::read(f.config.check_root().join("checks.json")).unwrap())
                .unwrap()
                .contains(KEY)
        );
        assert!(
            f.checks
                .begin_check("network-result", 2, request, CheckConfirmation::default())
                .unwrap()
                .execution
                .is_none()
        );
        if kind == CheckKind::Models {
            assert_eq!(result.models[0].id, "remote-model");
            assert!(f.config.channels().unwrap()[0].models.is_empty());
        }
    }
}

#[test]
fn local_and_scan_completion_wait_for_busy_storage_without_repeating_work() {
    let f = Fixture::new();
    let checks = Arc::new(AgentCheckService::open(f.config.clone()).unwrap());
    let local = f.local("contended-local");
    let observer = CompletionObserver::new(f.config.check_root());
    let held = io::lock(f.config.check_root()).unwrap();
    let service = checks.clone();
    let worker = std::thread::spawn(move || service.execute(local.execution.unwrap()));
    observer.wait();
    assert!(!worker.is_finished());
    let journal = Journal::load(f.config.check_root()).unwrap();
    assert_eq!(
        journal.operations["contended-local"].state(),
        CheckState::Sending
    );
    assert!(matches!(
        io::operation_lease(
            f.config.check_root(),
            journal.operations["contended-local"].id()
        ),
        Err(AgentConfigError::Busy)
    ));
    drop(held);
    let result = worker.join().unwrap().unwrap();
    assert_eq!(result.state, CheckState::Failed);
    assert_eq!(result.code, Some(CheckFailure::ConditionsUnknown));
    assert!(result.elapsed_ms > 0);
    assert_eq!(checks.get(&result.check_id).unwrap(), result);

    // Read-side contention is an unknown condition, not invented corruption.
    // The local validation is attempted once; only its final write waits.
    drop(observer);
    let observer = CompletionObserver::new(f.config.check_root());
    let local = checks
        .begin_check(
            "contended-native-read",
            1,
            CheckRequest {
                runtime: Some(NativeRuntime::Claude),
                source: Some(CheckSource::DirectLocal),
                ..f.request(CheckKind::LocalConditions)
            },
            CheckConfirmation::default(),
        )
        .unwrap();
    let held = io::lock(f.config.check_root()).unwrap();
    let service = checks.clone();
    let worker = std::thread::spawn(move || service.execute(local.execution.unwrap()));
    observer.wait();
    drop(held);
    let result = worker.join().unwrap().unwrap();
    assert_eq!(result.code, Some(CheckFailure::ConditionsUnknown));
    assert!(
        result
            .local_conditions
            .iter()
            .any(
                |condition| condition.code == "native_configuration_and_drift"
                    && condition.status == LocalConditionStatus::Unknown
            )
    );

    drop(observer);
    let observer = CompletionObserver::new(f.config.check_root());
    let scan = checks.begin_scan("contended-scan", true).unwrap();
    let held = io::lock(f.config.check_root()).unwrap();
    let service = checks.clone();
    let worker = std::thread::spawn(move || {
        service.finish_scan(scan.execution.unwrap(), json!({"agents":[]}))
    });
    observer.wait();
    assert!(!worker.is_finished());
    drop(held);
    let result = worker.join().unwrap().unwrap();
    assert_eq!(result.state, CheckState::Succeeded);
    assert_eq!(checks.scan_by_command("contended-scan").unwrap(), result);
    assert!(
        checks
            .begin_scan("contended-scan", true)
            .unwrap()
            .execution
            .is_none()
    );
}

#[test]
fn ticket_drop_retains_lease_while_waiting_to_save_uncertainty() {
    let f = Fixture::new();
    let scan = f.checks.begin_scan("contended-drop", false).unwrap();
    let id = scan.view.operation_id.clone();
    let observer = CompletionObserver::new(f.config.check_root());
    let held = io::lock(f.config.check_root()).unwrap();
    let worker = std::thread::spawn(move || drop(scan.execution));
    observer.wait();
    assert!(!worker.is_finished());
    assert!(matches!(
        io::operation_lease(f.config.check_root(), &id),
        Err(AgentConfigError::Busy)
    ));
    assert_eq!(
        Journal::load(f.config.check_root()).unwrap().operations["contended-drop"].state(),
        CheckState::Sending
    );
    drop(held);
    worker.join().unwrap();
    assert_eq!(
        f.checks.scan_by_command("contended-drop").unwrap().state,
        CheckState::OutcomeUnknown
    );
}

#[test]
fn completion_wait_is_bounded_and_permanent_storage_errors_are_not_retried() {
    let f = Fixture::new();
    assert_eq!(COMPLETION_WAIT, Duration::from_secs(2));
    let root = f.config.check_root();
    let observer = CompletionObserver::new(root);
    let held = io::lock(root).unwrap();
    let started = Instant::now();
    assert!(matches!(
        completion_lock(root, started + Duration::from_millis(30)),
        Err(AgentConfigError::Busy)
    ));
    assert!(started.elapsed() >= Duration::from_millis(30));
    observer.wait();
    drop(held);
    assert!(matches!(
        completion_lock(&root.join("absent-root"), Instant::now() + COMPLETION_WAIT),
        Err(AgentConfigError::UnsafePath)
    ));

    let mut scan = f
        .checks
        .begin_scan("expired-finalization", false)
        .unwrap()
        .execution
        .unwrap();
    scan.ticket.finalization_deadline = Some(Instant::now());
    let held = io::lock(root).unwrap();
    assert_eq!(
        f.checks.finish_scan(scan, json!({})).unwrap_err(),
        AgentConfigError::Busy
    );
    drop(held);
    assert_eq!(
        f.checks
            .scan_by_command("expired-finalization")
            .unwrap()
            .state,
        CheckState::OutcomeUnknown
    );

    let scan = f.checks.begin_scan("permanent-storage", false).unwrap();
    let journal = Journal::load(root).unwrap();
    fs::write(root.join("checks.json"), b"corrupt-storage").unwrap();
    assert_eq!(
        f.checks
            .finish_scan(scan.execution.unwrap(), json!({}))
            .unwrap_err(),
        AgentConfigError::StorageUnavailable
    );
    journal.save(root).unwrap();
    assert_eq!(
        f.checks.scan_by_command("permanent-storage").unwrap().state,
        CheckState::OutcomeUnknown
    );
}

#[test]
fn completed_http_waits_for_the_local_commit_and_is_sent_exactly_once() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::atomic::{AtomicBool, AtomicUsize},
        thread,
    };
    let f = Fixture::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let requests = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let server_requests = requests.clone();
    let server_stop = stop.clone();
    let server = thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        while !server_stop.load(Ordering::SeqCst) {
            let (mut stream, _) = match listener.accept() {
                Ok(accepted) => accepted,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(2));
                    continue;
                }
                Err(error) => panic!("synthetic listener failed: {error:?}"),
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0_u8; 4096];
            loop {
                let count = stream.read(&mut buffer).unwrap();
                assert!(count > 0);
                request.extend_from_slice(&buffer[..count]);
                if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
                    let length = headers
                        .lines()
                        .find_map(|line| {
                            line.strip_prefix("content-length:")
                                .and_then(|value| value.trim().parse::<usize>().ok())
                        })
                        .unwrap_or(0);
                    if request.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            server_requests.fetch_add(1, Ordering::SeqCst);
            let body = serde_json::to_vec(&json!({"type":"message", "role":"assistant", "model":"m", "stop_reason":"end_turn", "content":[{"type":"text", "text":"hello"}]})).unwrap();
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
            stream.write_all(&body).unwrap();
        }
    });
    let mut channel = input();
    channel.base_url = format!("http://{address}");
    f.config
        .put_channel("commit-server", "alpha", 1, channel)
        .unwrap();
    let request = CheckRequest {
        channel_version: 2,
        ..f.request(CheckKind::MinimalRequest)
    };
    let preview = f.checks.preview(request.clone()).unwrap();
    let start = f
        .checks
        .begin_check(
            "contended-http",
            2,
            request.clone(),
            CheckConfirmation {
                preview_id: Some(preview.preview_id),
                confirm_network: true,
                confirm_possible_charge: true,
            },
        )
        .unwrap();
    let checks = Arc::new(AgentCheckService::open(f.config.clone()).unwrap());
    let observer = CompletionObserver::new(f.config.check_root());
    let held = io::lock(f.config.check_root()).unwrap();
    let service = checks.clone();
    let worker = thread::spawn(move || service.execute(start.execution.unwrap()));
    // This event can only occur after the single HTTP completion was parsed.
    observer.wait();
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    assert!(!worker.is_finished());
    assert_eq!(
        Journal::load(f.config.check_root()).unwrap().operations["contended-http"].state(),
        CheckState::Sending
    );
    drop(held);
    let result = worker.join().unwrap().unwrap();
    assert_eq!(result.state, CheckState::Succeeded);
    assert_eq!(checks.get(&result.check_id).unwrap(), result);
    assert!(
        checks
            .begin_check("contended-http", 2, request, CheckConfirmation::default())
            .unwrap()
            .execution
            .is_none()
    );
    assert_eq!(requests.load(Ordering::SeqCst), 1);
    stop.store(true, Ordering::SeqCst);
    server.join().unwrap();
}
