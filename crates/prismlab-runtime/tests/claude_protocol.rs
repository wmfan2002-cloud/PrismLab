use prismlab_domain::NativeSessionId;
use prismlab_runtime::{
    ScopedNativeEvent,
    claude::{
        ClaudeCodec, ClaudeError, ClaudeEvent, ControlOperation, InitializationState,
        NativeOutcome, PermissionDecision, UnassociatedReason, new_session_arguments,
        resume_arguments,
    },
};
use serde_json::{Value, json};

const SESSION: &str = "10000000-0000-4000-8000-000000000001";
const OTHER_SESSION: &str = "10000000-0000-4000-8000-000000000002";
const INPUT: &str = "20000000-0000-4000-8000-000000000001";
const OTHER_INPUT: &str = "20000000-0000-4000-8000-000000000002";
const PROMPT: &str = "Inspect the synthetic fixture.";

fn native_id(value: &str) -> NativeSessionId {
    NativeSessionId::new(value).unwrap()
}

fn new_codec() -> ClaudeCodec {
    ClaudeCodec::new(native_id(SESSION)).unwrap()
}

fn init_ack() -> Value {
    serde_json::from_str(include_str!("fixtures/claude/initialize-success.json")).unwrap()
}

fn echo() -> Value {
    serde_json::from_str(include_str!("fixtures/claude/input-echo.json")).unwrap()
}

fn permission() -> Value {
    serde_json::from_str(include_str!("fixtures/claude/permission.json")).unwrap()
}

fn result() -> Value {
    serde_json::from_str(include_str!("fixtures/claude/native-success.json")).unwrap()
}

fn ready_codec() -> ClaudeCodec {
    let mut codec = new_codec();
    codec.initialize("init-1").unwrap();
    codec.receive(init_ack()).unwrap();
    codec
}

fn prepared_codec() -> ClaudeCodec {
    let mut codec = ready_codec();
    codec.user_input(INPUT, PROMPT).unwrap();
    codec
}

fn active_codec() -> ClaudeCodec {
    let mut codec = prepared_codec();
    codec.receive(echo()).unwrap();
    codec
}

#[test]
fn permission_response_echo_is_exact_and_never_a_tool_completion() {
    for decision in [
        PermissionDecision::AllowOriginalInput,
        PermissionDecision::Deny {
            message: "not approved".into(),
            interrupt: false,
        },
    ] {
        let mut codec = active_codec();
        codec.receive(permission()).unwrap();
        let frame = codec
            .respond_permission("permission-1", decision)
            .unwrap()
            .into_value();
        let mut changed = frame.clone();
        changed["response"]["response"]["behavior"] = json!("other");
        assert_rejected(
            &mut codec,
            changed,
            ClaudeError::InvalidField("permission.response_echo"),
        );
        let echoed = codec.receive(frame.clone()).unwrap();
        assert!(
            matches!(echoed, ClaudeEvent::PermissionResponseEchoed { ref request_id } if request_id == "permission-1")
        );
        assert!(echoed.scope().is_none());
        assert_rejected(&mut codec, frame, ClaudeError::RequestAlreadyResolved);
        assert_eq!(
            codec
                .respond_permission("permission-1", PermissionDecision::AllowOriginalInput)
                .unwrap_err(),
            ClaudeError::RequestAlreadyResolved
        );
    }
}

fn assistant() -> Value {
    json!({"type":"assistant", "session_id":SESSION,
        "message":{"role":"assistant", "content":[{"type":"text", "text":"synthetic output"}]}})
}

fn stream() -> Value {
    json!({"type":"stream_event", "session_id":SESSION,
        "event":{"type":"message_start", "message":{"id":"msg-synthetic-1"}}})
}

fn system_init() -> Value {
    json!({"type":"system", "subtype":"init", "session_id":SESSION, "tools":["Read"]})
}

fn system_notice() -> Value {
    json!({"type":"system", "subtype":"session_state_changed", "session_id":SESSION, "state":"idle"})
}

fn tool_result() -> Value {
    json!({"type":"user", "session_id":SESSION,
        "message":{"role":"user", "content":[{"type":"tool_result", "tool_use_id":"tool-1", "content":"ok"}]}})
}

fn assert_rejected(codec: &mut ClaudeCodec, frame: Value, expected: ClaudeError) {
    let before = codec.clone();
    assert_eq!(codec.receive(frame).unwrap_err(), expected);
    assert_eq!(*codec, before);
}

#[test]
fn session_selectors_are_exact_and_validate_uuid_syntax() {
    assert_eq!(
        resume_arguments(&native_id(SESSION)).unwrap(),
        ["--resume", SESSION]
    );
    assert_eq!(
        new_session_arguments(&native_id(SESSION)).unwrap(),
        ["--session-id", SESSION]
    );
    let uppercase = "ABCDEF01-ABCD-4000-8000-ABCDEF012345";
    assert_eq!(
        resume_arguments(&native_id(uppercase)).unwrap()[1],
        uppercase
    );
    for invalid in [
        "latest",
        "--continue",
        "../session.jsonl",
        "10000000000040008000000000000001",
        "10000000-0000-4000-8000-00000000000z",
        "10000000_0000-4000-8000-000000000001",
    ] {
        let id = native_id(invalid);
        assert_eq!(
            ClaudeCodec::new(id.clone()).unwrap_err(),
            ClaudeError::InvalidSessionId
        );
        assert_eq!(resume_arguments(&id), Err(ClaudeError::InvalidSessionId));
        assert_eq!(
            new_session_arguments(&id),
            Err(ClaudeError::InvalidSessionId)
        );
    }
}

#[test]
fn explicit_next_input_preserves_single_input_entry_and_requires_result() {
    let mut codec = ready_codec();
    let before = codec.clone();
    assert_eq!(
        codec.next_user_input(OTHER_INPUT, "next"),
        Err(ClaudeError::NoActiveInput)
    );
    assert_eq!(codec, before);
    codec.user_input(INPUT, PROMPT).unwrap();
    let before = codec.clone();
    assert_eq!(
        codec.next_user_input(OTHER_INPUT, "next"),
        Err(ClaudeError::InputNotFinished)
    );
    assert_eq!(codec, before);
    codec.receive(echo()).unwrap();
    codec.receive(result()).unwrap();
    assert_eq!(
        codec.user_input(OTHER_INPUT, "next"),
        Err(ClaudeError::InputAlreadyPrepared)
    );
    for (id, text, expected) in [
        (INPUT, "next", ClaudeError::DuplicateInput),
        ("not-a-uuid", "next", ClaudeError::InvalidField("uuid")),
        (
            OTHER_INPUT,
            "  ",
            ClaudeError::InvalidField("message.content"),
        ),
    ] {
        let before = codec.clone();
        assert_eq!(codec.next_user_input(id, text), Err(expected));
        assert_eq!(codec, before);
    }
    let input = codec.next_user_input(OTHER_INPUT, "next").unwrap();
    assert_eq!(input.as_value()["uuid"], OTHER_INPUT);
    assert!(matches!(
        codec.receive(assistant()).unwrap(),
        ClaudeEvent::Unassociated {
            reason: UnassociatedReason::AwaitingInputEcho,
            ..
        }
    ));
    let mut next_echo = echo();
    next_echo["uuid"] = json!(OTHER_INPUT);
    next_echo["message"]["content"] = json!("next");
    assert!(
        matches!(codec.receive(next_echo).unwrap(), ClaudeEvent::InputAcknowledged { message_id, .. } if message_id == OTHER_INPUT)
    );
    assert!(matches!(
        codec.receive(assistant()).unwrap(),
        ClaudeEvent::Assistant { .. }
    ));
}

#[test]
fn next_input_cannot_abandon_a_pending_native_permission() {
    let mut codec = active_codec();
    codec.receive(permission()).unwrap();
    codec.receive(result()).unwrap();
    let before = codec.clone();
    assert_eq!(
        codec.next_user_input(OTHER_INPUT, "next"),
        Err(ClaudeError::InputNotFinished)
    );
    assert_eq!(codec, before);
}

#[test]
fn initialization_is_a_correlated_control_handshake_not_input_delivery() {
    let mut codec = new_codec();
    assert_eq!(codec.initialization_state(), InitializationState::New);
    assert_eq!(
        codec.user_input(INPUT, PROMPT).unwrap_err(),
        ClaudeError::NotInitialized
    );
    let frame = codec.initialize("init-1").unwrap();
    assert_eq!(
        frame.as_value(),
        &json!({"type":"control_request", "request_id":"init-1", "request":{"subtype":"initialize"}})
    );
    assert_eq!(frame.clone().into_value(), *frame.as_value());
    assert_eq!(codec.initialization_state(), InitializationState::Requested);
    assert_eq!(
        codec.user_input(INPUT, PROMPT).unwrap_err(),
        ClaudeError::NotInitialized
    );
    let event = codec.receive(init_ack()).unwrap();
    assert!(matches!(
        event,
        ClaudeEvent::ControlSucceeded {
            operation: ControlOperation::Initialize,
            ..
        }
    ));
    assert!(event.scope().is_none());
    assert_eq!(codec.initialization_state(), InitializationState::Ready);
    let before = codec.clone();
    assert_eq!(
        codec.initialize("another").unwrap_err(),
        ClaudeError::InitializationAlreadyRequested
    );
    assert_eq!(codec, before);
    assert_rejected(&mut codec, init_ack(), ClaudeError::RequestAlreadyResolved);
}

#[test]
fn malformed_initialization_has_no_partial_state_change() {
    for id in [
        "",
        " ",
        "with space",
        "tab\tid",
        "line\nid",
        "control\u{7}id",
    ] {
        let mut codec = new_codec();
        let before = codec.clone();
        assert_eq!(
            codec.initialize(id).unwrap_err(),
            ClaudeError::InvalidField("request_id")
        );
        assert_eq!(codec, before);
    }
    let mut codec = new_codec();
    codec.initialize("init-1").unwrap();
    for (frame, error) in [
        (
            json!({"type":"control_response"}),
            ClaudeError::InvalidField("response"),
        ),
        (
            json!({"type":"control_response", "response":[]}),
            ClaudeError::InvalidField("response"),
        ),
        (
            json!({"type":"control_response", "response":{"subtype":"success"}}),
            ClaudeError::InvalidField("request_id"),
        ),
        (
            json!({"type":"control_response", "response":{"request_id":"other", "subtype":"success", "response":{}}}),
            ClaudeError::UnknownRequestId,
        ),
        (
            json!({"type":"control_response", "response":{"request_id":"init-1", "subtype":"success"}}),
            ClaudeError::InvalidField("response"),
        ),
        (
            json!({"type":"control_response", "response":{"request_id":"init-1", "subtype":"success", "response":null}}),
            ClaudeError::InvalidField("response"),
        ),
        (
            json!({"type":"control_response", "response":{"request_id":"init-1", "subtype":"future"}}),
            ClaudeError::InvalidField("response.subtype"),
        ),
        (
            json!({"type":"control_response", "response":{"request_id":"init-1", "subtype":"error", "error":{}}}),
            ClaudeError::InvalidField("response.error"),
        ),
    ] {
        assert_rejected(&mut codec, frame, error);
    }
    codec.receive(init_ack()).unwrap();
    assert_eq!(codec.initialization_state(), InitializationState::Ready);
}

#[test]
fn native_initialize_rejection_is_a_retained_fact_and_disallows_input() {
    let mut codec = new_codec();
    codec.initialize("init-1").unwrap();
    let rejection = json!({"type":"control_response", "response":{"request_id":"init-1", "subtype":"error", "error":"synthetic-private-error"}});
    let event = codec.receive(rejection.clone()).unwrap();
    assert!(event.scope().is_none());
    assert!(!format!("{event:?}").contains("synthetic-private-error"));
    match event {
        ClaudeEvent::ControlFailed {
            operation: ControlOperation::Initialize,
            response,
            ..
        } => assert_eq!(response.into_value(), rejection),
        other => panic!("unexpected event: {other:?}"),
    }
    assert_eq!(codec.initialization_state(), InitializationState::Rejected);
    let before = codec.clone();
    assert_eq!(
        codec.user_input(INPUT, PROMPT).unwrap_err(),
        ClaudeError::NotInitialized
    );
    assert_eq!(
        codec.interrupt("interrupt-1").unwrap_err(),
        ClaudeError::NotInitialized
    );
    assert_eq!(codec, before);
}

#[test]
fn system_init_neither_satisfies_handshake_nor_associates_a_run() {
    let mut codec = new_codec();
    let event = codec.receive(system_init()).unwrap();
    assert!(matches!(event, ClaudeEvent::SessionInitialized { .. }));
    assert!(event.scope().is_none());
    assert_eq!(codec.initialization_state(), InitializationState::New);
    assert_eq!(
        codec.user_input(INPUT, PROMPT).unwrap_err(),
        ClaudeError::NotInitialized
    );
    assert!(
        active_codec()
            .receive(system_init())
            .unwrap()
            .scope()
            .is_none()
    );
}

#[test]
fn structured_input_preserves_text_and_only_prepares_one_input() {
    let mut codec = ready_codec();
    for (id, text, error) in [
        ("not-a-uuid", PROMPT, ClaudeError::InvalidField("uuid")),
        (INPUT, "", ClaudeError::InvalidField("message.content")),
        (INPUT, " \n\t", ClaudeError::InvalidField("message.content")),
    ] {
        let before = codec.clone();
        assert_eq!(codec.user_input(id, text).unwrap_err(), error);
        assert_eq!(codec, before);
    }
    let text = "A synthetic secret\n含中文、引号\"和换行";
    let frame = codec.user_input(INPUT, text).unwrap();
    assert_eq!(
        frame.as_value(),
        &json!({"type":"user", "uuid":INPUT, "session_id":SESSION,
        "parent_tool_use_id":null, "message":{"role":"user", "content":text}})
    );
    assert!(!format!("{frame:?} {codec:?}").contains(text));
    let before = codec.clone();
    assert_eq!(
        codec.user_input(OTHER_INPUT, "second").unwrap_err(),
        ClaudeError::InputAlreadyPrepared
    );
    assert_eq!(codec, before);
}

#[test]
fn exact_echo_establishes_input_scope_without_a_fabricated_turn_id() {
    for content in [json!(PROMPT), json!([{"type":"text", "text":PROMPT}])] {
        let mut codec = prepared_codec();
        let mut frame = echo();
        frame["message"]["content"] = content;
        let event = codec.receive(frame.clone()).unwrap();
        assert!(
            matches!(event, ClaudeEvent::InputAcknowledged {ref message_id, ..} if message_id == INPUT)
        );
        let scope = event.scope().unwrap();
        assert_eq!(scope.native_session_id(), &native_id(SESSION));
        assert!(scope.turn_id().is_none());
        let after = codec.clone();
        assert_eq!(codec.receive(frame).unwrap(), event);
        assert_eq!(codec, after);
    }
}

#[test]
fn historical_result_is_preserved_without_ending_the_prepared_input() {
    let mut codec = prepared_codec();
    let before = codec.clone();
    let event = codec.receive(result()).unwrap();
    assert_eq!(codec, before);
    assert!(event.scope().is_none());
    match event {
        ClaudeEvent::Unassociated {
            reason: UnassociatedReason::AwaitingInputEcho,
            payload,
        } => assert_eq!(payload.into_value(), result()),
        other => panic!("unexpected event: {other:?}"),
    }
    codec.receive(echo()).unwrap();
    assert!(matches!(
        codec.receive(result()).unwrap(),
        ClaudeEvent::NativeResult {
            outcome: NativeOutcome::Success,
            ..
        }
    ));
}

#[test]
fn missing_or_wrong_echo_cannot_be_replaced_by_similar_content_or_tool_output() {
    let mut codec = prepared_codec();
    let mut wrong_id = echo();
    wrong_id["uuid"] = json!(OTHER_INPUT);
    let mut missing_id = echo();
    missing_id.as_object_mut().unwrap().remove("uuid");
    let mut missing_replay = echo();
    missing_replay.as_object_mut().unwrap().remove("isReplay");
    let mut nested = echo();
    nested["parent_tool_use_id"] = json!("nested-tool-1");
    for frame in [wrong_id, missing_id, missing_replay, nested, tool_result()] {
        let before = codec.clone();
        assert!(codec.receive(frame).unwrap().scope().is_none());
        assert_eq!(codec, before);
    }
    let mut wrong_content = echo();
    wrong_content["message"]["content"] = json!("same UUID, different input");
    assert_rejected(
        &mut codec,
        wrong_content,
        ClaudeError::InvalidField("message.content"),
    );
    let mut tool_content = echo();
    tool_content["message"]["content"] = json!([{"type":"tool_result", "content":PROMPT}]);
    assert_rejected(
        &mut codec,
        tool_content,
        ClaudeError::InvalidField("message.content"),
    );
    codec.receive(echo()).unwrap();
    let mut another = echo();
    another["uuid"] = json!(OTHER_INPUT);
    assert_rejected(&mut codec, another, ClaudeError::UnexpectedInput);
}

#[test]
fn malformed_user_frames_leave_the_input_boundary_unchanged() {
    let mut codec = prepared_codec();
    for (key, value, error) in [
        (
            "isReplay",
            json!("true"),
            ClaudeError::InvalidField("isReplay"),
        ),
        (
            "uuid",
            json!("not-a-uuid"),
            ClaudeError::InvalidField("uuid"),
        ),
        ("uuid", Value::Null, ClaudeError::InvalidField("uuid")),
        (
            "parent_tool_use_id",
            json!(" "),
            ClaudeError::InvalidField("parent_tool_use_id"),
        ),
        (
            "parent_tool_use_id",
            json!(5),
            ClaudeError::InvalidField("parent_tool_use_id"),
        ),
        (
            "message",
            json!({"role":"assistant", "content":PROMPT}),
            ClaudeError::InvalidField("message.role"),
        ),
        (
            "message",
            json!({"role":"user", "content":{}}),
            ClaudeError::InvalidField("message.content"),
        ),
        ("message", Value::Null, ClaudeError::InvalidField("message")),
    ] {
        let mut frame = echo();
        frame[key] = value;
        assert_rejected(&mut codec, frame, error);
    }
}

#[test]
fn native_activity_requires_echo_and_keeps_original_frame_fields() {
    for frame in [assistant(), stream(), system_notice(), tool_result()] {
        let mut before_echo = prepared_codec();
        assert!(
            before_echo
                .receive(frame.clone())
                .unwrap()
                .scope()
                .is_none()
        );
        let mut codec = active_codec();
        let event = codec.receive(frame.clone()).unwrap();
        assert_eq!(
            event.scope().unwrap().native_session_id(),
            &native_id(SESSION)
        );
        let payload = match event {
            ClaudeEvent::Assistant { payload, .. }
            | ClaudeEvent::Stream { payload, .. }
            | ClaudeEvent::System { payload, .. }
            | ClaudeEvent::User { payload, .. } => payload,
            other => panic!("unexpected event: {other:?}"),
        };
        assert_eq!(payload.into_value(), frame);
    }
}

#[test]
fn native_result_ends_attribution_but_not_a_lab_task_or_process() {
    let mut codec = active_codec();
    let event = codec.receive(result()).unwrap();
    assert!(matches!(
        event,
        ClaudeEvent::NativeResult {
            outcome: NativeOutcome::Success,
            ..
        }
    ));
    assert!(event.scope().is_some());
    for frame in [
        result(),
        assistant(),
        stream(),
        tool_result(),
        system_notice(),
    ] {
        let before = codec.clone();
        let event = codec.receive(frame).unwrap();
        assert!(matches!(
            event,
            ClaudeEvent::Unassociated {
                reason: UnassociatedReason::AfterNativeResult,
                ..
            }
        ));
        assert!(event.scope().is_none());
        assert_eq!(codec, before);
    }
    assert!(codec.receive(echo()).unwrap().scope().is_none());
    let before = codec.clone();
    assert_eq!(
        codec.user_input(OTHER_INPUT, PROMPT).unwrap_err(),
        ClaudeError::InputAlreadyPrepared
    );
    assert_eq!(
        codec.interrupt("interrupt-1").unwrap_err(),
        ClaudeError::NoActiveInput
    );
    assert_eq!(codec, before);
}

#[test]
fn native_failure_is_preserved_as_failure_not_a_protocol_parser_error() {
    let mut codec = active_codec();
    let frame: Value =
        serde_json::from_str(include_str!("fixtures/claude/native-failure.json")).unwrap();
    let event = codec.receive(frame.clone()).unwrap();
    assert!(event.scope().is_some());
    match event {
        ClaudeEvent::NativeResult {
            outcome: NativeOutcome::Failure,
            payload,
            ..
        } => assert_eq!(payload.into_value(), frame),
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
fn malformed_result_does_not_consume_input_attribution() {
    let mut codec = active_codec();
    for (key, value, error) in [
        (
            "is_error",
            Value::Null,
            ClaudeError::InvalidField("is_error"),
        ),
        (
            "subtype",
            json!("future_success"),
            ClaudeError::InvalidField("result.subtype"),
        ),
        ("subtype", json!(""), ClaudeError::InvalidField("subtype")),
        (
            "result",
            json!({"unexpected":"object"}),
            ClaudeError::InvalidField("result"),
        ),
        (
            "errors",
            json!("single error"),
            ClaudeError::InvalidField("errors"),
        ),
        (
            "errors",
            json!(["error", 7]),
            ClaudeError::InvalidField("errors"),
        ),
    ] {
        let mut frame = result();
        frame[key] = value;
        assert_rejected(&mut codec, frame, error);
    }
    assert!(matches!(
        codec.receive(result()).unwrap(),
        ClaudeEvent::NativeResult { .. }
    ));
}

#[test]
fn permission_without_wire_session_uses_only_the_confirmed_exclusive_input() {
    for (mut codec, expected) in [
        (new_codec(), ClaudeError::NotInitialized),
        (ready_codec(), ClaudeError::NoActiveInput),
        (prepared_codec(), ClaudeError::InputNotAcknowledged),
    ] {
        assert_rejected(&mut codec, permission(), expected);
    }
    let mut codec = active_codec();
    let event = codec.receive(permission()).unwrap();
    assert_eq!(
        event.scope().unwrap().native_session_id(),
        &native_id(SESSION)
    );
    match event {
        ClaudeEvent::PermissionRequested {
            request_id,
            tool_use_id,
            tool_name,
            input,
            payload,
            ..
        } => {
            assert_eq!(request_id, "permission-1");
            assert_eq!(tool_use_id, "tool-synthetic-1");
            assert_eq!(tool_name, "Bash");
            assert_eq!(input.as_value(), &permission()["request"]["input"]);
            assert_eq!(payload.into_value(), permission());
        }
        other => panic!("unexpected event: {other:?}"),
    }
}

#[test]
fn allow_is_one_request_with_exact_input_and_no_persistent_permission_updates() {
    let mut codec = active_codec();
    codec.receive(permission()).unwrap();
    let frame = codec
        .respond_permission("permission-1", PermissionDecision::AllowOriginalInput)
        .unwrap();
    assert_eq!(
        frame.as_value(),
        &json!({"type":"control_response", "response":{
        "subtype":"success", "request_id":"permission-1", "response":{
            "behavior":"allow", "updatedInput":permission()["request"]["input"]}}})
    );
    assert!(
        frame.as_value()["response"]["response"]
            .get("updatedPermissions")
            .is_none()
    );
    let before = codec.clone();
    assert_eq!(
        codec
            .respond_permission("permission-1", PermissionDecision::AllowOriginalInput)
            .unwrap_err(),
        ClaudeError::RequestAlreadyResolved
    );
    assert_eq!(
        codec
            .respond_permission("unknown", PermissionDecision::AllowOriginalInput)
            .unwrap_err(),
        ClaudeError::UnknownRequestId
    );
    assert_eq!(codec, before);
    assert_rejected(&mut codec, permission(), ClaudeError::DuplicateRequestId);
}

#[test]
fn deny_requires_a_message_and_does_not_expose_it_in_debug() {
    let mut codec = active_codec();
    codec.receive(permission()).unwrap();
    let before = codec.clone();
    assert_eq!(
        codec
            .respond_permission(
                "permission-1",
                PermissionDecision::Deny {
                    message: " \n".into(),
                    interrupt: false
                }
            )
            .unwrap_err(),
        ClaudeError::InvalidField("permission.message")
    );
    assert_eq!(codec, before);
    let decision = PermissionDecision::Deny {
        message: "private-review-reason".into(),
        interrupt: true,
    };
    assert!(!format!("{decision:?}").contains("private-review-reason"));
    let frame = codec.respond_permission("permission-1", decision).unwrap();
    assert_eq!(
        frame.as_value()["response"]["response"],
        json!({"behavior":"deny", "message":"private-review-reason", "interrupt":true})
    );
    assert!(!format!("{frame:?}").contains("private-review-reason"));
    assert_eq!(
        format!("{:?}", PermissionDecision::AllowOriginalInput),
        "PermissionDecision::AllowOriginalInput"
    );
}

#[test]
fn malformed_permission_fields_and_duplicate_ids_leave_state_unchanged() {
    let mut codec = active_codec();
    for (field, value, error) in [
        (
            "tool_use_id",
            Value::Null,
            ClaudeError::InvalidField("tool_use_id"),
        ),
        (
            "tool_use_id",
            json!(" "),
            ClaudeError::InvalidField("tool_use_id"),
        ),
        (
            "tool_name",
            json!(""),
            ClaudeError::InvalidField("tool_name"),
        ),
        ("input", json!([]), ClaudeError::InvalidField("input")),
        (
            "permission_suggestions",
            json!({}),
            ClaudeError::InvalidField("permission_suggestions"),
        ),
    ] {
        let mut frame = permission();
        frame["request"][field] = value;
        assert_rejected(&mut codec, frame, error);
    }
    let mut empty_request = permission();
    empty_request["request"] = Value::Null;
    assert_rejected(
        &mut codec,
        empty_request,
        ClaudeError::InvalidField("request"),
    );
    let mut invalid_id = permission();
    invalid_id["request_id"] = json!("bad request id");
    assert_rejected(
        &mut codec,
        invalid_id,
        ClaudeError::InvalidField("request_id"),
    );
    codec.receive(permission()).unwrap();
    assert_rejected(&mut codec, permission(), ClaudeError::DuplicateRequestId);
    for suggestions in [Value::Null, json!([])] {
        let mut another = permission();
        another["request"]["permission_suggestions"] = suggestions;
        assert!(active_codec().receive(another).is_ok());
    }
}

#[test]
fn native_cancellation_withdraws_pending_or_prepared_permission() {
    for prepare_response in [false, true] {
        let mut codec = active_codec();
        codec.receive(permission()).unwrap();
        if prepare_response {
            codec
                .respond_permission("permission-1", PermissionDecision::AllowOriginalInput)
                .unwrap();
        }
        let cancel = json!({"type":"control_cancel_request", "request_id":"permission-1"});
        let event = codec.receive(cancel.clone()).unwrap();
        assert!(
            matches!(event, ClaudeEvent::PermissionCancelled {ref request_id, ..} if request_id == "permission-1")
        );
        assert!(event.scope().is_some());
        let before = codec.clone();
        assert_eq!(
            codec
                .respond_permission("permission-1", PermissionDecision::AllowOriginalInput)
                .unwrap_err(),
            ClaudeError::RequestAlreadyResolved
        );
        assert_eq!(codec, before);
        assert_rejected(&mut codec, cancel, ClaudeError::RequestAlreadyResolved);
        assert_rejected(
            &mut codec,
            json!({"type":"control_cancel_request", "request_id":"unknown"}),
            ClaudeError::UnknownRequestId,
        );
    }
}

#[test]
fn native_result_prevents_late_permission_grants_but_preserves_pending_request_for_denial() {
    let mut codec = active_codec();
    codec.receive(permission()).unwrap();
    codec.receive(result()).unwrap();
    let before = codec.clone();
    assert_eq!(
        codec
            .respond_permission("permission-1", PermissionDecision::AllowOriginalInput)
            .unwrap_err(),
        ClaudeError::NoActiveInput
    );
    assert_eq!(codec, before);
    let mut another = permission();
    another["request_id"] = json!("after-result");
    assert_rejected(&mut codec, another, ClaudeError::NoActiveInput);
    assert_eq!(
        codec
            .respond_permission(
                "permission-1",
                PermissionDecision::Deny {
                    message: "Native turn ended".into(),
                    interrupt: false
                }
            )
            .unwrap()
            .as_value()["response"]["response"]["behavior"],
        "deny"
    );
}

#[test]
fn unknown_control_requests_have_explicit_rejection_not_an_implicit_grant() {
    let mut codec = active_codec();
    let frame = json!({"type":"control_request", "request_id":"unknown-control", "request":{"subtype":"future_operation", "input":{"private":"unknown secret"}}});
    let event = codec.receive(frame.clone()).unwrap();
    assert!(event.scope().is_none());
    assert!(!format!("{event:?}").contains("unknown secret"));
    match event {
        ClaudeEvent::UnsupportedControlRequest {
            request_id,
            payload,
            rejection,
        } => {
            assert_eq!(request_id, "unknown-control");
            assert_eq!(payload.into_value(), frame);
            assert_eq!(
                rejection.as_value(),
                &json!({"type":"control_response", "response":{
                "subtype":"error", "request_id":"unknown-control", "error":"Unsupported Claude control request"}})
            );
        }
        other => panic!("unexpected event: {other:?}"),
    }
    let before = codec.clone();
    assert_eq!(
        codec
            .respond_permission("unknown-control", PermissionDecision::AllowOriginalInput)
            .unwrap_err(),
        ClaudeError::RequestAlreadyResolved
    );
    assert_eq!(codec, before);
    assert_rejected(&mut codec, frame, ClaudeError::DuplicateRequestId);
    assert_rejected(
        &mut codec,
        json!({"type":"control_cancel_request", "request_id":"unknown-control"}),
        ClaudeError::RequestAlreadyResolved,
    );
}

#[test]
fn interrupt_response_is_correlated_and_never_infers_native_exit() {
    let mut codec = active_codec();
    let before = codec.clone();
    assert_eq!(
        codec.interrupt("init-1").unwrap_err(),
        ClaudeError::DuplicateRequestId
    );
    assert_eq!(codec, before);
    assert_eq!(
        codec.interrupt("interrupt-1").unwrap().as_value(),
        &json!({"type":"control_request", "request_id":"interrupt-1", "request":{"subtype":"interrupt"}})
    );
    let before = codec.clone();
    assert_eq!(
        codec.interrupt("interrupt-2").unwrap_err(),
        ClaudeError::InterruptAlreadyPending
    );
    assert_eq!(codec, before);
    assert_rejected(
        &mut codec,
        json!({"type":"control_response", "response":{"request_id":"interrupt-1", "subtype":"success", "response":[]}}),
        ClaudeError::InvalidField("response.response"),
    );
    let event = codec.receive(json!({"type":"control_response", "response":{"request_id":"interrupt-1", "subtype":"success"}})).unwrap();
    assert!(matches!(
        event,
        ClaudeEvent::ControlSucceeded {
            operation: ControlOperation::Interrupt,
            ..
        }
    ));
    assert!(event.scope().is_none());
    assert!(matches!(
        codec.receive(assistant()).unwrap(),
        ClaudeEvent::Assistant { .. }
    ));
    assert!(matches!(
        codec.receive(result()).unwrap(),
        ClaudeEvent::NativeResult { .. }
    ));
}

#[test]
fn interrupt_errors_and_nullable_ack_remain_control_facts() {
    assert_eq!(
        ready_codec().interrupt("interrupt-1").unwrap_err(),
        ClaudeError::NoActiveInput
    );
    let mut codec = prepared_codec();
    codec.interrupt("interrupt-1").unwrap();
    let event = codec.receive(json!({"type":"control_response", "response":{"request_id":"interrupt-1", "subtype":"error"}})).unwrap();
    assert!(matches!(
        event,
        ClaudeEvent::ControlFailed {
            operation: ControlOperation::Interrupt,
            ..
        }
    ));
    codec.interrupt("interrupt-2").unwrap();
    let event = codec.receive(json!({"type":"control_response", "response":{"request_id":"interrupt-2", "subtype":"success", "response":null}})).unwrap();
    assert!(matches!(
        event,
        ClaudeEvent::ControlSucceeded {
            operation: ControlOperation::Interrupt,
            ..
        }
    ));
    codec.receive(echo()).unwrap();
    assert!(codec.receive(result()).unwrap().scope().is_some());
}

#[test]
fn inbound_and_outbound_control_ids_have_independent_namespaces() {
    let mut codec = active_codec();
    let mut frame = permission();
    frame["request_id"] = json!("init-1");
    codec.receive(frame).unwrap();
    let reply = codec
        .respond_permission("init-1", PermissionDecision::AllowOriginalInput)
        .unwrap();
    assert_eq!(reply.as_value()["response"]["request_id"], "init-1");
    assert!(
        matches!(codec.receive(reply.into_value()).unwrap(), ClaudeEvent::PermissionResponseEchoed { request_id } if request_id == "init-1")
    );
}

#[test]
fn all_explicit_foreign_sessions_are_rejected_even_for_unknown_messages() {
    let mut codec = active_codec();
    codec.receive(permission()).unwrap();
    for frame in [
        init_ack(),
        echo(),
        assistant(),
        stream(),
        system_init(),
        system_notice(),
        result(),
        permission(),
        tool_result(),
        json!({"type":"control_cancel_request", "request_id":"permission-1"}),
        json!({"type":"future_type", "private":"never leak this"}),
    ] {
        let mut foreign = frame.clone();
        foreign["session_id"] = json!(OTHER_SESSION);
        assert_rejected(&mut codec, foreign, ClaudeError::ForeignSession);
        let mut malformed = frame;
        malformed["session_id"] = Value::Null;
        assert_rejected(
            &mut codec,
            malformed,
            ClaudeError::InvalidField("session_id"),
        );
    }
}

#[test]
fn known_activity_requires_explicit_session_identity() {
    let mut codec = active_codec();
    for mut frame in [echo(), assistant(), stream(), system_init(), result()] {
        frame.as_object_mut().unwrap().remove("session_id");
        assert_rejected(&mut codec, frame, ClaudeError::InvalidField("session_id"));
    }
    let mut malformed_stream = stream();
    malformed_stream["event"] = json!({});
    assert_rejected(
        &mut codec,
        malformed_stream,
        ClaudeError::InvalidField("type"),
    );
    let mut malformed_system = system_init();
    malformed_system.as_object_mut().unwrap().remove("subtype");
    assert_rejected(
        &mut codec,
        malformed_system,
        ClaudeError::InvalidField("subtype"),
    );
}

#[test]
fn unknown_frames_remain_unscoped_and_debug_does_not_reveal_wire_content() {
    let mut codec = active_codec();
    for session in [None, Some(SESSION)] {
        let mut frame = json!({"type":"future_event", "payload":{"token":"private-native-value"}});
        if let Some(session) = session {
            frame["session_id"] = json!(session);
        }
        let before = codec.clone();
        let event = codec.receive(frame.clone()).unwrap();
        assert_eq!(codec, before);
        assert!(event.scope().is_none());
        assert!(!format!("{event:?}").contains("private-native-value"));
        match event {
            ClaudeEvent::Unknown { payload } => {
                assert!(!format!("{payload:?}").contains("private-native-value"));
                assert_eq!(payload.into_value(), frame);
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }
    let mut secret_permission = permission();
    secret_permission["request"]["input"]["command"] = json!("private-command-value");
    let event = codec.receive(secret_permission).unwrap();
    assert!(!format!("{event:?} {codec:?}").contains("private-command-value"));
}

#[test]
fn non_objects_or_missing_type_are_errors_not_silently_ignored() {
    let mut codec = active_codec();
    for frame in [
        Value::Null,
        json!([]),
        json!(42),
        json!("private-error-value"),
    ] {
        assert_rejected(&mut codec, frame, ClaudeError::InvalidField("frame"));
    }
    for frame in [json!({}), json!({"type":null}), json!({"type":" "})] {
        assert_rejected(&mut codec, frame, ClaudeError::InvalidField("type"));
    }
    let error = codec
        .receive(json!({"type":"user", "session_id":"private-error-value"}))
        .unwrap_err();
    assert!(!format!("{error} {error:?}").contains("private-error-value"));
}

#[test]
fn error_messages_are_stable_and_contain_no_wire_values() {
    for error in [
        ClaudeError::InvalidField("frame"),
        ClaudeError::InvalidSessionId,
        ClaudeError::ForeignSession,
        ClaudeError::InitializationAlreadyRequested,
        ClaudeError::NotInitialized,
        ClaudeError::InputAlreadyPrepared,
        ClaudeError::NoActiveInput,
        ClaudeError::InputNotAcknowledged,
        ClaudeError::UnexpectedInput,
        ClaudeError::DuplicateRequestId,
        ClaudeError::UnknownRequestId,
        ClaudeError::RequestAlreadyResolved,
        ClaudeError::InterruptAlreadyPending,
    ] {
        assert!(!error.to_string().is_empty());
        let error: &dyn std::error::Error = &error;
        assert!(error.source().is_none());
    }
}
