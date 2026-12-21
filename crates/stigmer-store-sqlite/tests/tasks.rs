//! SQLite-only task checks that need the raw database: an audit row that cannot be written
//! rolls the task change back with it, and one damaged board does not stop the expiry sweep.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use rusqlite::Connection;
use stigmer_core::task::TaskError;
use stigmer_core::task::{Actor, NewTaskSpec, TaskAction, TaskState, LEASE_GRACE_MS, MIN_LEASE_MS};
use stigmer_core::{BoardId, ChannelPath, IdempotencyKey, Principal, PrincipalKind, Role};
use stigmer_store::{
    SecurityEvent, SecurityEventKind, Store, StoreError, TaskChange, TaskFilter, TaskStore,
};
use stigmer_store_sqlite::SqliteStore;

const NOW: i64 = 1_700_000_000_000;

fn actor(name: &str, kind: PrincipalKind, role: Role) -> Actor {
    Actor {
        principal: Principal::new(name).unwrap(),
        kind,
        role,
    }
}

fn spec(text: &str) -> NewTaskSpec {
    NewTaskSpec {
        key: None,
        channel: ChannelPath::new("eng").unwrap(),
        text: text.to_owned(),
        labels: vec![],
        depends_on: vec![],
        assignee: None,
    }
}

fn audit(kind: SecurityEventKind) -> SecurityEvent {
    SecurityEvent {
        at_ms: NOW,
        kind,
        board: Some(BoardId::main()),
        principal: Some("boss".to_owned()),
        detail: kind.to_string(),
    }
}

fn sql(path: &Path, statement: &str) {
    Connection::open(path)
        .unwrap()
        .execute_batch(statement)
        .unwrap();
}

#[tokio::test]
async fn an_audit_row_that_cannot_be_written_rolls_the_task_change_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("board.db");
    let store = SqliteStore::open(&path).await.unwrap();
    let main = BoardId::main();
    let lead = actor("lead", PrincipalKind::Agent, Role::Member);
    let boss = actor("boss", PrincipalKind::Human, Role::Admin);
    let task = store
        .create_tasks(&main, &lead, vec![spec("x")], None, NOW)
        .await
        .unwrap()
        .remove(0);
    let head = store.head(&main).await.unwrap();
    sql(
        &path,
        "CREATE TRIGGER refuse_audit BEFORE INSERT ON security_log
         BEGIN SELECT RAISE(ABORT, 'injected audit failure'); END;",
    );
    let change = TaskChange {
        action: TaskAction::Cancel,
        note: None,
        audit: Some(audit(SecurityEventKind::TaskCancelled)),
    };
    let result = store.act(&main, &task.id, &boss, change, NOW).await;
    assert!(matches!(result, Err(StoreError::Backend(_))), "{result:?}");
    assert_eq!(
        store.get_task(&main, &task.id).await.unwrap(),
        task,
        "unchanged"
    );
    assert_eq!(store.head(&main).await.unwrap(), head, "no event");
}

#[tokio::test]
async fn one_damaged_board_does_not_stop_the_sweep() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("board.db");
    let store = SqliteStore::open(&path).await.unwrap();
    let worker = actor("w", PrincipalKind::Agent, Role::Member);
    let lead = actor("lead", PrincipalKind::Agent, Role::Member);
    let mut held = Vec::new();
    for name in ["aaa", "zzz"] {
        let board = BoardId::new(name).unwrap();
        let row = SecurityEvent {
            board: Some(board.clone()),
            ..audit(SecurityEventKind::BoardCreated)
        };
        store.create_board(&board, None, row).await.unwrap();
        store
            .create_tasks(&board, &lead, vec![spec(name)], None, NOW)
            .await
            .unwrap();
        let claimed = store
            .claim_next(
                &board,
                &worker,
                &TaskFilter::default(),
                MIN_LEASE_MS,
                NOW,
                None,
            )
            .await
            .unwrap()
            .unwrap();
        held.push((board, claimed));
    }
    // Board aaa (swept first) holds a row no valid task could have.
    sql(
        &path,
        &format!(
            "UPDATE tasks SET creator = 'Not A Name' WHERE id = '{}'",
            held[0].1.id
        ),
    );
    let late = NOW + MIN_LEASE_MS + LEASE_GRACE_MS + 1;
    let result = store.expire_overdue(late).await;
    assert!(matches!(result, Err(StoreError::Backend(_))), "{result:?}");
    let (zzz, task) = &held[1];
    let swept = store.get_task(zzz, &task.id).await.unwrap();
    assert_eq!(swept.state, TaskState::Ready, "the healthy board was swept");
}

/// An idle claim takes no write lock (audit finding 5): while another connection holds the
/// database's write lock, a claim that may claim nothing answers `None` at once (the only ready
/// task in its channel is for someone else; the only claim there is at the very end of its
/// grace, so not yet dead), and a bridge is still refused. A claim with work to do (a ready task,
/// a lease one millisecond past its grace) does take the lock: it is seen waiting in the busy
/// handler, and succeeds once the other connection lets go.
#[tokio::test]
async fn a_claim_with_nothing_to_claim_takes_no_write_lock() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("board.db");
    let store = Arc::new(SqliteStore::open(&path).await.unwrap());
    let main = BoardId::main();
    let lead = actor("lead", PrincipalKind::Agent, Role::Member);
    let me = actor("me", PrincipalKind::Agent, Role::Member);
    let mut for_bob = spec("for bob");
    for_bob.assignee = Some(Principal::new("bob").unwrap());
    let in_channel = |name: &str| {
        let mut s = spec(name);
        s.channel = ChannelPath::new(name).unwrap();
        s
    };
    let specs = vec![for_bob, in_channel("ops"), in_channel("qa")];
    let tasks = store
        .create_tasks(&main, &lead, specs, None, NOW)
        .await
        .unwrap();
    let only = |name: &str| TaskFilter {
        channel_prefix: Some(ChannelPath::new(name).unwrap()),
        ..TaskFilter::default()
    };
    let bob = actor("bob", PrincipalKind::Agent, Role::Member);
    let qa = only("qa");
    let held = store.claim_next(&main, &bob, &qa, MIN_LEASE_MS, NOW, None);
    let held = held.await.unwrap().unwrap();
    let end_of_grace = NOW + MIN_LEASE_MS + LEASE_GRACE_MS;

    let holder = Connection::open(&path).unwrap();
    holder.execute_batch("BEGIN IMMEDIATE").unwrap();
    for (why, filter, now) in [
        ("nothing for me in eng", only("eng"), NOW),
        (
            "bob's lease at the end of its grace",
            only("qa"),
            end_of_grace,
        ),
    ] {
        let claim = store
            .claim_next(&main, &me, &filter, MIN_LEASE_MS, now, None)
            .await;
        assert_eq!(claim, Ok(None), "{why}: answered without the lock");
    }
    let relay = actor("relay", PrincipalKind::Bridge, Role::Bridge);
    let anything = TaskFilter::default();
    assert_eq!(
        store
            .claim_next(&main, &relay, &anything, MIN_LEASE_MS, NOW, None)
            .await,
        Err(StoreError::Task(TaskError::BridgeCannotClaim))
    );
    holder.execute_batch("ROLLBACK").unwrap();

    // From here the store's connection reports each time it finds the database locked.
    let waiting = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&waiting);
    store
        .busy_handler_for_tests(move |tries| {
            seen.store(true, Ordering::SeqCst);
            // The retry pause SQLite's own busy timeout makes; the test waits on `waiting`.
            std::thread::sleep(Duration::from_millis(1));
            tries < 20_000
        })
        .await
        .unwrap();
    for (why, filter, now, expected) in [
        ("a ready task", only("ops"), NOW, &tasks[1]),
        (
            "a lease past its grace",
            only("qa"),
            end_of_grace + 1,
            &held,
        ),
    ] {
        waiting.store(false, Ordering::SeqCst);
        holder.execute_batch("BEGIN IMMEDIATE").unwrap();
        let claim = {
            let (store, main, me) = (Arc::clone(&store), main.clone(), me.clone());
            tokio::spawn(async move {
                store
                    .claim_next(&main, &me, &filter, MIN_LEASE_MS, now, None)
                    .await
            })
        };
        let blocked = tokio::time::timeout(Duration::from_secs(10), async {
            while !waiting.load(Ordering::SeqCst) {
                assert!(
                    !claim.is_finished(),
                    "{why}: finished while the lock was held"
                );
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(blocked.is_ok(), "{why}: the claim waits for the lock");
        holder.execute_batch("ROLLBACK").unwrap();
        let claimed = claim.await.unwrap().unwrap().map(|t| t.id);
        assert_eq!(
            claimed,
            Some(expected.id.clone()),
            "{why}: claimed once free"
        );
    }
}

/// The schema lets a claimed task have no lease end; the core counts that claim as dead, and so
/// does `claim_next`, both in its look before the lock and in its expiry, as does the sweep.
#[tokio::test]
async fn a_claim_with_no_lease_end_is_expired_like_a_dead_one() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("board.db");
    let store = SqliteStore::open(&path).await.unwrap();
    let main = BoardId::main();
    let lead = actor("lead", PrincipalKind::Agent, Role::Member);
    let (w, x) = (
        actor("w", PrincipalKind::Agent, Role::Member),
        actor("x", PrincipalKind::Agent, Role::Member),
    );
    let tasks = store
        .create_tasks(&main, &lead, vec![spec("a"), spec("b")], None, NOW)
        .await
        .unwrap();
    let anything = TaskFilter::default();
    for _ in &tasks {
        let claim = store.claim_next(&main, &w, &anything, MIN_LEASE_MS, NOW, None);
        claim.await.unwrap().unwrap();
    }
    sql(&path, "UPDATE tasks SET lease_expires_at_ms = NULL");
    let again = store
        .claim_next(&main, &x, &TaskFilter::default(), MIN_LEASE_MS, NOW, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((again.id.clone(), again.expiries), (tasks[0].id.clone(), 1));
    assert_eq!(
        store.get_task(&main, &tasks[1].id).await.unwrap().state,
        TaskState::Ready,
        "the claim expired every dead claim first"
    );
    sql(&path, "UPDATE tasks SET lease_expires_at_ms = NULL");
    assert_eq!(
        store.expire_overdue(NOW).await,
        Ok(vec![(main.clone(), tasks[0].id.clone())]),
        "the sweep too"
    );
}

/// A replay is a read (audit item 9): while another connection holds the write lock, a keyed
/// claim asked again answers its live claim at once, even with another ready task it could
/// claim; a claim without the key, which must take the lock, cannot.
#[tokio::test]
async fn a_replayed_claim_takes_no_write_lock() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("board.db");
    let store = SqliteStore::open(&path).await.unwrap();
    let main = BoardId::main();
    let lead = actor("lead", PrincipalKind::Agent, Role::Member);
    let me = actor("me", PrincipalKind::Agent, Role::Member);
    store
        .create_tasks(&main, &lead, vec![spec("a"), spec("b")], None, NOW)
        .await
        .unwrap();
    let key = IdempotencyKey::new("attempt-1").unwrap();
    let anything = TaskFilter::default();
    let held = store
        .claim_next(&main, &me, &anything, MIN_LEASE_MS, NOW, Some(&key))
        .await
        .unwrap();
    // From here the store's connection gives up at once when the database is locked.
    store.busy_handler_for_tests(|_| false).await.unwrap();
    let holder = Connection::open(&path).unwrap();
    holder.execute_batch("BEGIN IMMEDIATE").unwrap();
    let replay = store
        .claim_next(&main, &me, &anything, MIN_LEASE_MS, NOW + 1, Some(&key))
        .await;
    assert_eq!(replay, Ok(held), "answered without the lock");
    let fresh = store
        .claim_next(&main, &me, &anything, MIN_LEASE_MS, NOW + 1, None)
        .await;
    assert!(matches!(fresh, Err(StoreError::Backend(_))), "{fresh:?}");
    holder.execute_batch("ROLLBACK").unwrap();
}
