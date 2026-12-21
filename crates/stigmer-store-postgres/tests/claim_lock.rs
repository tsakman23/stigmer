//! An idle claim does not take the board row lock (audit finding 5): `claim_next` looks in a
//! read-only snapshot first and answers `None` without the lock when it would find nothing to
//! claim and no lease to expire, so claim waiters woken by chat do not queue the board's posts.
//! A claim that has something to do still locks the board row, and so waits behind a holder.
//!
//! The test holds the board row in a transaction of its own and checks the claims queued
//! behind it (`queued_behind`): conditions, not sleeps.

use std::sync::Arc;
use std::time::Duration;

use stigmer_core::task::{Actor, NewTaskSpec, TaskError, LEASE_GRACE_MS, MIN_LEASE_MS};
use stigmer_core::{BoardId, ChannelPath, IdempotencyKey, Principal, PrincipalKind, Role};
use stigmer_store::{StoreError, TaskFilter, TaskStore};
use stigmer_store_postgres::testing::{backend_pid, database_url, queued_behind, TestSchema};
use stigmer_store_postgres::PgStore;

const NOW: i64 = 1_700_000_000_000;

/// Upper bound for a claim that must not wait, and for one to show up queued. Only a bound:
/// nothing sleeps for it.
const LIMIT: Duration = Duration::from_secs(5);

fn actor(name: &str, kind: PrincipalKind, role: Role) -> Actor {
    Actor {
        principal: Principal::new(name).unwrap(),
        kind,
        role,
    }
}

fn agent(name: &str) -> Actor {
    actor(name, PrincipalKind::Agent, Role::Member)
}

fn spec(channel: &str, assignee: Option<&str>) -> NewTaskSpec {
    NewTaskSpec {
        key: None,
        channel: ChannelPath::new(channel).unwrap(),
        text: format!("work in {channel}"),
        labels: vec![],
        depends_on: vec![],
        assignee: assignee.map(|a| Principal::new(a).unwrap()),
    }
}

fn in_channel(channel: &str) -> TaskFilter {
    TaskFilter {
        channel_prefix: Some(ChannelPath::new(channel).unwrap()),
        ..TaskFilter::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_claim_with_nothing_to_claim_does_not_wait_for_the_board_lock() {
    const TEST: &str = "a_claim_with_nothing_to_claim_does_not_wait_for_the_board_lock";
    let Some(url) = database_url(TEST).unwrap() else {
        return;
    };
    let schema = TestSchema::create(&url).await.unwrap();
    let store = PgStore::connect(schema.url(), schema.options())
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let store = Arc::new(store);
    let main = BoardId::main();
    let (lead, me) = (agent("lead"), agent("me"));
    // eng: a ready task for bob only. ops: one for anyone. qa: one claimed by bob at NOW.
    let specs = vec![
        spec("eng", Some("bob")),
        spec("ops", None),
        spec("qa", None),
    ];
    let tasks = store
        .create_tasks(&main, &lead, specs, None, NOW)
        .await
        .unwrap();
    let held = store
        .claim_next(
            &main,
            &agent("bob"),
            &in_channel("qa"),
            MIN_LEASE_MS,
            NOW,
            None,
        )
        .await
        .unwrap()
        .unwrap();
    let blocker = schema.client().await.unwrap();
    let pid = backend_pid(&blocker).await.unwrap();
    let watcher = schema.client().await.unwrap();
    blocker
        .batch_execute("BEGIN; SELECT 1 FROM boards WHERE id = 'main' FOR UPDATE")
        .await
        .unwrap();

    let dead = NOW + MIN_LEASE_MS + LEASE_GRACE_MS + 1;
    // Nothing to claim: answered at once, without queueing.
    let idle = [
        ("only bob's task", in_channel("eng"), NOW),
        (
            "bob's lease at the end of its grace",
            in_channel("qa"),
            dead - 1,
        ),
        ("nothing in the channel", in_channel("docs"), NOW),
    ];
    for (why, filter, now) in idle {
        let attempt = store.claim_next(&main, &me, &filter, MIN_LEASE_MS, now, None);
        let result = tokio::time::timeout(LIMIT, attempt).await;
        assert_eq!(result, Ok(Ok(None)), "{why}: not queued behind the lock");
    }
    let relay = actor("relay", PrincipalKind::Bridge, Role::Bridge);
    let anything = TaskFilter::default();
    let refused = store.claim_next(&main, &relay, &anything, MIN_LEASE_MS, NOW, None);
    assert_eq!(
        tokio::time::timeout(LIMIT, refused).await,
        Ok(Err(StoreError::Task(TaskError::BridgeCannotClaim)))
    );
    assert_eq!(queued_behind(&watcher, pid).await.unwrap(), 0);

    // Something to do: a ready task, or a lease past its grace to expire. Each waits.
    let busy = [("a ready task", "ops", NOW), ("a dead lease", "qa", dead)];
    let mut waiting = Vec::new();
    for (n, (why, channel, now)) in (1..).zip(busy) {
        let (store, main, me) = (Arc::clone(&store), main.clone(), me.clone());
        let filter = in_channel(channel);
        let claim = tokio::spawn(async move {
            store
                .claim_next(&main, &me, &filter, MIN_LEASE_MS, now, None)
                .await
        });
        let queued = tokio::time::timeout(LIMIT, async {
            while queued_behind(&watcher, pid).await.unwrap() < n {
                assert!(
                    !claim.is_finished(),
                    "{why}: finished while the board was held"
                );
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(
            queued.is_ok(),
            "{why}: the claim queues behind the board lock"
        );
        waiting.push(claim);
    }
    blocker.batch_execute("ROLLBACK").await.unwrap();
    let mut claimed = Vec::new();
    for claim in waiting {
        claimed.push(claim.await.unwrap().unwrap().map(|t| t.id));
    }
    assert_eq!(
        claimed,
        [Some(tasks[1].id.clone()), Some(held.id.clone())],
        "both claim once the lock is free"
    );
}

/// A replay is a read (audit item 9): while the board row is held, a keyed claim asked again
/// answers its live claim at once without queueing, even with another ready task it could claim.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_replayed_claim_does_not_wait_for_the_board_lock() {
    const TEST: &str = "a_replayed_claim_does_not_wait_for_the_board_lock";
    let Some(url) = database_url(TEST).unwrap() else {
        return;
    };
    let schema = TestSchema::create(&url).await.unwrap();
    let store = PgStore::connect(schema.url(), schema.options())
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let main = BoardId::main();
    let (lead, me) = (agent("lead"), agent("me"));
    let specs = vec![spec("eng", None), spec("eng", None)];
    store
        .create_tasks(&main, &lead, specs, None, NOW)
        .await
        .unwrap();
    let key = IdempotencyKey::new("attempt-1").unwrap();
    let anything = TaskFilter::default();
    let held = store
        .claim_next(&main, &me, &anything, MIN_LEASE_MS, NOW, Some(&key))
        .await
        .unwrap();
    assert!(held.is_some());
    let blocker = schema.client().await.unwrap();
    let pid = backend_pid(&blocker).await.unwrap();
    let watcher = schema.client().await.unwrap();
    blocker
        .batch_execute("BEGIN; SELECT 1 FROM boards WHERE id = 'main' FOR UPDATE")
        .await
        .unwrap();
    let replay = store.claim_next(&main, &me, &anything, MIN_LEASE_MS, NOW + 1, Some(&key));
    assert_eq!(
        tokio::time::timeout(LIMIT, replay).await,
        Ok(Ok(held)),
        "answered without queueing"
    );
    assert_eq!(queued_behind(&watcher, pid).await.unwrap(), 0);
    blocker.batch_execute("ROLLBACK").await.unwrap();
}
