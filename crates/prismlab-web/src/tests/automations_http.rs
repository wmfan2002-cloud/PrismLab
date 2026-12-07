//! Automation-only tests. Mounting automations.rs includes this module; these
//! fixtures use private temporary directories and never start a native Agent.
use super::*;

use axum::{body::Body, http::Request};
use http_body_util::BodyExt;
use prismlab_collaboration::{Availability, ChannelContext, ChannelFactory, NativeChannel};
use prismlab_domain::ProjectId;
use prismlab_host::{
    WorkspaceLease,
    agent_config::{
        AclBackend, AgentConfigError, AgentConfigPaths, AgentConfigService, DiscoveryEnvironment,
        builtin_catalog,
    },
};
use tower::ServiceExt;

struct Root(PathBuf);
impl Root {
    fn new() -> Self {
        let root = std::env::temp_dir().join(fresh_id("prismlab-automations-test-").unwrap());
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
}
impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Debug)]
struct FixtureAcl;
impl AclBackend for FixtureAcl {
    fn secure_private_directory(&self, _: &Path) -> Result<(), AgentConfigError> {
        Ok(())
    }
    fn copy_acl(&self, _: &Path, _: &Path) -> Result<(), AgentConfigError> {
        Ok(())
    }
}
struct NoLaunch;
impl ChannelFactory for NoLaunch {
    fn availability(&self, _: &AgentInstance) -> Availability {
        Availability {
            availability: "available",
            detail: None,
        }
    }
    fn start(&mut self, _: &ChannelContext) -> Result<Box<dyn NativeChannel>, CollaborationError> {
        panic!("automation tests must never launch native Agents")
    }
}

struct Fixture {
    router: Router,
    manager: Arc<Projects>,
    root: Root,
}
impl Fixture {
    fn new() -> Self {
        let root = Root::new();
        for name in ["workspace", "state", "native"] {
            fs::create_dir_all(root.0.join(name)).unwrap();
        }
        let configuration = Arc::new(
            AgentConfigService::open_with_acl(
                AgentConfigPaths {
                    private_root: root.0.join("configuration"),
                    claude_settings: root.0.join("native/settings.json"),
                    codex_config: root.0.join("native/config.toml"),
                    forbidden_roots: vec![root.0.join("workspace"), root.0.join("state")],
                },
                Arc::new(FixtureAcl),
            )
            .unwrap(),
        );
        let context = crate::agent_config::Context::configured(
            configuration,
            DiscoveryEnvironment::default(),
            None,
        )
        .unwrap();
        let agents = Arc::new(
            crate::agents::AgentDirectory::with(
                builtin_catalog().unwrap(),
                DiscoveryEnvironment::default(),
            )
            .with_channels(context.applied_channels()),
        );
        let lease = WorkspaceLease::acquire(
            &root.0.join("workspace"),
            &root.0.join("state"),
            ProjectId::new("automation-project").unwrap(),
        )
        .unwrap();
        let token = Arc::new("automation-fixture-token".to_owned());
        let owner = ProjectController::open(
            lease,
            "自动化测试".into(),
            token.as_str().into(),
            Box::new(NoLaunch),
            "http://127.0.0.1:3847/api/bridge/v1".into(),
        )
        .unwrap();
        let manager = Projects::new(
            crate::server::AppState::new(owner, token.clone()),
            token,
            "http://127.0.0.1:3847/api/bridge/v1".into(),
            agents,
        )
        .unwrap();
        let router = routes().with_state(manager.clone());
        Self {
            router,
            manager,
            root,
        }
    }
    fn store(&self) -> Arc<AutomationStore> {
        let (root, scheduler) = scheduler(&self.manager).unwrap();
        scheduler.store(&root).unwrap()
    }
}

struct FixedClock(i64);
impl LocalClock for FixedClock {
    fn offset_seconds(&self, _: i64) -> Result<i64, ApiError> {
        Ok(self.0)
    }
}

fn at(value: &str) -> u64 {
    Connection::open_in_memory()
        .unwrap()
        .query_row("SELECT unixepoch(?1) * 1000", [value], |row| row.get(0))
        .unwrap()
}
fn schedule(value: Value) -> AutomationSchedule {
    serde_json::from_value(value).unwrap()
}
fn input(schedule: Value) -> AutomationInput {
    serde_json::from_value(json!({"title":"每日研究", "prompt":"整理本项目的研究进展", "schedule":schedule, "project_id":"automation-project", "control_mode":"fine"})).unwrap()
}
fn manual_input() -> Value {
    serde_json::to_value(input(json!({"kind":"manual"}))).unwrap()
}

fn wait_for_scheduler(scheduler: &Scheduler) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while scheduler.tick.lock().unwrap().running {
        assert!(
            std::time::Instant::now() < deadline,
            "scheduler did not finish"
        );
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

fn worker_spawns(scheduler: &Scheduler) -> usize {
    scheduler
        .worker_spawns
        .load(std::sync::atomic::Ordering::Relaxed)
}

#[test]
fn automation_mutations_publish_generation_and_unread_without_prompts() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let events = fixture.manager.agents.events();
    let initial = events.recorded("automations").last().unwrap()["generation"]
        .as_u64()
        .unwrap();
    store
        .create(
            input(json!({"kind":"manual"})),
            at("2026-12-06"),
            &FixedClock(0),
        )
        .unwrap();
    store
        .change(|data| {
            data.items[0].unread = true;
            Ok(())
        })
        .unwrap();
    let emitted = events.recorded("automations");
    assert_eq!(
        emitted.last().unwrap(),
        &json!({"generation":initial+2,"unread_count":1})
    );
    assert!(
        emitted
            .iter()
            .all(|event| event.as_object().unwrap().len() == 2)
    );
}

#[test]
fn idle_scheduler_loads_once_and_does_not_spawn_or_lock_store_on_later_ticks() {
    let fixture = Fixture::new();
    let (_, scheduler) = scheduler(&fixture.manager).unwrap();
    assert!(scheduler.hint.lock().unwrap().is_none());
    let now = at("2026-12-06");
    tick_due_automations(&fixture.manager, now);
    wait_for_scheduler(&scheduler);
    assert_eq!(worker_spawns(&scheduler), 1);
    let store = fixture.store();
    store
        .create(input(json!({"kind":"manual"})), now, &FixedClock(0))
        .unwrap();
    let hint = scheduler.hint.lock().unwrap().unwrap();
    assert!(!hint.has_enabled);
    assert_eq!(hint.next_due_at_ms, None);
    // If the idle timer were to read the full store, these calls would block.
    let _state = store.state.lock().unwrap();
    for offset in 1..=60 {
        tick_due_automations(&fixture.manager, now + offset * 1000);
    }
    assert_eq!(worker_spawns(&scheduler), 1);
    assert!(!scheduler.tick.lock().unwrap().running);
}

#[test]
fn schedule_hint_skips_future_ticks_and_enabled_overdue_task_fires_immediately() {
    let fixture = Fixture::new();
    let (_, scheduler) = scheduler(&fixture.manager).unwrap();
    let now = at("2026-12-06");
    tick_due_automations(&fixture.manager, now);
    wait_for_scheduler(&scheduler);
    let store = fixture.store();
    let mut future = input(json!({"kind":"once","run_at_ms":now + MINUTE_MS}));
    future.project_id = Some("missing-project".into());
    let task = store.create(future, now, &FixedClock(0)).unwrap();
    assert_eq!(
        scheduler.hint.lock().unwrap().unwrap().next_due_at_ms,
        Some(now + MINUTE_MS)
    );
    for offset in 1..60 {
        tick_due_automations(&fixture.manager, now + offset * 1000);
    }
    assert_eq!(worker_spawns(&scheduler), 1);
    store
        .update(&task.id, json!({"enabled":false}), now, &FixedClock(0))
        .unwrap();
    assert!(!scheduler.hint.lock().unwrap().unwrap().has_enabled);
    store
        .update(
            &task.id,
            json!({"schedule":{"kind":"once","run_at_ms":now - 1}}),
            now,
            &FixedClock(0),
        )
        .unwrap();
    store
        .update(&task.id, json!({"enabled":true}), now, &FixedClock(0))
        .unwrap();
    // Same timestamp as the initial load: a mutation bypasses its 1s throttle.
    tick_due_automations(&fixture.manager, now);
    wait_for_scheduler(&scheduler);
    assert_eq!(worker_spawns(&scheduler), 2);
    let data = store.list().unwrap();
    assert_eq!(data["runs"][0]["scheduled_for_ms"], now - 1);
    assert_eq!(data["runs"][0]["status"], "skipped");
    assert_eq!(data["runs"][0]["skip_reason"], "project_unavailable");
    assert_eq!(data["items"][0]["enabled"], false);
    tick_due_automations(&fixture.manager, now + MINUTE_MS);
    assert_eq!(worker_spawns(&scheduler), 2);
}

#[test]
fn schedule_hint_keeps_once_claims_reconciling_after_disable_or_delete() {
    let fixture = Fixture::new();
    let store = fixture.store();
    let (_, scheduler) = scheduler(&fixture.manager).unwrap();
    let now = at("2026-12-06");
    let task = store
        .create(
            input(json!({"kind":"once","run_at_ms":now})),
            now,
            &FixedClock(0),
        )
        .unwrap();
    let (_, mut run) = store
        .claim(&task.id, Trigger::Schedule, now, &FixedClock(0))
        .unwrap()
        .unwrap();
    let hint = scheduler.hint.lock().unwrap().unwrap();
    assert!(!hint.has_enabled);
    assert!(hint.has_active && hint.needs_pass(now));
    store
        .change(|data| {
            data.items.clear();
            Ok(())
        })
        .unwrap();
    assert!(scheduler.hint.lock().unwrap().unwrap().needs_pass(now));
    run.status = RunStatus::Completed;
    run.finished_at_ms = Some(now);
    store.record(&run, true).unwrap();
    assert!(!scheduler.hint.lock().unwrap().unwrap().needs_pass(now));
    tick_due_automations(&fixture.manager, now);
    assert_eq!(worker_spawns(&scheduler), 0);
}

#[test]
fn failed_initial_load_is_retried_without_caching_an_empty_schedule() {
    let fixture = Fixture::new();
    let (root, scheduler) = scheduler(&fixture.manager).unwrap();
    let path = root.join("automations.json");
    fs::write(&path, "invalid JSON").unwrap();
    let now = at("2026-12-06");
    tick_due_automations(&fixture.manager, now);
    wait_for_scheduler(&scheduler);
    assert_eq!(worker_spawns(&scheduler), 1);
    assert!(scheduler.hint.lock().unwrap().is_none());
    fs::remove_file(path).unwrap();
    tick_due_automations(&fixture.manager, now + 1000);
    wait_for_scheduler(&scheduler);
    assert_eq!(worker_spawns(&scheduler), 2);
    assert!(!scheduler.hint.lock().unwrap().unwrap().has_enabled);
    tick_due_automations(&fixture.manager, now + 2000);
    assert_eq!(worker_spawns(&scheduler), 2);
}

async fn request(router: &Router, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap())
}
async fn ok(router: &Router, method: &str, path: &str, body: Value) -> Value {
    let (status, value) = request(router, method, path, body).await;
    assert_eq!(status, StatusCode::OK, "{method} {path}: {value}");
    value
}

#[test]
fn all_schedules_find_the_next_slot_and_respect_strict_boundaries() {
    let clock = FixedClock(0);
    let cases = [
        (
            json!({"kind":"hourly","every_hours":3}),
            "2026-12-04 23:59:00",
            "2026-12-05 00:00:00",
        ),
        (
            json!({"kind":"hourly","every_hours":6}),
            "2026-12-04 06:00:00",
            "2026-12-04 12:00:00",
        ),
        (
            json!({"kind":"daily","time":"09:30"}),
            "2026-12-04 09:30:00",
            "2026-12-05 09:30:00",
        ),
        (
            json!({"kind":"weekdays","time":"09:00"}),
            "2026-12-04 09:00:00",
            "2026-12-07 09:00:00",
        ),
        (
            json!({"kind":"weekly","days":[0,2],"time":"08:00"}),
            "2026-12-06 08:00:00",
            "2026-12-08 08:00:00",
        ),
        (
            json!({"kind":"weekly","days":[1],"time":"00:00"}),
            "2026-12-07 00:00:00",
            "2026-12-14 00:00:00",
        ),
        (
            json!({"kind":"interval","every_minutes":90}),
            "2026-12-04 23:15:27",
            "2026-12-05 00:45:27",
        ),
        (
            json!({"kind":"cron","expression":"*/15 9-17 * * 1-5"}),
            "2026-12-04 17:45:00",
            "2026-12-07 09:00:00",
        ),
        (
            json!({"kind":"cron","expression":"5,35 8-10/2 * * 0,6"}),
            "2026-12-04 23:00:00",
            "2026-12-05 08:05:00",
        ),
        (
            json!({"kind":"cron","expression":"0 0 1 * 1"}),
            "2026-12-01 00:00:00",
            "2026-12-07 00:00:00",
        ),
        (
            json!({"kind":"cron","expression":"0 0 * * 7"}),
            "2026-12-05 00:00:00",
            "2026-12-06 00:00:00",
        ),
        (
            json!({"kind":"cron","expression":"0 0 29 2 *"}),
            "2096-02-29 00:00:00",
            "2104-02-29 00:00:00",
        ),
    ];
    for (spec, from, expected) in cases {
        assert_eq!(
            schedule(spec.clone()).next_after(at(from), &clock).unwrap(),
            Some(at(expected)),
            "{spec}"
        );
    }
    assert_eq!(
        AutomationSchedule::Manual
            .next_after(at("2026-12-04"), &clock)
            .unwrap(),
        None
    );
    let once = AutomationSchedule::Once {
        run_at_ms: at("2026-12-05"),
    };
    assert_eq!(
        once.next_after(at("2026-12-04"), &clock).unwrap(),
        Some(at("2026-12-05"))
    );
    assert_eq!(once.next_after(at("2026-12-05"), &clock).unwrap(), None);
    // Overdue Once is due immediately when created/re-enabled.
    assert_eq!(
        once.initial_next(true, at("2026-12-06"), &clock).unwrap(),
        Some(at("2026-12-05"))
    );
    for every in [1, 2, 3, 4, 6, 8, 12] {
        assert_eq!(
            AutomationSchedule::Hourly { every_hours: every }
                .next_after(at("2026-12-04"), &clock)
                .unwrap(),
            Some(at("2026-12-04") + u64::from(every) * 60 * MINUTE_MS)
        );
    }
}

#[test]
fn local_midnight_alignment_uses_local_date_and_weekday() {
    let clock = FixedClock(8 * 3600);
    assert_eq!(
        schedule(json!({"kind":"hourly","every_hours":12}))
            .next_after(at("2026-12-04 15:59:00"), &clock)
            .unwrap(),
        Some(at("2026-12-04 16:00:00"))
    );
    assert_eq!(
        schedule(json!({"kind":"weekly","days":[0],"time":"00:15"}))
            .next_after(at("2026-12-05 15:00:00"), &clock)
            .unwrap(),
        Some(at("2026-12-05 16:15:00"))
    );
    assert_eq!(
        schedule(json!({"kind":"cron","expression":"0 9 * * 1"}))
            .next_after(at("2026-12-06 23:00:00"), &clock)
            .unwrap(),
        Some(at("2026-12-07 01:00:00"))
    );
}

struct DstClock;
impl LocalClock for DstClock {
    fn offset_seconds(&self, utc: i64) -> Result<i64, ApiError> {
        Ok(
            if utc >= (at("2026-03-08 07:00:00") / 1000) as i64
                && utc < (at("2026-11-01 06:00:00") / 1000) as i64
            {
                -4 * 3600
            } else {
                -5 * 3600
            },
        )
    }
}
#[test]
fn daylight_saving_gap_advances_once_and_fold_does_not_fire_twice() {
    let gap = schedule(json!({"kind":"daily","time":"02:30"}));
    assert_eq!(
        gap.next_after(at("2026-03-08 05:00:00"), &DstClock)
            .unwrap(),
        Some(at("2026-03-08 07:30:00"))
    );
    let fold = schedule(json!({"kind":"daily","time":"01:30"}));
    assert_eq!(
        fold.next_after(at("2026-11-01 04:00:00"), &DstClock)
            .unwrap(),
        Some(at("2026-11-01 05:30:00"))
    );
    assert_eq!(
        fold.next_after(at("2026-11-01 05:30:00"), &DstClock)
            .unwrap(),
        Some(at("2026-11-02 06:30:00"))
    );
    assert_eq!(
        fold.calendar_slot(at("2026-11-01 06:40:00"), true, &DstClock)
            .unwrap(),
        Some(at("2026-11-01 05:30:00"))
    );
}

#[test]
fn invalid_schedule_forms_are_rejected() {
    for value in [
        json!({"kind":"interval","every_minutes":4}),
        json!({"kind":"interval","every_minutes":10081}),
        json!({"kind":"hourly","every_hours":5}),
        json!({"kind":"hourly","every_hours":0}),
        json!({"kind":"daily","time":"9:00"}),
        json!({"kind":"daily","time":"24:00"}),
        json!({"kind":"weekdays","time":"12:60"}),
        json!({"kind":"weekly","days":[],"time":"09:00"}),
        json!({"kind":"weekly","days":[7],"time":"09:00"}),
        json!({"kind":"once","run_at_ms":u64::MAX}),
    ] {
        assert!(schedule(value.clone()).validate().is_err(), "{value}");
    }
    for expression in [
        "* * * *",
        "0 * * * * *",
        "60 * * * *",
        "* 24 * * *",
        "* * 0 * *",
        "* * * 13 *",
        "* * * * 8",
        "*/0 * * * *",
        "* * * * 5-1",
        "* * * * MON",
        "0 0 31 2 *",
        "0 0 L * *",
        "0 0 ? * *",
        "1,,2 * * * *",
        "0/1/2 * * * *",
    ] {
        assert!(Cron::parse(expression).is_err(), "{expression}");
    }
}

#[test]
fn sleep_catchup_claims_only_latest_slot_with_one_missed_audit() {
    let root = Root::new();
    let store = AutomationStore::open(&root.0).unwrap();
    let start = at("2026-12-04 08:00:00");
    let task = store
        .create(
            input(json!({"kind":"interval","every_minutes":5})),
            start,
            &FixedClock(0),
        )
        .unwrap();
    let now = start + 27 * MINUTE_MS;
    let (_, run) = store
        .claim(&task.id, Trigger::Schedule, now, &FixedClock(0))
        .unwrap()
        .unwrap();
    assert_eq!(run.scheduled_for_ms, start + 25 * MINUTE_MS);
    let data = &store.state.lock().unwrap().data;
    assert_eq!(data.runs.len(), 2);
    assert_eq!(data.runs[0].status, RunStatus::Missed);
    assert_eq!(data.runs[0].scheduled_for_ms, start + 5 * MINUTE_MS);
    assert_eq!(data.items[0].next_run_at_ms, Some(start + 30 * MINUTE_MS));
    assert!(data.items[0].unread);
    // A separate reopened store verifies the durable next slot, not a memory-only fence.
    let reopened = AutomationStore::open(&root.0).unwrap();
    assert!(
        reopened
            .claim(&task.id, Trigger::Schedule, now, &FixedClock(0))
            .unwrap()
            .is_none()
    );
}

#[test]
fn calendar_catchup_crosses_weeks_without_replaying_every_day() {
    let s = schedule(json!({"kind":"weekdays","time":"09:00"}));
    let (last, next) = s
        .due_slots(
            at("2026-11-23 09:00:00"),
            at("2026-12-06 17:00:00"),
            &FixedClock(0),
        )
        .unwrap();
    assert_eq!(last, at("2026-12-04 09:00:00"));
    assert_eq!(next, Some(at("2026-12-07 09:00:00")));
}

#[test]
fn previous_running_skips_survive_history_eviction_and_once_disables() {
    let root = Root::new();
    let store = AutomationStore::open(&root.0).unwrap();
    let start = at("2026-12-04");
    let task = store
        .create(
            input(json!({"kind":"interval","every_minutes":5})),
            start,
            &FixedClock(0),
        )
        .unwrap();
    let (_, active) = store
        .claim(
            &task.id,
            Trigger::Schedule,
            start + 5 * MINUTE_MS,
            &FixedClock(0),
        )
        .unwrap()
        .unwrap();
    // Model a long-running first turn and enough skip audits to evict it.
    store
        .change(|data| {
            for _ in 0..MAX_RUNS {
                let mut skip = active.clone();
                skip.run_id = fresh_id("skip-")?;
                skip.status = RunStatus::Skipped;
                data.runs.push(skip);
            }
            Ok(())
        })
        .unwrap();
    let store = AutomationStore::open(&root.0).unwrap();
    let (_, skipped) = store
        .claim(
            &task.id,
            Trigger::Schedule,
            start + 10 * MINUTE_MS,
            &FixedClock(0),
        )
        .unwrap()
        .unwrap();
    assert_eq!(skipped.status, RunStatus::Skipped);
    assert_eq!(skipped.skip_reason.as_deref(), Some("previous_running"));
    assert_eq!(
        store.state.lock().unwrap().data.items[0].next_run_at_ms,
        Some(start + 15 * MINUTE_MS)
    );
    assert_eq!(store.state.lock().unwrap().data.runs.len(), MAX_RUNS);
    let once = store
        .create(
            input(json!({"kind":"once","run_at_ms":start+1})),
            start,
            &FixedClock(0),
        )
        .unwrap();
    store
        .claim(&once.id, Trigger::Schedule, start + 2, &FixedClock(0))
        .unwrap();
    let state = store.state.lock().unwrap();
    let once = state.data.items.iter().find(|t| t.id == once.id).unwrap();
    assert!(!once.enabled);
    assert_eq!(once.next_run_at_ms, None);
}

#[test]
fn unsafe_or_oversized_store_is_not_overwritten() {
    let root = Root::new();
    let file = root.0.join("automations.json");
    fs::write(&file, "invalid JSON").unwrap();
    assert!(AutomationStore::open(&root.0).is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "invalid JSON");
    OpenOptions::new()
        .write(true)
        .open(&file)
        .unwrap()
        .set_len(MAX_STORE_BYTES + 1)
        .unwrap();
    assert!(AutomationStore::open(&root.0).is_err());
}

#[tokio::test]
async fn http_crud_toggle_read_and_validation() {
    let fixture = Fixture::new();
    let api = "/api/v1/automations";
    let created = ok(&fixture.router, "POST", api, manual_input()).await;
    let id = created["id"].as_str().unwrap();
    let item = format!("{api}/{id}");
    assert_eq!(created["control_mode"], "fine");
    assert!(created["next_run_at_ms"].is_null());
    let updated = ok(
        &fixture.router,
        "PUT",
        &item,
        json!({"title":"每周研究", "schedule":{"kind":"weekly","days":[1,5],"time":"08:30"}}),
    )
    .await;
    assert_eq!(updated["title"], "每周研究");
    assert!(updated["next_run_at_ms"].as_u64().is_some());
    let disabled = ok(
        &fixture.router,
        "POST",
        &format!("{item}/toggle"),
        json!({"enabled":false}),
    )
    .await;
    assert_eq!(disabled["enabled"], false);
    assert!(disabled["next_run_at_ms"].is_null());
    let enabled = ok(
        &fixture.router,
        "POST",
        &format!("{item}/toggle"),
        json!({"enabled":true}),
    )
    .await;
    assert!(enabled["next_run_at_ms"].as_u64().is_some());
    fixture
        .store()
        .change(|data| {
            data.items[0].unread = true;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        ok(
            &fixture.router,
            "POST",
            &format!("{item}/mark-read"),
            Value::Null
        )
        .await,
        json!({"id":id,"unread":false})
    );
    let listed = ok(&fixture.router, "GET", api, Value::Null).await;
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    assert!(listed["runs"].is_array());
    for bad in [
        json!({"schedule":{"kind":"interval","every_minutes":0}}),
        json!({"title":" "}),
        json!({"prompt":""}),
        json!({"next_run_at_ms":0}),
        json!({"enabled":"yes"}),
        json!({"schedule":{"kind":"cron","expression":"0 * * *"}}),
        json!({"schedule":{"kind":"daily","time":"01:00","extra":1}}),
    ] {
        assert_eq!(
            request(&fixture.router, "PUT", &item, bad).await.0,
            StatusCode::BAD_REQUEST
        );
    }
    let mut unknown = manual_input();
    unknown["extra"] = json!(true);
    assert_eq!(
        request(&fixture.router, "POST", api, unknown).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        request(
            &fixture.router,
            "POST",
            &format!("{item}/toggle"),
            json!({"enabled":1})
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let reopened = AutomationStore::open(&fixture.root.0.join("configuration")).unwrap();
    assert_eq!(reopened.list().unwrap()["items"][0]["title"], "每周研究");
    assert_eq!(
        ok(&fixture.router, "DELETE", &item, Value::Null).await,
        json!({"deleted":true,"id":id})
    );
    assert_eq!(
        request(&fixture.router, "DELETE", &item, Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn fine_run_creates_notice_reuses_and_replaces_missing_conversation() {
    let fixture = Fixture::new();
    let mut body = manual_input();
    body["session_mode"] = json!("reuse_conversation");
    let task = ok(&fixture.router, "POST", "/api/v1/automations", body).await;
    let path = format!("/api/v1/automations/{}/run", task["id"].as_str().unwrap());
    let first = ok(&fixture.router, "POST", &path, Value::Null).await;
    assert_eq!(first["run"]["status"], "awaiting_approval");
    let conversation = first["run"]["conversation_id"].as_str().unwrap();
    assert_eq!(first["automation"]["reuse_conversation_id"], conversation);
    let state = fixture
        .manager
        .conversation("automation-project", conversation)
        .unwrap();
    {
        let owner = state.owned.lock().unwrap();
        assert_eq!(owner.state().unwrap().mode, ControlMode::Fine);
        assert!(owner.conversation.active_turns().unwrap().is_empty());
        let id = first["run"]["run_id"].as_str().unwrap();
        assert!(matches!(
            owner.conversation.message(id),
            Err(CollaborationError::NotFound)
        ));
        assert!(
            owner
                .conversation
                .message(&format!("{id}-approval"))
                .unwrap()
                .text
                .contains("整理本项目的研究进展")
        );
    }
    let second = ok(&fixture.router, "POST", &path, Value::Null).await;
    assert_eq!(second["run"]["conversation_id"], conversation);
    assert_ne!(second["run"]["run_id"], first["run"]["run_id"]);
    let id = task["id"].as_str().unwrap();
    ok(
        &fixture.router,
        "PUT",
        &format!("/api/v1/automations/{id}"),
        json!({"reuse_conversation_id":"missing-conversation"}),
    )
    .await;
    let third = ok(&fixture.router, "POST", &path, Value::Null).await;
    assert_ne!(third["run"]["conversation_id"], conversation);
    assert_eq!(
        third["automation"]["reuse_conversation_id"],
        third["run"]["conversation_id"]
    );
}

#[tokio::test]
async fn scratch_target_and_missing_project_have_distinct_outcomes() {
    let fixture = Fixture::new();
    for (project, expected) in [
        (Value::Null, "awaiting_approval"),
        (json!("missing-project"), "skipped"),
    ] {
        let mut body = manual_input();
        body["project_id"] = project.clone();
        let task = ok(&fixture.router, "POST", "/api/v1/automations", body).await;
        let result = ok(
            &fixture.router,
            "POST",
            &format!("/api/v1/automations/{}/run", task["id"].as_str().unwrap()),
            Value::Null,
        )
        .await;
        assert_eq!(result["run"]["status"], expected);
        if project.is_null() {
            let project = result["run"]["project_id"].as_str().unwrap();
            let registration = fixture
                .manager
                .registry
                .lock()
                .unwrap()
                .project(project)
                .unwrap();
            assert!(crate::projects::is_scratch_project(&registration));
        } else {
            assert_eq!(result["run"]["skip_reason"], "project_unavailable");
        }
    }
}

fn seed_coordinator(owner: &mut ProjectController) {
    owner
        .put_instance(
            "seed-coordinator",
            0,
            AgentInstance {
                instance_id: "test-coordinator".into(),
                version: 0,
                label: "测试主控".into(),
                runtime: AgentRuntime::Codex,
                model: None,
                role_description: None,
                reasoning_effort: None,
                service_tier: None,
                fast_mode: None,
                ultracode: None,
                reasoning_native_reset: false,
                profile: Some(json!({"fixture":true})),
            },
        )
        .unwrap();
    owner
        .select_coordinator(
            "select-fixture",
            owner.state().unwrap().version,
            "test-coordinator",
            vec![],
            ControlMode::Automatic,
        )
        .unwrap();
}
fn begin_fixture_turn(owner: &mut ProjectController, input_id: &str) -> ChatTurn {
    let turn = ChatTurn {
        id: fresh_id("fixture-turn-").unwrap(),
        instance_id: "test-coordinator".into(),
        session_id: "fixture-session".into(),
        attempt_id: "fixture-attempt".into(),
        role: MessageAuthor::Coordinator,
        task_id: None,
        run_id: None,
        revision: None,
        messages: vec![input_id.into()],
        redelivered: vec![],
        continuation_of: None,
        auto_continued_by: None,
        state: TurnState::Writing,
        native_turn_id: None,
        summary_only: false,
        last_activity_at_ms: None,
        context: None,
    };
    owner.conversation.begin_turn(&turn).unwrap();
    turn
}

#[tokio::test]
async fn automatic_run_queues_exact_input_and_active_turn_produces_skip_audit() {
    let fixture = Fixture::new();
    let state = fixture.manager.project("automation-project").unwrap();
    seed_coordinator(&mut state.owned.lock().unwrap());
    state
        .owned
        .lock()
        .unwrap()
        .conversation
        .decide(
            "fixture-existing-session",
            None,
            &"fixture-session",
            |lab| {
                lab.coordinator.as_mut().unwrap().session_id = Some("fixture-session".into());
                Ok(())
            },
        )
        .unwrap();
    let mut body = manual_input();
    body["control_mode"] = json!("automatic");
    body["session_mode"] = json!("reuse_conversation");
    body["reuse_conversation_id"] = json!("default");
    let task = ok(&fixture.router, "POST", "/api/v1/automations", body).await;
    let path = format!("/api/v1/automations/{}/run", task["id"].as_str().unwrap());
    let result = ok(&fixture.router, "POST", &path, Value::Null).await;
    assert_eq!(result["run"]["status"], "started");
    let input_id = result["run"]["run_id"].as_str().unwrap();
    let turn = {
        let mut owner = state.owned.lock().unwrap();
        assert_eq!(
            owner
                .state()
                .unwrap()
                .coordinator
                .unwrap()
                .session_id
                .as_deref(),
            Some("fixture-session")
        );
        assert_eq!(
            owner.conversation.message(input_id).unwrap().delivery,
            MessageDelivery::Queued
        );
        begin_fixture_turn(&mut owner, input_id)
    };
    let skipped = ok(&fixture.router, "POST", &path, Value::Null).await;
    assert_eq!(skipped["run"]["status"], "skipped");
    assert_eq!(skipped["run"]["skip_reason"], "previous_running");
    state
        .owned
        .lock()
        .unwrap()
        .conversation
        .update_turn(&turn.id, TurnState::Completed, None)
        .unwrap();
    reconcile(&fixture.manager, &fixture.store(), now_ms()).unwrap();
    let stored = fixture.store();
    let state = stored.state.lock().unwrap();
    assert_eq!(
        state
            .data
            .runs
            .iter()
            .find(|r| r.run_id == input_id)
            .unwrap()
            .status,
        RunStatus::Completed
    );
    assert!(state.data.active.is_empty());
    // The newer skipped outcome remains the latest outcome.
    assert_eq!(state.data.items[0].last_outcome.as_deref(), Some("skipped"));
}

#[tokio::test]
async fn pause_preserves_control_and_preset_mode_cannot_bypass_fine() {
    let fixture = Fixture::new();
    let state = fixture.manager.project("automation-project").unwrap();
    {
        let mut owner = state.owned.lock().unwrap();
        seed_coordinator(&mut owner);
        let version = owner.state().unwrap().version;
        owner.control("pause-fixture", version, "pause").unwrap();
    }
    let mut body = manual_input();
    body["control_mode"] = json!("automatic");
    body["session_mode"] = json!("reuse_conversation");
    body["reuse_conversation_id"] = json!("default");
    let task = ok(&fixture.router, "POST", "/api/v1/automations", body).await;
    let result = ok(
        &fixture.router,
        "POST",
        &format!("/api/v1/automations/{}/run", task["id"].as_str().unwrap()),
        Value::Null,
    )
    .await;
    assert_eq!(result["run"]["status"], "awaiting_approval");
    assert_eq!(
        state.owned.lock().unwrap().state().unwrap().control,
        LabControl::Paused
    );
    fs::write(fixture.root.0.join("configuration/team-presets.json"), serde_json::to_vec(&json!({"version":1,"items":[{"id":"preset","mode":"selected","members":{"codex":{"enabled":false,"role_description":"核对结果","default_model":null}},"control_mode":"automatic","future_metadata":true}]})).unwrap()).unwrap();
    let mut body = manual_input();
    body["team_preset_id"] = json!("preset");
    let task = ok(&fixture.router, "POST", "/api/v1/automations", body).await;
    let result = ok(
        &fixture.router,
        "POST",
        &format!("/api/v1/automations/{}/run", task["id"].as_str().unwrap()),
        Value::Null,
    )
    .await;
    assert_eq!(result["run"]["status"], "awaiting_approval");
    let owner = fixture
        .manager
        .conversation(
            "automation-project",
            result["run"]["conversation_id"].as_str().unwrap(),
        )
        .unwrap();
    let owner = owner.owned.lock().unwrap();
    assert_eq!(owner.state().unwrap().mode, ControlMode::Fine);
    let preferences = crate::agent_config::read_team_preferences_in(
        owner.private_state(),
        crate::agent_config::CONVERSATION_TEAM_PREFERENCES_FILE,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        preferences.members["codex"].role_description.as_deref(),
        Some("核对结果")
    );
}

#[test]
fn restart_observation_does_not_invent_completion_or_replay_missing_input() {
    assert_eq!(
        observed_outcome(None, None, false, false).unwrap().0,
        RunStatus::Failed
    );
    let mut message = ChatMessage {
        id: "input".into(),
        sequence: 0,
        author: MessageAuthor::User,
        instance_id: None,
        task_id: None,
        run_id: None,
        kind: MessageKind::Text,
        text: "工作".into(),
        delivery: MessageDelivery::Queued,
        turn_id: None,
        recipient: Some("lead".into()),
        source_outbox: None,
        target_run: None,
    };
    assert!(observed_outcome(Some(&message), None, false, true).is_none());
    assert!(observed_outcome(Some(&message), None, false, false).is_none());
    message.delivery = MessageDelivery::Failed;
    assert_eq!(
        observed_outcome(Some(&message), None, false, true)
            .unwrap()
            .0,
        RunStatus::Failed
    );
}
