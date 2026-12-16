//! The task sweep: what it expires and when, the waiting claims its events wake (through the
//! router, on one server and, with Postgres, on another), and the loop that runs it.
//!
//! Nothing here sleeps to synchronise: the loop tests run on paused time and move it by hand,
//! and the rest wait on a condition with an upper bound.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use stigmer_api::{router, AllowAll, ApiConfig};
use stigmer_core::task::{
    Actor, BlockReason, NewTaskSpec, Task, TaskState, LEASE_GRACE_MS, MIN_LEASE_MS,
};
use stigmer_core::{BoardId, ChannelPath, EventFilter, EventKind, Principal, PrincipalKind, Role};
use stigmer_store::{SecurityEvent, SecurityEventKind, Store, TaskFilter};
use stigmer_store_sqlite::SqliteStore;
use tower::ServiceExt;

use super::*;

const NOW: i64 = 1_800_000_000_000;
/// The lease every claim here takes: the shortest allowed.
const LEASE: i64 = MIN_LEASE_MS;
/// Time after a claim at which its lease is over, grace included.
const DEAD: i64 = LEASE + LEASE_GRACE_MS + 1;
/// An upper bound for anything that must happen, never a pause.
const BOUND: Duration = Duration::from_secs(20);

fn agent(name: &str) -> Actor {
    Actor {
        principal: Principal::new(name).unwrap(),
        kind: PrincipalKind::Agent,
        role: Role::Member,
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

async fn create<S: TaskStore>(store: &S, board: &BoardId, text: &str) -> Task {
    let mut tasks = store
        .create_tasks(board, &agent("lead"), vec![spec(text)], None, NOW)
        .await
        .unwrap();
    tasks.remove(0)
}

/// `w` claims the oldest ready task on `board` at `at`.
async fn claim<S: TaskStore>(store: &S, board: &BoardId, at: i64) -> Task {
    store
        .claim_next(board, &agent("w"), &TaskFilter::default(), LEASE, at)
        .await
        .unwrap()
        .expect("a ready task")
}

/// A new task on `board`, claimed by `w` at `NOW`, whose worker never comes back.
async fn abandoned<S: TaskStore>(store: &S, board: &BoardId) -> Task {
    create(store, board, "work").await;
    claim(store, board, NOW).await
}

async fn reload<S: TaskStore>(store: &S, board: &BoardId, task: &Task) -> Task {
    store.get_task(board, &task.id).await.unwrap()
}

/// Waits, bounded, until the task is in `state`, and returns it.
async fn until_state<S: TaskStore>(
    store: &S,
    board: &BoardId,
    task: &Task,
    state: TaskState,
) -> Task {
    let reached = tokio::time::timeout(BOUND, async {
        loop {
            let now = reload(store, board, task).await;
            if now.state == state {
                break now;
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    reached.unwrap_or_else(|_| panic!("the task never became {state:?}"))
}

/// Waits, bounded, until `reached` holds.
async fn until(what: &str, mut reached: impl FnMut() -> bool) {
    let done = tokio::time::timeout(BOUND, async {
        while !reached() {
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert!(done.is_ok(), "never reached: {what}");
}

/// The kinds and actors of the events on `board` after `head`.
async fn events_since<S: TaskStore>(
    store: &S,
    board: &BoardId,
    head: Option<&stigmer_core::Cursor>,
) -> Vec<(EventKind, String)> {
    store
        .events_after(board, head, &EventFilter::default(), 500)
        .await
        .unwrap()
        .into_iter()
        .map(|e| (e.kind, e.actor.to_string()))
        .collect()
}

/// Starts the task sweep with a clock stuck at `now_ms`: it sweeps at once, then hourly, and
/// stops when the returned sender is dropped.
fn sweeping<S: TaskStore>(store: &Arc<S>, now_ms: i64) -> watch::Sender<bool> {
    let (stop, shutdown) = watch::channel(false);
    tokio::spawn(run_tasks(
        Arc::clone(store),
        Arc::new(move || now_ms),
        SWEEP_EVERY,
        shutdown,
    ));
    stop
}

/// A local-mode router over `store` whose clock is stuck at `now_ms`.
fn app<S: Store + IdentityStore + TaskStore>(
    store: &Arc<S>,
    now_ms: i64,
) -> (Router, watch::Sender<bool>) {
    let (stop, shutdown) = watch::channel(false);
    let mut config = ApiConfig::local();
    config.clock = Arc::new(move || now_ms);
    (router(Arc::clone(store), AllowAll, shutdown, config), stop)
}

/// `POST /tasks/claim` on `main` as `who`, waiting up to 300 s; spawned so the test can go on.
fn claim_waiting(app: &Router, who: &str) -> tokio::task::JoinHandle<(StatusCode, Value)> {
    let req = Request::post("/v1/boards/main/tasks/claim")
        .header("x-stigmer-as", who)
        .header("content-type", "application/json")
        .body(Body::from(json!({"wait_seconds": 300}).to_string()))
        .unwrap();
    let app = app.clone();
    tokio::spawn(async move {
        let resp = app.oneshot(req).await.unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    })
}

/// The claim's answer, which must come within the bound.
async fn answer(claim: tokio::task::JoinHandle<(StatusCode, Value)>) -> Value {
    let (status, body) = tokio::time::timeout(BOUND, claim)
        .await
        .expect("the waiting claim was woken")
        .unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

fn id_of(task: &Task) -> Value {
    serde_json::to_value(&task.id).unwrap()
}

#[tokio::test]
async fn the_sweep_expires_an_abandoned_claim_with_no_claimer_present() {
    let store = Arc::new(SqliteStore::open_memory().await.unwrap());
    let main = BoardId::main();
    let task = abandoned(&*store, &main).await;
    let head = store.head(&main).await.unwrap();
    let _sweep = sweeping(&store, NOW + DEAD);
    let swept = until_state(&*store, &main, &task, TaskState::Ready).await;
    assert_eq!(
        swept.claimed_by,
        Some(Principal::new("w").unwrap()),
        "last holder kept"
    );
    assert_eq!((swept.expiries, swept.lease_expires_at_ms), (1, None));
    assert_eq!(
        events_since(&*store, &main, head.as_ref()).await,
        vec![(EventKind::TaskExpired, "w".to_owned())],
        "one expiry, naming the holder"
    );
}

#[tokio::test]
async fn an_expiry_by_the_sweep_wakes_a_waiting_claim() {
    let store = Arc::new(SqliteStore::open_memory().await.unwrap());
    let main = BoardId::main();
    let task = abandoned(&*store, &main).await;
    // The server's own clock still sees the lease as live, so only the sweep can free the task.
    let (app, _api) = app(&store, NOW + 1);
    let before = store.waiters_for_tests(&main);
    let waiting = claim_waiting(&app, "bob");
    until("the claim waits", || {
        store.waiters_for_tests(&main) > before
    })
    .await;
    let _sweep = sweeping(&store, NOW + DEAD);
    let body = answer(waiting).await;
    assert_eq!(body["task"]["id"], id_of(&task), "{body}");
    assert_eq!(body["task"]["claimed_by"], "bob", "{body}");
}

#[tokio::test]
async fn the_third_expiry_blocks_the_task_and_a_waiting_claim_passes_it_by() {
    let store = Arc::new(SqliteStore::open_memory().await.unwrap());
    let main = BoardId::main();
    let task = abandoned(&*store, &main).await;
    sweep_tasks(&*store, NOW + DEAD).await.unwrap();
    claim(&*store, &main, NOW + DEAD).await;
    sweep_tasks(&*store, NOW + 2 * DEAD).await.unwrap();
    let third = NOW + 2 * DEAD;
    claim(&*store, &main, third).await;
    let (app, _api) = app(&store, third + 1);
    let before = store.waiters_for_tests(&main);
    let waiting = claim_waiting(&app, "bob");
    until("the claim waits", || {
        store.waiters_for_tests(&main) > before
    })
    .await;
    let head = store.head(&main).await.unwrap();
    let _sweep = sweeping(&store, third + DEAD);
    let blocked = until_state(&*store, &main, &task, TaskState::Blocked).await;
    assert_eq!(blocked.block_reason, Some(BlockReason::ExpiredTooOften));
    assert_eq!(blocked.expiries, 3);
    assert_eq!(
        events_since(&*store, &main, head.as_ref()).await,
        vec![(EventKind::TaskBlocked, "w".to_owned())]
    );
    // The claim was not given the blocked task: it is still waiting, and takes the next one.
    let next = create(&*store, &main, "next").await;
    let body = answer(waiting).await;
    assert_eq!(body["task"]["id"], id_of(&next), "{body}");
}

#[tokio::test]
async fn a_lease_is_expired_only_past_the_grace_however_far_ahead_the_clock() {
    let store = SqliteStore::open_memory().await.unwrap();
    let main = BoardId::main();
    let task = abandoned(&store, &main).await;
    let end = NOW + LEASE;
    // A server whose clock runs ahead of the holder's by up to the grace sees the lease at most
    // that far past its end, and must leave it alone.
    for ahead in [0, 1, LEASE_GRACE_MS - 1, LEASE_GRACE_MS] {
        sweep_tasks(&store, end + ahead).await.unwrap();
        let held = reload(&store, &main, &task).await;
        assert_eq!(
            held.state,
            TaskState::Claimed,
            "swept {ahead} ms after the lease ended"
        );
    }
    sweep_tasks(&store, end + LEASE_GRACE_MS + 1).await.unwrap();
    assert_eq!(reload(&store, &main, &task).await.state, TaskState::Ready);
}

fn audit(kind: SecurityEventKind, board: &BoardId) -> SecurityEvent {
    SecurityEvent {
        at_ms: NOW,
        kind,
        board: Some(board.clone()),
        principal: None,
        detail: String::new(),
    }
}

#[tokio::test]
async fn the_sweep_skips_archived_boards() {
    let store = SqliteStore::open_memory().await.unwrap();
    let (main, old) = (BoardId::main(), BoardId::new("old").unwrap());
    store
        .create_board(&old, None, audit(SecurityEventKind::BoardCreated, &old))
        .await
        .unwrap();
    let live = abandoned(&store, &main).await;
    let archived = abandoned(&store, &old).await;
    store
        .archive_board(&old, audit(SecurityEventKind::BoardArchived, &old))
        .await
        .unwrap();
    sweep_tasks(&store, NOW + DEAD).await.unwrap();
    assert_eq!(reload(&store, &main, &live).await.state, TaskState::Ready);
    assert_eq!(
        reload(&store, &old, &archived).await.state,
        TaskState::Claimed
    );
}

#[tokio::test]
async fn one_failing_board_does_not_stop_the_sweep_of_the_others() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("stigmer.db");
    let store = SqliteStore::open(&path).await.unwrap();
    let mut held = Vec::new();
    // Boards are swept in name order: the broken one comes first.
    for name in ["aaa", "zzz"] {
        let board = BoardId::new(name).unwrap();
        store
            .create_board(&board, None, audit(SecurityEventKind::BoardCreated, &board))
            .await
            .unwrap();
        let task = abandoned(&store, &board).await;
        held.push((board, task));
    }
    // A row no valid task could have makes board aaa's sweep fail.
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE tasks SET creator = 'Not A Name' WHERE id = ?1",
            [held[0].1.id.to_string()],
        )
        .unwrap();
    let result = sweep_tasks(&store, NOW + DEAD).await;
    assert!(
        matches!(result, Err(StoreError::Backend(_))),
        "the failure is reported"
    );
    let (zzz, task) = &held[1];
    assert_eq!(
        reload(&store, zzz, task).await.state,
        TaskState::Ready,
        "the other board swept"
    );
}

#[tokio::test]
async fn the_task_sweep_runs_in_both_modes() {
    for mode in [Mode::Local, Mode::Network] {
        let store = Arc::new(SqliteStore::open_memory().await.unwrap());
        let main = BoardId::main();
        let task = abandoned(&*store, &main).await;
        let (_stop, shutdown) = watch::channel(false);
        let clock: Clock = Arc::new(|| NOW + DEAD);
        spawn(mode, &store, &clock, SWEEP_EVERY, &shutdown);
        until_state(&*store, &main, &task, TaskState::Ready).await;
    }
}

/// Lets every ready task on this (current-thread, paused-time) runtime run until it waits.
async fn settle() {
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test(start_paused = true)]
async fn the_loop_runs_at_once_then_every_period_and_goes_on_after_a_failure() {
    let calls = Arc::new(AtomicUsize::new(0));
    let (stop, shutdown) = watch::channel(false);
    let counted = Arc::clone(&calls);
    let task = tokio::spawn(every(
        Duration::from_secs(7),
        shutdown,
        "planted failure",
        move || {
            let n = counted.fetch_add(1, Ordering::SeqCst);
            async move {
                if n == 0 {
                    Err(StoreError::Backend("planted".into()))
                } else {
                    Ok(())
                }
            }
        },
    ));
    let count = || calls.load(Ordering::SeqCst);
    settle().await;
    assert_eq!(count(), 1, "at once");
    tokio::time::advance(Duration::from_millis(6_999)).await;
    settle().await;
    assert_eq!(count(), 1, "not before the period");
    tokio::time::advance(Duration::from_millis(1)).await;
    settle().await;
    assert_eq!(count(), 2, "again after a failure");
    tokio::time::advance(Duration::from_secs(7)).await;
    settle().await;
    assert_eq!(count(), 3);
    stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_millis(1), task)
        .await
        .expect("the loop stops on shutdown")
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn the_loop_never_overlaps_itself_and_shutdown_ends_a_run_in_progress() {
    let (started, running, most) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicUsize::new(0)),
    );
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let (stop, shutdown) = watch::channel(false);
    let work = {
        let (started, running, most, gate) = (
            Arc::clone(&started),
            Arc::clone(&running),
            Arc::clone(&most),
            Arc::clone(&gate),
        );
        move || {
            started.fetch_add(1, Ordering::SeqCst);
            let now = running.fetch_add(1, Ordering::SeqCst) + 1;
            most.fetch_max(now, Ordering::SeqCst);
            let (running, gate) = (Arc::clone(&running), Arc::clone(&gate));
            async move {
                gate.acquire().await.unwrap().forget();
                running.fetch_sub(1, Ordering::SeqCst);
                Ok(())
            }
        }
    };
    let task = tokio::spawn(every(Duration::from_secs(5), shutdown, "unused", work));
    settle().await;
    // The first run hangs across three periods: no second run starts beside it.
    tokio::time::advance(Duration::from_secs(15)).await;
    settle().await;
    assert_eq!(started.load(Ordering::SeqCst), 1);
    gate.add_permits(1);
    settle().await;
    assert_eq!(
        started.load(Ordering::SeqCst),
        2,
        "the missed tick runs once it is free"
    );
    assert_eq!(most.load(Ordering::SeqCst), 1, "never two at once");
    // The second run hangs; shutdown ends it without waiting for it.
    stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_millis(1), task)
        .await
        .expect("shutdown ends a run in progress")
        .unwrap();
}

mod with_postgres {
    use stigmer_store_postgres::testing::{database_url, store_with_poll, TestSchema, HOURLY_POLL};

    use super::*;

    /// Two servers on one database, each polling only hourly, so a wake from one to the other
    /// can only come from the notification the sweep's events send.
    #[tokio::test]
    async fn an_expiry_swept_on_one_server_wakes_a_claim_waiting_on_another() {
        let Some(url) =
            database_url("an_expiry_swept_on_one_server_wakes_a_claim_waiting_on_another").unwrap()
        else {
            return;
        };
        let schema = TestSchema::create(&url).await.unwrap();
        let a = Arc::new(store_with_poll(&schema, HOURLY_POLL).await.unwrap());
        let b = Arc::new(store_with_poll(&schema, HOURLY_POLL).await.unwrap());
        let main = BoardId::main();
        let task = abandoned(&*a, &main).await;
        let (app_b, _api) = app(&b, NOW + 1);
        let before = b.sleeping_waiters_for_tests(&main);
        let waiting = claim_waiting(&app_b, "bob");
        until("the claim sleeps on b", || {
            b.sleeping_waiters_for_tests(&main) > before
        })
        .await;
        let _sweep = sweeping(&a, NOW + DEAD);
        let body = answer(waiting).await;
        assert_eq!(body["task"]["id"], id_of(&task), "{body}");
        assert_eq!(body["task"]["claimed_by"], "bob", "{body}");
    }
}
