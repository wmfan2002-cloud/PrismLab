use super::*;

#[test]
fn migration_rolls_back_every_table_and_version_when_storage_fills() {
    let mut connection = Connection::open_in_memory().unwrap();
    connection
        .execute_batch("PRAGMA page_size=512; PRAGMA max_page_count=2;")
        .unwrap();
    assert_eq!(
        migration::migrate(
            &mut connection,
            &ProjectId::new("project").unwrap(),
            None,
            None
        ),
        Err(ApplicationError::Storage)
    );
    let count: i64 = connection
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name NOT LIKE 'sqlite_%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    let app: i64 = connection
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .unwrap();
    assert_eq!((version, app), (0, 0));
    connection
        .execute_batch("PRAGMA max_page_count=1000;")
        .unwrap();
    migration::migrate(
        &mut connection,
        &ProjectId::new("project").unwrap(),
        None,
        None,
    )
    .unwrap();
}

#[test]
fn each_store_connection_enables_foreign_keys_wal_and_normal_sync() {
    let path = std::env::temp_dir().join(format!("prismlab-pragma-{}.sqlite", std::process::id()));
    let database = Database::open(&path, ProjectId::new("project").unwrap()).unwrap();
    let enabled: i64 = database
        .connection
        .pragma_query_value(None, "foreign_keys", |r| r.get(0))
        .unwrap();
    let synchronous: i64 = database
        .connection
        .pragma_query_value(None, "synchronous", |r| r.get(0))
        .unwrap();
    let journal: String = database
        .connection
        .pragma_query_value(None, "journal_mode", |r| r.get(0))
        .unwrap();
    let busy_timeout: i64 = database
        .connection
        .pragma_query_value(None, "busy_timeout", |r| r.get(0))
        .unwrap();
    assert_eq!((enabled, synchronous, journal.as_str()), (1, 1, "wal"));
    assert_eq!(busy_timeout, 5000);
    assert!(database.connection.execute("INSERT INTO outbox(command_id,task_id,message,state) VALUES('missing','missing','{}','queued')",[]).is_err());
    drop(database);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn v1_upgrade_disk_failure_keeps_original_version_and_a_usable_backup() {
    let path = std::env::temp_dir().join(format!(
        "prismlab-migration-full-{}.sqlite",
        std::process::id()
    ));
    let backup = path.with_extension("backup.sqlite");
    let mut connection = Connection::open(&path).unwrap();
    connection
        .execute_batch(include_str!("../../tests/fixtures/schema_v1.sql"))
        .unwrap();
    connection
        .execute("INSERT INTO project VALUES(1,'project')", [])
        .unwrap();
    let pages: i64 = connection
        .pragma_query_value(None, "page_count", |r| r.get(0))
        .unwrap();
    connection
        .pragma_update(None, "max_page_count", pages)
        .unwrap();
    assert_eq!(
        migration::migrate(
            &mut connection,
            &ProjectId::new("project").unwrap(),
            Some(&path),
            Some(&backup)
        ),
        Err(ApplicationError::Storage)
    );
    let version: i64 = connection
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 1);
    let tables: i64 = connection
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name='session_records'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 0);
    let restored = Connection::open(&backup).unwrap();
    let version: i64 = restored
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 1);
    let project: String = restored
        .query_row("SELECT id FROM project", [], |r| r.get(0))
        .unwrap();
    assert_eq!(project, "project");
    drop(restored);
    drop(connection);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_file(backup).unwrap();
}

#[test]
fn backup_disk_failure_does_not_change_the_source_database() {
    let source = Connection::open_in_memory().unwrap();
    source
        .execute_batch(
            "CREATE TABLE payload(value BLOB); INSERT INTO payload VALUES(zeroblob(40000));",
        )
        .unwrap();
    let mut destination = Connection::open_in_memory().unwrap();
    destination
        .execute_batch("PRAGMA max_page_count=2;")
        .unwrap();
    assert!(migration::copy_backup(&source, &mut destination).is_err());
    let size: i64 = source
        .query_row("SELECT length(value) FROM payload", [], |r| r.get(0))
        .unwrap();
    assert_eq!(size, 40000);
}
