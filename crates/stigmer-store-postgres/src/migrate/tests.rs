//! Migration 9 on a real schema at version 8: the author's kind is backfilled from the members
//! that still exist (ADR 0017).

use stigmer_core::{BoardId, ChannelPath, MessageId, NewMessage, Principal, PrincipalKind, Target};
use stigmer_store::Store;

use crate::schema::{MIGRATIONS, VERSION_TABLE};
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
async fn write_v8_schema(client: &tokio_postgres::Client) -> Vec<MessageId> {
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
    assert_eq!(report, MigrationReport { from: 8, to: 9 });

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
        MigrationReport { from: 9, to: 9 },
        "a second migrate applies nothing"
    );
}
