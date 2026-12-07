use super::*;
use prismlab_host::{ChannelQuestionAnswer as Answer, ChannelQuestionInput as Input};

fn launch(space: &Space, behavior: &str) -> SessionChannel {
    let mut plan = space.plan("codex", behavior);
    plan.arguments[0] = "codex-question".into();
    let mut channel = SessionChannel::spawn(plan, &Permit(true)).unwrap();
    input_ready(&mut channel);
    channel.send_turn("lab-question-turn", "Ask").unwrap();
    channel
}

#[test]
fn codex_question_roundtrip_preserves_the_entire_form_and_original_request() {
    for behavior in ["normal", "early"] {
        let space = Space::new();
        let mut channel = launch(&space, behavior);
        let events = collect_until(&mut channel, |events| {
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::QuestionRequested { .. }))
        });
        let (request, input) = events
            .iter()
            .find_map(|event| match event {
                ChannelEvent::QuestionRequested {
                    turn_key,
                    request_id,
                    input,
                    ..
                } => {
                    assert_eq!(turn_key, "lab-question-turn");
                    Some((request_id, input))
                }
                _ => None,
            })
            .unwrap();
        let Input::Form { questions } = input else {
            panic!("missing form")
        };
        assert_eq!(questions.len(), 2);
        assert_eq!(
            questions[0].options.as_ref().unwrap()[0].description,
            "Only this module"
        );
        assert!(questions[1].allow_other);
        assert!(
            input
                .answer(r#"{"scope":["Small"],"scope":["Full"],"note":["keep"]}"#)
                .is_err()
        );
        assert_eq!(
            channel.answer_permission(request, ChannelPermissionDecision::AllowOnce),
            Err(ChannelError::UnknownPermission)
        );
        assert_eq!(
            channel.answer_question(request, Answer::Select(0)),
            Err(ChannelError::InvalidInput)
        );
        let text = r#"{"scope":["Small"],"note":["Keep existing behavior"]}"#;
        let write = channel
            .answer_question(request, input.answer(text).unwrap())
            .unwrap();
        assert_eq!(
            channel.answer_question(request, Answer::Cancel),
            Err(ChannelError::UnknownQuestion)
        );
        let events = ended_with_control_receipt(&mut channel, write, "lab-question-turn");
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, ChannelEvent::QuestionClosed { .. }))
                .count(),
            1
        );
        let response: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(space.work.join("codex-question-response.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            response,
            json!({"id":"native-question","result":{"answers":{
            "scope":{"answers":["Small"]},"note":{"answers":["Keep existing behavior"]}}}})
        );
        shutdown(&mut channel);
    }
}

#[test]
fn codex_unsafe_or_unowned_question_never_leaks_or_becomes_an_approval() {
    for behavior in ["secret", "timed", "nonblocking", "foreign", "malformed"] {
        let space = Space::new();
        let mut channel = launch(&space, behavior);
        let events = collect_until(&mut channel, |events| {
            events
                .iter()
                .any(|event| matches!(event, ChannelEvent::QuestionUnsupported { .. }))
        });
        assert!(!events.iter().any(|event| matches!(
            event,
            ChannelEvent::QuestionRequested { .. }
                | ChannelEvent::PermissionRequested { .. }
                | ChannelEvent::Unassociated { .. }
        )));
        assert!(!format!("{events:?}").contains("PRIVATE_QUESTION"));
        assert!(!space.work.join("codex-question-response.json").exists());
        shutdown(&mut channel);
    }
}

#[test]
fn codex_cancel_and_closed_question_never_retarget_a_later_turn() {
    for behavior in ["normal", "closed"] {
        let space = Space::new();
        let mut channel = launch(&space, behavior);
        let events = collect_until(&mut channel, |events| {
            events.iter().any(|event| {
                if behavior == "closed" {
                    matches!(event, ChannelEvent::TurnEnded { .. })
                } else {
                    matches!(event, ChannelEvent::QuestionRequested { .. })
                }
            })
        });
        let request = events
            .iter()
            .find_map(|event| match event {
                ChannelEvent::QuestionRequested { request_id, .. } => Some(request_id.clone()),
                _ => None,
            })
            .unwrap();
        if behavior == "closed" {
            assert_eq!(
                channel.answer_question(&request, Answer::Cancel),
                Err(ChannelError::UnknownQuestion)
            );
            assert_eq!(
                events
                    .iter()
                    .filter(|event| matches!(event, ChannelEvent::QuestionClosed { .. }))
                    .count(),
                1
            );
        } else {
            channel.answer_question(&request, Answer::Cancel).unwrap();
            ended(&mut channel);
            let response: serde_json::Value = serde_json::from_str(
                &std::fs::read_to_string(space.work.join("codex-question-response.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(response["result"], json!({"answers":{}}));
        }
        shutdown(&mut channel);
    }
}

#[test]
fn codex_question_resolved_before_start_receipt_never_opens_a_stale_dialog() {
    let space = Space::new();
    let mut channel = launch(&space, "early-resolved");
    let events = ended(&mut channel);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, ChannelEvent::QuestionRequested { .. }))
    );
    assert!(!space.work.join("codex-question-response.json").exists());
    shutdown(&mut channel);
}
