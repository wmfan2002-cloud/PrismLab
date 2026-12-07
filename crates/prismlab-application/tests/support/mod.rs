#![allow(dead_code)]

use prismlab_application::*;
use prismlab_domain::{ProjectId, TaskId};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

static NEXT: AtomicU64 = AtomicU64::new(1);

pub const REMOVE_OUTBOX_LIVE: &str = "DROP INDEX outbox_queued_task; DROP INDEX outbox_queued_kind; ALTER TABLE feedback_routes DROP COLUMN rejected; ALTER TABLE outbox DROP COLUMN kind; ALTER TABLE outbox DROP COLUMN retired_at; ALTER TABLE outbox DROP COLUMN retired; DELETE FROM schema_migrations WHERE version=12;";
pub const REMOVE_EXECUTION_POLICIES: &str = "DROP INDEX outbox_queued_task; DROP INDEX outbox_queued_kind; ALTER TABLE feedback_routes DROP COLUMN rejected; ALTER TABLE outbox DROP COLUMN kind; ALTER TABLE outbox DROP COLUMN retired_at; ALTER TABLE outbox DROP COLUMN retired; DELETE FROM schema_migrations WHERE version=12; DROP TABLE run_dispatch_selections; DROP TABLE dispatch_selection_grants; DROP TABLE run_side_effect_checks; DROP TABLE execution_policy_commands; DROP TABLE task_execution_policies; DROP TABLE dispatch_rule_versions; DELETE FROM schema_migrations WHERE version=11;";
// Older fixtures remove successor tables before recreating their released schema.
pub const REMOVE_PENDING_RUN_ADMISSIONS: &str = "DROP INDEX outbox_queued_task; DROP INDEX outbox_queued_kind; ALTER TABLE feedback_routes DROP COLUMN rejected; ALTER TABLE outbox DROP COLUMN kind; ALTER TABLE outbox DROP COLUMN retired_at; ALTER TABLE outbox DROP COLUMN retired; DELETE FROM schema_migrations WHERE version=12; DROP TABLE run_dispatch_selections; DROP TABLE dispatch_selection_grants; DROP TABLE run_side_effect_checks; DROP TABLE execution_policy_commands; DROP TABLE task_execution_policies; DROP TABLE dispatch_rule_versions; DELETE FROM schema_migrations WHERE version=11; DROP INDEX pending_run_turn_admissions; ALTER TABLE run_turn_admissions DROP COLUMN conversation_store_id; ALTER TABLE run_turn_admissions DROP COLUMN pending_conversation; DELETE FROM schema_migrations WHERE version=10;";

#[derive(Debug)]
pub struct FileDb(pub PathBuf);
impl FileDb {
    pub fn new() -> Self {
        // A crashed test process cannot run Drop, and Windows reuses process ids.
        // The timestamp keeps a later run from silently reopening that leftover store.
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        Self(std::env::temp_dir().join(format!(
            "prismlab-app-{}-{time}-{}.sqlite",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )))
    }
    pub fn open(&self) -> Database {
        Database::open(&self.0, ProjectId::new("project").unwrap()).unwrap()
    }
    pub fn app(&self) -> Application<TestPolicy> {
        Application::new(self.open(), TestPolicy::default())
    }
}
impl Drop for FileDb {
    fn drop(&mut self) {
        // Only these three files were created by this unique fixture; no directory deletion.
        let _ = std::fs::remove_file(&self.0);
        for suffix in ["-wal", "-shm"] {
            let mut path = self.0.as_os_str().to_os_string();
            path.push(suffix);
            let _ = std::fs::remove_file(PathBuf::from(path));
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct TestPolicy {
    pub deny: Arc<AtomicBool>,
}
impl Policy for TestPolicy {
    fn authenticate(&self, credential: &str) -> Result<Principal, PolicyDenied> {
        let role = match credential {
            "user" | "wrong-project" => Role::User,
            "coordinator" => Role::Coordinator {
                instance: credential.into(),
            },
            "worker" | "intruder" => Role::Instance {
                instance: credential.into(),
            },
            "runtime" => Role::Runtime {
                task: "task".into(),
                run: "run-1".into(),
                instance: "worker".into(),
            },
            "runtime-2" => Role::Runtime {
                task: "task".into(),
                run: "run-2".into(),
                instance: "worker".into(),
            },
            "coordinator-runtime" => Role::Runtime {
                task: "task".into(),
                run: "run-1".into(),
                instance: "coordinator".into(),
            },
            "dispatch" => Role::Dispatcher,
            _ => return Err(PolicyDenied),
        };
        Ok(Principal {
            project: if credential == "wrong-project" {
                "other"
            } else {
                "project"
            }
            .into(),
            subject: credential.into(),
            role,
        })
    }
    fn authorize(&self, _: &Principal, _: PolicyOperation<'_>) -> Result<(), PolicyDenied> {
        if self.deny.load(Ordering::SeqCst) {
            Err(PolicyDenied)
        } else {
            Ok(())
        }
    }
}

pub fn task_id() -> TaskId {
    TaskId::new("task").unwrap()
}
pub fn requirements(goal: &str) -> Requirements {
    Requirements {
        goal: goal.into(),
        work_scope: "src and tests".into(),
        deliverables: vec!["result".into()],
        acceptance_criteria: vec!["correct".into()],
        fine_rules: None,
    }
}
pub fn create_command() -> Command {
    Command::Create {
        coordinator: Some("coordinator".into()),
        requirements: requirements("goal"),
    }
}
pub fn request(id: &str, version: u64, command: Command) -> CommandRequest {
    CommandRequest {
        id: id.into(),
        task_id: task_id(),
        expected_version: Some(version),
        command,
    }
}
pub fn execute(app: &mut Application<TestPolicy>, id: &str, command: Command) -> CommandResult {
    let version = app.task(&task_id()).map(|v| v.version).unwrap_or(0);
    app.execute("user", request(id, version, command)).unwrap()
}
pub fn create(app: &mut Application<TestPolicy>) {
    execute(app, "create", create_command());
}
pub fn authorize(app: &mut Application<TestPolicy>, id: &str, rev: u32, target: Target) {
    execute(
        app,
        id,
        Command::Authorize {
            authorization: id.into(),
            revision: rev,
            instance: "worker".into(),
            target,
        },
    );
}
pub fn dispatch(app: &mut Application<TestPolicy>) -> u64 {
    create(app);
    authorize(app, "grant-1", 1, Target::NewRun);
    execute(
        app,
        "dispatch",
        Command::Dispatch {
            run: "run-1".into(),
            authorization: "grant-1".into(),
            retry: None,
        },
    )
    .outbox_ids[0]
}
pub fn fact(kind: FactKind) -> Fact {
    Fact {
        run_id: "run-1".into(),
        revision: 1,
        instance_id: "worker".into(),
        kind,
    }
}
pub fn record(app: &mut Application<TestPolicy>, id: &str, event: Fact) -> CommandResult {
    app.execute(
        "runtime",
        CommandRequest {
            id: id.into(),
            task_id: task_id(),
            expected_version: None,
            command: Command::RecordFact(event),
        },
    )
    .unwrap()
}
pub fn started(app: &mut Application<TestPolicy>) {
    record(app, "started", fact(FactKind::Started));
    record(
        app,
        "adopted",
        fact(FactKind::Adoption {
            authorization: "grant-1".into(),
        }),
    );
}
pub fn submission(id: &str) -> Submission {
    Submission {
        id: id.into(),
        summary: "delivered".into(),
        artifacts: vec!["result.txt".into()],
        checks: vec!["synthetic check passed".into()],
        remaining_work: vec![],
        outcome: Default::default(),
    }
}
pub fn review(id: &str, outcome: ReviewResult) -> Command {
    Command::Review(Review {
        id: id.into(),
        submission_id: "submission".into(),
        revision: 1,
        outcome,
        rationale: "checked".into(),
        assessments: vec![Assessment {
            criterion_index: 0,
            verdict: Verdict::Satisfied,
            evidence: vec![(Source::LabObservation, "checked output".into())],
        }],
    })
}
