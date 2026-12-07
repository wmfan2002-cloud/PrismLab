use super::*;
use crate::{ChatMessage, LabControl, MessageAuthor, MessageDelivery, MessageKind};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Dir(PathBuf);
impl Dir {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "prismlab-budget-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn path(&self) -> PathBuf {
        self.0.join("collaboration.sqlite")
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        if let (Ok(path), Ok(temp)) = (self.0.canonicalize(), std::env::temp_dir().canonicalize())
            && path.parent() == Some(temp.as_path())
            && path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("prismlab-budget-")
        {
            let _ = std::fs::remove_dir_all(path);
        }
    }
}
fn open() -> (Dir, ConversationStore) {
    let dir = Dir::new();
    let store = ConversationStore::open(&dir.path(), "budget-project").unwrap();
    (dir, store)
}
fn input(store: &mut ConversationStore, id: &str, session: &str) -> ChatTurn {
    let message_id = format!("{id}-message");
    store
        .append(ChatMessage {
            id: message_id.clone(),
            sequence: 0,
            author: MessageAuthor::User,
            instance_id: None,
            task_id: None,
            run_id: None,
            kind: MessageKind::Text,
            text: "budget fixture".into(),
            delivery: MessageDelivery::Queued,
            turn_id: None,
            recipient: Some("agent".into()),
            source_outbox: None,
            target_run: None,
        })
        .unwrap();
    ChatTurn {
        id: id.into(),
        instance_id: "agent".into(),
        session_id: session.into(),
        attempt_id: format!("attempt-{session}"),
        role: MessageAuthor::Coordinator,
        task_id: None,
        run_id: None,
        revision: None,
        messages: vec![message_id],
        redelivered: vec![],
        continuation_of: None,
        auto_continued_by: None,
        state: TurnState::Writing,
        native_turn_id: None,
        summary_only: false,
        last_activity_at_ms: None,
        context: None,
    }
}
fn begin(store: &mut ConversationStore, id: &str, session: &str) {
    let turn = input(store, id, session);
    store.begin_turn(&turn).unwrap();
    store.update_turn(id, TurnState::Running, None).unwrap();
}
fn finish(store: &mut ConversationStore, id: &str) {
    store.update_turn(id, TurnState::Completed, None).unwrap();
}
fn authorize(store: &mut ConversationStore, limits: ReportedBudgetLimits) {
    let state = store.state().unwrap();
    store
        .decide(
            &format!("auth-{}", state.version),
            Some(state.version),
            &limits,
            |state| {
                state.authorization.native_config = true;
                state.authorization.model_calls = true;
                state.authorization.max_turns = 1000;
                state.authorization.reported_budget = limits.clone();
                Ok(())
            },
        )
        .unwrap();
}
fn limits(tokens: Option<u64>, cost: Option<&str>) -> ReportedBudgetLimits {
    ReportedBudgetLimits {
        tokens,
        cost_usd: cost.map(|s| Usd::parse(s).unwrap()),
        allow_unpriced: false,
        count_estimates: false,
    }
}
fn total(input: u64, output: u64) -> Value {
    json!({"scope":"turn_total","token_coverage":"native_turn","input_includes_cache":true,"input_tokens":input,"output_tokens":output})
}

#[test]
fn money_and_limit_wire_values_are_exact_and_bounded() {
    for (text, expected) in [
        ("0", "0"),
        ("1.230000000", "1.23"),
        ("0.000000001", "0.000000001"),
        ("9007199254740993", "9007199254740993"),
    ] {
        let amount = Usd::parse(text).unwrap();
        assert_eq!(amount.to_string(), expected);
        assert_eq!(serde_json::to_value(amount).unwrap(), json!(expected));
        assert_eq!(
            serde_json::from_value::<Usd>(json!(expected)).unwrap(),
            amount
        );
    }
    for invalid in [
        "",
        "-1",
        "+1",
        " 1",
        "1 ",
        ".1",
        "1.",
        "1e2",
        "1.0000000001",
        "1.2.3",
        "NaN",
    ] {
        assert!(Usd::parse(invalid).is_none(), "{invalid}");
    }
    assert_eq!(Usd::native(&json!(0.1)).unwrap().0, 100_000_000);
    assert_eq!(Usd::native(&json!(1e-10)).unwrap().0, 0);
    assert_eq!(Usd::native(&json!(5e-10)).unwrap().0, 1);
    assert_eq!(Usd::native(&json!(1e-100)).unwrap().0, 0);
    assert_eq!(
        Usd::native(&json!(0.0009000000000000001)).unwrap().0,
        900_000
    );
    assert_eq!(Usd::native(&json!(2e3)).unwrap().0, 2_000_000_000_000);
    assert!(Usd::native(&json!(-0.01)).is_none());
    assert!(Usd::native(&json!("0.1")).is_none());
    assert!(Usd::native(&json!(1e100)).is_none());
    let wire = json!({"tokens":"18446744073709551615","cost_usd":"0.1","allow_unpriced":false,"count_estimates":false});
    assert_eq!(
        serde_json::to_value(serde_json::from_value::<ReportedBudgetLimits>(wire.clone()).unwrap())
            .unwrap(),
        wire
    );
    assert_eq!(
        serde_json::from_value::<ReportedBudgetLimits>(
            json!({"tokens":"18446744073709551615","cost_usd":"0.1","allow_unpriced":false})
        )
        .unwrap(),
        serde_json::from_value::<ReportedBudgetLimits>(wire).unwrap()
    );
    for bad in [
        json!({"tokens":10}),
        json!({"tokens":"-1"}),
        json!({"tokens":""}),
        json!({"tokens":"18446744073709551616"}),
        json!({"cost_usd":0.1}),
        json!({"other":1}),
    ] {
        assert!(serde_json::from_value::<ReportedBudgetLimits>(bad).is_err());
    }
    assert!(limits(Some(0), None).validate().is_err());
    assert!(limits(None, Some("0")).validate().is_err());
    assert!(ReportedBudgetLimits::default().validate().is_ok());
}

#[test]
fn partial_limit_updates_keep_omitted_metrics_and_require_explicit_null_to_remove() {
    let update: ReportedBudgetUpdate = serde_json::from_value(json!({"tokens":"200"})).unwrap();
    let mut current = limits(Some(100), Some("1.25"));
    update.apply(&mut current);
    assert_eq!(current, limits(Some(200), Some("1.25")));
    assert_eq!(
        serde_json::to_value(update).unwrap(),
        json!({"tokens":"200"})
    );
    let remove: ReportedBudgetUpdate = serde_json::from_value(json!({"cost_usd":null})).unwrap();
    remove.apply(&mut current);
    assert_eq!(current, limits(Some(200), None));
    assert_eq!(
        serde_json::to_value(remove).unwrap(),
        json!({"cost_usd":null})
    );
    let zero: ReportedBudgetUpdate = serde_json::from_value(json!({"tokens":"0"})).unwrap();
    assert!(zero.validate().is_err());
    assert!(serde_json::from_value::<ReportedBudgetUpdate>(json!({"tokens":1})).is_err());
    assert!(serde_json::from_value::<ReportedBudgetUpdate>(json!({"cost_usd":1.25})).is_err());
    assert!(serde_json::from_value::<ReportedBudgetUpdate>(json!({"unknown":1})).is_err());
}

#[test]
fn whole_turn_reports_include_cache_once_and_never_promote_last_message() {
    let (_dir, mut store) = open();
    for (id, usage) in [
        ("codex", total(100, 10)),
        (
            "claude",
            json!({"scope":"turn_total","token_coverage":"main_loop","input_includes_cache":false,"tokens":{"input_tokens":5,"output_tokens":7,"cache_read_input_tokens":20,"cache_creation_input_tokens":3}}),
        ),
        (
            "pi",
            json!({"scope":"turn_total","token_coverage":"assistant_messages","input_includes_cache":false,"input":9,"output":11,"cacheRead":4,"cacheWrite":0}),
        ),
        (
            "acp",
            json!({"scope":"last_message","token_coverage":"last_message","input_includes_cache":false,"input":999,"output":999,"cacheRead":999,"cacheWrite":999}),
        ),
        (
            "last",
            json!({"scope":"last_request","token_coverage":"last_request","input_includes_cache":true,"input_tokens":999,"output_tokens":999}),
        ),
        (
            "cache-missing",
            json!({"scope":"turn_total","token_coverage":"main_loop","input_includes_cache":false,"input_tokens":3,"output_tokens":2}),
        ),
        (
            "legacy",
            json!({"scope":"turn_total","input_includes_cache":true,"input_tokens":3,"output_tokens":2}),
        ),
        (
            "regressed",
            json!({"scope":"turn_total","token_coverage":"unknown","input_includes_cache":true,"input_tokens":3,"output_tokens":2}),
        ),
    ] {
        begin(&mut store, id, id);
        store.save_turn_usage(id, &usage).unwrap();
        finish(&mut store, id);
    }
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_tokens, 169);
    assert_eq!(status.unknown_token_turns, 5);
    assert_eq!(status.token_coverage.len(), 3);
    assert!(!status.blocked());
    authorize(&mut store, limits(Some(1000), None));
    assert_eq!(
        store.reported_budget().unwrap().blockers,
        [BudgetBlocker::TokenUsageUnknown]
    );
}

#[test]
fn empty_in_flight_and_missing_finished_usage_are_distinct() {
    let (_dir, mut store) = open();
    authorize(&mut store, limits(Some(50), Some("1")));
    let empty = store.reported_budget().unwrap();
    assert_eq!(
        (
            empty.reported_tokens,
            empty.in_flight_turns,
            empty.unknown_token_turns
        ),
        (0, 0, 0)
    );
    assert!(!empty.blocked());
    begin(&mut store, "a", "a");
    let active = store.reported_budget().unwrap();
    assert_eq!(
        (
            active.in_flight_turns,
            active.unknown_token_turns,
            active.unknown_cost_turns
        ),
        (1, 0, 0)
    );
    assert!(!active.blocked());
    finish(&mut store, "a");
    let missing = store.reported_budget().unwrap();
    assert_eq!(
        (
            missing.in_flight_turns,
            missing.unknown_token_turns,
            missing.unknown_cost_turns
        ),
        (0, 1, 1)
    );
    assert_eq!(missing.check(), Err(E::BudgetUsageUnknown));
    authorize(&mut store, limits(Some(5000), Some("5000")));
    assert_eq!(
        store.reported_budget().unwrap().check(),
        Err(E::BudgetUsageUnknown)
    );
    authorize(&mut store, ReportedBudgetLimits::default());
    assert!(!store.reported_budget().unwrap().blocked());
}

#[test]
fn reports_replace_without_double_count_and_survive_reopen() {
    let (dir, mut store) = open();
    begin(&mut store, "a", "a");
    store.save_turn_usage("a", &total(10, 2)).unwrap();
    assert!(!store.save_turn_usage("a", &total(10, 2)).unwrap());
    store.save_turn_usage("a", &total(20, 4)).unwrap();
    assert_eq!(store.reported_budget().unwrap().reported_tokens, 24);
    finish(&mut store, "a");
    assert!(store.save_turn_usage("a", &total(500, 500)).unwrap());
    assert!(!store.save_turn_usage("a", &total(500, 500)).unwrap());
    assert_eq!(store.turn("a").unwrap().state, TurnState::Completed);
    drop(store);
    let store = ConversationStore::open(&dir.path(), "budget-project").unwrap();
    assert_eq!(store.reported_budget().unwrap().reported_tokens, 1000);
    assert_eq!(store.turn("a").unwrap().state, TurnState::Completed);
}

#[test]
fn cumulative_cost_covers_missing_turns_and_more_than_sixty_four_records() {
    let (_dir, mut store) = open();
    begin(&mut store, "a", "session");
    store
        .save_turn_usage("a", &json!({"scope":"turn_total","session_cost_usd":0.1}))
        .unwrap();
    finish(&mut store, "a");
    for i in 0..70 {
        let id = format!("gap-{i}");
        begin(&mut store, &id, "session");
        store.save_turn_usage(&id, &total(1, 1)).unwrap();
        finish(&mut store, &id);
    }
    assert_eq!(store.reported_budget().unwrap().unknown_cost_turns, 70);
    begin(&mut store, "last", "session");
    store
        .save_turn_usage(
            "last",
            &json!({"scope":"turn_total","session_cost_usd":0.3}),
        )
        .unwrap();
    let last_usage = store.turn_usage("last").unwrap().unwrap();
    assert_eq!(last_usage.cost_usd, None);
    assert_eq!(last_usage.session_cost_usd, Some(0.3));
    finish(&mut store, "last");
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_cost_usd, Usd::parse("0.3").unwrap());
    assert_eq!(status.unknown_cost_turns, 0);
}

#[test]
fn costs_are_session_scoped_and_regressions_do_not_invent_a_counter_epoch() {
    let (_dir, mut store) = open();
    for (id, session, usage) in [
        (
            "a",
            "one",
            json!({"scope":"last_message","session_cost_usd":0.1}),
        ),
        (
            "b",
            "one",
            json!({"scope":"last_message","session_cost_usd":0.2}),
        ),
        ("c", "two", json!({"scope":"turn_total","cost_usd":0.1})),
        ("d", "two", json!({"scope":"turn_total","cost_usd":0.2})),
        (
            "reset",
            "one",
            json!({"scope":"turn_total","session_cost_usd":0.01}),
        ),
        (
            "after-reset",
            "one",
            json!({"scope":"turn_total","session_cost_usd":0.3}),
        ),
    ] {
        begin(&mut store, id, session);
        store.save_turn_usage(id, &usage).unwrap();
        finish(&mut store, id);
    }
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_cost_usd, Usd::parse("0.5").unwrap());
    assert_eq!(status.unknown_cost_turns, 2);
    authorize(&mut store, limits(None, Some("0.4")));
    assert_eq!(
        store.reported_budget().unwrap().blockers,
        [BudgetBlocker::CostReached, BudgetBlocker::CostUsageUnknown]
    );
}

#[test]
fn admitted_turn_and_budget_count_commit_or_rollback_together() {
    let (_dir, mut store) = open();
    authorize(&mut store, limits(Some(20), None));
    let turn = input(&mut store, "a", "a");
    store.connection.execute_batch("CREATE TRIGGER fail_turn BEFORE INSERT ON turns BEGIN SELECT RAISE(ABORT,'test budget rollback'); END;").unwrap();
    assert!(store.begin_admitted_turn(&turn).is_err());
    assert_eq!(store.state().unwrap().authorization.used_turns, 0);
    assert_eq!(
        store.message(&turn.messages[0]).unwrap().delivery,
        MessageDelivery::Queued
    );
    store
        .connection
        .execute_batch("DROP TRIGGER fail_turn")
        .unwrap();
    store.begin_admitted_turn(&turn).unwrap();
    assert_eq!(store.state().unwrap().authorization.used_turns, 1);
    store.save_turn_usage("a", &total(10, 10)).unwrap();
    finish(&mut store, "a");
    let blocked = input(&mut store, "b", "b");
    assert_eq!(
        store.begin_admitted_turn(&blocked),
        Err(E::ReportedBudgetExhausted)
    );
    assert_eq!(store.state().unwrap().authorization.used_turns, 1);
    assert_eq!(
        store.message(&blocked.messages[0]).unwrap().delivery,
        MessageDelivery::Queued
    );
    authorize(&mut store, limits(Some(21), None));
    store
        .decide("pause", None, &"pause", |s| {
            s.control = LabControl::Paused;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        store.begin_admitted_turn(&blocked),
        Err(E::InvalidTransition)
    );
}

#[test]
fn legacy_gap_in_admission_history_is_not_a_zero_cost_project() {
    let (_dir, mut store) = open();
    store
        .decide("legacy-count", None, &1, |s| {
            s.authorization.used_turns = 1;
            Ok(())
        })
        .unwrap();
    let status = store.reported_budget().unwrap();
    assert_eq!(
        (
            status.unrecorded_turns,
            status.unknown_token_turns,
            status.unknown_cost_turns
        ),
        (1, 1, 1)
    );
    assert!(!status.blocked());
}

#[test]
fn same_turn_counter_regression_remains_unknown_after_later_updates() {
    let (_dir, mut store) = open();
    begin(&mut store, "a", "s");
    for (input, output, cost) in [(20, 5, 0.5), (10, 3, 0.2), (30, 7, 0.7)] {
        store.save_turn_usage("a", &json!({"scope":"turn_total","token_coverage":"native_turn","input_includes_cache":true,"input_tokens":input,"output_tokens":output,"session_cost_usd":cost})).unwrap();
    }
    finish(&mut store, "a");
    let status = store.reported_budget().unwrap();
    assert_eq!(
        (status.unknown_token_turns, status.unknown_cost_turns),
        (1, 1)
    );
    assert_eq!(status.reported_cost_usd, Usd::parse("0.5").unwrap());
}

#[test]
fn in_flight_token_regression_keeps_the_trusted_lower_bound_and_blocks_admission() {
    let (dir, mut store) = open();
    authorize(&mut store, limits(Some(100), None));
    begin(&mut store, "running", "s");
    store.save_turn_usage("running", &total(90, 10)).unwrap();
    assert_eq!(
        store.reported_budget().unwrap().blockers,
        [BudgetBlocker::TokensReached]
    );
    for report in [total(80, 10), total(120, 15)] {
        store.save_turn_usage("running", &report).unwrap();
        let status = store.reported_budget().unwrap();
        assert_eq!(
            (
                status.reported_tokens,
                status.unknown_token_turns,
                status.in_flight_turns
            ),
            (100, 1, 1)
        );
        assert_eq!(
            status.blockers,
            [
                BudgetBlocker::TokensReached,
                BudgetBlocker::TokenUsageUnknown
            ]
        );
    }
    authorize(&mut store, limits(Some(1000), None));
    let next = input(&mut store, "next", "other");
    assert_eq!(store.begin_admitted_turn(&next), Err(E::BudgetUsageUnknown));
    drop(store);
    let store = ConversationStore::open(&dir.path(), "budget-project").unwrap();
    let status = store.reported_budget().unwrap();
    assert_eq!(
        (status.reported_tokens, status.unknown_token_turns),
        (100, 1)
    );
    assert_eq!(status.check(), Err(E::BudgetUsageUnknown));
}

#[test]
fn explicit_native_regression_is_not_an_ordinary_unreported_in_flight_turn() {
    let (_dir, mut store) = open();
    authorize(&mut store, limits(Some(100), None));
    begin(&mut store, "running", "s");
    let unknown = json!({"scope":"turn_total","token_coverage":"unknown","input_includes_cache":true,"input_tokens":50,"output_tokens":5});
    store.save_turn_usage("running", &unknown).unwrap();
    assert!(!store.reported_budget().unwrap().blocked());
    let mut regressed = unknown;
    regressed["token_counter_regressed"] = json!(true);
    store.save_turn_usage("running", &regressed).unwrap();
    let status = store.reported_budget().unwrap();
    assert_eq!((status.reported_tokens, status.unknown_token_turns), (0, 1));
    assert_eq!(status.check(), Err(E::BudgetUsageUnknown));
}

#[test]
fn a_scope_change_cannot_erase_a_complete_token_bound_or_hide_its_regression() {
    let (_dir, mut store) = open();
    authorize(&mut store, limits(Some(100), None));
    begin(&mut store, "running", "s");
    for input in [40, 20] {
        store.save_turn_usage("running", &json!({"scope":"last_request","token_coverage":"last_request","input_includes_cache":true,"input_tokens":input,"output_tokens":2})).unwrap();
        assert!(
            !store
                .turn_usage("running")
                .unwrap()
                .unwrap()
                .metering
                .unwrap()
                .token_counter_regressed
        );
    }
    store.save_turn_usage("running", &total(90, 10)).unwrap();
    store.save_turn_usage("running", &json!({"scope":"last_request","token_coverage":"last_request","input_includes_cache":true,"input_tokens":20,"output_tokens":2})).unwrap();
    assert_eq!(store.reported_budget().unwrap().reported_tokens, 100);
    store.save_turn_usage("running", &total(80, 10)).unwrap();
    let status = store.reported_budget().unwrap();
    assert_eq!(
        (status.reported_tokens, status.unknown_token_turns),
        (100, 1)
    );
    assert_eq!(status.check(), Err(E::BudgetUsageUnknown));
}

#[test]
fn cross_turn_cost_regression_survives_replacement_and_reopen_without_covering_a_gap() {
    let (dir, mut store) = open();
    authorize(&mut store, limits(None, Some("0.5")));
    begin(&mut store, "a", "s");
    store
        .save_turn_usage("a", &json!({"scope":"turn_total","session_cost_usd":0.5}))
        .unwrap();
    finish(&mut store, "a");
    begin(&mut store, "gap", "s");
    finish(&mut store, "gap");
    begin(&mut store, "b", "s");
    let prior = prior_cumulative(&store.connection, "b")
        .unwrap()
        .snapshot
        .unwrap();
    for cumulative in [0.2, 0.7] {
        store
            .save_turn_usage(
                "b",
                &json!({"scope":"turn_total","session_cost_usd":cumulative}),
            )
            .unwrap();
        let meter = store.turn_usage("b").unwrap().unwrap().metering.unwrap();
        assert!(meter.cumulative_regressed);
        assert_eq!(meter.session_cost_usd, Some(prior.1));
        assert_eq!(meter.cumulative_covered_order, Some(prior.0));
        let status = store.reported_budget().unwrap();
        assert_eq!(status.reported_cost_usd.to_string(), "0.5");
        assert_eq!((status.unknown_cost_turns, status.in_flight_turns), (2, 1));
    }
    finish(&mut store, "b");
    drop(store);
    let mut store = ConversationStore::open(&dir.path(), "budget-project").unwrap();
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_cost_usd.to_string(), "0.5");
    assert_eq!(status.unknown_cost_turns, 2);
    assert_eq!(
        status.blockers,
        [BudgetBlocker::CostReached, BudgetBlocker::CostUsageUnknown]
    );
    authorize(&mut store, limits(None, Some("100")));
    assert_eq!(
        store.reported_budget().unwrap().check(),
        Err(E::BudgetUsageUnknown)
    );
}

#[test]
fn an_earlier_valid_snapshot_of_the_same_turn_still_covers_prior_missing_costs() {
    let (_dir, mut store) = open();
    begin(&mut store, "a", "s");
    store
        .save_turn_usage("a", &json!({"scope":"turn_total","session_cost_usd":0.5}))
        .unwrap();
    finish(&mut store, "a");
    begin(&mut store, "gap", "s");
    finish(&mut store, "gap");
    begin(&mut store, "b", "s");
    for cumulative in [0.6, 0.2, 0.7] {
        store
            .save_turn_usage(
                "b",
                &json!({"scope":"turn_total","session_cost_usd":cumulative}),
            )
            .unwrap();
    }
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_cost_usd.to_string(), "0.6");
    assert_eq!(status.unknown_cost_turns, 1);
}

#[test]
fn direct_turn_cost_regression_keeps_its_trusted_lower_bound_until_valid_coverage() {
    let (dir, mut store) = open();
    authorize(&mut store, limits(None, Some("0.5")));
    begin(&mut store, "a", "s");
    store
        .save_turn_usage("a", &json!({"scope":"turn_total","cost_usd":0.5}))
        .unwrap();
    // A last-message report is not a replacement for a whole-turn total.
    store
        .save_turn_usage("a", &json!({"scope":"last_message","cost_usd":0.01}))
        .unwrap();
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_cost_usd.to_string(), "0.5");
    assert_eq!(status.blockers, [BudgetBlocker::CostReached]);
    for cost in [0.2, 0.7] {
        store
            .save_turn_usage("a", &json!({"scope":"turn_total","cost_usd":cost}))
            .unwrap();
        let status = store.reported_budget().unwrap();
        assert_eq!(status.reported_cost_usd.to_string(), "0.5");
        assert_eq!((status.unknown_cost_turns, status.in_flight_turns), (1, 1));
        assert_eq!(status.check(), Err(E::BudgetUsageUnknown));
    }
    finish(&mut store, "a");
    drop(store);
    let mut store = ConversationStore::open(&dir.path(), "budget-project").unwrap();
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_cost_usd.to_string(), "0.5");
    assert_eq!(status.unknown_cost_turns, 1);
    // A later trustworthy session snapshot covers this earlier direct-cost gap.
    begin(&mut store, "b", "s");
    store
        .save_turn_usage("b", &json!({"scope":"last_message","session_cost_usd":0.9}))
        .unwrap();
    finish(&mut store, "b");
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_cost_usd.to_string(), "0.9");
    assert_eq!(status.unknown_cost_turns, 0);
}

#[test]
fn a_contradictory_cumulative_snapshot_cannot_clear_direct_cost_uncertainty() {
    let (dir, mut store) = open();
    authorize(&mut store, limits(None, Some("0.5")));
    begin(&mut store, "a", "s");
    for cost in [0.5, 0.2] {
        store
            .save_turn_usage("a", &json!({"scope":"turn_total","cost_usd":cost}))
            .unwrap();
    }
    finish(&mut store, "a");
    begin(&mut store, "b", "s");
    store
        .save_turn_usage("b", &json!({"scope":"turn_total","session_cost_usd":0.4}))
        .unwrap();
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_cost_usd.to_string(), "0.5");
    assert_eq!(status.unknown_cost_turns, 2);
    assert_eq!(
        status.blockers,
        [BudgetBlocker::CostReached, BudgetBlocker::CostUsageUnknown]
    );
    drop(store);
    let mut store = ConversationStore::open(&dir.path(), "budget-project").unwrap();
    store
        .save_turn_usage("b", &json!({"scope":"turn_total","session_cost_usd":0.9}))
        .unwrap();
    let meter = store.turn_usage("b").unwrap().unwrap().metering.unwrap();
    assert!(meter.cumulative_regressed);
    assert_eq!(meter.session_cost_usd, None);
    assert_eq!(meter.cumulative_covered_order, None);
    finish(&mut store, "b");
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_cost_usd.to_string(), "0.5");
    assert_eq!(status.unknown_cost_turns, 2);
    authorize(&mut store, limits(None, Some("100")));
    assert_eq!(
        store.reported_budget().unwrap().check(),
        Err(E::BudgetUsageUnknown)
    );
}

#[test]
fn cumulative_coverage_checks_the_snapshot_plus_all_later_direct_lower_bounds() {
    let (_dir, mut store) = open();
    for (id, report) in [
        ("a", json!({"scope":"turn_total","session_cost_usd":0.5})),
        ("b", json!({"scope":"turn_total","cost_usd":0.2})),
    ] {
        begin(&mut store, id, "s");
        store.save_turn_usage(id, &report).unwrap();
        finish(&mut store, id);
    }
    begin(&mut store, "c", "s");
    for total in [0.6, 0.9] {
        store
            .save_turn_usage("c", &json!({"scope":"turn_total","session_cost_usd":total}))
            .unwrap();
        let status = store.reported_budget().unwrap();
        assert_eq!(status.reported_cost_usd.to_string(), "0.7");
        assert_eq!(status.unknown_cost_turns, 1);
    }
}

#[test]
fn a_direct_only_update_can_advance_beyond_a_retained_snapshot_without_regressing_it() {
    let (dir, mut store) = open();
    authorize(&mut store, limits(None, Some("0.7")));
    begin(&mut store, "a", "s");
    store
        .save_turn_usage("a", &json!({"scope":"turn_total","session_cost_usd":0.5}))
        .unwrap();
    finish(&mut store, "a");
    begin(&mut store, "b", "s");
    store
        .save_turn_usage(
            "b",
            &json!({"scope":"turn_total","cost_usd":0.1,"session_cost_usd":0.6}),
        )
        .unwrap();
    assert_eq!(
        store
            .reported_budget()
            .unwrap()
            .reported_cost_usd
            .to_string(),
        "0.6"
    );
    store
        .save_turn_usage("b", &json!({"scope":"turn_total","cost_usd":0.2}))
        .unwrap();
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_cost_usd.to_string(), "0.7");
    assert_eq!((status.unknown_cost_turns, status.in_flight_turns), (0, 1));
    assert_eq!(status.blockers, [BudgetBlocker::CostReached]);
    let meter = store.turn_usage("b").unwrap().unwrap().metering.unwrap();
    assert!(!meter.cumulative_regressed);
    assert_eq!(meter.session_cost_usd.unwrap().to_string(), "0.6");
    assert!(meter.cumulative_covered_order.is_some());
    drop(store);
    let mut store = ConversationStore::open(&dir.path(), "budget-project").unwrap();
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_cost_usd.to_string(), "0.7");
    assert_eq!(status.unknown_cost_turns, 0);
    store
        .save_turn_usage(
            "b",
            &json!({"scope":"turn_total","cost_usd":0.2,"session_cost_usd":0.7}),
        )
        .unwrap();
    let meter = store.turn_usage("b").unwrap().unwrap().metering.unwrap();
    assert!(!meter.cumulative_regressed);
    assert_eq!(meter.session_cost_usd.unwrap().to_string(), "0.7");
    assert_eq!(meter.cumulative_covered_order, None);
    finish(&mut store, "b");
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_cost_usd.to_string(), "0.7");
    assert_eq!(status.unknown_cost_turns, 0);
    authorize(&mut store, limits(None, Some("0.8")));
    assert_eq!(store.reported_budget().unwrap().check(), Ok(()));
}

#[test]
fn a_fresh_cumulative_conflict_after_a_direct_only_update_stays_unknown() {
    let (_dir, mut store) = open();
    begin(&mut store, "a", "s");
    store
        .save_turn_usage("a", &json!({"scope":"turn_total","session_cost_usd":0.5}))
        .unwrap();
    finish(&mut store, "a");
    begin(&mut store, "b", "s");
    store
        .save_turn_usage(
            "b",
            &json!({"scope":"turn_total","cost_usd":0.1,"session_cost_usd":0.6}),
        )
        .unwrap();
    store
        .save_turn_usage("b", &json!({"scope":"turn_total","cost_usd":0.2}))
        .unwrap();
    for total in [0.65, 0.9] {
        store
            .save_turn_usage("b", &json!({"scope":"turn_total","session_cost_usd":total}))
            .unwrap();
        let status = store.reported_budget().unwrap();
        assert_eq!(status.reported_cost_usd.to_string(), "0.7");
        assert_eq!(status.unknown_cost_turns, 1);
        assert!(
            store
                .turn_usage("b")
                .unwrap()
                .unwrap()
                .metering
                .unwrap()
                .cumulative_regressed
        );
    }
}

#[test]
fn same_turn_direct_bounds_and_cumulative_snapshots_are_not_double_counted() {
    let (_dir, mut store) = open();
    begin(&mut store, "a", "s");
    store
        .save_turn_usage(
            "a",
            &json!({"scope":"turn_total","cost_usd":0.2,"session_cost_usd":0.5}),
        )
        .unwrap();
    finish(&mut store, "a");
    begin(&mut store, "b", "s");
    store
        .save_turn_usage(
            "b",
            &json!({"scope":"turn_total","cost_usd":0.1,"session_cost_usd":0.6}),
        )
        .unwrap();
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_cost_usd.to_string(), "0.6");
    assert_eq!(status.unknown_cost_turns, 0);
    store
        .save_turn_usage("b", &json!({"scope":"turn_total","session_cost_usd":0.4}))
        .unwrap();
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_cost_usd.to_string(), "0.6");
    assert_eq!(status.unknown_cost_turns, 1);
    finish(&mut store, "b");

    // A first cumulative report must also cover the same turn's direct floor.
    begin(&mut store, "other", "other-session");
    store
        .save_turn_usage("other", &json!({"scope":"turn_total","cost_usd":0.5}))
        .unwrap();
    store
        .save_turn_usage(
            "other",
            &json!({"scope":"turn_total","session_cost_usd":0.4}),
        )
        .unwrap();
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_cost_usd.to_string(), "1.1");
    assert_eq!(status.unknown_cost_turns, 2);
}

#[test]
fn late_older_usage_never_uses_a_future_turn_as_its_cumulative_baseline() {
    let (_dir, mut store) = open();
    for (id, cost) in [("a", 0.1), ("b", 0.2), ("c", 0.9)] {
        begin(&mut store, id, "s");
        store
            .save_turn_usage(id, &json!({"scope":"turn_total","session_cost_usd":cost}))
            .unwrap();
        finish(&mut store, id);
    }
    assert!(
        prior_cumulative(&store.connection, "a")
            .unwrap()
            .snapshot
            .is_none()
    );
    let baseline = prior_cumulative(&store.connection, "b").unwrap();
    assert!(!baseline.regressed);
    assert_eq!(baseline.snapshot.unwrap().1.to_string(), "0.1");
    assert!(
        store
            .save_turn_usage("b", &json!({"scope":"turn_total","session_cost_usd":0.3}))
            .unwrap()
    );
    assert!(
        !store
            .save_turn_usage("b", &json!({"scope":"turn_total","session_cost_usd":0.3}))
            .unwrap()
    );
    assert_eq!(store.turn("b").unwrap().state, TurnState::Completed);
    assert_eq!(store.turn_usage("b").unwrap().unwrap().cost_usd, Some(0.2));
    assert_eq!(store.turn_usage("c").unwrap().unwrap().cost_usd, Some(0.6));
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_cost_usd.to_string(), "0.9");
    assert_eq!(status.unknown_cost_turns, 0);
}

#[test]
fn real_claude_cumulative_sequence_keeps_one_session_across_attempts_and_float_tails() {
    let (_dir, mut store) = open();
    for (i, cumulative) in [0.00036, 0.00072, 0.0009000000000000001]
        .into_iter()
        .enumerate()
    {
        let id = format!("claude-{i}");
        let mut turn = input(&mut store, &id, "same-lab-native-session");
        turn.attempt_id = format!("attempt-{i}");
        store.begin_turn(&turn).unwrap();
        store.save_turn_usage(&id, &json!({"scope":"turn_total","token_coverage":"main_loop","input_includes_cache":false,"tokens":{"input_tokens":1,"output_tokens":1,"cache_read_input_tokens":0,"cache_creation_input_tokens":0},"session_cost_usd":cumulative})).unwrap();
        finish(&mut store, &id);
    }
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_cost_usd.to_string(), "0.0009");
    assert_eq!(status.unknown_cost_turns, 0);
    assert_eq!(status.reported_tokens, 6);
}

#[test]
fn v8_upgrade_preserves_old_records_and_keeps_a_restorable_backup() {
    let (dir, mut store) = open();
    begin(&mut store, "legacy", "s");
    store
        .save_turn_usage("legacy", &json!({"input_tokens":5,"output_tokens":2}))
        .unwrap();
    finish(&mut store, "legacy");
    store.connection.execute_batch("DROP TABLE execution_control_records; DROP TABLE member_assignment_questions; DROP TABLE member_assignment_decisions; DROP TABLE member_assignment_sources; DROP TABLE cost_reservations; DROP TABLE run_usage_prices; DROP TABLE message_references; DROP TABLE material_evidence; DROP TABLE conversation_identity; UPDATE lab_state SET state=json_remove(state,'$.authorization.reported_budget'); DELETE FROM conversation_migrations WHERE version>=9; PRAGMA user_version=8;").unwrap();
    drop(store);
    let store = ConversationStore::open(&dir.path(), "budget-project").unwrap();
    assert_eq!(
        store.state().unwrap().authorization.reported_budget,
        ReportedBudgetLimits::default()
    );
    assert_eq!(store.reported_budget().unwrap().unknown_token_turns, 1);
    let backup: String = store
        .connection
        .query_row(
            "SELECT backup_path FROM conversation_migrations WHERE version=9",
            [],
            |row| row.get(0),
        )
        .unwrap();
    let old = Connection::open(backup).unwrap();
    assert_eq!(
        old.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        8
    );
    assert_eq!(
        old.query_row("SELECT count(*) FROM turns", [], |row| row.get::<_, u32>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        store
            .connection
            .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        15
    );
}

#[test]
fn unpriced_opt_in_only_relaxes_unknown_cost_and_survives_partial_updates_and_restart() {
    let (dir, mut store) = open();
    begin(&mut store, "codex", "codex-session");
    store.save_turn_usage("codex", &total(5, 2)).unwrap();
    finish(&mut store, "codex");
    authorize(&mut store, limits(None, Some("1")));
    assert_eq!(
        store.reported_budget().unwrap().blockers,
        [BudgetBlocker::CostUsageUnknown]
    );

    let mut allowed = limits(None, Some("1"));
    allowed.allow_unpriced = true;
    authorize(&mut store, allowed.clone());
    let status = store.reported_budget().unwrap();
    assert!(!status.blocked());
    assert_eq!(status.unknown_cost_turns, 1);
    for update in [
        json!({}),
        json!({"allow_unpriced":null}),
        json!({"cost_usd":"1"}),
    ] {
        let update: ReportedBudgetUpdate = serde_json::from_value(update).unwrap();
        update.apply(&mut allowed);
        assert!(allowed.allow_unpriced);
    }
    begin(&mut store, "claude", "claude-session");
    store
        .save_turn_usage("claude", &json!({"scope":"turn_total","cost_usd":1}))
        .unwrap();
    finish(&mut store, "claude");
    allowed.tokens = Some(100);
    authorize(&mut store, allowed);
    drop(store);
    let store = ConversationStore::open(&dir.path(), "budget-project").unwrap();
    let status = store.reported_budget().unwrap();
    assert!(status.limits.allow_unpriced);
    assert_eq!(
        status.blockers,
        [BudgetBlocker::TokenUsageUnknown, BudgetBlocker::CostReached]
    );
}

#[test]
fn explicit_unknown_never_reuses_a_previously_reported_zero_cost() {
    let (_dir, mut store) = open();
    begin(&mut store, "pi", "s");
    store
        .save_turn_usage("pi", &json!({"scope":"turn_total","input":1,"cost_usd":0}))
        .unwrap();
    store
        .save_turn_usage(
            "pi",
            &json!({"scope":"turn_total","input":2,"cost_usd":0,"cost_source":"unknown"}),
        )
        .unwrap();
    let usage = store.turn_usage("pi").unwrap().unwrap();
    assert_eq!(usage.cost_source(), crate::CostSource::Unknown);
    assert_eq!(usage.cost_usd, None);
    finish(&mut store, "pi");
    assert_eq!(store.reported_budget().unwrap().unknown_cost_turns, 1);
}

fn observe_runtime(store: &mut ConversationStore, session: &str, runtime: crate::AgentRuntime) {
    store
        .record_attempt(&crate::AttemptObservation {
            observed_effort: None,
            attempt_id: format!("attempt-{session}"),
            session_id: session.into(),
            instance_id: "agent".into(),
            runtime,
            runtime_version: "fixture".into(),
            task_id: None,
            run_id: None,
            resumed: false,
            launch: crate::LaunchObservation::default(),
            observed_at_ms: None,
            confirmed: false,
            observed_model: None,
            observed_provider: None,
            confirmed_at_ms: None,
            tool_evidence: None,
            header_capture: None,
        })
        .unwrap();
}

#[test]
fn cost_classes_and_unpriced_sources_keep_native_estimated_and_unknown_separate() {
    let (dir, mut store) = open();
    observe_runtime(&mut store, "c", crate::AgentRuntime::Codex);
    observe_runtime(&mut store, "p", crate::AgentRuntime::Catalog("pi".into()));
    for (id, session, report) in [
        ("native", "n", json!({"scope":"turn_total","cost_usd":0.2})),
        (
            "estimated",
            "c",
            json!({"scope":"turn_total","cost_source":"estimated","cost_usd":0.3}),
        ),
        (
            "unknown",
            "p",
            json!({"scope":"turn_total","cost_source":"unknown","cost_usd":0}),
        ),
        ("unobserved", "old", json!({"scope":"turn_total","input":1})),
    ] {
        begin(&mut store, id, session);
        assert!(store.save_turn_usage(id, &report).unwrap());
        finish(&mut store, id);
    }
    authorize(&mut store, limits(None, Some("1")));
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_cost_usd.to_string(), "0.2");
    assert_eq!(status.native_cost_turns, 1);
    assert_eq!(status.estimated_cost_usd.to_string(), "0.3");
    assert_eq!(status.estimated_cost_turns, 1);
    assert_eq!(status.unknown_cost_turns, 3);
    assert_eq!(status.unpriced_sources.len(), 3);
    let codex = status
        .unpriced_sources
        .iter()
        .find(|source| source.runtime == Some(crate::AgentRuntime::Codex))
        .unwrap();
    assert_eq!(codex.turn_ids, ["estimated"]);
    assert_eq!((codex.estimated_turns, codex.unknown_turns), (1, 0));
    let pi = status
        .unpriced_sources
        .iter()
        .find(|source| source.runtime == Some(crate::AgentRuntime::Catalog("pi".into())))
        .unwrap();
    assert_eq!(pi.turn_ids, ["unknown"]);
    assert_eq!((pi.estimated_turns, pi.unknown_turns), (0, 1));
    drop(store);
    let store = ConversationStore::open(&dir.path(), "budget-project").unwrap();
    assert_eq!(store.reported_budget().unwrap(), status);
    let estimate = store.turn_usage("estimated").unwrap().unwrap();
    assert_eq!(estimate.cost_usd, None);
    assert_eq!(estimate.estimated_cost_usd.unwrap().to_string(), "0.3");
    assert_eq!(estimate.cost_source(), crate::CostSource::Estimated);
}

#[test]
fn source_changes_do_not_mix_estimates_with_native_cost_or_trust_unknown_labels() {
    let (_dir, mut store) = open();
    begin(&mut store, "turn", "s");
    for (report, expected_source, expected_native, expected_estimate) in [
        (
            json!({"scope":"turn_total","cost_source":"estimated","cost_usd":0.2}),
            crate::CostSource::Estimated,
            None,
            Some("0.2"),
        ),
        (
            json!({"scope":"turn_total","input":1}),
            crate::CostSource::Estimated,
            None,
            Some("0.2"),
        ),
        (
            json!({"scope":"turn_total","cost_usd":0.3}),
            crate::CostSource::Native,
            Some(0.3),
            None,
        ),
        (
            json!({"scope":"turn_total","cost_source":"unrecognized","cost_usd":9}),
            crate::CostSource::Unknown,
            None,
            None,
        ),
        (
            json!({"scope":"turn_total","cost_source":"estimated","cost_usd":-1}),
            crate::CostSource::Estimated,
            None,
            None,
        ),
    ] {
        store.save_turn_usage("turn", &report).unwrap();
        let usage = store.turn_usage("turn").unwrap().unwrap();
        assert_eq!(usage.cost_source(), expected_source, "{report}");
        assert_eq!(usage.cost_usd, expected_native, "{report}");
        assert_eq!(
            usage
                .estimated_cost_usd
                .map(|cost| cost.to_string())
                .as_deref(),
            expected_estimate,
            "{report}"
        );
    }
    finish(&mut store, "turn");
    assert_eq!(store.reported_budget().unwrap().estimated_cost_turns, 0);
}

#[test]
fn older_json_defaults_to_native_or_unknown_without_rewriting_historical_prices() {
    let (dir, mut store) = open();
    begin(&mut store, "old", "s");
    store
        .save_turn_usage("old", &json!({"scope":"turn_total","cost_usd":0.3}))
        .unwrap();
    finish(&mut store, "old");
    store.connection.execute_batch("UPDATE turn_usage SET record=json_remove(record,'$.cost_source','$.estimated_cost_usd'); UPDATE lab_state SET state=json_remove(state,'$.authorization.reported_budget.allow_unpriced');").unwrap();
    drop(store);
    let store = ConversationStore::open(&dir.path(), "budget-project").unwrap();
    let usage = store.turn_usage("old").unwrap().unwrap();
    assert_eq!(usage.cost_source(), crate::CostSource::Native);
    assert_eq!(
        serde_json::to_value(usage).unwrap()["cost_source"],
        "native"
    );
    assert!(!store.reported_budget().unwrap().limits.allow_unpriced);
    assert_eq!(
        store
            .reported_budget()
            .unwrap()
            .reported_cost_usd
            .to_string(),
        "0.3"
    );
}

#[test]
fn token_scope_change_does_not_relabel_or_erase_a_native_cost_lower_bound() {
    let (_dir, mut store) = open();
    begin(&mut store, "turn", "s");
    store
        .save_turn_usage("turn", &json!({"scope":"turn_total","cost_usd":0.4}))
        .unwrap();
    store
        .save_turn_usage("turn", &json!({"scope":"last_message","input":2}))
        .unwrap();
    let usage = store.turn_usage("turn").unwrap().unwrap();
    assert_eq!(usage.cost_source(), crate::CostSource::Native);
    assert_eq!(
        store
            .reported_budget()
            .unwrap()
            .reported_cost_usd
            .to_string(),
        "0.4"
    );
    finish(&mut store, "turn");
    assert_eq!(store.reported_budget().unwrap().unknown_cost_turns, 1);
}

#[test]
fn later_native_cumulative_coverage_removes_unpriced_estimates_without_double_counting() {
    let (_dir, mut store) = open();
    begin(&mut store, "estimated", "s");
    store
        .save_turn_usage(
            "estimated",
            &json!({"scope":"turn_total","cost_source":"estimated","cost_usd":0.2}),
        )
        .unwrap();
    finish(&mut store, "estimated");
    begin(&mut store, "native", "s");
    store
        .save_turn_usage(
            "native",
            &json!({"scope":"turn_total","session_cost_usd":0.3}),
        )
        .unwrap();
    finish(&mut store, "native");
    let status = store.reported_budget().unwrap();
    assert_eq!(status.reported_cost_usd.to_string(), "0.3");
    assert_eq!(status.estimated_cost_usd.to_string(), "0");
    assert_eq!(status.estimated_cost_turns, 0);
    assert_eq!(status.native_cost_turns, 2);
    assert_eq!(status.unknown_cost_turns, 0);
    assert!(status.unpriced_sources.is_empty());
    assert_eq!(
        store
            .turn_usage("estimated")
            .unwrap()
            .unwrap()
            .cost_source(),
        crate::CostSource::Estimated
    );
}
