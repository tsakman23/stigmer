//! Migration 12 (the claim key, ADR 0023) on a real schema at version 11 holding a ready task:
//! every old row is kept, the task's claim key is empty, and a keyed claim then claims it and
//! replays.

use stigmer_core::task::{Actor, MIN_LEASE_MS};
use stigmer_core::{BoardId, IdempotencyKey, Principal, PrincipalKind, Role};
use stigmer_store::{TaskFilter, TaskStore};

use super::tests::{dump_tables, write_v8_schema};
use crate::schema::MIGRATIONS;
use crate::testing::{database_url, TestSchema};
use crate::{MigrationReport, PgStore};

#[tokio::test]
async fn v11_schema_migrates_to_v12_and_keyed_claims_work() {
    let Some(url) = database_url("v11_schema_migrates_to_v12_and_keyed_claims_work").unwrap()
    else {
        return;
    };
    let schema = TestSchema::create(&url).await.unwrap();
    let client = schema.client().await.unwrap();
    // v8 history, then 9 to 11, and a ready task on the first message (event 1 of main).
    let ids = write_v8_schema(&client).await;
    for sql in &MIGRATIONS[8..11] {
        client.batch_execute(sql).await.unwrap();
    }
    client
        .batch_execute("INSERT INTO schema_version (version) VALUES (9), (10), (11)")
        .await
        .unwrap();
    client
        .execute(
            "INSERT INTO tasks (id, board_id, channel, created_seq, state, creator, creator_kind,
                                claim_epoch, expiries, revision, created_at_ms, updated_at_ms)
             VALUES ($1, 'main', 'eng', 1, 'ready', 'alice', 'agent', 0, 0, 1, 1000, 1000)",
            &[&ids[0].as_str()],
        )
        .await
        .unwrap();
    let before = dump_tables(&client).await;
    let store = PgStore::connect(schema.url(), schema.options())
        .await
        .unwrap();

    let report = store.migrate().await.unwrap();
    assert_eq!(report, MigrationReport { from: 11, to: 12 });

    // A row's text form gains one empty field at the end: the NULL claim key.
    let expected: Vec<(String, Vec<String>)> = before
        .into_iter()
        .map(|(table, rows)| {
            let rows = if table == "tasks" {
                rows.into_iter()
                    .map(|row| format!("{},)", row.trim_end_matches(')')))
                    .collect()
            } else {
                rows
            };
            (table, rows)
        })
        .collect();
    assert_eq!(
        dump_tables(&client).await,
        expected,
        "every row kept, no claim key"
    );

    let worker = Actor {
        principal: Principal::new("w").unwrap(),
        kind: PrincipalKind::Agent,
        role: Role::Member,
    };
    let (main, anything) = (BoardId::main(), TaskFilter::default());
    let key = IdempotencyKey::new("first").unwrap();
    let claim = || store.claim_next(&main, &worker, &anything, MIN_LEASE_MS, 2_000, Some(&key));
    let held = claim().await.unwrap().unwrap();
    assert_eq!((&held.id, held.claim_epoch), (&ids[0], 1));
    assert_eq!(claim().await.unwrap(), Some(held), "replayed");
}
