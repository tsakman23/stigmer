//! Migration 11 (tasks, ADR 0023) on a real schema at version 10: every old row is kept, the
//! three task tables arrive empty, and the upgraded schema takes tasks.

use stigmer_core::task::{Actor, NewTaskSpec, TaskState};
use stigmer_core::{BoardId, ChannelPath, Principal, PrincipalKind, Role};
use stigmer_store::TaskStore;

use super::tests::{dump_tables, write_v8_schema};
use crate::schema::{latest, MIGRATIONS};
use crate::testing::{database_url, TestSchema};
use crate::{MigrationReport, PgStore};

#[tokio::test]
async fn v10_schema_migrates_to_v11_with_empty_task_tables_and_old_rows_untouched() {
    let Some(url) =
        database_url("v10_schema_migrates_to_v11_with_empty_task_tables_and_old_rows_untouched")
            .unwrap()
    else {
        return;
    };
    let schema = TestSchema::create(&url).await.unwrap();
    let client = schema.client().await.unwrap();
    // v8 history (boards, members, one post per message with its event), then 9 and 10.
    write_v8_schema(&client).await;
    client.batch_execute(MIGRATIONS[8]).await.unwrap();
    client.batch_execute(MIGRATIONS[9]).await.unwrap();
    client
        .batch_execute(
            "INSERT INTO schema_version (version) VALUES (9), (10);
             INSERT INTO credentials (id, secret_hash, board_id, principal, created_at_ms,
                                      expires_at_ms)
             VALUES ('0000000000000001', decode(repeat('00', 32), 'hex'), 'main', 'alice', 1, 99);
             INSERT INTO sessions (id, secret_hash, credential_id, created_at_ms, expires_at_ms,
                                   last_seen_ms)
             VALUES ('00000000000000ac', decode(repeat('07', 32), 'hex'), '0000000000000001', 1,
                     99, 1);",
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
            from: 10,
            to: latest()
        }
    );

    let mut expected = before;
    for table in ["task_batches", "task_deps", "tasks"] {
        expected.push((table.to_owned(), Vec::new()));
    }
    expected.sort();
    assert_eq!(
        dump_tables(&client).await,
        expected,
        "every old row kept, the three task tables empty"
    );

    let lead = Actor {
        principal: Principal::new("lead").unwrap(),
        kind: PrincipalKind::Agent,
        role: Role::Member,
    };
    let spec = NewTaskSpec {
        key: None,
        channel: ChannelPath::new("eng").unwrap(),
        text: "after the upgrade".to_owned(),
        labels: vec![],
        depends_on: vec![],
        assignee: None,
    };
    let main = BoardId::main();
    let created = store
        .create_tasks(&main, &lead, vec![spec], None, 1_000)
        .await
        .unwrap();
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].state, TaskState::Ready);
    assert_eq!(
        store.get_task(&main, &created[0].id).await,
        Ok(created[0].clone())
    );
}
