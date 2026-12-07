use prismlab_collaboration::{
    CollaborationError as E, ConversationRegistration, DEFAULT_CONVERSATION, ProjectCreationStatus,
    ProjectRegistration, ProjectRegistry,
};
use rusqlite::{Connection, params};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Barrier,
        atomic::{AtomicU64, Ordering},
    },
};

static NEXT: AtomicU64 = AtomicU64::new(0);

const SCHEMA_V1: &str = "CREATE TABLE project_catalog(id TEXT PRIMARY KEY,workspace TEXT NOT NULL UNIQUE,record TEXT NOT NULL); CREATE TABLE registry_commands(id TEXT PRIMARY KEY,request TEXT NOT NULL,project TEXT NOT NULL REFERENCES project_catalog(id)); PRAGMA user_version=1; PRAGMA application_id=1347572807;";

#[test]
fn conversations_create_idempotently_under_real_projects_without_opening_team_databases() {
    let f = Fixture::new();
    let mut registry = f.open();
    let a = registry
        .create("a", &f.parent, "a", "A")
        .unwrap()
        .project
        .unwrap();
    let b = registry
        .create("b", &f.parent, "b", "B")
        .unwrap()
        .project
        .unwrap();
    let one = registry
        .create_conversation(&a.project_id, "same-command", "One")
        .unwrap();
    let two = registry
        .create_conversation(&b.project_id, "same-command", "Two")
        .unwrap();
    assert_eq!(
        registry
            .create_conversation(&a.project_id, "same-command", "One")
            .unwrap(),
        one
    );
    assert_eq!(
        registry.create_conversation(&a.project_id, "same-command", "Changed"),
        Err(E::IdempotencyConflict)
    );
    assert_ne!(one.conversation_id, two.conversation_id);
    assert_eq!(registry.conversations(&a.project_id).unwrap().len(), 2);
    assert_eq!(
        registry.conversations(&a.project_id).unwrap()[0].conversation_id,
        "default"
    );
    assert_eq!(
        registry.conversation(&a.project_id, &two.conversation_id),
        Err(E::NotFound)
    );
    assert!(!a.private_state.join("lab.sqlite").exists());
    assert!(!a.private_state.join("conversations").exists());
    drop(registry);
    assert_eq!(
        f.open()
            .conversation(&a.project_id, &one.conversation_id)
            .unwrap(),
        one
    );
}

#[test]
fn default_conversation_rename_persists_without_duplicate_and_clear_restores_projection() {
    let f = Fixture::new();
    let mut registry = f.open();
    let project = registry
        .create("project", &f.parent, "project", "Project")
        .unwrap()
        .project
        .unwrap();

    let renamed = registry
        .rename_conversation(&project.project_id, DEFAULT_CONVERSATION, "Research")
        .unwrap();
    assert_eq!(
        renamed,
        ConversationRegistration {
            project_id: project.project_id.clone(),
            conversation_id: DEFAULT_CONVERSATION.into(),
            name: "Research".into(),
        }
    );
    assert_eq!(
        registry
            .conversation(&project.project_id, DEFAULT_CONVERSATION)
            .unwrap(),
        renamed
    );
    let conversations = registry.conversations(&project.project_id).unwrap();
    assert_eq!(conversations[0], renamed);
    assert_eq!(
        conversations
            .iter()
            .filter(|conversation| conversation.conversation_id == DEFAULT_CONVERSATION)
            .count(),
        1
    );

    let renamed = registry
        .rename_conversation(&project.project_id, DEFAULT_CONVERSATION, "Research v2")
        .unwrap();
    drop(registry);
    let mut registry = f.open();
    assert_eq!(
        registry
            .conversation(&project.project_id, DEFAULT_CONVERSATION)
            .unwrap(),
        renamed
    );
    assert_eq!(
        registry.conversations(&project.project_id).unwrap()[0],
        renamed
    );

    registry
        .clear_default_conversation_override(&project.project_id)
        .unwrap();
    assert_eq!(
        registry
            .conversation(&project.project_id, DEFAULT_CONVERSATION)
            .unwrap(),
        ConversationRegistration::default_for(&project)
    );
    assert_eq!(
        registry.conversations(&project.project_id).unwrap(),
        vec![ConversationRegistration::default_for(&project)]
    );
}

#[test]
fn deleting_conversation_removes_commands_and_rejects_default_or_missing_ids() {
    let f = Fixture::new();
    let mut registry = f.open();
    let project = registry
        .create("project", &f.parent, "project", "Project")
        .unwrap()
        .project
        .unwrap();
    let created = registry
        .create_conversation(&project.project_id, "create-team", "Team")
        .unwrap();

    let db = f.db();
    let commands_before: u64 = db
        .query_row(
            "SELECT count(*) FROM conversation_commands WHERE project=?1 AND conversation=?2",
            rusqlite::params![project.project_id, created.conversation_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(commands_before, 1);
    assert!(
        registry
            .delete_conversation(&project.project_id, &created.conversation_id)
            .unwrap()
    );
    let commands_after: u64 = db
        .query_row(
            "SELECT count(*) FROM conversation_commands WHERE project=?1 AND conversation=?2",
            rusqlite::params![project.project_id, created.conversation_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(commands_after, 0);
    assert_eq!(
        registry.conversation(&project.project_id, &created.conversation_id),
        Err(E::NotFound)
    );
    assert_eq!(
        registry.delete_conversation(&project.project_id, &created.conversation_id),
        Err(E::NotFound)
    );
    assert_eq!(
        registry.delete_conversation(&project.project_id, DEFAULT_CONVERSATION),
        Err(E::InvalidInput)
    );
}

#[test]
fn registry_v2_upgrade_preserves_legacy_default_and_backs_up_before_new_conversations() {
    let f = Fixture::new();
    let mut registry = f.open();
    let project = registry
        .create("old", &f.parent, "old", "Legacy")
        .unwrap()
        .project
        .unwrap();
    drop(registry);
    f.db().execute_batch("DROP TABLE project_relocations; DROP TABLE project_relocation_previews; DROP TABLE publication_commands; DROP TABLE published_materials; DROP TABLE conversation_commands; DROP TABLE project_conversations; PRAGMA user_version=2;").unwrap();
    let mut registry = f.open();
    assert_eq!(
        registry.conversations(&project.project_id).unwrap(),
        vec![prismlab_collaboration::ConversationRegistration::default_for(&project)]
    );
    assert_eq!(registry.project(&project.project_id).unwrap(), project);
    let backup = f.registry.join("projects.sqlite.schema-v2-backup-1.sqlite");
    assert!(backup.is_file());
    let old = Connection::open(backup).unwrap();
    assert_eq!(
        old.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        2
    );
    registry
        .create_conversation(&project.project_id, "new", "New team")
        .unwrap();
    assert_eq!(
        registry.conversations(&project.project_id).unwrap().len(),
        2
    );
    assert_eq!(
        registry.project(&project.project_id).unwrap().private_state,
        project.private_state
    );
}

// The released v1 reader's version/application identity gate (registry.rs at
// bcb2b7a). It must reject the new store before reading any Project records.
fn released_v1_records(path: &Path) -> Result<Vec<ProjectRegistration>, E> {
    let connection = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let version: u32 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let identity: u32 = connection.pragma_query_value(None, "application_id", |row| row.get(0))?;
    if version != 1 || identity != 1347572807 {
        return Err(E::CorruptStore);
    }
    let mut query = connection.prepare("SELECT record FROM project_catalog ORDER BY id")?;
    query
        .query_map([], |row| row.get::<_, String>(0))?
        .map(|row| serde_json::from_str(&row?).map_err(|_| E::CorruptStore))
        .collect()
}

struct Fixture {
    root: PathBuf,
    parent: PathBuf,
    registry: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "prismlab-project-creation-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&root).unwrap();
        let parent = root.join("parent");
        let registry = root.join("registry");
        fs::create_dir(&parent).unwrap();
        fs::create_dir(&registry).unwrap();
        Self {
            root,
            parent,
            registry,
        }
    }

    fn open(&self) -> ProjectRegistry {
        ProjectRegistry::open(&self.registry).unwrap()
    }

    fn db(&self) -> Connection {
        Connection::open(self.registry.join("projects.sqlite")).unwrap()
    }

    fn target(&self, name: &str) -> PathBuf {
        fs::canonicalize(&self.parent).unwrap().join(name)
    }

    fn intent(&self, workspace: &Path) -> Value {
        let value: String = self
            .db()
            .query_row(
                "SELECT record FROM registry_intents WHERE workspace=?1",
                [workspace.to_str().unwrap()],
                |row| row.get(0),
            )
            .unwrap();
        serde_json::from_str(&value).unwrap()
    }

    fn fail_catalog(&self) {
        self.db().execute_batch("CREATE TRIGGER fail_catalog BEFORE INSERT ON project_catalog BEGIN SELECT RAISE(ABORT,'fixture interruption'); END;").unwrap();
    }

    fn fail_mkdir_receipt(&self) {
        self.db().execute_batch("CREATE TRIGGER fail_receipt BEFORE UPDATE ON registry_intents BEGIN SELECT RAISE(ABORT,'fixture interruption'); END;").unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let (Ok(root), Ok(parent)) = (
            fs::canonicalize(&self.root),
            fs::canonicalize(std::env::temp_dir()),
        ) && root.parent() == Some(parent.as_path())
            && root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("prismlab-project-creation-")
        {
            let _ = fs::remove_dir_all(root);
        }
    }
}

#[test]
fn create_registers_one_leaf_and_replays_without_opening_or_authorizing() {
    let f = Fixture::new();
    let mut registry = f.open();
    let created = registry
        .create("create", &f.parent, "研究项目", "Research")
        .unwrap();
    assert_eq!(created.command_id, "create");
    assert_eq!(created.workspace, f.target("研究项目"));
    assert_eq!(created.status, ProjectCreationStatus::Registered);
    let project = created.project.as_ref().unwrap();
    assert_eq!(project.name, "Research");
    assert_eq!(project.workspace, created.workspace);
    assert!(project.private_state.is_dir());
    assert_eq!(fs::read_dir(&project.private_state).unwrap().count(), 0);
    assert_eq!(fs::read_dir(&created.workspace).unwrap().count(), 0);
    assert_eq!(registry.list().unwrap(), vec![project.clone()]);
    assert_eq!(registry.project(&project.project_id).unwrap(), *project);
    assert_eq!(
        serde_json::to_value(&created).unwrap()["status"],
        "registered"
    );
    drop(registry);
    let mut reopened = f.open();
    assert_eq!(
        reopened
            .create("create", &f.parent, "研究项目", "Research")
            .unwrap(),
        created
    );
    assert_eq!(
        reopened.create("create", &f.parent, "研究项目", "Changed"),
        Err(E::IdempotencyConflict)
    );
    assert_eq!(
        reopened.create("create", &f.parent, "other", "Research"),
        Err(E::IdempotencyConflict)
    );
    assert!(!f.parent.join("other").exists());
}

#[test]
fn duplicate_project_id_in_another_workspace_has_a_recoverable_error_and_keeps_registration() {
    let f = Fixture::new();
    fs::create_dir(f.target("original")).unwrap();
    fs::create_dir(f.target("copy")).unwrap();
    let original = ProjectRegistration {
        project_id: "same-project".into(),
        name: "Original".into(),
        workspace: fs::canonicalize(f.target("original")).unwrap(),
        private_state: fs::canonicalize(&f.registry)
            .unwrap()
            .join("original-private"),
    };
    let copy = ProjectRegistration {
        name: "Copy".into(),
        workspace: fs::canonicalize(f.target("copy")).unwrap(),
        private_state: fs::canonicalize(&f.registry).unwrap().join("copy-private"),
        ..original.clone()
    };
    let mut registry = f.open();
    registry.register_existing(&original).unwrap();
    let error = registry.register_existing(&copy).unwrap_err();
    assert_eq!(registry.project("same-project").unwrap(), original);
    assert_eq!(
        registry.list().unwrap().as_slice(),
        std::slice::from_ref(&original)
    );
    assert_eq!(
        error.to_string(),
        "此 Project 已登记在另一个工作区。请返回原工作区，或将此副本作为新 Project 创建。"
    );
    registry.register_existing(&original).unwrap();
    let same_workspace_other_private = ProjectRegistration {
        private_state: copy.private_state,
        ..original.clone()
    };
    assert_eq!(
        registry.register_existing(&same_workspace_other_private),
        Err(E::IdempotencyConflict)
    );
    assert_eq!(registry.project("same-project").unwrap(), original);
}

#[test]
fn existing_workspace_check_is_read_only_and_requires_a_verified_catalog_record() {
    let f = Fixture::new();
    let original = f.target("original");
    let copy = f.target("copy");
    fs::create_dir(&original).unwrap();
    fs::create_dir(&copy).unwrap();
    assert!(ProjectRegistry::check_existing_workspace(&f.registry, "project", &copy).is_ok());
    assert!(!f.registry.join("projects.sqlite").exists());
    assert_eq!(
        ProjectRegistry::check_existing_workspace(Path::new("relative"), "project", &copy),
        Err(E::InvalidInput)
    );
    assert_eq!(
        ProjectRegistry::check_existing_workspace(&f.registry, " ", &copy),
        Err(E::InvalidInput)
    );
    let project = ProjectRegistration {
        project_id: "project".into(),
        name: "Original".into(),
        workspace: fs::canonicalize(&original).unwrap(),
        private_state: f.registry.join("state"),
    };
    let mut registry = f.open();
    registry.register_existing(&project).unwrap();
    drop(registry);
    assert!(ProjectRegistry::check_existing_workspace(&f.registry, "project", &original).is_ok());
    assert!(ProjectRegistry::check_existing_workspace(&f.registry, "missing", &copy).is_ok());
    assert_eq!(
        ProjectRegistry::check_existing_workspace(&f.registry, "project", &copy),
        Err(E::ProjectWorkspaceConflict)
    );
    assert_eq!(f.open().project("project").unwrap(), project);
    let db = f.db();
    db.pragma_update(None, "user_version", 99).unwrap();
    assert_eq!(
        ProjectRegistry::check_existing_workspace(&f.registry, "project", &copy),
        Err(E::CorruptStore)
    );
    assert_eq!(
        db.pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
            .unwrap(),
        99
    );
    db.pragma_update(None, "user_version", 3).unwrap();
    db.pragma_update(None, "application_id", 0).unwrap();
    assert_eq!(
        ProjectRegistry::check_existing_workspace(&f.registry, "project", &copy),
        Err(E::CorruptStore)
    );
    db.pragma_update(None, "application_id", 1347572807)
        .unwrap();
    db.execute(
        "UPDATE project_catalog SET workspace='mismatched-column' WHERE id='project'",
        [],
    )
    .unwrap();
    assert_eq!(
        ProjectRegistry::check_existing_workspace(&f.registry, "project", &copy),
        Err(E::CorruptStore)
    );
}

#[test]
fn new_request_rejects_existing_directories_and_files_without_modification() {
    let f = Fixture::new();
    let mut registry = f.open();
    fs::create_dir(f.parent.join("existing")).unwrap();
    fs::write(f.parent.join("existing/keep.txt"), b"keep").unwrap();
    fs::write(f.parent.join("file"), b"keep-file").unwrap();
    for name in ["existing", "file"] {
        assert_eq!(
            registry.create(name, &f.parent, name, "P"),
            Err(E::WorkspaceTargetExists)
        );
    }
    assert_eq!(
        fs::read(f.parent.join("existing/keep.txt")).unwrap(),
        b"keep"
    );
    assert_eq!(fs::read(f.parent.join("file")).unwrap(), b"keep-file");
    assert_eq!(registry.list().unwrap().len(), 0);
    let count: u32 = f
        .db()
        .query_row("SELECT count(*) FROM registry_intents", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 0);
    let project = registry
        .register("open-existing", &f.parent.join("existing"), "Existing")
        .unwrap();
    assert_eq!(
        registry.create("already-registered", &f.parent, "existing", "New"),
        Err(E::WorkspaceTargetExists)
    );
    assert_eq!(registry.list().unwrap(), vec![project]);
}

#[test]
fn invalid_names_and_parents_are_rejected_before_any_directory_or_intent() {
    let f = Fixture::new();
    let mut registry = f.open();
    for name in [
        "",
        " ",
        ".",
        "..",
        "nested/child",
        "nested\\child",
        "C:drive",
        "AUX",
        "con.txt",
        "CON .txt",
        "Lpt1.data",
        "COM9",
        "COM¹",
        "CONIN$",
        "NUL",
        "trailing.",
        "trailing ",
        "bad?",
        "bad*",
        "bad<",
        "bad>",
        "bad|",
        "bad\"",
        "bad\n",
        "bad\0",
    ] {
        assert_eq!(
            registry.create("invalid", &f.parent, name, "P"),
            Err(E::WorkspaceNameInvalid),
            "{name:?}"
        );
    }
    assert_eq!(
        registry.create("long", &f.parent, &"a".repeat(256), "P"),
        Err(E::WorkspaceNameInvalid)
    );
    assert_eq!(
        registry.create("relative", Path::new("relative"), "child", "P"),
        Err(E::InvalidInput)
    );
    assert_eq!(
        registry.create("missing", &f.parent.join("missing"), "child", "P"),
        Err(E::WorkspaceParentNotFound)
    );
    fs::write(f.parent.join("file"), b"keep").unwrap();
    assert_eq!(
        registry.create("file", &f.parent.join("file"), "child", "P"),
        Err(E::WorkspaceParentNotDirectory)
    );
    assert_eq!(
        registry.create("private", &f.registry, "child", "P"),
        Err(E::InvalidInput)
    );
    assert_eq!(
        registry.create(" ", &f.parent, "child", "P"),
        Err(E::InvalidInput)
    );
    assert_eq!(
        registry.create("blank", &f.parent, "child", " "),
        Err(E::InvalidInput)
    );
    assert!(!f.parent.join("missing").exists());
    assert!(!f.registry.join("child").exists());
    assert_eq!(registry.list().unwrap().len(), 0);
}

#[test]
fn normal_nonreserved_names_and_canonical_parent_aliases_work() {
    let f = Fixture::new();
    let mut registry = f.open();
    for (n, name) in ["COM10", "LPT0", ".research", "方案 v2", "name.with.dots"]
        .iter()
        .enumerate()
    {
        let command = format!("create-{n}");
        let first = registry.create(&command, &f.parent, name, "P").unwrap();
        assert_eq!(
            registry
                .create(&command, &f.parent.join("."), name, "P")
                .unwrap(),
            first
        );
    }
}

#[test]
fn catalog_failure_after_mkdir_keeps_stable_project_and_private_identity_on_restart() {
    let f = Fixture::new();
    let mut registry = f.open();
    f.fail_catalog();
    assert_eq!(
        registry.create("create", &f.parent, "new", "P"),
        Err(E::Storage)
    );
    let intent = f.intent(&f.target("new"));
    assert_eq!(intent["phase"], "directory_ready");
    let private = PathBuf::from(intent["project"]["private_state"].as_str().unwrap());
    assert!(private.is_dir());
    fs::write(private.join("keep"), b"private retained").unwrap();
    fs::write(f.target("new").join("keep"), b"workspace retained").unwrap();
    assert!(registry.list().unwrap().is_empty());
    drop(registry);
    f.db().execute_batch("DROP TRIGGER fail_catalog;").unwrap();
    let mut registry = f.open();
    let result = registry.create("create", &f.parent, "new", "P").unwrap();
    assert_eq!(result.status, ProjectCreationStatus::Registered);
    assert_eq!(
        serde_json::to_value(result.project.as_ref().unwrap()).unwrap(),
        intent["project"]
    );
    assert_eq!(fs::read(private.join("keep")).unwrap(), b"private retained");
    assert_eq!(
        fs::read(f.target("new").join("keep")).unwrap(),
        b"workspace retained"
    );
    assert_eq!(
        fs::read_dir(&f.registry)
            .unwrap()
            .filter(|entry| entry.as_ref().unwrap().file_type().unwrap().is_dir())
            .count(),
        1
    );
}

#[test]
fn uncommitted_mkdir_receipt_requires_explicit_confirmation_even_for_empty_directory() {
    let f = Fixture::new();
    let mut registry = f.open();
    f.fail_mkdir_receipt();
    assert_eq!(
        registry.create("create", &f.parent, "unknown", "P"),
        Err(E::Storage)
    );
    assert!(f.target("unknown").is_dir());
    assert_eq!(fs::read_dir(f.target("unknown")).unwrap().count(), 0);
    let intent = f.intent(&f.target("unknown"));
    assert_eq!(intent["phase"], "directory_attempt");
    drop(registry);
    f.db().execute_batch("DROP TRIGGER fail_receipt;").unwrap();
    let mut registry = f.open();
    let pending = registry
        .create("create", &f.parent, "unknown", "P")
        .unwrap();
    assert_eq!(pending.status, ProjectCreationStatus::NeedsConfirmation);
    assert!(pending.project.is_none());
    assert_eq!(
        serde_json::to_value(&pending).unwrap()["status"],
        "needs_confirmation"
    );
    assert!(registry.list().unwrap().is_empty());
    assert!(!Path::new(intent["project"]["private_state"].as_str().unwrap()).exists());
    assert_eq!(
        registry.reconcile_creation("create", "confirm", &pending.workspace, false),
        Err(E::InvalidInput)
    );
    assert_eq!(
        registry.reconcile_creation("create", "confirm", &f.target("different"), true),
        Err(E::InvalidTransition)
    );
    assert_eq!(
        registry.register("accidental-fallback", &pending.workspace, "P"),
        Err(E::InvalidTransition)
    );
    fs::write(pending.workspace.join("keep"), b"user data").unwrap();
    let confirmed = registry
        .reconcile_creation("create", "confirm", &pending.workspace, true)
        .unwrap();
    assert_eq!(confirmed.command_id, "create");
    assert_eq!(confirmed.status, ProjectCreationStatus::Registered);
    assert_eq!(
        serde_json::to_value(confirmed.project.as_ref().unwrap()).unwrap(),
        intent["project"]
    );
    assert_eq!(
        fs::read(pending.workspace.join("keep")).unwrap(),
        b"user data"
    );
    drop(registry);
    let mut registry = f.open();
    assert_eq!(
        registry
            .reconcile_creation("create", "confirm", &pending.workspace, true)
            .unwrap(),
        confirmed
    );
    assert_eq!(
        registry
            .create("create", &f.parent, "unknown", "P")
            .unwrap(),
        confirmed
    );
    assert_eq!(
        registry.reconcile_creation("create", "confirm", &pending.workspace, false),
        Err(E::IdempotencyConflict)
    );
    assert_eq!(
        registry.reconcile_creation("create", "confirm", &f.target("different"), true),
        Err(E::IdempotencyConflict)
    );
}

#[test]
fn persisted_intent_before_mkdir_retries_absent_leaf_without_a_new_identity() {
    let f = Fixture::new();
    drop(f.open());
    let workspace = f.target("not-yet-created");
    let private = fs::canonicalize(&f.registry)
        .unwrap()
        .join("project-reserved");
    let project = ProjectRegistration {
        project_id: "project-reserved".into(),
        name: "P".into(),
        workspace: workspace.clone(),
        private_state: private,
    };
    let intent = json!({"project":project,"creation_command":"create","phase":"directory_attempt"});
    let request =
        serde_json::to_string(&(fs::canonicalize(&f.parent).unwrap(), "not-yet-created", "P"))
            .unwrap();
    let db = f.db();
    db.execute(
        "INSERT INTO registry_intents(workspace,record) VALUES(?1,?2)",
        params![workspace.to_str().unwrap(), intent.to_string()],
    )
    .unwrap();
    db.execute("INSERT INTO registry_operations(id,kind,request,workspace) VALUES('create','create',?1,?2)", params![request, workspace.to_str().unwrap()]).unwrap();
    drop(db);
    let mut registry = f.open();
    assert_eq!(
        registry.create("other-command", &f.parent, "not-yet-created", "P"),
        Err(E::InvalidTransition)
    );
    #[cfg(windows)]
    assert_eq!(
        registry.create("case-alias", &f.parent, "NOT-YET-CREATED", "P"),
        Err(E::InvalidTransition)
    );
    let result = registry
        .create("create", &f.parent, "not-yet-created", "P")
        .unwrap();
    assert_eq!(result.status, ProjectCreationStatus::Registered);
    assert_eq!(result.project.unwrap(), project);
}

#[test]
fn confirmation_is_durable_before_catalog_write_and_can_retry_after_restart() {
    let f = Fixture::new();
    let mut registry = f.open();
    f.fail_mkdir_receipt();
    assert_eq!(
        registry.create("create", &f.parent, "pending", "P"),
        Err(E::Storage)
    );
    f.db().execute_batch("DROP TRIGGER fail_receipt;").unwrap();
    f.fail_catalog();
    assert_eq!(
        registry.reconcile_creation("create", "confirm", &f.target("pending"), true),
        Err(E::Storage)
    );
    let intent = f.intent(&f.target("pending"));
    assert_eq!(intent["phase"], "directory_ready");
    drop(registry);
    f.db().execute_batch("DROP TRIGGER fail_catalog;").unwrap();
    let result = f
        .open()
        .reconcile_creation("create", "confirm", &f.target("pending"), true)
        .unwrap();
    assert_eq!(result.status, ProjectCreationStatus::Registered);
    assert_eq!(
        serde_json::to_value(result.project.unwrap()).unwrap(),
        intent["project"]
    );
}

#[test]
fn ordinary_registration_also_reuses_reserved_private_directory_after_failed_catalog_commit() {
    let f = Fixture::new();
    let mut registry = f.open();
    fs::create_dir(f.target("existing")).unwrap();
    fs::write(f.target("existing").join("user.txt"), b"user data").unwrap();
    f.fail_catalog();
    assert_eq!(
        registry.register("register", &f.target("existing"), "Original"),
        Err(E::Storage)
    );
    let intent = f.intent(&f.target("existing"));
    assert!(intent["creation_command"].is_null());
    let private = PathBuf::from(intent["project"]["private_state"].as_str().unwrap());
    fs::write(private.join("retained"), b"private data").unwrap();
    drop(registry);
    f.db().execute_batch("DROP TRIGGER fail_catalog;").unwrap();
    let mut registry = f.open();
    let project = registry
        .register("register", &f.target("existing"), "Original")
        .unwrap();
    assert_eq!(serde_json::to_value(&project).unwrap(), intent["project"]);
    assert_eq!(
        registry.register("register", &f.target("existing"), "Changed"),
        Err(E::IdempotencyConflict)
    );
    assert_eq!(
        registry
            .register("new-register", &f.target("existing"), "Other name")
            .unwrap(),
        project
    );
    assert_eq!(fs::read(private.join("retained")).unwrap(), b"private data");
    assert_eq!(
        fs::read(f.target("existing").join("user.txt")).unwrap(),
        b"user data"
    );
    assert_eq!(
        registry.register("missing", &f.target("missing"), "P"),
        Err(E::InvalidInput)
    );
    assert!(!f.target("missing").exists());
}

#[test]
fn command_ids_cannot_switch_between_create_register_and_reconcile() {
    let f = Fixture::new();
    let mut registry = f.open();
    let created = registry.create("create", &f.parent, "one", "P").unwrap();
    assert_eq!(
        registry.register("create", &created.workspace, "P"),
        Err(E::IdempotencyConflict)
    );
    assert_eq!(
        registry.reconcile_creation("create", "create", &created.workspace, true),
        Err(E::IdempotencyConflict)
    );
    registry
        .register("legacy-command", &created.workspace, "P")
        .unwrap();
    assert_eq!(
        registry.create("legacy-command", &f.parent, "two", "P"),
        Err(E::IdempotencyConflict)
    );
    assert_eq!(
        registry.reconcile_creation("create", "legacy-command", &created.workspace, true),
        Err(E::IdempotencyConflict)
    );
    assert_eq!(
        registry.reconcile_creation("missing", "confirm", &created.workspace, true),
        Err(E::NotFound)
    );
    assert_eq!(
        registry.reconcile_creation("create", "confirm", Path::new("relative"), true),
        Err(E::InvalidInput)
    );
    let confirmed = registry
        .reconcile_creation("create", "confirm", &created.workspace, true)
        .unwrap();
    assert_eq!(confirmed, created);
    assert_eq!(
        registry.create("confirm", &f.parent, "two", "P"),
        Err(E::IdempotencyConflict)
    );
    assert!(!f.target("two").exists());
}

#[test]
fn concurrent_same_command_converges_on_one_identity() {
    let f = Fixture::new();
    drop(f.open());
    let barrier = Arc::new(Barrier::new(2));
    let handles = (0..2)
        .map(|_| {
            let registry = f.registry.clone();
            let parent = f.parent.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let mut registry = ProjectRegistry::open(&registry).unwrap();
                barrier.wait();
                registry.create("same", &parent, "target", "P")
            })
        })
        .collect::<Vec<_>>();
    let results = handles
        .into_iter()
        .map(|handle| handle.join().unwrap().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(results[0], results[1]);
    assert_eq!(results[0].status, ProjectCreationStatus::Registered);
    assert_eq!(f.open().list().unwrap().len(), 1);
}

#[test]
fn concurrent_distinct_commands_never_share_or_overwrite_a_new_target() {
    let f = Fixture::new();
    drop(f.open());
    let barrier = Arc::new(Barrier::new(2));
    let handles = (0..2)
        .map(|n| {
            let registry = f.registry.clone();
            let parent = f.parent.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let mut registry = ProjectRegistry::open(&registry).unwrap();
                barrier.wait();
                registry.create(&format!("command-{n}"), &parent, "target", "P")
            })
        })
        .collect::<Vec<_>>();
    let results = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert!(
        results
            .iter()
            .filter_map(|result| result.as_ref().err())
            .all(|error| matches!(error, E::WorkspaceTargetExists | E::InvalidTransition))
    );
    assert_eq!(f.open().list().unwrap().len(), 1);
}

#[test]
fn schema_one_upgrade_keeps_catalog_identity_and_completed_command_replays() {
    let f = Fixture::new();
    fs::create_dir(f.target("existing")).unwrap();
    let private = fs::canonicalize(&f.registry).unwrap().join("legacy");
    fs::create_dir(&private).unwrap();
    let project = ProjectRegistration {
        project_id: "legacy".into(),
        name: "Legacy".into(),
        workspace: f.target("existing"),
        private_state: private,
    };
    let db = f.db();
    db.execute_batch(SCHEMA_V1).unwrap();
    db.execute(
        "INSERT INTO project_catalog(id,workspace,record) VALUES(?1,?2,?3)",
        params![
            project.project_id,
            project.workspace.to_str().unwrap(),
            serde_json::to_string(&project).unwrap()
        ],
    )
    .unwrap();
    db.execute(
        "INSERT INTO registry_commands(id,request,project) VALUES('legacy-command',?1,'legacy')",
        [serde_json::to_string(&(project.workspace.clone(), "Legacy")).unwrap()],
    )
    .unwrap();
    drop(db);
    let mut registry = f.open();
    let backup = f.registry.join("projects.sqlite.schema-v1-backup-1.sqlite");
    assert_eq!(released_v1_records(&backup).unwrap(), vec![project.clone()]);
    assert_eq!(
        released_v1_records(&f.registry.join("projects.sqlite")),
        Err(E::CorruptStore)
    );
    let backed_up = Connection::open(&backup).unwrap();
    let previous_command: String = backed_up
        .query_row(
            "SELECT project FROM registry_commands WHERE id='legacy-command'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(previous_command, "legacy");
    assert_eq!(
        registry
            .register("legacy-command", &project.workspace, "Legacy")
            .unwrap(),
        project
    );
    assert_eq!(
        registry.register("legacy-command", &project.workspace, "Changed"),
        Err(E::IdempotencyConflict)
    );
    registry.register_existing(&project).unwrap();
    assert_eq!(registry.list().unwrap(), vec![project]);
    registry
        .create("new-create", &f.parent, "new", "New")
        .unwrap();
    let version: u32 = f
        .db()
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 4);
    assert_eq!(registry.list().unwrap().len(), 2);
}

#[test]
fn migration_backup_is_unique_and_opening_v2_does_not_make_another_backup() {
    let f = Fixture::new();
    f.db().execute_batch(SCHEMA_V1).unwrap();
    let collision = f.registry.join("projects.sqlite.schema-v1-backup-1.sqlite");
    fs::write(&collision, b"preexisting backup must stay unchanged").unwrap();
    drop(f.open());
    assert_eq!(
        fs::read(&collision).unwrap(),
        b"preexisting backup must stay unchanged"
    );
    let actual = f.registry.join("projects.sqlite.schema-v1-backup-2.sqlite");
    assert!(released_v1_records(&actual).unwrap().is_empty());
    drop(f.open());
    assert!(
        !f.registry
            .join("projects.sqlite.schema-v1-backup-3.sqlite")
            .exists()
    );
}

#[test]
fn migration_backup_includes_committed_wal_records_and_is_standalone_v1() {
    let f = Fixture::new();
    let source = f.db();
    source
        .execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    source.execute_batch(SCHEMA_V1).unwrap();
    let project = ProjectRegistration {
        project_id: "wal-project".into(),
        name: "WAL committed project".into(),
        workspace: f.target("workspace"),
        private_state: fs::canonicalize(&f.registry).unwrap().join("wal-project"),
    };
    source
        .execute(
            "INSERT INTO project_catalog(id,workspace,record) VALUES(?1,?2,?3)",
            params![
                project.project_id,
                project.workspace.to_str().unwrap(),
                serde_json::to_string(&project).unwrap()
            ],
        )
        .unwrap();
    source.execute("INSERT INTO registry_commands(id,request,project) VALUES('wal-command','retained request','wal-project')", []).unwrap();
    assert!(
        fs::metadata(f.registry.join("projects.sqlite-wal"))
            .unwrap()
            .len()
            > 0
    );
    let registry = f.open();
    assert_eq!(registry.list().unwrap(), vec![project.clone()]);
    let backup = f.registry.join("projects.sqlite.schema-v1-backup-1.sqlite");
    assert_eq!(released_v1_records(&backup).unwrap(), vec![project]);
    let copied = Connection::open(&backup).unwrap();
    let request: String = copied
        .query_row(
            "SELECT request FROM registry_commands WHERE id='wal-command'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(request, "retained request");
    let journal: String = copied
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .unwrap();
    assert_eq!(journal, "delete");
    let integrity: String = copied
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    assert_eq!(
        released_v1_records(&f.registry.join("projects.sqlite")),
        Err(E::CorruptStore)
    );
}

#[test]
fn pending_confirmation_does_not_adopt_a_file_or_a_missing_target() {
    let f = Fixture::new();
    let mut registry = f.open();
    f.fail_mkdir_receipt();
    assert_eq!(
        registry.create("create", &f.parent, "pending", "P"),
        Err(E::Storage)
    );
    f.db().execute_batch("DROP TRIGGER fail_receipt;").unwrap();
    // Remove only the verified empty directory created by this test, then
    // replace it with a fixture file to exercise changed external state.
    let target = f.target("pending");
    assert_eq!(
        target.parent(),
        Some(fs::canonicalize(&f.parent).unwrap().as_path())
    );
    fs::remove_dir(&target).unwrap();
    assert_eq!(
        registry.reconcile_creation("create", "confirm", &target, true),
        Err(E::InvalidTransition)
    );
    fs::write(&target, b"not a directory").unwrap();
    assert_eq!(
        registry.reconcile_creation("create", "confirm", &target, true),
        Err(E::InvalidTransition)
    );
    let pending = registry
        .create("create", &f.parent, "pending", "P")
        .unwrap();
    assert_eq!(pending.status, ProjectCreationStatus::NeedsConfirmation);
    assert_eq!(fs::read(&target).unwrap(), b"not a directory");
    assert!(registry.list().unwrap().is_empty());
}
