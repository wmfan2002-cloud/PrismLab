use super::*;

#[test]
fn resume_paths_match_only_when_both_canonicalizations_succeed() {
    use std::io::{Error, ErrorKind};

    let record = PathBuf::from("registered-session.jsonl");
    assert!(canonical_paths_match(
        Ok(record.clone()),
        Ok(record.clone())
    ));
    assert!(!canonical_paths_match(
        Ok(record.clone()),
        Ok(PathBuf::from("another-session.jsonl"))
    ));
    assert!(!canonical_paths_match(
        Err(Error::from(ErrorKind::PermissionDenied)),
        Err(Error::from(ErrorKind::PermissionDenied))
    ));
    assert!(!canonical_paths_match(
        Err(Error::from(ErrorKind::PermissionDenied)),
        Ok(record.clone())
    ));
    assert!(!canonical_paths_match(
        Ok(record),
        Err(Error::from(ErrorKind::NotFound))
    ));
}

#[test]
fn text_blocks_and_final_snapshots_replace_deltas_without_duplication() {
    let mut text = FinalText::default();
    text.update(0, "Hel", true);
    text.update(0, "lo", true);
    text.update(1, "world", false);
    text.update(0, "Hello ", false);
    assert_eq!(text.current(), "Hello world");
    text.snapshot("Hello world");
    assert_eq!(text.result().as_deref(), Some("Hello world"));
    text.next_message();
    text.update(0, "Second", true);
    assert_eq!(text.result().as_deref(), Some("Hello worldSecond"));
    assert_eq!(FinalText::default().result(), None);
}

#[test]
fn thinking_snapshots_keep_original_block_indices_and_drop_signatures() {
    let content = json!([
        {"type":"text","text":"Answer"},
        {"type":"thinking","thinking":"Thought","thinkingSignature":"opaque"},
        {"type":"thinking","thinking":"secret","redacted":true},
        {"type":"thinking","thinking":"Second"}
    ]);
    assert_eq!(
        thinking_content(&content),
        Some(vec![(1, "Thought"), (3, "Second")])
    );
    assert_eq!(thinking_content(&Value::Null), None);
    assert_eq!(
        thinking_content(&json!([{"type":"thinking","thinking":false}])),
        None
    );
    assert_eq!(
        thinking_content(&json!([{"type":"thinking","redacted":true}])),
        Some(vec![])
    );
}

#[test]
fn final_text_bound_is_exact_and_overflow_never_produces_a_truncated_result() {
    let mut text = FinalText::default();
    text.update(0, &"x".repeat(MAX_RESULT_BYTES), true);
    assert_eq!(text.result().unwrap().len(), MAX_RESULT_BYTES);
    text.next_message();
    text.update(0, "x", false);
    assert!(text.overflow);
    assert_eq!(text.result(), None);
    text.next_message();
    text.snapshot("later snapshot cannot restore lost text");
    assert_eq!(text.result(), None);
    assert!(text.current().is_empty());
}

#[test]
fn uuid_identifiers_and_usage_projection_have_narrow_non_sensitive_shapes() {
    assert!(uuid("11111111-2222-4333-8444-555555555555"));
    for value in [
        "",
        "recent",
        "111111112222-4333-8444-555555555555",
        "11111111-2222-4333-8444-55555555555Z",
        "AAAAAAAA-2222-4333-8444-555555555555",
    ] {
        assert!(!uuid(value));
    }
    assert!(!valid_text("line\nbreak", MAX_IDENTIFIER));
    assert!(!valid_text(&"x".repeat(MAX_IDENTIFIER + 1), MAX_IDENTIFIER));
    let empty_snapshot = json!({
        "usage_snapshot": true,
        "cost_incomplete": true,
        "token_incomplete": false,
        "source": "upstream",
        "cost_source": "unknown",
        "scope": "turn_total",
        "token_coverage": "assistant_messages",
        "input_includes_cache": false
    });
    assert_eq!(usage(&Value::Null), Some(empty_snapshot.clone()));
    assert_eq!(
        usage(&json!({"input":-1,"output":"secret"})),
        Some(empty_snapshot)
    );
    assert_eq!(
        usage(
            &json!({"input":7,"output":3,"errorMessage":"secret","apiKey":"secret","cost":{"secret":"hidden"}})
        ),
        Some(
            json!({"input":7,"output":3,"usage_snapshot":true,"cost_incomplete":true,"token_incomplete":false,
                "source":"upstream","cost_source":"unknown","scope":"turn_total","token_coverage":"assistant_messages",
                "input_includes_cache":false})
        )
    );
    assert_eq!(
        text_content(&json!([{"type":"image","data":"hidden"},{"type":"text","text":"visible"}])),
        Some("visible".into())
    );
    assert_eq!(text_content(&json!([{"type":"text","text":false}])), None);
    assert_eq!(
        ChannelError::BridgeNameConflict.to_string(),
        "native MCP configuration already owns the prismlab name"
    );
}

#[test]
fn pi_usage_keeps_only_valid_cost_and_labels_the_turn_total() {
    for cost in [json!(0), json!(0.013)] {
        let usage = usage(&json!({"input":7,"output":3,"cacheRead":2,"cacheWrite":1,
            "totalTokens":13,"cost":{"total":cost,"apiKey":"never-export"}}))
        .unwrap();
        assert_eq!(usage["input"], 7);
        assert_eq!(usage["output"], 3);
        assert_eq!(usage["cacheRead"], 2);
        assert_eq!(usage["cacheWrite"], 1);
        assert_eq!(usage["totalTokens"], 13);
        assert_eq!(usage["cost_usd"].as_f64(), cost.as_f64());
        assert_eq!(usage["usage_snapshot"], true);
        assert_eq!(usage["cost_incomplete"], false);
        assert_eq!(usage["token_incomplete"], false);
        assert_eq!(usage["source"], "upstream");
        assert_eq!(usage["scope"], "turn_total");
        assert_eq!(usage["token_coverage"], "assistant_messages");
        assert_eq!(usage["input_includes_cache"], false);
        assert!(usage.get("cost").is_none());
    }
    for cost in [
        json!(-0.1),
        json!("0.1"),
        json!(null),
        json!(false),
        json!({}),
        json!(f64::INFINITY),
    ] {
        let only_bad_cost = usage(&json!({"cost":{"total":cost}})).unwrap();
        assert_eq!(only_bad_cost["usage_snapshot"], true);
        assert_eq!(only_bad_cost["cost_incomplete"], true);
        assert_eq!(only_bad_cost["cost_source"], "unknown");
        assert!(only_bad_cost.get("cost_usd").is_none());
        assert!(only_bad_cost.get("cost_lower_bound_usd").is_none());
        assert!(only_bad_cost.get("input").is_none() && only_bad_cost.get("output").is_none());
        let report = usage(&json!({"input":0,"cost":{"total":cost}})).unwrap();
        assert_eq!(report["input"], 0);
        assert_eq!(report["cost_incomplete"], true);
        assert!(report.get("cost_usd").is_none());
    }
    let report = usage(&json!({"cost":{"total":0.2}})).unwrap();
    assert_eq!(report["cost_usd"], 0.2);
    assert_eq!(report["cost_incomplete"], false);
    assert!(report.get("input").is_none() && report.get("output").is_none());
    for empty in [json!({"cost":{}}), json!({})] {
        let report = usage(&empty).unwrap();
        assert_eq!(report["usage_snapshot"], true);
        assert_eq!(report["cost_incomplete"], true);
        assert_eq!(report["cost_source"], "unknown");
        assert!(report.get("cost_usd").is_none());
        assert!(report.get("input").is_none() && report.get("output").is_none());
    }
}

/// One assistant message's usage as a turn report.
fn usage(value: &Value) -> Option<Value> {
    let mut sum = UsageSum::default();
    sum.add(value);
    sum.report(false)
}

#[test]
fn pi_turn_usage_sums_every_assistant_message_and_never_a_partial_counter() {
    // A two-tool turn: three model calls, the first two ending in tool use.
    let mut sum = UsageSum::default();
    assert_eq!(sum.report(false), None);
    for (input, output, cost) in [(409, 60, 0.0031), (512, 40, 0.0042), (601, 47, 0.0030616)] {
        sum.add(
            &json!({"input":input,"output":output,"cacheRead":100,"cacheWrite":0,
            "totalTokens":input + output + 100,"cost":{"total":cost}}),
        );
    }
    assert_eq!(
        sum.report(false),
        Some(
            json!({"input":1522,"output":147,"cacheRead":300,"cacheWrite":0,
            "totalTokens":1969,"cost_usd":0.0103616,"usage_snapshot":true,"cost_incomplete":false,
            "token_incomplete":false,"source":"upstream","cost_source":"native",
            "scope":"turn_total","token_coverage":"assistant_messages","input_includes_cache":false})
        )
    );
    // One message without a counter or a valid cost makes that sum unknown,
    // never a lower partial value; the other counters stay known, and known cost
    // is reported explicitly as a lower bound with `cost_incomplete: true`.
    sum.add(&json!({"input":5,"cost":{"total":"0.1"}}));
    sum.add(&json!({"input":5,"output":1,"cost":{"total":0.1}}));
    let report = sum.report(false).unwrap();
    assert_eq!(report["input"], 1532);
    assert!(report.get("output").is_none() && report.get("cacheRead").is_none());
    assert!(report.get("cost_usd").is_none());
    assert_eq!(report["cost_lower_bound_usd"], 0.1103616);
    assert_eq!(report["cost_incomplete"], true);
    assert_eq!(report["cost_source"], "native");
    assert_eq!(report["scope"], "turn_total");
    // A message without any usage leaves all counters unknown while still
    // emitting an explicit incomplete snapshot rather than silently dropping it.
    let mut missing = UsageSum::default();
    missing.add(&json!({"input":1,"output":1}));
    missing.add(&Value::Null);
    assert_eq!(
        missing.report(false),
        Some(json!({
            "usage_snapshot": true,
            "cost_incomplete": true,
            "token_incomplete": false,
            "source": "upstream",
            "cost_source": "unknown",
            "scope": "turn_total",
            "token_coverage": "assistant_messages",
            "input_includes_cache": false
        }))
    );
}

#[test]
fn pi_zero_rate_catalog_is_explicit_and_never_exports_prices() {
    let zero = json!({"cost":{"input":0,"output":0.0,"cacheRead":0,"cacheWrite":0}});
    assert!(zero_model_rates(&zero));
    for model in [
        json!(null),
        json!({"cost":{"input":0}}),
        json!({"cost":{"input":1,"output":0,"cacheRead":0,"cacheWrite":0}}),
        json!({"cost":{"input":"0","output":0,"cacheRead":0,"cacheWrite":0}}),
    ] {
        assert!(!zero_model_rates(&model));
    }
    let mut sum = UsageSum::default();
    sum.add(&json!({"input":1,"output":2,"cost":{"total":0}}));
    let report = sum.report(true).unwrap();
    assert_eq!(report["cost_source"], "unknown");
    assert!(report.get("cost_usd").is_none());
    assert_eq!(sum.report(false).unwrap()["cost_source"], "native");
}
