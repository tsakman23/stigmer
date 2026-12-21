//! Claims with an idempotency key (audit item 9, ADR 0023): a worker whose claim answer was
//! lost asks again with the same key and gets the same live claim back, unchanged and with no
//! event; anything else (another actor, a dead lease, an ended claim, no key) claims as before.

use std::sync::Arc;
use std::time::Duration;

use stigmer_core::task::{Task, TaskAction, TaskState, LEASE_GRACE_MS};
use stigmer_core::{BoardId, EventKind, IdempotencyKey};
use stigmer_store::{TaskFilter, TaskStore};

use crate::fixture::Fixture;
use crate::support::{channel, fail, ok, yield_times, YIELDS};
use crate::tasks_support::{
    act_ok, agent, create_one, head_of, kinds_since, reload, spec, DEAD, LEASE, NOW,
};

fn key(raw: &str) -> IdempotencyKey {
    ok(IdempotencyKey::new(raw), "a valid key")
}

/// Tasks in channel `path` only, so each case of a scenario sees its own tasks.
fn only(path: &str) -> TaskFilter {
    TaskFilter {
        channel_prefix: Some(channel(path)),
        ..TaskFilter::default()
    }
}

/// `claim_next` by agent `by` in `path` at `now`, with `k` as the key.
async fn claim_in<S: TaskStore>(
    store: &S,
    by: &str,
    path: &str,
    now: i64,
    k: Option<&IdempotencyKey>,
    scenario: &str,
) -> Option<Task> {
    let (main, by) = (BoardId::main(), agent(by));
    ok(
        store
            .claim_next(&main, &by, &only(path), LEASE, now, k)
            .await,
        format_args!("{scenario}: claim by {} in {path}", by.principal),
    )
}

fn some(task: Option<Task>, what: &str) -> Task {
    task.unwrap_or_else(|| fail(format_args!("{what}: nothing claimed")))
}

/// A keyed claim asked again while its lease lives (up to the end of its grace) returns the same
/// task as stored: same epoch, same lease end, same revision, and no event. The key names the
/// attempt, not the request: a different filter or lease still gets the first task back.
pub(crate) async fn a_keyed_claim_replays_while_its_lease_lives<S: TaskStore>(store: S) {
    const SCENARIO: &str = "a_keyed_claim_replays_while_its_lease_lives";
    let (main, lead) = (BoardId::main(), agent("lead"));
    let first = create_one(&store, &main, &lead, spec("eng", "first"), SCENARIO).await;
    let second = create_one(&store, &main, &lead, spec("eng", "second"), SCENARIO).await;
    let k = key("attempt-1");
    let held = some(
        claim_in(&store, "w", "eng", NOW, Some(&k), SCENARIO).await,
        SCENARIO,
    );
    assert_eq!((&held.id, held.claim_epoch), (&first.id, 1), "{SCENARIO}");
    let head = head_of(&store, &main, SCENARIO).await;
    let end_of_grace = NOW + LEASE + LEASE_GRACE_MS;
    for (why, now) in [
        ("at once", NOW + 1),
        ("at the end of the grace", end_of_grace),
    ] {
        let again = claim_in(&store, "w", "eng", now, Some(&k), SCENARIO).await;
        assert_eq!(
            again.as_ref(),
            Some(&held),
            "{SCENARIO}: {why}: the same claim"
        );
    }
    let other_request = ok(
        store
            .claim_next(
                &main,
                &agent("w"),
                &only("ops"),
                10 * LEASE,
                NOW + 2,
                Some(&k),
            )
            .await,
        SCENARIO,
    );
    assert_eq!(
        other_request.as_ref(),
        Some(&held),
        "{SCENARIO}: another filter and lease, the same key: the first claim"
    );
    assert_eq!(
        reload(&store, &main, &held, SCENARIO).await,
        held,
        "{SCENARIO}: no lease extended, nothing changed"
    );
    assert_eq!(
        kinds_since(&store, &main, head.as_ref(), SCENARIO).await,
        [],
        "{SCENARIO}: no event"
    );
    assert_eq!(
        reload(&store, &main, &second, SCENARIO).await.state,
        TaskState::Ready,
        "{SCENARIO}: the other task is left ready"
    );
}

/// A key is the actor's own: another actor with the same key claims the next task.
pub(crate) async fn a_claim_key_belongs_to_its_actor<S: TaskStore>(store: S) {
    const SCENARIO: &str = "a_claim_key_belongs_to_its_actor";
    let (main, lead) = (BoardId::main(), agent("lead"));
    let first = create_one(&store, &main, &lead, spec("eng", "first"), SCENARIO).await;
    let second = create_one(&store, &main, &lead, spec("eng", "second"), SCENARIO).await;
    let k = key("shared");
    let mine = some(
        claim_in(&store, "w", "eng", NOW, Some(&k), SCENARIO).await,
        SCENARIO,
    );
    let theirs = some(
        claim_in(&store, "x", "eng", NOW, Some(&k), SCENARIO).await,
        SCENARIO,
    );
    assert_eq!(mine.id, first.id, "{SCENARIO}");
    assert_eq!(
        (&theirs.id, theirs.claimed_by.as_ref().map(|p| p.as_str())),
        (&second.id, Some("x")),
        "{SCENARIO}: x claims the next task, never w's"
    );
}

/// A key whose lease is past its grace is not replayed: the claim expires it and claims as
/// usual, here the same task again under a new epoch.
pub(crate) async fn a_dead_lease_is_not_replayed<S: TaskStore>(store: S) {
    const SCENARIO: &str = "a_dead_lease_is_not_replayed";
    let (main, lead) = (BoardId::main(), agent("lead"));
    let task = create_one(&store, &main, &lead, spec("eng", "x"), SCENARIO).await;
    let k = key("late");
    some(
        claim_in(&store, "w", "eng", NOW, Some(&k), SCENARIO).await,
        SCENARIO,
    );
    let head = head_of(&store, &main, SCENARIO).await;
    let again = some(
        claim_in(&store, "w", "eng", NOW + DEAD, Some(&k), SCENARIO).await,
        SCENARIO,
    );
    assert_eq!(
        (&again.id, again.claim_epoch, again.expiries),
        (&task.id, 2, 1),
        "{SCENARIO}: expired, then claimed anew"
    );
    assert_eq!(
        kinds_since(&store, &main, head.as_ref(), SCENARIO).await,
        [EventKind::TaskExpired, EventKind::TaskClaimed],
        "{SCENARIO}"
    );
}

/// A key whose claim ended (completed, released or cancelled) is not replayed: the claim takes
/// the next ready task.
pub(crate) async fn an_ended_claim_is_not_replayed<S: TaskStore>(store: S) {
    const SCENARIO: &str = "an_ended_claim_is_not_replayed";
    let (main, lead, w) = (BoardId::main(), agent("lead"), agent("w"));
    for path in ["done", "released", "cancelled"] {
        let first = create_one(&store, &main, &lead, spec(path, "first"), SCENARIO).await;
        let k = key(path);
        let held = some(
            claim_in(&store, "w", path, NOW, Some(&k), SCENARIO).await,
            SCENARIO,
        );
        assert_eq!(held.id, first.id, "{SCENARIO}: {path}");
        let epoch = held.claim_epoch;
        let (by, end) = match path {
            "done" => (&w, TaskAction::Complete { epoch }),
            "released" => (&w, TaskAction::Release { epoch }),
            _ => (&lead, TaskAction::Cancel),
        };
        act_ok(&store, &main, &held, by, end, NOW, SCENARIO).await;
        let next = create_one(&store, &main, &lead, spec(path, "next"), SCENARIO).await;
        let again = claim_in(&store, "w", path, NOW + 1, Some(&k), SCENARIO).await;
        // A released task is ready again and the oldest: it is claimed anew, under epoch 2.
        let expected = if path == "released" {
            (first.id.clone(), 2)
        } else {
            (next.id.clone(), 1)
        };
        assert_eq!(
            again.map(|t| (t.id, t.claim_epoch)),
            Some(expected),
            "{SCENARIO}: {path}: a new claim"
        );
    }
}

/// Without a key a claim is never a replay: the same actor asking twice claims two tasks.
pub(crate) async fn without_a_key_a_second_claim_takes_another_task<S: TaskStore>(store: S) {
    const SCENARIO: &str = "without_a_key_a_second_claim_takes_another_task";
    let (main, lead) = (BoardId::main(), agent("lead"));
    let first = create_one(&store, &main, &lead, spec("eng", "first"), SCENARIO).await;
    let second = create_one(&store, &main, &lead, spec("eng", "second"), SCENARIO).await;
    let a = claim_in(&store, "w", "eng", NOW, None, SCENARIO).await;
    let b = claim_in(&store, "w", "eng", NOW, None, SCENARIO).await;
    assert_eq!(
        (a.map(|t| t.id), b.map(|t| t.id)),
        (Some(first.id), Some(second.id)),
        "{SCENARIO}"
    );
}

/// A key lives as long as its claim: any later claim of the task (keyless, or by id) drops it,
/// so the old key no longer replays even though the same actor holds the task again.
pub(crate) async fn a_new_claim_of_the_task_drops_its_key<S: TaskStore>(store: S) {
    const SCENARIO: &str = "a_new_claim_of_the_task_drops_its_key";
    let (main, lead, w) = (BoardId::main(), agent("lead"), agent("w"));
    for (path, by_id) in [("keyless", false), ("by-id", true)] {
        let task = create_one(&store, &main, &lead, spec(path, "x"), SCENARIO).await;
        let k = key(path);
        let held = some(
            claim_in(&store, "w", path, NOW, Some(&k), SCENARIO).await,
            SCENARIO,
        );
        let release = TaskAction::Release {
            epoch: held.claim_epoch,
        };
        act_ok(&store, &main, &held, &w, release, NOW, SCENARIO).await;
        let again = if by_id {
            let claim = TaskAction::Claim { lease_ms: LEASE };
            act_ok(&store, &main, &task, &w, claim, NOW, SCENARIO).await
        } else {
            some(
                claim_in(&store, "w", path, NOW, None, SCENARIO).await,
                SCENARIO,
            )
        };
        assert_eq!(
            (&again.id, again.claim_epoch),
            (&task.id, 2),
            "{SCENARIO}: {path}"
        );
        let next = create_one(&store, &main, &lead, spec(path, "next"), SCENARIO).await;
        let replay = claim_in(&store, "w", path, NOW + 1, Some(&k), SCENARIO).await;
        assert_eq!(
            replay.map(|t| t.id),
            Some(next.id),
            "{SCENARIO}: {path}: the old key claims the next task"
        );
    }
}

/// A replay records no event, so it wakes no waiter.
pub(crate) async fn a_replay_wakes_no_waiter<S: TaskStore>(store: S) {
    const SCENARIO: &str = "a_replay_wakes_no_waiter";
    let store = Arc::new(store);
    let (main, lead) = (BoardId::main(), agent("lead"));
    create_one(&*store, &main, &lead, spec("eng", "x"), SCENARIO).await;
    let k = key("quiet");
    some(
        claim_in(&*store, "w", "eng", NOW, Some(&k), SCENARIO).await,
        SCENARIO,
    );
    let head = head_of(&*store, &main, SCENARIO).await;
    let mut waiters = Vec::new();
    for yields in 0..=YIELDS {
        let waiter = {
            let (store, main, head) = (Arc::clone(&store), main.clone(), head.clone());
            tokio::spawn(async move {
                store
                    .wait_past(&main, head.as_ref(), Duration::from_millis(300))
                    .await
            })
        };
        yield_times(yields).await;
        let again = claim_in(&*store, "w", "eng", NOW + 1, Some(&k), SCENARIO).await;
        assert!(again.is_some(), "{SCENARIO}: replayed");
        waiters.push((yields, waiter));
    }
    for (yields, waiter) in waiters {
        let woke = ok(waiter.await, format_args!("{SCENARIO}: waiter task"));
        assert_eq!(woke, Ok(false), "{SCENARIO}: no wake ({yields} yields)");
    }
}

/// Two claims with one key race across two handles, at every interleaving up to `YIELDS`:
/// exactly one claim is made (one `task.claimed`, epoch 1), both callers get that same task,
/// and the other ready task is left alone.
pub(crate) async fn two_claims_with_one_key_claim_once<X: Fixture>(fixture: &X)
where
    X::Store: TaskStore,
{
    const SCENARIO: &str = "two_claims_with_one_key_claim_once";
    let a = Arc::new(fixture.fresh().await);
    let b = Arc::new(fixture.second_handle(&a).await);
    let (main, lead) = (BoardId::main(), agent("lead"));
    for yields in 0..=YIELDS {
        let path = format!("race{yields}");
        create_one(&*a, &main, &lead, spec(&path, "first"), SCENARIO).await;
        let spare = create_one(&*a, &main, &lead, spec(&path, "spare"), SCENARIO).await;
        let head = head_of(&*a, &main, SCENARIO).await;
        let k = key(&format!("race-{yields}"));
        let racer = {
            let (b, path, k) = (Arc::clone(&b), path.clone(), k.clone());
            tokio::spawn(async move {
                let (main, w) = (BoardId::main(), agent("w"));
                b.claim_next(&main, &w, &only(&path), LEASE, NOW, Some(&k))
                    .await
            })
        };
        yield_times(yields).await;
        let mine = claim_in(&*a, "w", &path, NOW, Some(&k), SCENARIO).await;
        let theirs = ok(
            ok(racer.await, format_args!("{SCENARIO}: racer task")),
            format_args!("{SCENARIO}: racer claim ({yields} yields)"),
        );
        let mine = some(mine, SCENARIO);
        assert_eq!(
            theirs.as_ref(),
            Some(&mine),
            "{SCENARIO}: the same task ({yields} yields)"
        );
        assert_eq!(
            mine.claim_epoch, 1,
            "{SCENARIO}: one epoch bump ({yields} yields)"
        );
        assert_eq!(
            kinds_since(&*a, &main, head.as_ref(), SCENARIO).await,
            [EventKind::TaskClaimed],
            "{SCENARIO}: one claim ({yields} yields)"
        );
        assert_eq!(
            reload(&*a, &main, &spare, SCENARIO).await.state,
            TaskState::Ready,
            "{SCENARIO}: the spare task is left ({yields} yields)"
        );
    }
}
