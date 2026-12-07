use prismlab_domain::NativeSessionId;
use prismlab_runtime::{
    NativeTurnId, ScopedNativeEvent,
    codex::{
        ApprovalDecision, ApprovalKind, ClientInfo, ClientRequestKind, CodexError, CodexEvent,
        CodexProtocol, ConnectionState, NotificationKind, RequestId, ThreadState, TurnOutcome,
    },
};
use serde_json::{Value, json};

fn lifecycle() -> Vec<Value> {
    include_str!("fixtures/codex/lifecycle.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn approvals() -> Vec<Value> {
    include_str!("fixtures/codex/approvals.jsonl")
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn id(value: i64) -> RequestId {
    RequestId::Integer(value)
}

fn client() -> ClientInfo {
    ClientInfo {
        name: "prismlab".into(),
        title: Some("PrismLab".into()),
        version: "0.1.0".into(),
    }
}

fn ready() -> CodexProtocol {
    let mut codec = CodexProtocol::new();
    codec.initialize(id(1), client()).unwrap();
    codec.ingest(lifecycle()[0].clone()).unwrap();
    codec.initialized().unwrap();
    codec
}

fn thread() -> CodexProtocol {
    let mut codec = ready();
    codec.start_thread(id(2), "D:/synthetic-workspace").unwrap();
    codec.ingest(lifecycle()[1].clone()).unwrap();
    codec
}

fn active() -> CodexProtocol {
    let mut codec = thread();
    codec.start_turn(id(3), "Synthetic task").unwrap();
    codec.ingest(lifecycle()[3].clone()).unwrap();
    codec
}

#[test]
fn pinned_typed_skill_input_is_explicit_bounded_and_preserves_legacy_text() {
    use prismlab_runtime::codex::SkillInput;
    let skill = SkillInput {
        name: "evidence-review".into(),
        path: std::env::temp_dir()
            .join("private/SKILL.md")
            .to_string_lossy()
            .into_owned(),
    };
    let mut codec = thread();
    let frame = codec
        .start_turn_with_skills(
            id(3),
            "Read the approved evidence",
            Some("high"),
            std::slice::from_ref(&skill),
        )
        .unwrap();
    assert_eq!(
        frame.as_value()["params"]["input"],
        json!([{ "type":"text","text":"Read the approved evidence" }, { "type":"skill","name":skill.name,"path":skill.path }])
    );
    assert_eq!(frame.as_value()["params"]["effort"], "high");
    assert!(!format!("{skill:?}").contains("private"));
    let mut legacy = thread();
    let mut empty = legacy.clone();
    assert_eq!(
        legacy.start_turn(id(3), "Skill text alone"),
        empty.start_turn_with_skills(id(3), "Skill text alone", None, &[])
    );
    for invalid in [
        vec![SkillInput {
            name: "".into(),
            ..skill.clone()
        }],
        vec![SkillInput {
            name: "bad\nname".into(),
            ..skill.clone()
        }],
        vec![SkillInput {
            path: "relative/SKILL.md".into(),
            ..skill.clone()
        }],
        vec![SkillInput {
            path: std::env::temp_dir()
                .join("private/../other/SKILL.md")
                .to_string_lossy()
                .into_owned(),
            ..skill.clone()
        }],
        vec![skill.clone(), skill.clone()],
        vec![skill.clone(); 33],
    ] {
        let mut codec = thread();
        assert_rejected(&mut codec, CodexError::InvalidInput, |codec| {
            codec.start_turn_with_skills(id(3), "Do not change state", None, &invalid)
        });
    }
}

#[test]
fn reasoning_turn_effort_preserves_legacy_input_and_rejects_bad_values_atomically() {
    let mut legacy = thread();
    let mut inherited = legacy.clone();
    assert_eq!(
        legacy
            .start_turn(id(3), "Keep the old entry point")
            .unwrap(),
        inherited
            .start_turn_with_effort(id(3), "Keep the old entry point", None)
            .unwrap()
    );
    assert_eq!(legacy, inherited);
    for effort in [
        "none",
        "minimal",
        "low",
        "medium",
        "high",
        "xhigh",
        "max",
        "ultra",
        "persistent",
        "model-custom",
    ] {
        let mut codec = thread();
        let frame = codec
            .start_turn_with_effort(id(3), "Synthetic reasoning", Some(effort))
            .unwrap();
        assert_eq!(frame.as_value()["params"]["effort"], effort);
        assert_eq!(frame.as_value()["params"]["threadId"], "thread-1");
    }
    let too_long = "x".repeat(129);
    for effort in ["", "high\n", "high\r", "\0", too_long.as_str()] {
        let mut codec = thread();
        assert_rejected(&mut codec, CodexError::InvalidInput, |codec| {
            codec.start_turn_with_effort(id(3), "Synthetic reasoning", Some(effort))
        });
    }
    let mut codec = active();
    assert_rejected(&mut codec, CodexError::TurnAlreadyActive, |codec| {
        codec.start_turn_with_effort(id(4), "Do not change a running turn", Some("low"))
    });
}

#[test]
fn reasoning_turn_effort_is_explicit_on_each_resumed_turn() {
    let mut codec = ready();
    codec
        .resume_thread(id(2), NativeSessionId::new("thread-1").unwrap())
        .unwrap();
    codec.ingest(lifecycle()[1].clone()).unwrap();
    for (request, turn, effort) in [(3, "effort-first", "high"), (4, "effort-second", "low")] {
        let frame = codec
            .start_turn_with_effort(id(request), "Synthetic reasoning", Some(effort))
            .unwrap();
        assert_eq!(frame.as_value()["params"]["effort"], effort);
        codec
            .ingest(json!({"id":request,"result":{"turn":{"id":turn,"status":"inProgress"}}}))
            .unwrap();
        codec.ingest(completion(turn, "completed")).unwrap();
    }
}

fn assert_rejected<T: std::fmt::Debug + PartialEq>(
    codec: &mut CodexProtocol,
    expected: CodexError,
    operation: impl FnOnce(&mut CodexProtocol) -> Result<T, CodexError>,
) {
    let before = codec.clone();
    assert_eq!(operation(codec), Err(expected));
    assert_eq!(
        *codec, before,
        "rejection must not partially change protocol state"
    );
}

fn completion(turn: &str, status: &str) -> Value {
    json!({"method":"turn/completed", "params":{"threadId":"thread-1", "turn":{"id":turn, "status":status, "items":[], "error":null}}})
}

fn mcp_tool_approval() -> Value {
    json!({"id":"mcp-approval","method":"mcpServer/elicitation/request","params":{
        "threadId":"thread-1","turnId":"turn-1","serverName":"prismlab",
        "mode":"form","message":"This description is not an operation identity",
        "requestedSchema":{"type":"object","properties":{}},
        "_meta":{"codex_approval_kind":"mcp_tool_call","tool_params":{"summary":"ready"},
            "persist":["session","always"]}
    }})
}

fn user_input() -> Value {
    json!({"id":"ask-native","method":"item/tool/requestUserInput","params":{
    "threadId":"thread-1","turnId":"turn-1","itemId":"question-tool","questions":[
        {"id":"scope","header":"Scope","question":"Choose scope","options":[
            {"label":"Small","description":"Only this module"},{"label":"Full","description":"All modules"}]},
        {"id":"note","header":"Note","question":"Additional requirement","isOther":true,"options":null}
    ]}})
}

#[test]
fn server_request_liveness_tracks_responses_resolutions_and_terminal_turns() {
    for question in [false, true] {
        for closure in ["response", "resolved", "terminal"] {
            let mut codec = active();
            let frame = if question {
                user_input()
            } else {
                mcp_tool_approval()
            };
            let native_id = frame["id"].clone();
            let request = RequestId::String(native_id.as_str().unwrap().into());
            assert!(!codec.is_server_request_pending(&request));
            codec.ingest(frame).unwrap();
            let before = codec.clone();
            assert!(codec.is_server_request_pending(&request));
            assert_eq!(codec, before, "the liveness query must be read-only");
            match closure {
                "response" if question => {
                    codec.respond_user_input(&request, None).unwrap();
                }
                "response" => {
                    codec
                        .respond_approval(&request, ApprovalDecision::Decline)
                        .unwrap();
                }
                "resolved" => {
                    codec
                        .ingest(json!({"method":"serverRequest/resolved","params":{
                    "threadId":"thread-1","requestId":native_id}}))
                        .unwrap();
                }
                _ => {
                    codec.ingest(completion("turn-1", "completed")).unwrap();
                }
            }
            assert!(!codec.is_server_request_pending(&request));
        }
    }
}

#[test]
fn codex_native_question_is_scoped_not_approval_and_answers_the_complete_set() {
    let mut codec = active();
    let event = codec.ingest(user_input()).unwrap();
    let CodexEvent::UserInputRequested {
        request_id,
        input,
        scope,
        ..
    } = &event
    else {
        panic!("not a question")
    };
    assert_eq!(scope.turn_id().unwrap().as_str(), "turn-1");
    assert!(input.is_blocking);
    assert_eq!(
        input.questions[0].options.as_ref().unwrap()[0].description,
        "Only this module"
    );
    assert!(input.questions[1].is_other);
    assert!(!format!("{event:?} {input:?}").contains("Additional requirement"));
    assert_rejected(&mut codec, CodexError::NotApprovalRequest, |codec| {
        codec.respond_approval(request_id, ApprovalDecision::Accept)
    });
    assert_rejected(&mut codec, CodexError::NotApprovalRequest, |codec| {
        codec.reject_unsupported(request_id)
    });
    for value in [
        json!({}),
        json!({"scope":["Small"]}),
        json!({"scope":["Small"],"note":["kept"],"extra":["x"]}),
        json!({"scope":["wrong"],"note":["kept"]}),
        json!({"scope":["Small","Full"],"note":["kept"]}),
        json!({"scope":["Small"],"note":[]}),
        json!({"scope":["Small"],"note":[" "]}),
        json!({"scope":["Small"],"note":["\u{0000}"]}),
    ] {
        let answers = serde_json::from_value(value).unwrap();
        assert_rejected(&mut codec, CodexError::InvalidInput, |codec| {
            codec.respond_user_input(request_id, Some(answers))
        });
    }
    let answers =
        serde_json::from_value(json!({"scope":["Small"],"note":["Keep existing behavior"]}))
            .unwrap();
    let response = codec.respond_user_input(request_id, Some(answers)).unwrap();
    assert_eq!(
        response.as_value(),
        &json!({"id":"ask-native","result":{"answers":{
        "scope":{"answers":["Small"]},"note":{"answers":["Keep existing behavior"]}}}})
    );
    assert_rejected(&mut codec, CodexError::UnknownServerRequest, |codec| {
        codec.respond_user_input(request_id, None)
    });
}

#[test]
fn codex_native_question_cancellation_and_expiry_do_not_fabricate_answers() {
    let request = RequestId::String("ask-native".into());
    let mut codec = active();
    codec.ingest(user_input()).unwrap();
    assert_eq!(
        codec.respond_user_input(&request, None).unwrap().as_value(),
        &json!({"id":"ask-native","result":{"answers":{}}})
    );
    for terminal in [
        completion("turn-1", "completed"),
        json!({"method":"serverRequest/resolved","params":{"threadId":"thread-1","requestId":"ask-native"}}),
    ] {
        let mut codec = active();
        codec.ingest(user_input()).unwrap();
        codec.ingest(terminal).unwrap();
        assert_rejected(&mut codec, CodexError::UnknownServerRequest, |codec| {
            codec.respond_user_input(&request, None)
        });
    }
}

#[test]
fn codex_native_question_rejects_foreign_identity_and_invalid_shapes_atomically() {
    for (field, value, error) in [
        ("threadId", json!("foreign"), CodexError::ThreadMismatch),
        ("turnId", json!("foreign"), CodexError::TurnMismatch),
        ("itemId", Value::Null, CodexError::MalformedMessage),
        ("questions", json!([]), CodexError::InvalidInput),
        (
            "questions",
            json!([{"id":"q","header":"","question":"Ask","options":[]}]),
            CodexError::InvalidInput,
        ),
        (
            "questions",
            json!([{"id":"q","header":"","question":"Ask","options":null},
            {"id":"q","header":"","question":"Again","options":null}]),
            CodexError::InvalidInput,
        ),
        (
            "questions",
            json!([{"id":"q","header":"","question":"Ask","options":[
            {"label":"A","description":"one"},{"label":"A","description":"two"}]}]),
            CodexError::InvalidInput,
        ),
        ("isBlocking", json!("yes"), CodexError::MalformedMessage),
        ("autoResolutionMs", json!(-1), CodexError::MalformedMessage),
    ] {
        let mut codec = active();
        let mut frame = user_input();
        frame["params"][field] = value;
        assert_rejected(&mut codec, error, |codec| codec.ingest(frame));
    }
    let mut codec = active();
    codec.ingest(user_input()).unwrap();
    assert_rejected(&mut codec, CodexError::DuplicateRequestId, |codec| {
        codec.ingest(user_input())
    });
    let mut codec = active();
    codec.ingest(completion("turn-1", "completed")).unwrap();
    assert_rejected(&mut codec, CodexError::TurnEnded, |codec| {
        codec.ingest(user_input())
    });
}

#[test]
fn codex_question_limits_other_answers_and_wrong_response_kind_are_enforced() {
    let request = RequestId::String("ask-native".into());
    let mut codec = active();
    codec.ingest(mcp_tool_approval()).unwrap();
    assert_rejected(&mut codec, CodexError::NotUserInputRequest, |codec| {
        codec.respond_user_input(&RequestId::String("mcp-approval".into()), None)
    });
    let mut frame = user_input();
    frame["params"]["questions"][0]["isOther"] = json!(true);
    codec.ingest(frame).unwrap();
    let oversized =
        serde_json::from_value(json!({"scope":["Small"],"note":["x".repeat(16 * 1024)]})).unwrap();
    assert_rejected(&mut codec, CodexError::InvalidInput, |codec| {
        codec.respond_user_input(&request, Some(oversized))
    });
    let answers = serde_json::from_value(json!({"scope":["Custom"],"note":["Keep"]})).unwrap();
    assert_eq!(
        codec
            .respond_user_input(&request, Some(answers))
            .unwrap()
            .as_value()["result"]["answers"]["scope"],
        json!({"answers":["Custom"]})
    );
    for questions in [
        json!([{"id":"q","header":"h","question":"x".repeat(16 * 1024),"options":null}]),
        json!([{"id":"q".repeat(257),"header":"h","question":"ask","options":null}]),
        json!(
            (0..33)
                .map(
                    |id| json!({"id":format!("q{id}"),"header":"h","question":"ask","options":null})
                )
                .collect::<Vec<_>>()
        ),
        json!([{"id":"q","header":"h","question":"ask","options":(0..33).map(|id|
            json!({"label":format!("o{id}"),"description":"d"})).collect::<Vec<_>>()}]),
    ] {
        let mut codec = active();
        let mut frame = user_input();
        frame["params"]["questions"] = questions;
        assert_rejected(&mut codec, CodexError::InvalidInput, |codec| {
            codec.ingest(frame)
        });
    }
}

#[test]
fn native_mcp_tool_approval_has_explicit_scoped_once_only_actions() {
    for decision in [
        ApprovalDecision::Accept,
        ApprovalDecision::Decline,
        ApprovalDecision::Cancel,
    ] {
        let mut codec = active();
        let event = codec.ingest(mcp_tool_approval()).unwrap();
        assert!(matches!(
            event,
            CodexEvent::ApprovalRequested {
                kind: ApprovalKind::McpElicitation,
                ..
            }
        ));
        assert_eq!(event.scope().unwrap().turn_id().unwrap().as_str(), "turn-1");
        let request = RequestId::String("mcp-approval".into());
        assert_rejected(&mut codec, CodexError::DecisionUnavailable, |codec| {
            codec.respond_approval(&request, ApprovalDecision::AcceptForSession)
        });
        let action = match decision {
            ApprovalDecision::Accept => "accept",
            ApprovalDecision::Decline => "decline",
            _ => "cancel",
        };
        assert_eq!(
            codec
                .respond_approval(&request, decision)
                .unwrap()
                .as_value(),
            &json!({"id":"mcp-approval","result":{"action":action,"content":null,"_meta":null}})
        );
        assert_rejected(&mut codec, CodexError::UnknownServerRequest, |codec| {
            codec.respond_approval(&request, decision)
        });
    }
}

#[test]
fn arbitrary_forms_urls_and_unscoped_mcp_elicitations_remain_unsupported() {
    for (field, value) in [
        ("mode", json!("url")),
        ("mode", json!("openai/form")),
        ("turnId", Value::Null),
        (
            "requestedSchema",
            json!({"type":"object","properties":{"secret":{"type":"string"}}}),
        ),
        (
            "_meta",
            json!({"codex_approval_kind":"browser_auth","tool_params":{}}),
        ),
        ("_meta", json!({"codex_approval_kind":"mcp_tool_call"})),
    ] {
        let mut codec = active();
        let mut frame = mcp_tool_approval();
        frame["params"][field] = value;
        let event = codec.ingest(frame).unwrap();
        assert!(matches!(event, CodexEvent::UnsupportedRequest { .. }));
        let request = RequestId::String("mcp-approval".into());
        assert_rejected(&mut codec, CodexError::NotApprovalRequest, |codec| {
            codec.respond_approval(&request, ApprovalDecision::Accept)
        });
        assert_eq!(
            codec.reject_unsupported(&request).unwrap().as_value()["error"]["code"],
            -32601
        );
    }
    for (field, value, error) in [
        ("threadId", "foreign-thread", CodexError::ThreadMismatch),
        ("turnId", "foreign-turn", CodexError::TurnMismatch),
    ] {
        let mut codec = active();
        let mut frame = mcp_tool_approval();
        frame["params"][field] = json!(value);
        assert_rejected(&mut codec, error, |codec| codec.ingest(frame));
    }
}

#[test]
fn handshake_is_ordered_once_and_preserves_native_configuration() {
    let mut codec = CodexProtocol::default();
    assert_eq!(codec.state(), ConnectionState::Fresh);
    assert!(codec.native_session_id().is_none());
    assert_rejected(&mut codec, CodexError::InvalidState, |codec| {
        codec.initialized()
    });
    assert_rejected(&mut codec, CodexError::InvalidState, |codec| {
        codec.start_thread(id(9), "D:/lab")
    });
    let initialize = codec.initialize(id(1), client()).unwrap();
    assert_eq!(
        initialize.into_value(),
        json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"prismlab","title":"PrismLab","version":"0.1.0"}}})
    );
    assert_eq!(codec.state(), ConnectionState::Initializing);
    assert_rejected(&mut codec, CodexError::InvalidState, |codec| {
        codec.initialize(id(9), client())
    });
    assert_rejected(&mut codec, CodexError::InvalidState, |codec| {
        codec.initialized()
    });
    let event = codec.ingest(lifecycle()[0].clone()).unwrap();
    assert!(matches!(event, CodexEvent::InitializationAccepted { .. }));
    assert!(event.scope().is_none());
    assert_eq!(codec.state(), ConnectionState::AwaitingInitialized);
    assert_eq!(
        codec.initialized().unwrap().as_value(),
        &json!({"method":"initialized","params":{}})
    );
    assert_eq!(codec.state(), ConnectionState::Ready);
    assert_rejected(&mut codec, CodexError::InvalidState, |codec| {
        codec.initialized()
    });
    assert_rejected(&mut codec, CodexError::ThreadNotBound, |codec| {
        codec.start_turn(id(9), "task")
    });
    let request = codec.start_thread(id(2), "D:/synthetic-workspace").unwrap();
    assert_eq!(
        request.as_value(),
        &json!({"id":2,"method":"thread/start","params":{"cwd":"D:/synthetic-workspace"}})
    );
    assert!(codec.native_session_id().is_none());
}

#[test]
fn fixture_lifecycle_separates_requests_native_events_and_lab_completion() {
    let values = lifecycle();
    let mut codec = ready();
    codec.start_thread(id(2), "D:/synthetic-workspace").unwrap();
    let established = codec.ingest(values[1].clone()).unwrap();
    assert!(matches!(
        established,
        CodexEvent::ThreadEstablished {
            resumed: false,
            ready_for_new_turn: true,
            ..
        }
    ));
    assert_eq!(codec.native_session_id().unwrap().as_str(), "thread-1");
    assert_eq!(
        established.scope().unwrap().native_session_id().as_str(),
        "thread-1"
    );
    assert!(established.scope().unwrap().turn_id().is_none());
    let started = codec.ingest(values[2].clone()).unwrap();
    assert!(matches!(
        started,
        CodexEvent::Notification {
            kind: NotificationKind::ThreadStarted,
            ..
        }
    ));
    let start = codec.start_turn(id(3), "Synthetic task").unwrap();
    assert_eq!(
        start.as_value(),
        &json!({"id":3,"method":"turn/start","params":{"threadId":"thread-1","input":[{"type":"text","text":"Synthetic task"}]}})
    );
    assert!(codec.active_turn_id().is_none());
    assert!(matches!(
        codec.ingest(values[3].clone()).unwrap(),
        CodexEvent::TurnStartAccepted { .. }
    ));
    for (index, kind) in [
        (4, NotificationKind::TurnStarted),
        (5, NotificationKind::AgentMessageDelta),
        (6, NotificationKind::ItemCompleted),
        (7, NotificationKind::TurnCompleted(TurnOutcome::Completed)),
    ] {
        let event = codec.ingest(values[index].clone()).unwrap();
        assert!(matches!(event, CodexEvent::Notification { kind: actual, .. } if actual == kind));
        assert_eq!(event.scope().unwrap().turn_id().unwrap().as_str(), "turn-1");
        assert_eq!(event.payload().as_value(), &values[index]);
    }
    assert!(codec.active_turn_id().is_none());
    codec
        .start_turn(id(4), "Next separately authorized task")
        .unwrap();
}

#[test]
fn exact_resume_does_not_use_tree_root_path_history_or_latest_session() {
    let mut codec = ready();
    let native = NativeSessionId::new("registered-thread").unwrap();
    let request = codec
        .resume_thread(RequestId::String("resume".into()), native)
        .unwrap();
    assert_eq!(
        request.as_value(),
        &json!({"id":"resume","method":"thread/resume","params":{"threadId":"registered-thread"}})
    );
    assert_rejected(&mut codec, CodexError::ThreadMismatch, |codec| {
        codec.ingest(json!({"id":"resume","result":{"thread":{"id":"foreign-thread"}}}))
    });
    let event = codec.ingest(json!({"id":"resume","result":{"thread":{"id":"registered-thread","sessionId":"different-tree-root","status":{"type":"idle"},"turns":[]}}})).unwrap();
    assert!(matches!(
        event,
        CodexEvent::ThreadEstablished { resumed: true, .. }
    ));
    assert_eq!(
        codec.native_session_id().unwrap().as_str(),
        "registered-thread"
    );
    let turn = codec.start_turn(id(7), "task").unwrap();
    assert_eq!(turn.as_value()["params"]["threadId"], "registered-thread");
    assert_rejected(&mut codec, CodexError::ThreadAlreadyBound, |codec| {
        codec.start_thread(id(8), "D:/other")
    });
}

#[test]
fn resumed_active_turn_can_be_interrupted_but_not_silently_steered() {
    let mut codec = ready();
    codec
        .resume_thread(id(2), NativeSessionId::new("thread-1").unwrap())
        .unwrap();
    let event = codec.ingest(json!({"id":2,"result":{"thread":{"id":"thread-1","status":{"type":"active","activeFlags":[]},"turns":[{"id":"past","status":"completed"},{"id":"turn-1","status":"inProgress"}]}}})).unwrap();
    assert!(matches!(
        event,
        CodexEvent::ThreadEstablished {
            active_turn: Some(_),
            ready_for_new_turn: false,
            ..
        }
    ));
    assert_eq!(codec.active_turn_id().unwrap().as_str(), "turn-1");
    assert_rejected(&mut codec, CodexError::TurnAlreadyActive, |codec| {
        codec.start_turn(id(3), "not a steer")
    });
    assert_eq!(
        codec.interrupt(id(3)).unwrap().as_value()["params"]["turnId"],
        "turn-1"
    );
}

#[test]
fn resume_status_before_response_does_not_bind_or_poison_the_registered_thread() {
    let mut codec = ready();
    codec
        .resume_thread(id(2), NativeSessionId::new("thread-1").unwrap())
        .unwrap();
    let pending = codec.clone();
    // Codex rust-v0.163.0 (83086188): cold resume upserts the watched
    // thread before replying, broadcasting thread/status/changed first.
    for status in ["notLoaded", "active", "systemError", "idle"] {
        let event = codec
            .ingest(json!({"method":"thread/status/changed","params":{
                "threadId":"thread-1","status":{"type":status}},"emittedAtMs":1234}))
            .unwrap();
        assert!(matches!(
            event,
            CodexEvent::Notification {
                kind: NotificationKind::ThreadStatusChanged(_),
                ..
            }
        ));
        assert_eq!(
            event.scope().unwrap().native_session_id().as_str(),
            "thread-1"
        );
        assert_eq!(codec, pending, "a notification is not a resume response");
        assert_rejected(&mut codec, CodexError::ThreadNotBound, |codec| {
            codec.start_turn(id(3), "not admitted before the response")
        });
    }
    let event = codec
        .ingest(json!({"id":2,"result":{"thread":{"id":"thread-1",
            "status":{"type":"idle"},"turns":[{"id":"old-failed","status":"failed"}]}}}))
        .unwrap();
    assert!(matches!(
        event,
        CodexEvent::ThreadEstablished {
            resumed: true,
            active_turn: None,
            ready_for_new_turn: true,
            ..
        }
    ));
    codec.start_turn(id(3), "new authorized input").unwrap();
    codec
        .ingest(json!({"id":3,"result":{"turn":{"id":"new-turn","status":"inProgress"}}}))
        .unwrap();
    let running = codec.clone();
    codec.ingest(completion("old-failed", "failed")).unwrap();
    assert_eq!(codec, running, "old history must not change the new turn");
}

#[test]
fn resume_status_before_response_requires_its_exact_pending_identity_and_valid_status() {
    let status = |thread: &str, state: Value| json!({"method":"thread/status/changed","params":{"threadId":thread,"status":state}});
    let mut codec = ready();
    assert_rejected(&mut codec, CodexError::ThreadNotBound, |codec| {
        codec.ingest(status("thread-1", json!({"type":"idle"})))
    });
    codec
        .resume_thread(id(2), NativeSessionId::new("thread-1").unwrap())
        .unwrap();
    assert_rejected(&mut codec, CodexError::ThreadMismatch, |codec| {
        codec.ingest(status("another-thread", json!({"type":"idle"})))
    });
    for state in [Value::Null, json!({"type":"future"}), json!("idle")] {
        assert_rejected(&mut codec, CodexError::MalformedMessage, |codec| {
            codec.ingest(status("thread-1", state))
        });
    }
    // This is not a blanket allowance for other pre-response notifications.
    assert_rejected(&mut codec, CodexError::ThreadNotBound, |codec| {
        codec.ingest(json!({"method":"turn/started","params":{
            "threadId":"thread-1","turn":{"id":"old","status":"inProgress"}}}))
    });
    codec
        .ingest(status("thread-1", json!({"type":"idle"})))
        .unwrap();
    // The response remains authoritative; an earlier idle notification
    // cannot supply state missing from it or complete a rejected resume.
    let mut rejected = codec.clone();
    rejected
        .ingest(json!({"id":2,"error":{"code":-32000,"message":"resume rejected"}}))
        .unwrap();
    assert_rejected(&mut rejected, CodexError::ThreadNotBound, |codec| {
        codec.ingest(status("thread-1", json!({"type":"idle"})))
    });
    codec
        .ingest(json!({"id":2,"result":{"thread":{"id":"thread-1"}}}))
        .unwrap();
    assert_rejected(&mut codec, CodexError::ThreadNeedsReconciliation, |codec| {
        codec.start_turn(id(3), "missing response state")
    });
    let mut starting = ready();
    starting
        .start_thread(id(2), "D:/synthetic-workspace")
        .unwrap();
    assert_rejected(&mut starting, CodexError::ThreadNotBound, |codec| {
        codec.ingest(status("thread-1", json!({"type":"idle"})))
    });
}

#[test]
fn missing_resume_runtime_state_requires_an_idle_observation() {
    let mut codec = ready();
    codec
        .resume_thread(id(2), NativeSessionId::new("thread-1").unwrap())
        .unwrap();
    codec
        .ingest(json!({"id":2,"result":{"thread":{"id":"thread-1"}}}))
        .unwrap();
    assert_rejected(&mut codec, CodexError::ThreadNeedsReconciliation, |codec| {
        codec.start_turn(id(3), "task")
    });
    for (status, state) in [
        ("notLoaded", ThreadState::NotLoaded),
        ("systemError", ThreadState::SystemError),
        ("active", ThreadState::Active),
        ("idle", ThreadState::Idle),
    ] {
        let event = codec.ingest(json!({"method":"thread/status/changed","params":{"threadId":"thread-1","status":{"type":status}}})).unwrap();
        assert!(
            matches!(event, CodexEvent::Notification { kind: NotificationKind::ThreadStatusChanged(actual), .. } if actual == state)
        );
        assert!(event.scope().unwrap().turn_id().is_none());
    }
    codec.start_turn(id(3), "task").unwrap();
}

#[test]
fn contradictory_resume_state_does_not_bind_a_thread() {
    let mut codec = ready();
    codec
        .resume_thread(id(2), NativeSessionId::new("thread-1").unwrap())
        .unwrap();
    for (extra, error) in [
        (json!({"turns":{}}), CodexError::MalformedMessage),
        (
            json!({"status":{"type":"future"}}),
            CodexError::MalformedMessage,
        ),
        (
            json!({"turns":[{"id":"a","status":"future"}]}),
            CodexError::UnsupportedTurnStatus,
        ),
        (
            json!({"turns":[{"id":"a","status":"inProgress"},{"id":"b","status":"inProgress"}]}),
            CodexError::TurnMismatch,
        ),
        (
            json!({"status":{"type":"idle"},"turns":[{"id":"a","status":"inProgress"}]}),
            CodexError::MalformedMessage,
        ),
    ] {
        let mut thread = extra;
        thread["id"] = json!("thread-1");
        assert_rejected(&mut codec, error, |codec| {
            codec.ingest(json!({"id":2,"result":{"thread":thread}}))
        });
    }
}

#[test]
fn resume_history_preserves_each_terminal_outcome_and_refuses_stale_execution() {
    for (status, outcome) in [
        ("completed", TurnOutcome::Completed),
        ("interrupted", TurnOutcome::Interrupted),
        ("failed", TurnOutcome::Failed),
    ] {
        let mut codec = ready();
        codec
            .resume_thread(id(2), NativeSessionId::new("thread-1").unwrap())
            .unwrap();
        codec.ingest(json!({"id":2,"result":{"thread":{"id":"thread-1","status":{"type":"idle"},"turns":[{"id":"old","status":status}]}}})).unwrap();
        let restored = codec.clone();
        let late_start = json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"old","status":"inProgress"}}});
        let fact = codec.ingest(late_start.clone()).unwrap();
        assert_eq!(fact.scope().unwrap().turn_id().unwrap().as_str(), "old");
        assert_eq!(
            codec, restored,
            "a late start cannot revive restored history"
        );

        for method in [
            "item/commandExecution/requestApproval",
            "item/fileChange/requestApproval",
        ] {
            assert_rejected(&mut codec, CodexError::TurnEnded, |codec| {
                codec.ingest(json!({"id":90,"method":method,"params":{"threadId":"thread-1","turnId":"old","itemId":"old-tool"}}))
            });
            assert_rejected(&mut codec, CodexError::UnknownServerRequest, |codec| {
                codec.respond_approval(&id(90), ApprovalDecision::Accept)
            });
        }

        let duplicate_end = codec.ingest(completion("old", status)).unwrap();
        assert!(
            matches!(duplicate_end, CodexEvent::Notification { kind: NotificationKind::TurnCompleted(actual), .. } if actual == outcome)
        );
        assert_eq!(codec, restored);
        let conflicting = if status == "failed" {
            "completed"
        } else {
            "failed"
        };
        assert_rejected(&mut codec, CodexError::ConflictingTurnOutcome, |codec| {
            codec.ingest(completion("old", conflicting))
        });

        codec.start_turn(id(3), "new authorized work").unwrap();
        codec.ingest(completion("old", status)).unwrap();
        assert_rejected(&mut codec, CodexError::TurnEnded, |codec| {
            codec.ingest(json!({"id":3,"result":{"turn":{"id":"old","status":"inProgress"}}}))
        });
        // A rejected response does not consume the pending request or erase history.
        codec
            .ingest(json!({"id":3,"result":{"turn":{"id":"new","status":"inProgress"}}}))
            .unwrap();
        let running = codec.clone();
        let late_start = codec.ingest(late_start).unwrap();
        assert_eq!(
            late_start.scope().unwrap().turn_id().unwrap().as_str(),
            "old"
        );
        assert_eq!(codec, running);
        assert_eq!(codec.active_turn_id().unwrap().as_str(), "new");
    }
}

#[test]
fn inconsistent_resume_history_is_rejected_atomically_in_either_order() {
    let mut codec = ready();
    codec
        .resume_thread(id(2), NativeSessionId::new("thread-1").unwrap())
        .unwrap();
    for statuses in [
        ["completed", "failed"],
        ["failed", "interrupted"],
        ["interrupted", "completed"],
        ["completed", "inProgress"],
        ["inProgress", "completed"],
    ] {
        assert_rejected(&mut codec, CodexError::ConflictingTurnOutcome, |codec| {
            codec.ingest(json!({"id":2,"result":{"thread":{"id":"thread-1","status":{"type":"active"},"turns":[{"id":"valid-history","status":"completed"},{"id":"same","status":statuses[0]},{"id":"same","status":statuses[1]}]}}}))
        });
    }
    codec.ingest(json!({"id":2,"result":{"thread":{"id":"thread-1","status":{"type":"idle"},"turns":[{"id":"old","status":"completed"},{"id":"old","status":"completed"}]}}})).unwrap();
    assert!(codec.active_turn_id().is_none());
}

#[test]
fn interrupt_acknowledgment_is_not_turn_termination() {
    let mut codec = thread();
    assert_rejected(&mut codec, CodexError::TurnNotActive, |codec| {
        codec.interrupt(id(3))
    });
    codec.start_turn(id(3), "task").unwrap();
    codec.ingest(lifecycle()[3].clone()).unwrap();
    let request = codec.interrupt(id(4)).unwrap();
    assert_eq!(
        request.as_value(),
        &json!({"id":4,"method":"turn/interrupt","params":{"threadId":"thread-1","turnId":"turn-1"}})
    );
    assert_rejected(&mut codec, CodexError::OperationPending, |codec| {
        codec.interrupt(id(5))
    });
    let event = codec.ingest(json!({"id":4,"result":{}})).unwrap();
    assert!(matches!(event, CodexEvent::InterruptAccepted { .. }));
    assert_eq!(event.scope().unwrap().turn_id().unwrap().as_str(), "turn-1");
    assert!(codec.active_turn_id().is_some());
    codec.ingest(completion("turn-1", "interrupted")).unwrap();
    assert!(codec.active_turn_id().is_none());
}

#[test]
fn client_and_server_ids_preserve_type_direction_and_completed_id_reservations() {
    let mut codec = thread();
    assert_rejected(&mut codec, CodexError::DuplicateRequestId, |codec| {
        codec.start_turn(id(2), "task")
    });
    codec
        .start_turn(RequestId::String("2".into()), "task")
        .unwrap();
    assert_rejected(&mut codec, CodexError::UnexpectedResponse, |codec| {
        codec.ingest(json!({"id":2,"result":{"turn":{"id":"t","status":"inProgress"}}}))
    });
    codec
        .ingest(json!({"id":"2","result":{"turn":{"id":"turn-1","status":"inProgress"}}}))
        .unwrap();
    let mut approval = approvals()[0].clone();
    approval["id"] = json!("2");
    codec.ingest(approval.clone()).unwrap();
    codec
        .respond_approval(&RequestId::String("2".into()), ApprovalDecision::Accept)
        .unwrap();
    assert_rejected(&mut codec, CodexError::DuplicateRequestId, |codec| {
        codec.ingest(approval)
    });
    codec.ingest(completion("turn-1", "completed")).unwrap();
    assert_rejected(&mut codec, CodexError::DuplicateRequestId, |codec| {
        codec.start_turn(RequestId::String("2".into()), "task")
    });
}

#[test]
fn pending_operations_and_blank_inputs_do_not_consume_ids() {
    let mut fresh = CodexProtocol::new();
    for client in [
        ClientInfo {
            name: " ".into(),
            ..client()
        },
        ClientInfo {
            version: "\0".into(),
            ..client()
        },
        ClientInfo {
            title: Some("".into()),
            ..client()
        },
    ] {
        assert_rejected(&mut fresh, CodexError::InvalidInput, |codec| {
            codec.initialize(id(1), client)
        });
    }
    fresh
        .initialize(
            id(1),
            ClientInfo {
                title: None,
                ..client()
            },
        )
        .unwrap();
    let mut codec = ready();
    assert_rejected(&mut codec, CodexError::InvalidInput, |codec| {
        codec.start_thread(id(2), " ")
    });
    codec.start_thread(id(2), "D:/lab").unwrap();
    assert_rejected(&mut codec, CodexError::OperationPending, |codec| {
        codec.resume_thread(id(3), NativeSessionId::new("a").unwrap())
    });
    codec.ingest(lifecycle()[1].clone()).unwrap();
    assert_rejected(&mut codec, CodexError::InvalidInput, |codec| {
        codec.start_turn(id(3), "\0")
    });
    codec.start_turn(id(3), "task").unwrap();
    assert_rejected(&mut codec, CodexError::OperationPending, |codec| {
        codec.start_turn(id(4), "task")
    });
    let mut resumed = ready();
    resumed
        .resume_thread(id(2), NativeSessionId::new("a").unwrap())
        .unwrap();
    assert_rejected(&mut resumed, CodexError::OperationPending, |codec| {
        codec.start_thread(id(3), "D:/lab")
    });
}

#[test]
fn malformed_envelopes_are_rejected_without_echoing_content_or_mutation() {
    let mut codec = active();
    let invalid = [
        Value::Null,
        json!([]),
        json!(true),
        json!({}),
        json!({"method":5}),
        json!({"method":""}),
        json!({"method":"error","result":{}}),
        json!({"method":"error","error":{}}),
        json!({"id":99,"result":{},"error":{}}),
        json!({"id":99,"result":{},"params":{}}),
        json!({"id":99,"result":{},"jsonrpc":"1.0"}),
    ];
    for value in invalid {
        assert_rejected(&mut codec, CodexError::MalformedMessage, |codec| {
            codec.ingest(value)
        });
    }
    for bad_id in [
        Value::Null,
        json!(1.5),
        json!(true),
        json!([]),
        json!({}),
        json!(u64::MAX),
    ] {
        assert_rejected(&mut codec, CodexError::InvalidRequestId, |codec| {
            codec.ingest(json!({"id":bad_id,"result":{}}))
        });
    }
    assert_rejected(&mut codec, CodexError::UnexpectedResponse, |codec| {
        codec.ingest(json!({"id":-9,"result":{"secret":"private"}}))
    });
}

#[test]
fn malformed_responses_keep_matching_requests_available_for_reconciliation() {
    let mut codec = CodexProtocol::new();
    codec.initialize(id(1), client()).unwrap();
    for value in [
        json!({"id":1,"result":null}),
        json!({"id":1,"result":{}}),
        json!({"id":1,"error":{"code":1}}),
        json!({"id":1,"error":{"code":"bad","message":"private"}}),
    ] {
        assert_rejected(&mut codec, CodexError::MalformedMessage, |codec| {
            codec.ingest(value)
        });
    }
    codec.ingest(lifecycle()[0].clone()).unwrap();
    codec.initialized().unwrap();
    codec.start_thread(id(2), "D:/lab").unwrap();
    assert_rejected(&mut codec, CodexError::MalformedMessage, |codec| {
        codec.ingest(json!({"id":2,"result":{}}))
    });
    assert_rejected(&mut codec, CodexError::InvalidIdentity, |codec| {
        codec.ingest(json!({"id":2,"result":{"thread":{"id":" "}}}))
    });
    codec.ingest(lifecycle()[1].clone()).unwrap();
    codec.start_turn(id(3), "task").unwrap();
    assert_rejected(&mut codec, CodexError::MalformedMessage, |codec| {
        codec.ingest(json!({"id":3,"result":{}}))
    });
    assert_rejected(&mut codec, CodexError::UnsupportedTurnStatus, |codec| {
        codec.ingest(json!({"id":3,"result":{"turn":{"id":"turn-1","status":"future"}}}))
    });
    assert_rejected(&mut codec, CodexError::InvalidIdentity, |codec| {
        codec.ingest(json!({"id":3,"result":{"turn":{"id":"bad id","status":"inProgress"}}}))
    });
    codec.ingest(lifecycle()[3].clone()).unwrap();
}

#[test]
fn native_error_responses_are_consumed_facts_and_can_be_retried_with_new_ids() {
    let mut codec = CodexProtocol::new();
    codec.initialize(id(1), client()).unwrap();
    let error = codec.ingest(json!({"id":1,"error":{"code":-32001,"message":"PRIVATE_ERROR","data":{"token":"PRIVATE_TOKEN"}}})).unwrap();
    assert!(matches!(
        error,
        CodexEvent::RequestFailed {
            operation: ClientRequestKind::Initialize,
            code: -32001,
            ..
        }
    ));
    assert!(error.scope().is_none());
    assert_eq!(codec.state(), ConnectionState::Fresh);
    assert!(!format!("{error:?}").contains("PRIVATE"));
    assert_eq!(
        error.payload().as_value()["error"]["message"],
        "PRIVATE_ERROR"
    );
    assert_rejected(&mut codec, CodexError::DuplicateRequestId, |codec| {
        codec.initialize(id(1), client())
    });
    codec.initialize(id(7), client()).unwrap();
    codec
        .ingest(json!({"id":7,"result":{"userAgent":"synthetic"}}))
        .unwrap();
    codec.initialized().unwrap();
    codec.start_thread(id(2), "D:/lab").unwrap();
    codec
        .ingest(json!({"id":2,"error":{"code":-1,"message":"failure"}}))
        .unwrap();
    assert!(codec.native_session_id().is_none());
    codec.start_thread(id(8), "D:/lab").unwrap();
    codec
        .ingest(json!({"id":8,"result":{"thread":{"id":"thread-1"}}}))
        .unwrap();
    codec.start_turn(id(3), "task").unwrap();
    let error = codec
        .ingest(json!({"id":3,"error":{"code":-2,"message":"failure"}}))
        .unwrap();
    assert_eq!(
        error.scope().unwrap().native_session_id().as_str(),
        "thread-1"
    );
    assert!(error.scope().unwrap().turn_id().is_none());
    codec.start_turn(id(9), "task").unwrap();
    codec
        .ingest(json!({"id":9,"result":{"turn":{"id":"turn-1","status":"inProgress"}}}))
        .unwrap();
    codec.interrupt(id(10)).unwrap();
    let error = codec
        .ingest(json!({"id":10,"error":{"code":-3,"message":"failure"}}))
        .unwrap();
    assert_eq!(error.scope().unwrap().turn_id().unwrap().as_str(), "turn-1");
    assert!(codec.active_turn_id().is_some());
}

#[test]
fn observations_before_response_do_not_resurrect_a_completed_turn() {
    let mut codec = thread();
    codec.start_turn(id(3), "task").unwrap();
    codec.ingest(lifecycle()[4].clone()).unwrap();
    codec.ingest(completion("turn-1", "completed")).unwrap();
    codec.ingest(lifecycle()[3].clone()).unwrap();
    assert!(codec.active_turn_id().is_none());
    let once = codec.clone();
    codec.ingest(lifecycle()[4].clone()).unwrap();
    codec.ingest(completion("turn-1", "completed")).unwrap();
    assert_eq!(codec, once);
    assert_rejected(&mut codec, CodexError::ConflictingTurnOutcome, |codec| {
        codec.ingest(completion("turn-1", "failed"))
    });
    codec.start_turn(id(4), "next").unwrap();
    codec
        .ingest(json!({"id":4,"result":{"turn":{"id":"turn-2","status":"inProgress"}}}))
        .unwrap();
    codec.ingest(completion("turn-1", "completed")).unwrap();
    assert_eq!(codec.active_turn_id().unwrap().as_str(), "turn-2");
}

#[test]
fn foreign_thread_and_conflicting_active_turn_cannot_change_connection_state() {
    let mut codec = active();
    for mut value in [
        lifecycle()[4].clone(),
        lifecycle()[5].clone(),
        approvals()[0].clone(),
        approvals()[2].clone(),
    ] {
        value["params"]["threadId"] = json!("foreign-thread");
        assert_rejected(&mut codec, CodexError::ThreadMismatch, |codec| {
            codec.ingest(value)
        });
    }
    let mut value = lifecycle()[2].clone();
    value["params"]["thread"]["id"] = json!("foreign-thread");
    assert_rejected(&mut codec, CodexError::ThreadMismatch, |codec| {
        codec.ingest(value)
    });
    let mut value = lifecycle()[4].clone();
    value["params"]["turn"]["id"] = json!("other-turn");
    assert_rejected(&mut codec, CodexError::TurnMismatch, |codec| {
        codec.ingest(value)
    });
    let mut value = approvals()[0].clone();
    value["params"]["turnId"] = json!("other-turn");
    assert_rejected(&mut codec, CodexError::TurnMismatch, |codec| {
        codec.ingest(value)
    });
    let mut pending = thread();
    pending.start_turn(id(3), "task").unwrap();
    pending.ingest(lifecycle()[4].clone()).unwrap();
    assert_rejected(&mut pending, CodexError::TurnMismatch, |codec| {
        codec.ingest(json!({"id":3,"result":{"turn":{"id":"other-turn","status":"inProgress"}}}))
    });
}

#[test]
fn late_item_events_keep_their_actual_turn_scope_not_the_current_turn() {
    let mut codec = active();
    let mut late = lifecycle()[5].clone();
    late["params"]["turnId"] = json!("older-turn");
    let before = codec.clone();
    let event = codec.ingest(late).unwrap();
    assert_eq!(
        event.scope().unwrap().turn_id().unwrap().as_str(),
        "older-turn"
    );
    assert_eq!(codec, before);
}

#[test]
fn item_progress_and_transient_errors_are_not_completion() {
    let mut codec = active();
    for (method, kind, params) in [
        (
            "item/started",
            NotificationKind::ItemStarted,
            json!({"item":{"id":"item-1","type":"futureItem"}}),
        ),
        (
            "item/commandExecution/outputDelta",
            NotificationKind::CommandOutputDelta,
            json!({"itemId":"item-1","delta":"out"}),
        ),
        (
            "item/fileChange/outputDelta",
            NotificationKind::FileChangeOutputDelta,
            json!({"itemId":"item-1","delta":"patch"}),
        ),
        (
            "error",
            NotificationKind::Error { will_retry: true },
            json!({"error":{"message":"private"},"willRetry":true}),
        ),
        (
            "error",
            NotificationKind::Error { will_retry: false },
            json!({"error":{"message":"private"},"willRetry":false}),
        ),
    ] {
        let mut params = params;
        params["threadId"] = json!("thread-1");
        params["turnId"] = json!("turn-1");
        let event = codec
            .ingest(json!({"method":method,"params":params}))
            .unwrap();
        assert!(matches!(event, CodexEvent::Notification { kind: actual, .. } if actual == kind));
        assert!(!format!("{event:?}").contains("private"));
        assert!(codec.active_turn_id().is_some());
    }
    let event = codec.ingest(completion("turn-1", "failed")).unwrap();
    assert!(matches!(
        event,
        CodexEvent::Notification {
            kind: NotificationKind::TurnCompleted(TurnOutcome::Failed),
            ..
        }
    ));
}

#[test]
fn console_notifications_validate_scope_and_preserve_display_only_semantics() {
    for (method, kind, body) in [
        (
            "item/reasoning/summaryTextDelta",
            NotificationKind::ReasoningSummaryDelta,
            json!({"itemId":"reason-1","summaryIndex":0,"delta":"summary"}),
        ),
        (
            "item/reasoning/summaryPartAdded",
            NotificationKind::ReasoningSummaryPartAdded,
            json!({"itemId":"reason-1","summaryIndex":1}),
        ),
        (
            "item/reasoning/textDelta",
            NotificationKind::ReasoningTextDelta,
            json!({"itemId":"reason-1","contentIndex":0,"delta":"raw content for host to discard"}),
        ),
        (
            "turn/plan/updated",
            NotificationKind::PlanUpdated,
            json!({"plan":[{"step":"Read","status":"pending"},{"step":"Edit","status":"inProgress"},{"step":"Test","status":"completed"}]}),
        ),
        (
            "thread/tokenUsage/updated",
            NotificationKind::TokenUsageUpdated,
            json!({"tokenUsage":{"total":{"inputTokens":100},"last":{"inputTokens":10}}}),
        ),
    ] {
        let mut codec = active();
        let mut params = body;
        params["threadId"] = json!("thread-1");
        params["turnId"] = json!("turn-1");
        let before = codec.clone();
        let event = codec
            .ingest(json!({"method":method,"params":params}))
            .unwrap();
        assert!(matches!(event, CodexEvent::Notification { kind: actual, .. } if actual == kind));
        assert_eq!(event.scope().unwrap().turn_id().unwrap().as_str(), "turn-1");
        assert_eq!(codec, before, "console data must not start or end a turn");
        params["turnId"] = json!("previous-turn");
        let late = codec
            .ingest(json!({"method":method,"params":params}))
            .unwrap();
        assert_eq!(
            late.scope().unwrap().turn_id().unwrap().as_str(),
            "previous-turn"
        );
        params["threadId"] = json!("other-thread");
        assert_rejected(&mut codec, CodexError::ThreadMismatch, |codec| {
            codec.ingest(json!({"method":method,"params":params}))
        });
    }
}

#[test]
fn malformed_console_notifications_are_not_accepted_as_unknown() {
    for (method, body) in [
        (
            "item/reasoning/summaryTextDelta",
            json!({"itemId":"r","delta":"x"}),
        ),
        (
            "item/reasoning/summaryTextDelta",
            json!({"itemId":"r","summaryIndex":-1,"delta":"x"}),
        ),
        (
            "item/reasoning/summaryPartAdded",
            json!({"itemId":"r","summaryIndex":"0"}),
        ),
        (
            "item/reasoning/textDelta",
            json!({"itemId":"r","delta":"x"}),
        ),
        ("turn/plan/updated", json!({"plan":null})),
        (
            "turn/plan/updated",
            json!({"plan":[{"step":1,"status":"pending"}]}),
        ),
        (
            "turn/plan/updated",
            json!({"plan":[{"step":"x","status":"future"}]}),
        ),
        ("thread/tokenUsage/updated", json!({"tokenUsage":[]})),
        (
            "item/completed",
            json!({"item":{"id":"r","type":"reasoning","summary":[{"text":"unsupported"}]}}),
        ),
    ] {
        let mut codec = active();
        let mut params = body;
        params["threadId"] = json!("thread-1");
        params["turnId"] = json!("turn-1");
        assert_rejected(&mut codec, CodexError::InvalidDisplayData, |codec| {
            codec.ingest(json!({"method":method,"params":params}))
        });
    }
}

#[test]
fn token_usage_replay_without_turn_is_display_only_but_thread_validation_stays_strict() {
    let mut codec = active();
    for turn in [Value::Null, json!(""), json!(" ")] {
        assert_rejected(&mut codec, CodexError::InvalidDisplayData, |codec| {
            codec.ingest(json!({
            "method":"thread/tokenUsage/updated","params":{"threadId":"thread-1","turnId":turn,"tokenUsage":{}}
        }))
        });
    }
    assert_rejected(&mut codec, CodexError::ThreadMismatch, |codec| {
        codec.ingest(json!({
        "method":"thread/tokenUsage/updated","params":{"threadId":"foreign","turnId":"","tokenUsage":{}}
    }))
    });
    assert_rejected(&mut codec, CodexError::MalformedMessage, |codec| {
        codec.ingest(json!({
        "method":"thread/tokenUsage/updated","params":{"threadId":"thread-1","turnId":42,"tokenUsage":{}}
    }))
    });
    assert_eq!(
        CodexError::InvalidDisplayData.to_string(),
        "unsupported Codex console display data"
    );
    let mut resume = ready();
    resume
        .resume_thread(id(2), NativeSessionId::new("owned-thread").unwrap())
        .unwrap();
    assert_rejected(&mut resume, CodexError::InvalidDisplayData, |codec| {
        codec.ingest(json!({
        "method":"thread/tokenUsage/updated","params":{"threadId":"owned-thread","turnId":"history","tokenUsage":{}}
    }))
    });
    assert_rejected(&mut resume, CodexError::ThreadNotBound, |codec| {
        codec.ingest(json!({
        "method":"thread/tokenUsage/updated","params":{"threadId":"foreign-thread","turnId":"history","tokenUsage":{}}
    }))
    });
    let mut starting = ready();
    starting
        .start_thread(id(2), "D:/synthetic-workspace")
        .unwrap();
    for turn in [Value::Null, json!(""), json!("native-history")] {
        assert_rejected(&mut starting, CodexError::InvalidDisplayData, |codec| {
            codec.ingest(json!({
            "method":"thread/tokenUsage/updated","params":{"threadId":"native-new","turnId":turn,"tokenUsage":{}}
        }))
        });
    }
    starting.ingest(lifecycle()[1].clone()).unwrap();
    assert_rejected(&mut starting, CodexError::ThreadMismatch, |codec| {
        codec.ingest(json!({
        "method":"thread/tokenUsage/updated","params":{"threadId":"foreign","turnId":null,"tokenUsage":{}}
    }))
    });
}

#[test]
fn each_supported_approval_decision_is_explicit_and_single_use() {
    for (method, kind) in [
        (
            "item/commandExecution/requestApproval",
            ApprovalKind::CommandExecution,
        ),
        ("item/fileChange/requestApproval", ApprovalKind::FileChange),
    ] {
        for (decision, wire) in [
            (ApprovalDecision::Accept, "accept"),
            (ApprovalDecision::AcceptForSession, "acceptForSession"),
            (ApprovalDecision::Decline, "decline"),
            (ApprovalDecision::Cancel, "cancel"),
        ] {
            let mut codec = active();
            let request = json!({"id":1,"method":method,"params":{"threadId":"thread-1","turnId":"turn-1","itemId":"tool-1","startedAtMs":0}});
            let event = codec.ingest(request.clone()).unwrap();
            assert!(
                matches!(event, CodexEvent::ApprovalRequested { kind: actual, .. } if actual == kind)
            );
            assert_eq!(event.scope().unwrap().turn_id().unwrap().as_str(), "turn-1");
            assert_rejected(&mut codec, CodexError::NotApprovalRequest, |codec| {
                codec.reject_unsupported(&id(1))
            });
            let response = codec.respond_approval(&id(1), decision).unwrap();
            assert_eq!(
                response.as_value(),
                &json!({"id":1,"result":{"decision":wire}})
            );
            assert_rejected(&mut codec, CodexError::UnknownServerRequest, |codec| {
                codec.respond_approval(&id(1), decision)
            });
            assert_rejected(&mut codec, CodexError::DuplicateRequestId, |codec| {
                codec.ingest(request)
            });
            assert!(codec.active_turn_id().is_some());
        }
    }
}

#[test]
fn offered_decisions_are_enforced_and_unknown_policy_amendments_are_not_granted() {
    let mut codec = active();
    codec.ingest(approvals()[0].clone()).unwrap();
    let request = RequestId::String("command-approval".into());
    assert_rejected(&mut codec, CodexError::DecisionUnavailable, |codec| {
        codec.respond_approval(&request, ApprovalDecision::AcceptForSession)
    });
    codec
        .respond_approval(&request, ApprovalDecision::Decline)
        .unwrap();
    for offered in [
        json!([]),
        json!([{"acceptWithExecpolicyAmendment":{"execpolicy_amendment":["test"]}}]),
        json!(["futureDecision"]),
    ] {
        let mut codec = active();
        let mut value = approvals()[0].clone();
        value["params"]["availableDecisions"] = offered;
        codec.ingest(value).unwrap();
        assert_rejected(&mut codec, CodexError::DecisionUnavailable, |codec| {
            codec.respond_approval(&request, ApprovalDecision::Accept)
        });
    }
    let mut codec = active();
    let mut value = approvals()[0].clone();
    value["params"]["availableDecisions"] = Value::Null;
    codec.ingest(value).unwrap();
    codec
        .respond_approval(&request, ApprovalDecision::Cancel)
        .unwrap();
}

#[test]
fn resolved_or_ended_approval_requests_cannot_be_answered_later() {
    let values = approvals();
    let mut codec = active();
    codec.ingest(values[0].clone()).unwrap();
    codec.ingest(values[1].clone()).unwrap();
    let event = codec.ingest(values[2].clone()).unwrap();
    assert!(matches!(event, CodexEvent::RequestResolved { .. }));
    assert!(event.scope().unwrap().turn_id().is_none());
    assert_rejected(&mut codec, CodexError::UnknownServerRequest, |codec| {
        codec.respond_approval(
            &RequestId::String("command-approval".into()),
            ApprovalDecision::Accept,
        )
    });
    codec.ingest(completion("turn-1", "completed")).unwrap();
    assert_rejected(&mut codec, CodexError::UnknownServerRequest, |codec| {
        codec.respond_approval(&id(20), ApprovalDecision::Accept)
    });
    codec.ingest(values[3].clone()).unwrap();
    let mut late = values[1].clone();
    late["id"] = json!(21);
    assert_rejected(&mut codec, CodexError::TurnEnded, |codec| {
        codec.ingest(late)
    });
}

#[test]
fn a_resolution_observed_before_a_request_prevents_reopening_that_native_id() {
    let mut codec = active();
    codec.ingest(approvals()[2].clone()).unwrap();
    assert_rejected(&mut codec, CodexError::DuplicateRequestId, |codec| {
        codec.ingest(approvals()[0].clone())
    });
}

#[test]
fn unknown_notifications_and_requests_remain_visible_without_invented_scope() {
    let mut codec = active();
    let unknown = json!({"jsonrpc":"2.0","method":"private-method","params":{"threadId":"thread-1","turnId":"turn-1","secret":"PRIVATE"}});
    let before = codec.clone();
    let event = codec.ingest(unknown.clone()).unwrap();
    assert!(matches!(event, CodexEvent::UnknownNotification { .. }));
    assert!(event.scope().is_none());
    assert_eq!(event.payload().as_value(), &unknown);
    assert!(!format!("{event:?}").contains("PRIVATE"));
    assert_eq!(codec, before);
    let request = json!({"id":"unsupported","method":"item/permissions/requestApproval","params":{"threadId":"thread-1","turnId":"turn-1","permissions":{"network":true}}});
    let event = codec.ingest(request).unwrap();
    assert!(matches!(event, CodexEvent::UnsupportedRequest { .. }));
    assert!(event.scope().is_none());
    let request_id = RequestId::String("unsupported".into());
    assert_rejected(&mut codec, CodexError::NotApprovalRequest, |codec| {
        codec.respond_approval(&request_id, ApprovalDecision::Accept)
    });
    assert_eq!(
        codec.reject_unsupported(&request_id).unwrap().as_value(),
        &json!({"id":"unsupported","error":{"code":-32601,"message":"Method not supported by PrismLab"}})
    );
    assert_rejected(&mut codec, CodexError::UnknownServerRequest, |codec| {
        codec.reject_unsupported(&request_id)
    });
}

#[test]
fn malformed_known_notifications_never_degrade_to_unknown_or_default_success() {
    let mut codec = active();
    for (value, expected) in [
        (
            json!({"method":"turn/started"}),
            CodexError::MalformedMessage,
        ),
        (
            json!({"method":"turn/started","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"completed"}}}),
            CodexError::UnsupportedTurnStatus,
        ),
        (
            completion("turn-1", "inProgress"),
            CodexError::UnsupportedTurnStatus,
        ),
        (
            json!({"method":"item/agentMessage/delta","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"item-1","delta":4}}),
            CodexError::MalformedMessage,
        ),
        (
            json!({"method":"item/completed","params":{"threadId":"thread-1","turnId":"turn-1","item":{}}}),
            CodexError::MalformedMessage,
        ),
        (
            json!({"method":"item/started","params":{"threadId":"thread-1","turnId":"turn-1","item":{"id":" ","type":"x"}}}),
            CodexError::InvalidIdentity,
        ),
        (
            json!({"method":"error","params":{"threadId":"thread-1","turnId":"turn-1","error":{"message":"private"}}}),
            CodexError::MalformedMessage,
        ),
        (
            json!({"id":55,"method":"item/fileChange/requestApproval","params":{"threadId":"thread-1","turnId":"turn-1"}}),
            CodexError::MalformedMessage,
        ),
    ] {
        assert_rejected(&mut codec, expected, |codec| codec.ingest(value));
    }
    for bad in [json!({}), json!([12])] {
        let mut value = approvals()[0].clone();
        value["params"]["availableDecisions"] = bad;
        assert_rejected(&mut codec, CodexError::MalformedMessage, |codec| {
            codec.ingest(value)
        });
    }
    let mut fresh = CodexProtocol::new();
    assert_rejected(&mut fresh, CodexError::InvalidState, |codec| {
        codec.ingest(approvals()[0].clone())
    });
}

#[test]
fn debug_redacts_prompts_metadata_native_payloads_and_string_request_ids() {
    let metadata = ClientInfo {
        name: "PRIVATE".into(),
        title: None,
        version: "PRIVATE".into(),
    };
    assert!(!format!("{metadata:?}").contains("PRIVATE"));
    assert!(!format!("{:?}", RequestId::String("PRIVATE".into())).contains("PRIVATE"));
    assert!(format!("{:?}", id(5)).contains('5'));
    let mut codec = thread();
    let outbound = codec
        .start_turn(RequestId::String("PRIVATE".into()), "PRIVATE prompt")
        .unwrap();
    assert!(!format!("{outbound:?}").contains("PRIVATE"));
    assert!(!format!("{codec:?}").contains("PRIVATE"));
    assert_eq!(
        outbound.as_value()["params"]["input"][0]["text"],
        "PRIVATE prompt"
    );
    let turn = NativeTurnId::new("turn-1").unwrap();
    assert_eq!(turn.as_str(), "turn-1");
}

#[test]
fn codec_and_every_event_debug_redact_native_thread_turn_and_history_ids() {
    fn assert_redacted(value: &impl std::fmt::Debug) {
        for output in [format!("{value:?}"), format!("{value:#?}")] {
            assert!(!output.contains("PRIVATE"), "debug exposed native data");
        }
    }

    let mut codec = CodexProtocol::new();
    let mut events = Vec::new();
    codec.initialize(id(1), client()).unwrap();
    events.push(
        codec
            .ingest(json!({"id":1,"result":{"userAgent":"PRIVATE_AGENT"}}))
            .unwrap(),
    );
    codec.initialized().unwrap();
    codec
        .resume_thread(id(2), NativeSessionId::new("PRIVATE_THREAD").unwrap())
        .unwrap();
    assert_redacted(&codec);
    events.push(codec.ingest(json!({"id":2,"result":{"thread":{"id":"PRIVATE_THREAD","status":{"type":"active"},"turns":[{"id":"PRIVATE_COMPLETED","status":"completed"},{"id":"PRIVATE_INTERRUPTED","status":"interrupted"},{"id":"PRIVATE_FAILED","status":"failed"},{"id":"PRIVATE_ACTIVE","status":"inProgress"}]}}})).unwrap());
    assert_redacted(&codec);
    assert_eq!(
        codec.native_session_id().unwrap().as_str(),
        "PRIVATE_THREAD"
    );
    assert_eq!(codec.active_turn_id().unwrap().as_str(), "PRIVATE_ACTIVE");
    codec.interrupt(id(3)).unwrap();
    events.push(codec.ingest(json!({"id":3,"result":{}})).unwrap());
    events.push(codec.ingest(json!({"id":"PRIVATE_APPROVAL","method":"item/commandExecution/requestApproval","params":{"threadId":"PRIVATE_THREAD","turnId":"PRIVATE_ACTIVE","itemId":"PRIVATE_ITEM","command":"PRIVATE_COMMAND"}})).unwrap());
    assert_redacted(&codec);
    codec
        .respond_approval(
            &RequestId::String("PRIVATE_APPROVAL".into()),
            ApprovalDecision::Decline,
        )
        .unwrap();
    events.push(codec.ingest(json!({"method":"serverRequest/resolved","params":{"threadId":"PRIVATE_THREAD","requestId":"PRIVATE_APPROVAL"}})).unwrap());
    events.push(
        codec
            .ingest(json!({"id":"PRIVATE_UNSUPPORTED","method":"PRIVATE_METHOD"}))
            .unwrap(),
    );
    events.push(
        codec
            .ingest(json!({"method":"PRIVATE_NOTIFICATION"}))
            .unwrap(),
    );
    events.push(codec.ingest(json!({"method":"turn/completed","params":{"threadId":"PRIVATE_THREAD","turn":{"id":"PRIVATE_ACTIVE","status":"completed"}}})).unwrap());
    codec.start_turn(id(4), "PRIVATE_PROMPT").unwrap();
    events.push(
        codec
            .ingest(
                json!({"id":4,"result":{"turn":{"id":"PRIVATE_NEW_TURN","status":"inProgress"}}}),
            )
            .unwrap(),
    );
    codec.interrupt(id(5)).unwrap();
    events.push(
        codec
            .ingest(json!({"id":5,"error":{"code":-1,"message":"PRIVATE_ERROR"}}))
            .unwrap(),
    );
    for event in events {
        assert_redacted(&event);
        assert_redacted(event.payload());
    }
    assert_redacted(&codec);
}

#[test]
fn all_errors_are_stable_safe_diagnostics() {
    let errors = [
        CodexError::MalformedMessage,
        CodexError::InvalidRequestId,
        CodexError::InvalidIdentity,
        CodexError::InvalidInput,
        CodexError::InvalidState,
        CodexError::DuplicateRequestId,
        CodexError::UnexpectedResponse,
        CodexError::OperationPending,
        CodexError::ThreadAlreadyBound,
        CodexError::ThreadNotBound,
        CodexError::ThreadMismatch,
        CodexError::TurnNotActive,
        CodexError::TurnAlreadyActive,
        CodexError::ThreadNeedsReconciliation,
        CodexError::TurnMismatch,
        CodexError::TurnEnded,
        CodexError::UnsupportedTurnStatus,
        CodexError::ConflictingTurnOutcome,
        CodexError::UnknownServerRequest,
        CodexError::NotApprovalRequest,
        CodexError::DecisionUnavailable,
    ];
    for error in errors {
        assert!(!error.to_string().is_empty());
        assert!(std::error::Error::source(&error).is_none());
    }
}
