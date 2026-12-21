//! A claim that waits never misses a task (ADR 0005): `claim_next` may look at the queue without
//! the board lock and answer `None` from a stale look, so every way a task becomes claimable
//! must still reach the waiter. The scenario replays the claim loop of `POST /tasks/claim`
//! (read the head, try to claim, wait past the head, try again) and lands the change at every
//! point of it: before the head is read, between the head and the attempt, between the attempt
//! and the wait, and during the wait after every number of yields in `0..=YIELDS`.

use std::sync::Arc;

use stigmer_core::task::{Actor, BlockReason, Task, TaskAction};
use stigmer_core::{BoardId, EventKind};
use stigmer_store::{TaskFilter, TaskStore};

use crate::support::{fail, ok, principal, yield_times, LONG, YIELDS};
use crate::tasks_support::{
    act_ok, after, agent, claim_ok, create_one, head_of, kinds_since, spec, DEAD, LEASE, NOW,
};

/// What makes a task claimable for the waiter.
#[derive(Debug, Clone, Copy)]
enum Change {
    /// A new task is created.
    Created,
    /// Its one dependency is done, so it moves from waiting to ready.
    Ready,
    /// The sweep expires another worker's lease (the waiter's own clock is still in the grace).
    Expired,
    /// Its worker releases it.
    Released,
    /// Its creator answers the input it needed.
    Unblocked,
    /// It was for someone else and is reassigned to the waiter.
    Assigned,
}

const CHANGES: [Change; 6] = [
    Change::Created,
    Change::Ready,
    Change::Expired,
    Change::Released,
    Change::Unblocked,
    Change::Assigned,
];

/// Where in the claim loop the change lands.
#[derive(Debug, Clone, Copy)]
enum When {
    BeforeHead,
    BeforeAttempt,
    BeforeWait,
    DuringWait(usize),
}

fn whens() -> impl Iterator<Item = When> {
    [When::BeforeHead, When::BeforeAttempt, When::BeforeWait]
        .into_iter()
        .chain((0..=YIELDS).map(When::DuringWait))
}

/// Every change, at every point of the claim loop: the waiter ends up with the task, on its
/// first attempt when the change landed before it, else on the attempt after the wait woke.
pub(crate) async fn a_waiting_claim_never_misses_a_task<S: TaskStore>(store: S) {
    const SCENARIO: &str = "a_waiting_claim_never_misses_a_task";
    let store = Arc::new(store);
    let main = BoardId::main();
    let me = agent("me");
    for change in CHANGES {
        for when in whens() {
            let round = format!("{SCENARIO}: {change:?} {when:?}");
            let (mut target, apply) = prepare(&*store, &main, change, &round).await;
            // The waiter's clock: for the sweep, still inside the other worker's grace.
            let my_now = match change {
                Change::Expired => NOW + DEAD - 1,
                _ => NOW,
            };
            if matches!(when, When::BeforeHead) {
                target = target.or(apply.run(&*store, &main, &round).await);
            }
            let head = head_of(&*store, &main, &round).await;
            if matches!(when, When::BeforeAttempt) {
                target = target.or(apply.run(&*store, &main, &round).await);
            }
            let first = ok(
                store
                    .claim_next(&main, &me, &TaskFilter::default(), LEASE, my_now, None)
                    .await,
                format_args!("{round}: first attempt"),
            );
            let claimed = match (first, when) {
                (Some(task), When::BeforeHead | When::BeforeAttempt) => task,
                (None, When::BeforeHead | When::BeforeAttempt) => fail(format_args!(
                    "{round}: missed a task claimable before the attempt"
                )),
                (Some(task), _) => fail(format_args!(
                    "{round}: claimed {} before anything was claimable",
                    task.id
                )),
                (None, _) => {
                    if matches!(when, When::BeforeWait) {
                        target = target.or(apply.run(&*store, &main, &round).await);
                    }
                    let waiter = {
                        let (store, main, head) = (Arc::clone(&store), main.clone(), head.clone());
                        tokio::spawn(
                            async move { store.wait_past(&main, head.as_ref(), LONG).await },
                        )
                    };
                    if let When::DuringWait(yields) = when {
                        yield_times(yields).await;
                        target = target.or(apply.run(&*store, &main, &round).await);
                    }
                    let woke = ok(waiter.await, format_args!("{round}: waiter"));
                    assert_eq!(woke, Ok(true), "{round}: the wait wakes");
                    let again = store
                        .claim_next(&main, &me, &TaskFilter::default(), LEASE, my_now, None)
                        .await;
                    match ok(again, format_args!("{round}: attempt after the wake")) {
                        Some(task) => task,
                        None => fail(format_args!("{round}: missed the task after the wake")),
                    }
                }
            };
            let target = target.unwrap_or_else(|| fail(format_args!("{round}: no task")));
            assert_eq!(claimed.id, target.id, "{round}: the task that changed");
            // Done, so the next round starts with nothing claimable or claimed.
            let done = TaskAction::Complete {
                epoch: claimed.claim_epoch,
            };
            act_ok(&*store, &main, &claimed, &me, done, my_now, &round).await;
        }
    }
}

/// The last step of a change, prepared so that until it runs nothing is claimable for the waiter.
enum Apply {
    Create,
    Act(Box<Task>, Actor, TaskAction),
    Sweep,
}

impl Apply {
    /// Makes the step; returns the task it created, if any.
    async fn run<S: TaskStore>(&self, store: &S, board: &BoardId, round: &str) -> Option<Task> {
        match self {
            Apply::Create => {
                let new = spec("eng", "new");
                Some(create_one(store, board, &agent("lead"), new, round).await)
            }
            Apply::Act(task, by, action) => {
                act_ok(store, board, task, by, action.clone(), NOW, round).await;
                None
            }
            Apply::Sweep => {
                let swept = ok(store.expire_overdue(NOW + DEAD).await, round);
                assert_eq!(swept.len(), 1, "{round}: the sweep expires the one lease");
                None
            }
        }
    }
}

/// Sets up `change` up to its last step: the task the waiter must get (none yet for `Created`)
/// and that step.
async fn prepare<S: TaskStore>(
    store: &S,
    board: &BoardId,
    change: Change,
    round: &str,
) -> (Option<Task>, Apply) {
    let lead = agent("lead");
    let other = agent("other");
    match change {
        Change::Created => (None, Apply::Create),
        Change::Ready => {
            create_one(store, board, &lead, spec("eng", "dep"), round).await;
            let dep = claim_ok(store, board, &other, NOW, round).await;
            let target = create_one(store, board, &lead, after("then", &[&dep]), round).await;
            let done = TaskAction::Complete {
                epoch: dep.claim_epoch,
            };
            (Some(target), Apply::Act(Box::new(dep), other, done))
        }
        Change::Expired => {
            create_one(store, board, &lead, spec("eng", "x"), round).await;
            let held = claim_ok(store, board, &other, NOW, round).await;
            (Some(held), Apply::Sweep)
        }
        Change::Released => {
            create_one(store, board, &lead, spec("eng", "x"), round).await;
            let held = claim_ok(store, board, &other, NOW, round).await;
            let release = TaskAction::Release {
                epoch: held.claim_epoch,
            };
            (
                Some(held.clone()),
                Apply::Act(Box::new(held), other, release),
            )
        }
        Change::Unblocked => {
            create_one(store, board, &lead, spec("eng", "x"), round).await;
            let held = claim_ok(store, board, &other, NOW, round).await;
            let block = TaskAction::Block {
                epoch: held.claim_epoch,
                reason: BlockReason::NeedsInput,
            };
            let blocked = act_ok(store, board, &held, &other, block, NOW, round).await;
            let unblock = TaskAction::Unblock {
                dependencies: vec![],
            };
            (
                Some(blocked.clone()),
                Apply::Act(Box::new(blocked), lead, unblock),
            )
        }
        Change::Assigned => {
            let mut for_bob = spec("eng", "for bob");
            for_bob.assignee = Some(principal("bob"));
            let task = create_one(store, board, &lead, for_bob, round).await;
            let assign = TaskAction::Assign {
                to: Some(principal("me")),
            };
            (Some(task.clone()), Apply::Act(Box::new(task), lead, assign))
        }
    }
}

/// A lease is dead only once it is more than the grace past its end: a claim at exactly the end
/// of the grace finds nothing and records nothing; one millisecond later it expires the lease and
/// takes the task.
pub(crate) async fn a_lease_is_dead_only_past_its_grace<S: TaskStore>(store: S) {
    const SCENARIO: &str = "a_lease_is_dead_only_past_its_grace";
    let main = BoardId::main();
    create_one(&store, &main, &agent("lead"), spec("eng", "x"), SCENARIO).await;
    let held = claim_ok(&store, &main, &agent("w"), NOW, SCENARIO).await;
    let head = head_of(&store, &main, SCENARIO).await;
    let anything = TaskFilter::default();
    let at_end = store
        .claim_next(&main, &agent("x"), &anything, LEASE, NOW + DEAD - 1, None)
        .await;
    assert_eq!(at_end, Ok(None), "{SCENARIO}: at the end of the grace");
    assert_eq!(
        kinds_since(&store, &main, head.as_ref(), SCENARIO).await,
        [],
        "{SCENARIO}: nothing recorded"
    );
    let past = claim_ok(&store, &main, &agent("x"), NOW + DEAD, SCENARIO).await;
    assert_eq!(
        (past.id, past.expiries),
        (held.id, 1),
        "{SCENARIO}: past it"
    );
    assert_eq!(
        kinds_since(&store, &main, head.as_ref(), SCENARIO).await,
        [EventKind::TaskExpired, EventKind::TaskClaimed],
        "{SCENARIO}"
    );
}
