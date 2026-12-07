//! Pi registration send barriers through the real native factory. Everything
//! lives in Fixture's temporary root; the executable is channel_fixture.
use super::*;
use prismlab_host::agent_config::builtin_catalog;
use serde_json::Value;

fn factory(fixture: &Fixture) -> (NativeFactory, ChannelContext) {
    let bin = fixture.root.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::copy(
        fixture.launch(AgentRuntime::Codex, "unused").executable,
        bin.join(format!("pi{}", std::env::consts::EXE_SUFFIX)),
    )
    .unwrap();
    let agents = AgentDirectory::with(
        builtin_catalog().unwrap(),
        DiscoveryEnvironment {
            path: vec![bin],
            home: Some(fixture.root.join("home")),
            ..Default::default()
        },
    );
    let entry = agents.entry("pi").unwrap();
    let found = find_catalog_executables(entry, &agents.environment()).unwrap();
    let mut context = fixture.context();
    context.instance.runtime = AgentRuntime::parse("pi").unwrap();
    context.instance.profile = Some(
        serde_json::to_value(CatalogLaunchAuthorization::new(entry, &found[0]).unwrap()).unwrap(),
    );
    (
        NativeFactory {
            bridge_executable: fixture.root.join("unused-bridge"),
            agents: Arc::new(agents),
        },
        context,
    )
}

fn collect(
    channel: &mut dyn NativeChannel,
    done: impl Fn(&[ChannelEvent]) -> bool,
) -> Vec<ChannelEvent> {
    let deadline = Instant::now() + Duration::from_secs(8);
    let mut events = Vec::new();
    while !done(&events) {
        assert!(Instant::now() < deadline, "native Pi timed out: {events:?}");
        events.extend(channel.poll(64).unwrap());
        thread::sleep(Duration::from_millis(10));
    }
    events
}

fn ready(channel: &mut dyn NativeChannel) -> NativeSessionId {
    // Let the read-only command inventory settle before comparing the peer's
    // command log; Ready itself does not wait for that observation.
    collect(channel, |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::Ready { .. }))
            && events
                .iter()
                .any(|event| matches!(event, ChannelEvent::PiSkillsReported { .. }))
    })
    .into_iter()
    .find_map(|event| match event {
        ChannelEvent::Ready { native_session, .. } => Some(native_session),
        _ => None,
    })
    .unwrap()
}

fn close(channel: &mut dyn NativeChannel) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !channel.shutdown().unwrap().complete {
        assert!(Instant::now() < deadline, "native Pi shutdown timed out");
    }
}

#[test]
fn native_pi_adapter_delivers_the_question_response_to_the_same_owned_process() {
    let fixture = Fixture::new();
    fs::write(fixture.workspace.join("pi-behavior.txt"), "question-select").unwrap();
    let (mut factory, context) = factory(&fixture);
    let mut channel = factory.start(&context).unwrap();
    ready(channel.as_mut());
    channel
        .send_turn("question-turn", "ask a question")
        .unwrap();
    collect(channel.as_mut(), |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::QuestionRequested { .. }))
    });
    channel
        .question(
            "question-1",
            prismlab_host::ChannelQuestionAnswer::Select(1),
        )
        .unwrap();
    let events = collect(channel.as_mut(), |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
    });
    assert!(events.iter().any(|event| matches!(event, ChannelEvent::ToolOutput { name, text, .. } if name == "ask_user_question" && text.contains("2. 不重试"))));
    close(channel.as_mut());
    let response: Value =
        serde_json::from_slice(&fs::read(fixture.workspace.join("pi-ui-response.json")).unwrap())
            .unwrap();
    assert_eq!(response["value"], "2. 不重试 — 如实结束");
}

#[test]
fn pi_prompt_marker_failure_is_a_send_barrier_and_never_resets_on_resume() {
    let fixture = Fixture::new();
    let (mut factory, mut context) = factory(&fixture);
    let mut channel = factory.start(&context).unwrap();
    let native = ready(channel.as_mut());
    let registration = fixture
        .private
        .join("pi-sessions")
        .join(format!("{}.json", native.as_str()));
    let saved = fs::read(&registration).unwrap();
    let record = load_pi_session_record(
        &fixture.private,
        &SessionId::new("web-session").unwrap(),
        &native,
    )
    .unwrap();
    let commands = || fs::read_to_string(fixture.workspace.join("pi-commands.log")).unwrap();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Reading still succeeds, but this handle withholds DELETE sharing,
        // making the atomic false-to-true publication fail after temp sync.
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0x0000_0001 | 0x0000_0002)
            .open(&registration)
            .unwrap();
        assert_eq!(
            channel.send_turn("blocked-publish", "do not send"),
            Err(E::Storage)
        );
        assert_eq!(commands(), "get_state\nget_commands\n");
        assert_eq!(fs::read(&registration).unwrap(), saved);
        assert_eq!(
            fs::read_dir(registration.parent().unwrap())
                .unwrap()
                .count(),
            1
        );
        drop(held);
    }
    // The readiness record was valid. Removing its writable parent now makes
    // the first prompt's atomic marker impossible to publish.
    let parent = registration.parent().unwrap();
    let held = fixture.private.join("held-pi-registration");
    fs::rename(parent, &held).unwrap();
    fs::write(parent, b"blocked").unwrap();
    assert_eq!(channel.send_turn("blocked", "do not send"), Err(E::Storage));
    assert_eq!(commands(), "get_state\nget_commands\n");
    assert!(!record.exists());
    fs::remove_file(parent).unwrap();
    fs::rename(&held, parent).unwrap();
    assert_eq!(fs::read(&registration).unwrap(), saved);
    channel.send_turn("first", "hello").unwrap();
    let marker: serde_json::Value =
        serde_json::from_slice(&fs::read(&registration).unwrap()).unwrap();
    assert_eq!(marker["format"], 2);
    assert_eq!(marker["prompt_attempted"], true);
    collect(channel.as_mut(), |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::TurnEnded { .. }))
    });
    close(channel.as_mut());
    context.resume_native = Some(native.as_str().into());
    let mut resumed = factory.start(&context).unwrap();
    assert_eq!(ready(resumed.as_mut()), native);
    close(resumed.as_mut());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(&registration).unwrap()).unwrap()["prompt_attempted"],
        true
    );
    let registration_bytes = fs::read(&registration).unwrap();
    let mut lost = factory.start(&context).unwrap();
    fs::remove_file(&registration).unwrap();
    let events = collect(lost.as_mut(), |events| {
        events
            .iter()
            .any(|event| matches!(event, ChannelEvent::Ready { .. }))
            && events
                .iter()
                .any(|event| matches!(event, ChannelEvent::PiSkillsReported { .. }))
    });
    assert!(events.iter().any(|event| matches!(
        event,
        ChannelEvent::Diagnostic {
            code: "pi_session_record_unregistered"
        }
    )));
    assert!(
        !registration.exists(),
        "a cold resume must not recreate a lost marker as false"
    );
    let before_prompt = commands();
    assert_eq!(
        lost.send_turn("lost-registration", "do not send"),
        Err(E::Storage)
    );
    assert_eq!(commands(), before_prompt);
    close(lost.as_mut());
    fs::write(&registration, registration_bytes).unwrap();
    let before = commands();
    fs::remove_file(&record).unwrap();
    assert_eq!(
        factory.start(&context).err(),
        Some(E::UnsupportedConfiguration)
    );
    assert_eq!(commands(), before);
}

#[tokio::test]
async fn pi_bridge_conflict_maps_from_factory_to_the_shared_http_error() {
    use axum::response::IntoResponse;
    use http_body_util::BodyExt;
    let fixture = Fixture::new();
    let (mut factory, context) = factory(&fixture);
    let config = fixture.root.join("home").join(".pi").join("agent");
    fs::create_dir_all(&config).unwrap();
    fs::write(
        config.join("mcp.json"),
        br#"{"mcpServers":{"prismlab":{"enabled":false,"private":"must-not-leak"}}}"#,
    )
    .unwrap();
    let error = factory.start(&context).err().unwrap();
    assert_eq!(error, E::BridgeNameConflict);
    assert_eq!(launch_error(NativeProfileError::BridgeNameConflict), error);
    assert_eq!(catalog_error(CatalogLaunchError::BridgeNameConflict), error);
    let response = crate::error::ApiError::from(error).into_response();
    assert_eq!(response.status(), axum::http::StatusCode::CONFLICT);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(body["error"]["code"], "bridge_name_conflict");
    assert_eq!(
        body["error"]["message"],
        CatalogLaunchError::BridgeNameConflict.reason()
    );
    assert!(!body.to_string().contains("must-not-leak"));
    assert!(!fixture.workspace.join("pi-commands.log").exists());
}
