use super::*;

fn input() -> Value {
    json!({
        "command_id":"review", "expected_version":"9007199254740993", "revision":2,
        "submission_id":"submission", "outcome":"accepted", "rationale":"Checked each criterion",
        "assessments":[{"criterion_index":0,"verdict":"satisfied",
            "evidence":[{"source":"user_confirmation","detail":"Reviewed the actual output"}]}],
    })
}

#[test]
fn explicit_review_contract_keeps_precision_and_evidence_meaning() {
    for (outcome, expected) in [
        ("accepted", ReviewResult::Accepted),
        ("needs_evidence", ReviewResult::NeedsEvidence),
        ("rework", ReviewResult::Rework),
    ] {
        let mut body = input();
        body["outcome"] = json!(outcome);
        let (_, request) = serde_json::from_value::<ReviewInput>(body)
            .unwrap()
            .into_request("task".into())
            .unwrap();
        assert_eq!(request.expected_version, 9_007_199_254_740_993);
        assert_eq!(request.task_id, "task");
        assert_eq!(request.outcome, expected);
        assert_eq!(
            request.assessments[0].evidence[0].0,
            Source::UserConfirmation
        );
    }
    for (verdict, expected) in [
        ("satisfied", Verdict::Satisfied),
        ("not_satisfied", Verdict::NotSatisfied),
        ("uncertain", Verdict::Uncertain),
    ] {
        for (source, expected_source) in [
            ("executor_report", Source::ExecutorReport),
            ("lab_observation", Source::LabObservation),
            ("user_confirmation", Source::UserConfirmation),
        ] {
            let mut body = input();
            body["assessments"][0]["verdict"] = json!(verdict);
            body["assessments"][0]["evidence"][0]["source"] = json!(source);
            let (_, request) = serde_json::from_value::<ReviewInput>(body)
                .unwrap()
                .into_request("task".into())
                .unwrap();
            assert_eq!(request.assessments[0].verdict, expected);
            assert_eq!(request.assessments[0].evidence[0].0, expected_source);
        }
    }
}

#[test]
fn invalid_review_content_does_not_reach_the_decision_owner() {
    for (field, value) in [
        ("command_id", json!("")),
        ("submission_id", json!("")),
        ("expected_version", json!("01")),
        ("revision", json!(0)),
        ("rationale", json!(" ")),
    ] {
        let mut body = input();
        body[field] = value;
        assert!(
            serde_json::from_value::<ReviewInput>(body)
                .unwrap()
                .into_request("task".into())
                .is_err()
        );
    }
    let mut body = input();
    body["assessments"][0]["evidence"][0]["detail"] = json!(" ");
    assert!(
        serde_json::from_value::<ReviewInput>(body)
            .unwrap()
            .into_request("task".into())
            .is_err()
    );
    for field in ["assessments", "evidence"] {
        let mut body = input();
        if field == "assessments" {
            body[field] = json!(vec![body[field][0].clone(); 101]);
        } else {
            body["assessments"][0][field] =
                json!(vec![body["assessments"][0][field][0].clone(); 101]);
        }
        assert!(
            serde_json::from_value::<ReviewInput>(body)
                .unwrap()
                .into_request("task".into())
                .is_err()
        );
    }
}

#[test]
fn request_schema_cannot_supply_its_own_actor_or_native_facts() {
    let mut body = input();
    body["actor"] = json!("coordinator");
    assert!(serde_json::from_value::<ReviewInput>(body).is_err());
    let mut body = input();
    body["assessments"][0]["evidence"][0]["native_identity"] = json!("forged");
    assert!(serde_json::from_value::<ReviewInput>(body).is_err());
    assert!(
        serde_json::from_value::<DispatchInput>(json!({
            "command_id":"dispatch","expected_version":"1","revision":1,
            "instance_id":"worker","reason":"Begin","started":true,
        }))
        .is_err()
    );
}
