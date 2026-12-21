use rusqlite::Connection;
use stigmer_core::{
    event_hash, BoardId, ChannelPath, EventKind, HashInput, MessageId, NewMessage, Principal,
    PrincipalKind, Target, GENESIS_HASH,
};
use stigmer_store::{IdentityStore, Store};

use super::MIGRATIONS;
use crate::SqliteStore;

/// Builds a real database at schema `version` holding one message and its valid event.
fn write_old_database(path: &std::path::Path, version: usize) {
    let conn = Connection::open(path).unwrap();
    for sql in &MIGRATIONS[..version] {
        conn.execute_batch(sql).unwrap();
    }
    conn.pragma_update(None, "user_version", version as i64)
        .unwrap();

    let id = MessageId::generate().unwrap();
    let author = Principal::new("alice").unwrap();
    let channel = ChannelPath::new("eng").unwrap();
    let hash = event_hash(&HashInput {
        prev: GENESIS_HASH,
        seq: 1,
        kind: EventKind::ThreadCreated,
        actor: &author,
        message_id: &id,
        thread_id: &id,
        channel: &channel,
        at_ms: 1_000,
    });
    conn.execute(
        "INSERT INTO boards (id, head_seq, head_hash) VALUES ('main', 1, ?1)",
        [&hash],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (id, board_id, channel, thread_id, author, text, at_ms)
         VALUES (?1, 'main', 'eng', ?1, 'alice', 'old message', 1000)",
        [id.as_str()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO events (board_id, seq, kind, actor, message_id, thread_id, channel, at_ms, hash)
         VALUES ('main', 1, ?2, 'alice', ?1, ?1, 'eng', 1000, ?3)",
        (id.as_str(), EventKind::ThreadCreated.as_str(), &hash),
    )
    .unwrap();
}

#[tokio::test]
async fn v1_database_upgrades_to_v2_and_keeps_working() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("board.db");
    write_old_database(&path, 1);

    let store = SqliteStore::open(&path).await.unwrap();

    let conn = Connection::open(&path).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, MIGRATIONS.len() as i64);
    for index in ["messages_thread", "labels_message", "events_message"] {
        let found: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
                [index],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(found, 1, "index {index}");
    }
    let old_key: Option<String> = conn
        .query_row(
            "SELECT idempotency_key FROM messages WHERE text = 'old message'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(old_key, None);
    let index_sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_master WHERE type = 'index' AND name = 'messages_idempotency'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(index_sql.contains("UNIQUE") && index_sql.contains("WHERE"));

    let keyed = || {
        NewMessage::new(
            BoardId::main(),
            Target::NewThread {
                channel: ChannelPath::new("eng").unwrap(),
            },
            Principal::new("alice").unwrap(),
            "new message".to_owned(),
            vec![],
            Some("req-1".to_owned()),
        )
        .unwrap()
    };
    let first = store.post(keyed()).await.unwrap();
    assert!(!first.replayed);
    assert_eq!(first.event.seq, 2);
    let retry = store.post(keyed()).await.unwrap();
    assert!(retry.replayed);
    assert_eq!(retry.message, first.message);

    let report = store.verify_chain(&BoardId::main()).await.unwrap();
    assert!(report.valid);
    assert_eq!(report.checked, 2);
}

#[tokio::test]
async fn v4_database_upgrades_to_v5_and_keeps_main_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("board.db");
    write_old_database(&path, 4);

    let store = SqliteStore::open(&path).await.unwrap();

    let conn = Connection::open(&path).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, MIGRATIONS.len() as i64);
    let main = store.get_board(&BoardId::main()).await.unwrap();
    assert_eq!(main.created_at_ms, 0, "a board older than migration 5");
    assert_eq!(main.created_by, None);
    assert_eq!(main.archived_at_ms, None);
    assert_eq!(store.list_boards().await.unwrap(), vec![main]);

    let other = BoardId::new("other").unwrap();
    let created = store
        .create_board(
            &other,
            None,
            crate::tests::audit(stigmer_store::SecurityEventKind::BoardCreated, 1),
        )
        .await
        .unwrap();
    assert!(created.created_at_ms > 0);
    let report = store.verify_chain(&BoardId::main()).await.unwrap();
    assert!(report.valid);
    assert_eq!(report.checked, 1);
}

#[tokio::test]
async fn v3_database_upgrades_to_v4_and_marks_authors_local() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("board.db");
    write_old_database(&path, 3);

    let store = SqliteStore::open(&path).await.unwrap();

    let conn = Connection::open(&path).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, MIGRATIONS.len() as i64);
    let old_kind: String = conn
        .query_row(
            "SELECT author_kind FROM messages WHERE text = 'old message'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(old_kind, "local");

    let keyed = || {
        NewMessage::new(
            BoardId::main(),
            Target::NewThread {
                channel: ChannelPath::new("eng").unwrap(),
            },
            Principal::new("alice").unwrap(),
            "new message".to_owned(),
            vec![],
            Some("req-1".to_owned()),
        )
        .unwrap()
    };
    let first = store.post(keyed()).await.unwrap();
    assert!(!first.replayed);
    assert_eq!(first.event.seq, 2);
    assert!(store.post(keyed()).await.unwrap().replayed);
    let new_kind: String = conn
        .query_row(
            "SELECT author_kind FROM messages WHERE id = ?1",
            [first.message.id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(new_kind, "local");

    let report = store.verify_chain(&BoardId::main()).await.unwrap();
    assert!(report.valid);
    assert_eq!(report.checked, 2);
}

#[tokio::test]
async fn v5_database_upgrades_to_v7_in_local_mode_with_identity_tables() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("board.db");
    write_old_database(&path, 5);

    let store = SqliteStore::open(&path).await.unwrap();

    let conn = Connection::open(&path).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, MIGRATIONS.len() as i64);
    let mode: String = conn
        .query_row("SELECT mode FROM instance", [], |row| row.get(0))
        .unwrap();
    assert_eq!(
        mode, "local",
        "an upgraded data directory stays in local mode"
    );
    let found = |kind: &str, name: &str| -> i64 {
        conn.query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = ?1 AND name = ?2",
            [kind, name],
            |row| row.get(0),
        )
        .unwrap()
    };
    for table in [
        "instance",
        "principals",
        "credentials",
        "invites",
        "security_log",
    ] {
        assert_eq!(found("table", table), 1, "table {table}");
        let rows: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(rows, i64::from(table == "instance"), "rows in {table}");
    }
    for index in ["credentials_board", "principals_board"] {
        assert_eq!(found("index", index), 1, "index {index}");
    }
    let second_row = conn.execute("INSERT INTO instance (id, mode) VALUES (2, 'local')", []);
    assert!(second_row.is_err(), "instance holds a single row");
    let short_hash = conn.execute(
        "INSERT INTO credentials (id, secret_hash, principal, created_at_ms, expires_at_ms)
         VALUES ('0123456789abcdef', x'00', 'root', 1, 2)",
        [],
    );
    assert!(short_hash.is_err(), "a secret hash is exactly 32 bytes");
    let insert_invite = |hash: Vec<u8>| {
        conn.execute(
            "INSERT INTO invites
                 (id, secret_hash, board_id, role, kind, created_by, created_at_ms,
                  expires_at_ms)
             VALUES ('0123456789abcdef', ?1, 'main', 'member', 'agent', 'root', 1, 2)",
            [hash],
        )
    };
    assert!(
        insert_invite(vec![7; 31]).is_err(),
        "an invite hash is exactly 32 bytes"
    );
    assert_eq!(insert_invite(vec![7; 32]).unwrap(), 1, "32 bytes fit");

    let old_kind: String = conn
        .query_row(
            "SELECT author_kind FROM messages WHERE text = 'old message'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(old_kind, "local");
    let report = store.verify_chain(&BoardId::main()).await.unwrap();
    assert!(report.valid);
    assert_eq!(report.checked, 1);
}

/// One message of a v8 history: its author, the stored `author_kind` and the board.
const V8_MESSAGES: &[(&str, &str, &str)] = &[
    ("main", "alice", "principal"),
    ("main", "bot", "principal"),
    // Was a member when it posted, removed since: no member row is left to read a kind from.
    ("main", "gone", "principal"),
    ("main", "zed", "local"),
    // A local author whose name a member took later without adoption: still local.
    ("main", "carol", "local"),
    ("research", "bot", "principal"),
];

/// The members of the v8 history: `(board, name, kind)`.
const V8_MEMBERS: &[(&str, &str, &str)] = &[
    ("main", "alice", "human"),
    ("main", "bot", "agent"),
    ("main", "carol", "agent"),
    ("research", "bot", "bridge"),
];

/// The kind migration 9 gives each message of `V8_MESSAGES`, in order.
fn v8_backfilled() -> Vec<Option<PrincipalKind>> {
    vec![
        Some(PrincipalKind::Human),
        Some(PrincipalKind::Agent),
        None,
        None,
        None,
        Some(PrincipalKind::Bridge),
    ]
}

/// Builds a real database at schema 8 holding `V8_MEMBERS` and one thread root per
/// `V8_MESSAGES` entry, each with its event; returns the message ids in order.
fn write_v8_database(path: &std::path::Path) -> Vec<MessageId> {
    let conn = Connection::open(path).unwrap();
    for sql in &MIGRATIONS[..8] {
        conn.execute_batch(sql).unwrap();
    }
    conn.pragma_update(None, "user_version", 8).unwrap();
    for board in ["main", "research"] {
        conn.execute(
            "INSERT INTO boards (id, head_seq, head_hash) VALUES (?1, 0, ?2)",
            (board, GENESIS_HASH),
        )
        .unwrap();
    }
    for (board, name, kind) in V8_MEMBERS {
        conn.execute(
            "INSERT INTO principals (board_id, name, kind, role, created_at_ms)
             VALUES (?1, ?2, ?3, 'member', 1)",
            (board, name, kind),
        )
        .unwrap();
    }
    let mut ids = Vec::new();
    for (board, author, author_kind) in V8_MESSAGES {
        let id = MessageId::generate().unwrap();
        let seq: i64 = conn
            .query_row(
                "UPDATE boards SET head_seq = head_seq + 1 WHERE id = ?1 RETURNING head_seq",
                [board],
                |row| row.get(0),
            )
            .unwrap();
        conn.execute(
            "INSERT INTO messages (id, board_id, channel, thread_id, author, author_kind, text, at_ms)
             VALUES (?1, ?2, 'eng', ?1, ?3, ?4, 'old message', 1000)",
            (id.as_str(), board, author, author_kind),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO events (board_id, seq, kind, actor, message_id, thread_id, channel, at_ms, hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5, 'eng', 1000, ?6)",
            (
                board,
                seq,
                EventKind::ThreadCreated.as_str(),
                author,
                id.as_str(),
                GENESIS_HASH,
            ),
        )
        .unwrap();
        ids.push(id);
    }
    ids
}

#[tokio::test]
async fn v8_database_upgrades_to_v9_and_backfills_the_kind_of_existing_members() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("board.db");
    let ids = write_v8_database(&path);

    let store = SqliteStore::open(&path).await.unwrap();

    let conn = Connection::open(&path).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, MIGRATIONS.len() as i64);
    let mut read = Vec::new();
    for (id, (board, author, _)) in ids.iter().zip(V8_MESSAGES) {
        let thread = store
            .read_thread(&BoardId::new(board).unwrap(), id)
            .await
            .unwrap();
        assert_eq!(thread.root.author.as_str(), *author);
        read.push(thread.root.author_kind);
    }
    assert_eq!(read, v8_backfilled(), "the backfilled kinds, as read");
    let local: Vec<String> = conn
        .prepare("SELECT author_kind FROM messages ORDER BY rowid")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        local,
        V8_MESSAGES.iter().map(|m| m.2).collect::<Vec<_>>(),
        "the local/principal marker is untouched"
    );

    let new = store
        .post(
            NewMessage::new(
                BoardId::main(),
                Target::NewThread {
                    channel: ChannelPath::new("eng").unwrap(),
                },
                Principal::new("alice").unwrap(),
                "new message".to_owned(),
                vec![],
                None,
            )
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(new.message.author_kind, Some(PrincipalKind::Human));
    let bad = conn.execute(
        "UPDATE messages SET author_principal_kind = 'robot' WHERE id = ?1",
        [new.message.id.as_str()],
    );
    assert!(bad.is_err(), "only a principal kind's wire name is stored");
}

/// Every row of every table, as debug text, ordered by rowid: what an upgrade must keep.
fn dump_tables(conn: &Connection) -> Vec<(String, Vec<String>)> {
    let tables: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'
             ORDER BY name",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    tables
        .into_iter()
        .map(|table| {
            let mut stmt = conn
                .prepare(&format!("SELECT * FROM {table} ORDER BY rowid"))
                .unwrap();
            let columns = stmt.column_count();
            let rows = stmt
                .query_map([], |row| {
                    let mut values = Vec::with_capacity(columns);
                    for i in 0..columns {
                        values.push(format!("{:?}", row.get::<_, rusqlite::types::Value>(i)?));
                    }
                    Ok(values.join("|"))
                })
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            (table, rows)
        })
        .collect()
}

#[tokio::test]
async fn v9_database_upgrades_to_v10_with_an_empty_sessions_table_and_old_rows_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("board.db");
    write_v8_database(&path);
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(MIGRATIONS[8]).unwrap();
    conn.pragma_update(None, "user_version", 9).unwrap();
    conn.execute_batch(
        "UPDATE instance SET mode = 'network';
         INSERT INTO credentials (id, secret_hash, board_id, principal, created_at_ms,
                                  expires_at_ms, revoked_at_ms, last_seen_ms)
         VALUES ('0000000000000001', zeroblob(32), 'main', 'alice', 1, 99, NULL, 5),
                ('0000000000000002', zeroblob(32), NULL, 'instance-admin', 1, 99, 7, NULL);
         INSERT INTO invites (id, secret_hash, board_id, role, kind, created_by, created_at_ms,
                              expires_at_ms)
         VALUES ('0000000000000003', zeroblob(32), 'main', 'member', 'agent', 'root', 1, 99);
         INSERT INTO security_log (at_ms, kind, board_id, principal, detail)
         VALUES (1, 'join', 'main', 'alice', 'joined');",
    )
    .unwrap();
    let before = dump_tables(&conn);
    drop(conn);

    let store = SqliteStore::open(&path).await.unwrap();

    let conn = Connection::open(&path).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, MIGRATIONS.len() as i64);
    let after = dump_tables(&conn);
    let mut expected = before.clone();
    // Migration 10's table, and migration 11's (tasks), all empty.
    for table in ["sessions", "task_batches", "task_deps", "tasks"] {
        expected.push((table.to_owned(), Vec::new()));
    }
    expected.sort();
    assert_eq!(after, expected, "every old row kept, one new empty table");
    for index in ["sessions_credential", "sessions_expires"] {
        let found: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
                [index],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(found, 1, "index {index}");
    }

    let insert = |id: &str, hash: Vec<u8>, credential: &str| {
        conn.execute(
            "INSERT INTO sessions (id, secret_hash, credential_id, created_at_ms, expires_at_ms,
                                   last_seen_ms)
             VALUES (?1, ?2, ?3, 1, 2, 1)",
            (id, hash, credential),
        )
    };
    for short_or_long in [vec![7; 31], vec![7; 33], Vec::new()] {
        let len = short_or_long.len();
        assert!(
            insert("00000000000000aa", short_or_long, "0000000000000001").is_err(),
            "a {len}-byte session hash is refused"
        );
    }
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    assert!(
        insert("00000000000000ab", vec![7; 32], "00000000000000ff").is_err(),
        "a session needs an existing credential"
    );
    assert_eq!(
        insert("00000000000000ac", vec![7; 32], "0000000000000001").unwrap(),
        1,
        "32 bytes of an existing credential fit"
    );
    let stored: Vec<u8> = conn
        .query_row(
            "SELECT secret_hash FROM sessions WHERE id = '00000000000000ac'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, vec![7; 32]);

    let session = stigmer_store::Session {
        id: stigmer_core::SessionId::new("00000000000000ad").unwrap(),
        secret_hash: [9; 32],
        credential_id: stigmer_core::TokenId::new("0000000000000002").unwrap(),
        created_at_ms: 10,
        expires_at_ms: 20,
        last_seen_ms: 10,
        revoked_at_ms: None,
    };
    store
        .create_session(
            session.clone(),
            crate::tests::audit(stigmer_store::SecurityEventKind::SessionStarted, 10),
        )
        .await
        .unwrap();
    assert_eq!(store.find_session(&session.id).await, Ok(Some(session)));
}

/// Migration 12 (the claim key) on a v11 database holding a ready task: the task is kept as it
/// was, its claim key is empty, and a keyed claim then claims it and replays.
#[tokio::test]
async fn v11_database_upgrades_to_v12_and_keyed_claims_work() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("board.db");
    write_old_database(&path, 11);
    let conn = Connection::open(&path).unwrap();
    let id: String = conn
        .query_row("SELECT id FROM messages", [], |row| row.get(0))
        .unwrap();
    conn.execute(
        "INSERT INTO tasks (id, board_id, channel, created_seq, state, creator, creator_kind,
                            claim_epoch, expiries, revision, created_at_ms, updated_at_ms)
         VALUES (?1, 'main', 'eng', 1, 'ready', 'alice', 'agent', 0, 0, 1, 1000, 1000)",
        [&id],
    )
    .unwrap();
    let before = dump_tables(&conn);
    drop(conn);

    let store = SqliteStore::open(&path).await.unwrap();

    let conn = Connection::open(&path).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 12);
    let mut expected = before;
    for (table, rows) in &mut expected {
        if table == "tasks" {
            for row in rows {
                row.push_str("|Null");
            }
        }
    }
    assert_eq!(dump_tables(&conn), expected, "every row kept, no claim key");

    use stigmer_store::TaskStore;
    let main = BoardId::main();
    let worker = stigmer_core::task::Actor {
        principal: Principal::new("w").unwrap(),
        kind: PrincipalKind::Agent,
        role: stigmer_core::Role::Member,
    };
    let key = stigmer_core::IdempotencyKey::new("first").unwrap();
    let anything = stigmer_store::TaskFilter::default();
    let lease = stigmer_core::task::MIN_LEASE_MS;
    let claim = || store.claim_next(&main, &worker, &anything, lease, 2_000, Some(&key));
    let held = claim().await.unwrap().unwrap();
    assert_eq!((held.id.as_str(), held.claim_epoch), (id.as_str(), 1));
    assert_eq!(claim().await.unwrap(), Some(held), "replayed");
}
