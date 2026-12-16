//! Tasks across two handles on one database, as two servers share it: a task write through one
//! wakes a wait on the other, and a lease taken through one and left to run out (its server
//! gone) is swept and claimed through the other. The claim race across handles is
//! `tasks_claims::many_claimers_one_winner` (sixteen claimers over four handles).

use std::sync::Arc;
use std::time::Instant;

use stigmer_core::task::{TaskAction, TaskError, TaskState};
use stigmer_core::BoardId;
use stigmer_store::{Store, StoreError, TaskChange, TaskStore};

use crate::fixture::Fixture;
use crate::support::{fail, ok, yield_times, LONG, YIELDS};
use crate::tasks_support::{agent, claim_ok, create_one, head_of, reload, spec, DEAD, NOW};

/// A wait on handle `a` wakes for a claim through handle `b` (on Postgres only NOTIFY can wake
/// it: the fixture's safety poll is hourly), whether the claim lands before the waiter
/// subscribes, while it does or after: every number of yields up to `YIELDS`, then once with
/// the waiter known to be blocked.
pub(crate) async fn a_wait_wakes_for_a_claim_on_the_other_handle<X: Fixture>(fixture: &X)
where
    X::Store: TaskStore,
{
    const SCENARIO: &str = "a_wait_wakes_for_a_claim_on_the_other_handle";
    let a = Arc::new(fixture.fresh().await);
    let b = fixture.second_handle(&a).await;
    let main = BoardId::main();
    let lead = agent("lead");
    let ready_head = |text: String| {
        let (b, main, lead) = (&b, &main, &lead);
        async move {
            create_one(b, main, lead, spec("eng", &text), SCENARIO).await;
            head_of(b, main, SCENARIO)
                .await
                .unwrap_or_else(|| fail(format_args!("{SCENARIO}: a head after the create")))
        }
    };
    for yields in 0..=YIELDS {
        let head = ready_head(format!("after {yields} yields")).await;
        let waiter = {
            let a = Arc::clone(&a);
            tokio::spawn(async move { a.wait_past(&BoardId::main(), Some(&head), LONG).await })
        };
        yield_times(yields).await;
        assert!(
            !waiter.is_finished(),
            "{SCENARIO}: nothing claimed yet ({yields} yields)"
        );
        claim_ok(&b, &main, &agent("w"), NOW, SCENARIO).await;
        let result = ok(waiter.await, format_args!("{SCENARIO}: waiter task failed"));
        assert_eq!(
            result,
            Ok(true),
            "{SCENARIO}: a claim through b wakes a ({yields} yields)"
        );
    }

    let head = ready_head("blocked".to_owned()).await;
    let waiter = {
        let a = Arc::clone(&a);
        tokio::spawn(async move { a.wait_past(&BoardId::main(), Some(&head), LONG).await })
    };
    // A condition wait, not a sleep: LONG is only an upper bound.
    let blocked = tokio::time::timeout(LONG, async {
        while fixture.waiters(&a, &main) == 0 {
            if waiter.is_finished() {
                fail(format_args!(
                    "{SCENARIO}: the waiter ended before the claim"
                ));
            }
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert!(blocked.is_ok(), "{SCENARIO}: the waiter on a subscribed");
    let claimed_at = Instant::now();
    claim_ok(&b, &main, &agent("w"), NOW, SCENARIO).await;
    let result = ok(waiter.await, format_args!("{SCENARIO}: waiter task failed"));
    let woke_after = claimed_at.elapsed();
    assert_eq!(
        result,
        Ok(true),
        "{SCENARIO}: a claim through b wakes a blocked waiter"
    );
    assert!(
        woke_after < LONG / 2,
        "{SCENARIO}: woken well before the timeout, after {woke_after:?}"
    );
}

/// A lease taken through `b` whose server then goes away (the handle is dropped) runs out: the
/// sweep through `a` returns the task to ready, a worker on `a` claims it, and the old epoch
/// is refused.
pub(crate) async fn an_expired_lease_from_the_other_handle_is_claimable<X: Fixture>(fixture: &X)
where
    X::Store: TaskStore,
{
    const SCENARIO: &str = "an_expired_lease_from_the_other_handle_is_claimable";
    let a = fixture.fresh().await;
    let b = fixture.second_handle(&a).await;
    let main = BoardId::main();
    let task = create_one(&a, &main, &agent("lead"), spec("eng", "x"), SCENARIO).await;
    let held = claim_ok(&b, &main, &agent("old"), NOW, SCENARIO).await;
    assert_eq!((&held.id, held.claim_epoch), (&task.id, 1), "{SCENARIO}");
    drop(b);
    assert_eq!(
        a.expire_overdue(NOW + DEAD - 1).await,
        Ok(vec![]),
        "{SCENARIO}: in grace"
    );
    assert_eq!(
        a.expire_overdue(NOW + DEAD).await,
        Ok(vec![(main.clone(), task.id.clone())]),
        "{SCENARIO}: the sweep on a ends the lease"
    );
    let ready = reload(&a, &main, &task, SCENARIO).await;
    assert_eq!(
        (ready.state, ready.expiries),
        (TaskState::Ready, 1),
        "{SCENARIO}"
    );
    let taken = claim_ok(&a, &main, &agent("new"), NOW + DEAD, SCENARIO).await;
    assert_eq!((&taken.id, taken.claim_epoch), (&task.id, 2), "{SCENARIO}");
    let stale = TaskChange::plain(TaskAction::Complete { epoch: 1 });
    assert_eq!(
        a.act(&main, &task.id, &agent("old"), stale, NOW + DEAD)
            .await,
        Err(StoreError::Task(TaskError::StaleClaim)),
        "{SCENARIO}: the old epoch"
    );
}
