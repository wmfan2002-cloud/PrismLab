-- Released Round 21 schema, from commit 89a192f. Kept independently of v2 DDL.
PRAGMA application_id=1347570754;
PRAGMA user_version=1;
CREATE TABLE project (singleton INTEGER PRIMARY KEY CHECK(singleton=1), id TEXT NOT NULL);
CREATE TABLE tasks (
    id TEXT PRIMARY KEY, version INTEGER NOT NULL CHECK(version>0),
    steps INTEGER NOT NULL CHECK(steps>0), projection TEXT NOT NULL
);
CREATE TABLE task_steps (
    task_id TEXT NOT NULL REFERENCES tasks(id), seq INTEGER NOT NULL CHECK(seq>0),
    format INTEGER NOT NULL, operation TEXT NOT NULL, principal TEXT NOT NULL,
    PRIMARY KEY(task_id, seq)
);
CREATE TABLE commands (
    id TEXT PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id),
    request TEXT NOT NULL, result TEXT NOT NULL
);
CREATE TABLE audit (
    seq INTEGER PRIMARY KEY AUTOINCREMENT, command_id TEXT NOT NULL UNIQUE REFERENCES commands(id),
    task_id TEXT NOT NULL REFERENCES tasks(id), operation TEXT NOT NULL,
    subject TEXT NOT NULL, version INTEGER NOT NULL
);
CREATE TABLE inbox (
    id TEXT PRIMARY KEY REFERENCES commands(id), task_id TEXT NOT NULL REFERENCES tasks(id),
    fact TEXT NOT NULL, principal TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('pending','applied')), problem TEXT
);
CREATE TABLE outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT, command_id TEXT NOT NULL REFERENCES commands(id),
    task_id TEXT NOT NULL REFERENCES tasks(id), message TEXT NOT NULL,
    state TEXT NOT NULL CHECK(state IN ('queued','claimed','writing','written','confirmed','reconcile')),
    attempt INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE delivery_attempts (
    message_id INTEGER NOT NULL REFERENCES outbox(id), number INTEGER NOT NULL CHECK(number>0),
    token TEXT NOT NULL UNIQUE, lease_until INTEGER NOT NULL, state TEXT NOT NULL,
    receipt TEXT, PRIMARY KEY(message_id,number)
);
CREATE INDEX outbox_state ON outbox(state,id);
CREATE INDEX inbox_state ON inbox(state,task_id);
