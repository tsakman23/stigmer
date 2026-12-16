//! Migrations on real schemas at an older version: migration 9 backfills the author's kind from
//! the members that still exist (ADR 0017); migrations 10 (browser sessions) and 11 (tasks) add
//! empty tables and leave every existing row as it was.

use stigmer_core::{
    BoardId, ChannelPath, MessageId, NewMessage, Principal, PrincipalKind, SessionId, Target,
    TokenId,
};
use stigmer_store::{IdentityStore, SecurityEvent, SecurityEventKind, Session, Store};

use crate::schema::{latest, MIGRATIONS, VERSION_TABLE};
use crate::testing::{database_url, TestSchema};
use crate::{MigrationReport, PgStore};

/// One message of a v8 history: `(board, author, author_kind)`.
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

/// Applies migrations 1 to 8 as the v0.3.0 server did and writes `V8_MEMBERS` and one thread
/// root per `V8_MESSAGES` entry, each with its event; returns the message ids in order.
pub(super) async fn write_v8_schema(client: &tokio_postgres::Client) -> Vec<MessageId> {
    client.batch_execute(VERSION_TABLE).await.unwrap();
    for (version, sql) in (1i32..=8).zip(&MIGRATIONS[..8]) {
        client.batch_execute(sql).await.unwrap();
        client
            .execute(
                "INSERT INTO schema_version (version) VALUES ($1)",
                &[&version],
            )
            .await
            .unwrap();
    }
    let zero = vec![0u8; 32];
    for board in ["main", "research"] {
        client
            .execute(
                "INSERT INTO boards (id, head_seq, head_hash, created_at_ms) VALUES ($1, 0, $2, 0)",
                &[&board, &zero],
            )
            .await
            .unwrap();
    }
    for (board, name, kind) in V8_MEMBERS {
        client
            .execute(
                "INSERT INTO principals (board_id, name, kind, role, created_at_ms)
                 VALUES ($1, $2, $3, 'member', 1)",
                &[board, name, kind],
            )
            .await
            .unwrap();
    }
    let mut ids = Vec::new();
    for (board, author, author_kind) in V8_MESSAGES {
        let id = MessageId::generate().unwrap();
        let seq: i64 = client
            .query_one(
                "UPDATE boards SET head_seq = head_seq + 1 WHERE id = $1 RETURNING head_seq",
                &[board],
            )
            .await
            .unwrap()
            .get(0);
        client
            .execute(
                "INSERT INTO messages
                     (id, board_id, channel, thread_id, author, author_kind, text, at_ms)
                 VALUES ($1, $2, 'eng', $1, $3, $4, 'old message', 1000)",
                &[&id.as_str(), board, author, author_kind],
            )
            .await
            .unwrap();
        client
            .execute(
                "INSERT INTO events
                     (board_id, seq, kind, actor, message_id, thread_id, channel, at_ms, hash)
                 VALUES ($1, $2, 'thread.created', $3, $4, $4, 'eng', 1000, $5)",
                &[board, &seq, author, &id.as_str(), &zero],
            )
            .await
            .unwrap();
        ids.push(id);
    }
    ids
}

#[tokio::test]
async fn v8_schema_migrates_to_v9_and_backfills_the_kind_of_existing_members() {
    let Some(url) =
        database_url("v8_schema_migrates_to_v9_and_backfills_the_kind_of_existing_members")
            .unwrap()
    else {
        return;
    };
    let schema = TestSchema::create(&url).await.unwrap();
    let client = schema.client().await.unwrap();
    let ids = write_v8_schema(&client).await;
    let store = PgStore::connect(schema.url(), schema.options())
        .await
        .unwrap();

    let report = store.migrate().await.unwrap();
    assert_eq!(
        report,
        MigrationReport {
            from: 8,
            to: latest()
        }
    );

    let mut read = Vec::new();
    for (id, (board, author, _)) in ids.iter().zip(V8_MESSAGES) {
        let thread = store
            .read_thread(&BoardId::new(board).unwrap(), id)
            .await
            .unwrap();
        assert_eq!(thread.root.author.as_str(), *author);
        read.push(thread.root.author_kind);
    }
    assert_eq!(
        read,
        vec![
            Some(PrincipalKind::Human),
            Some(PrincipalKind::Agent),
            None,
            None,
            None,
            Some(PrincipalKind::Bridge),
        ],
        "the backfilled kinds, as read"
    );
    let markers: Vec<String> = client
        .query(
            "SELECT author_kind FROM messages ORDER BY at_ms, author, board_id",
            &[],
        )
        .await
        .unwrap()
        .iter()
        .map(|row| row.get(0))
        .collect();
    let mut want: Vec<(&str, &str, &str)> = V8_MESSAGES.to_vec();
    want.sort_by_key(|(board, author, _)| (*author, *board));
    assert_eq!(
        markers,
        want.iter().map(|m| m.2).collect::<Vec<_>>(),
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
    let bad = client
        .execute(
            "UPDATE messages SET author_principal_kind = 'robot' WHERE id = $1",
            &[&new.message.id.as_str()],
        )
        .await;
    assert!(bad.is_err(), "only a principal kind's wire name is stored");
    assert_eq!(
        store.migrate().await.unwrap(),
        MigrationReport {
            from: latest(),
            to: latest()
        },
        "a second migrate applies nothing"
    );
}

/// Every row of every table in the schema, as text, sorted: what an upgrade must keep.
pub(super) async fn dump_tables(client: &tokio_postgres::Client) -> Vec<(String, Vec<String>)> {
    let tables: Vec<String> = client
        .query(
            "SELECT table_name::text FROM information_schema.tables
              WHERE table_schema = current_schema() AND table_name <> 'schema_version'
              ORDER BY table_name",
            &[],
        )
        .await
        .unwrap()
        .iter()
        .map(|row| row.get(0))
        .collect();
    let mut dump = Vec::new();
    for table in tables {
        let rows: Vec<String> = client
            .query(
                &format!("SELECT t::text FROM {table} t ORDER BY t::text COLLATE \"C\""),
                &[],
            )
            .await
            .unwrap()
            .iter()
            .map(|row| row.get(0))
            .collect();
        dump.push((table, rows));
    }
    dump
}

#[tokio::test]
async fn v9_schema_migrates_to_v10_with_an_empty_sessions_table_and_old_rows_untouched() {
    let Some(url) = database_url(
        "v9_schema_migrates_to_v10_with_an_empty_sessions_table_and_old_rows_untouched",
    )
    .unwrap() else {
        return;
    };
    let schema = TestSchema::create(&url).await.unwrap();
    let client = schema.client().await.unwrap();
    write_v8_schema(&client).await;
    client.batch_execute(MIGRATIONS[8]).await.unwrap();
    client
        .batch_execute(
            "INSERT INTO schema_version (version) VALUES (9);
             UPDATE instance SET mode = 'network';
             INSERT INTO credentials (id, secret_hash, board_id, principal, created_at_ms,
                                      expires_at_ms, revoked_at_ms, last_seen_ms)
             VALUES ('0000000000000001', decode(repeat('00', 32), 'hex'), 'main', 'alice', 1,
                     99, NULL, 5),
                    ('0000000000000002', decode(repeat('00', 32), 'hex'), NULL,
                     'instance-admin', 1, 99, 7, NULL);
             INSERT INTO invites (id, secret_hash, board_id, role, kind, created_by,
                                  created_at_ms, expires_at_ms)
             VALUES ('0000000000000003', decode(repeat('00', 32), 'hex'), 'main', 'member',
                     'agent', 'root', 1, 99);
             INSERT INTO security_log (at_ms, kind, board_id, principal, detail)
             VALUES (1, 'join', 'main', 'alice', 'joined');",
        )
        .await
        .unwrap();
    let before = dump_tables(&client).await;
    let store = PgStore::connect(schema.url(), schema.options())
        .await
        .unwrap();

    let report = store.migrate().await.unwrap();
    assert_eq!(
        report,
        MigrationReport {
            from: 9,
            to: latest()
        }
    );

    let mut expected = before;
    // Migration 10's table, and migration 11's (tasks), all empty.
    for table in ["sessions", "task_batches", "task_deps", "tasks"] {
        expected.push((table.to_owned(), Vec::new()));
    }
    expected.sort();
    assert_eq!(
        dump_tables(&client).await,
        expected,
        "every old row kept, the new tables empty"
    );
    for index in ["sessions_credential", "sessions_expires"] {
        let found: i64 = client
            .query_one(
                "SELECT count(*) FROM pg_indexes
                  WHERE schemaname = current_schema() AND indexname = $1",
                &[&index],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(found, 1, "index {index}");
    }

    let insert = |id: &'static str, hash: Vec<u8>, credential: &'static str| {
        let client = &client;
        async move {
            client
                .execute(
                    "INSERT INTO sessions (id, secret_hash, credential_id, created_at_ms,
                                           expires_at_ms, last_seen_ms)
                     VALUES ($1, $2, $3, 1, 2, 1)",
                    &[&id, &hash, &credential],
                )
                .await
        }
    };
    for short_or_long in [vec![7u8; 31], vec![7; 33], Vec::new()] {
        let len = short_or_long.len();
        assert!(
            insert("00000000000000aa", short_or_long, "0000000000000001")
                .await
                .is_err(),
            "a {len}-byte session hash is refused"
        );
    }
    assert!(
        insert("00000000000000ab", vec![7; 32], "00000000000000ff")
            .await
            .is_err(),
        "a session needs an existing credential"
    );
    assert_eq!(
        insert("00000000000000ac", vec![7; 32], "0000000000000001")
            .await
            .unwrap(),
        1,
        "32 bytes of an existing credential fit"
    );
    let stored: Vec<u8> = client
        .query_one(
            "SELECT secret_hash FROM sessions WHERE id = '00000000000000ac'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    assert_eq!(stored, vec![7; 32]);

    let session = Session {
        id: SessionId::new("00000000000000ad").unwrap(),
        secret_hash: [9; 32],
        credential_id: TokenId::new("0000000000000002").unwrap(),
        created_at_ms: 10,
        expires_at_ms: 20,
        last_seen_ms: 10,
        revoked_at_ms: None,
    };
    let started = SecurityEvent {
        at_ms: 10,
        kind: SecurityEventKind::SessionStarted,
        board: None,
        principal: Some("instance-admin".to_owned()),
        detail: "session started".to_owned(),
    };
    store
        .create_session(session.clone(), started)
        .await
        .unwrap();
    assert_eq!(store.find_session(&session.id).await, Ok(Some(session)));
    assert_eq!(
        store.migrate().await.unwrap(),
        MigrationReport {
            from: latest(),
            to: latest()
        },
        "a second migrate applies nothing"
    );
}
