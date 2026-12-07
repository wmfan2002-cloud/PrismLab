use super::*;
use serde_json::json;

#[test]
fn inventory_retains_only_skill_names_and_finite_provenance() {
    let report = pi_skills_report(
        &json!({"command":"get_commands","success":true,"data":{"commands":[
            {"source":"skill","name":"skill:review","description":"PRIVATE","sourceInfo":{"scope":"project","origin":"top-level","path":"PRIVATE","source":"PRIVATE"}},
            {"source":"skill","name":"skill:stats","sourceInfo":{"scope":"future","origin":"PRIVATE","baseDir":"PRIVATE"}},
            {"source":"extension","name":"PRIVATE"},
            {"source":"prompt","name":"PRIVATE"}
        ]}}),
    );
    assert_eq!(
        serde_json::to_value(&report).unwrap(),
        json!({"status":"reported","entries":[
        {"name":"review","scope":"project","origin":"top-level"},
        {"name":"stats","scope":null,"origin":null}
    ],"truncated":false})
    );
    assert!(!format!("{report:?}").contains("PRIVATE"));
}

#[test]
fn empty_failure_and_malformed_are_not_interchangeable() {
    assert_eq!(
        pi_skills_report(&json!({"command":"get_commands","success":true,"data":{"commands":[]}})),
        NativeSkillsReport::Reported {
            entries: vec![],
            truncated: false
        }
    );
    assert_eq!(
        pi_skills_report(&json!({"command":"get_commands","success":false,"error":"PRIVATE"})),
        NativeSkillsReport::Failed {
            reason: NativeSkillsFailure::RequestFailed
        }
    );
    for frame in [
        json!({}),
        json!({"command":"prompt","success":true}),
        json!({"command":"get_commands","success":true,"data":{"commands":{}}}),
    ] {
        assert_eq!(
            pi_skills_report(&frame),
            NativeSkillsReport::Failed {
                reason: NativeSkillsFailure::InvalidResponse
            }
        );
    }
}

#[test]
fn invalid_names_and_overflow_are_explicitly_partial() {
    let mut commands: Vec<_> = (0..257)
        .map(|i| json!({"source":"skill","name":format!("skill:item-{i}")}))
        .collect();
    for name in [
        "skill:",
        "skill:path/to/private",
        "skill:https://secret",
        "skill:line\nbreak",
        "not-prefixed",
    ] {
        commands.push(json!({"source":"skill","name":name}));
    }
    commands.push(json!({"source":"future"}));
    let NativeSkillsReport::Reported { entries, truncated } = pi_skills_report(
        &json!({"command":"get_commands","success":true,"data":{"commands":commands}}),
    ) else {
        panic!("not reported")
    };
    assert_eq!(entries.len(), 256);
    assert!(truncated);
    assert_eq!(entries.last().unwrap().name, "item-255");
}
