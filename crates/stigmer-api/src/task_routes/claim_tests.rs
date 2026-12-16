//! The claim wait's order (ADR 0005): the head is read before each attempt, so a task that
//! becomes claimable during an attempt is claimed, not slept past; the deadline is fixed once;
//! a caller no longer allowed after a wake claims nothing.

use std::future::{pending, Future};
use std::sync::Mutex;
use std::time::Duration;

use stigmer_core::task::{Task, TaskState};
use stigmer_core::{ChannelPath, Cursor, MessageId, Principal, PrincipalKind};
use stigmer_store::StoreError;
use tokio::sync::watch;
use tokio::time::Instant;

use super::claim::{claim_waiting, Claimed, Queue};

fn ready_task() -> Task {
    Task {
        id: MessageId::new("msg_0123456789abcdef01234567").unwrap(),
        channel: ChannelPath::new("eng").unwrap(),
        state: TaskState::Claimed,
        block_reason: None,
        creator: Principal::new("lead").unwrap(),
        creator_kind: PrincipalKind::Agent,
        assignee: None,
        claimed_by: Some(Principal::new("worker").unwrap()),
        claim_epoch: 1,
        lease_expires_at_ms: Some(1),
        expiries: 0,
        depends_on: vec![],
        labels: vec![],
        revision: 2,
        created_at_ms: 0,
        updated_at_ms: 0,
    }
}

/// A queue whose events are numbers. `land_on_attempt`: during that attempt (1-based), after
/// it found nothing, a task lands: the head moves and the next attempt claims it. `wake_every`:
/// the head moves by an unrelated event this often, else a wait sleeps until its timeout.
struct FakeQueue {
    state: Mutex<(u64, bool, u32)>, // (head, claimable, attempts)
    land_on_attempt: Option<u32>,
    wake_every: Option<Duration>,
}

impl FakeQueue {
    fn new(land_on_attempt: Option<u32>, wake_every: Option<Duration>) -> Self {
        Self {
            state: Mutex::new((0, false, 0)),
            land_on_attempt,
            wake_every,
        }
    }

    fn attempts(&self) -> u32 {
        self.state.lock().unwrap().2
    }
}

impl Queue for FakeQueue {
    fn head(&self) -> impl Future<Output = Result<Option<Cursor>, StoreError>> + Send {
        let head = self.state.lock().unwrap().0;
        async move { Ok((head > 0).then(|| Cursor::from_seq(head))) }
    }

    fn try_claim(&self) -> impl Future<Output = Result<Option<Task>, StoreError>> + Send {
        let mut state = self.state.lock().unwrap();
        state.2 += 1;
        let found = state.1.then(ready_task);
        if found.is_none() && Some(state.2) == self.land_on_attempt {
            state.0 += 1;
            state.1 = true;
        }
        async move { Ok(found) }
    }

    fn wait_past(
        &self,
        after: Option<&Cursor>,
        timeout: Duration,
    ) -> impl Future<Output = Result<bool, StoreError>> + Send {
        let after = after.map_or(0, |c| c.seq().unwrap());
        let moved = self.state.lock().unwrap().0 > after;
        let wake_every = self.wake_every;
        async move {
            if moved {
                return Ok(true);
            }
            match wake_every {
                Some(every) if every < timeout => {
                    tokio::time::sleep(every).await;
                    Ok(true)
                }
                // Never moves by itself: only the deadline ends it.
                _ => {
                    tokio::time::sleep(timeout).await;
                    Ok(false)
                }
            }
        }
    }
}

fn no_shutdown() -> watch::Receiver<bool> {
    let (tx, rx) = watch::channel(false);
    std::mem::forget(tx);
    rx
}

async fn allowed() -> Result<bool, StoreError> {
    Ok(true)
}

#[tokio::test(start_paused = true)]
async fn a_task_landing_during_an_attempt_is_claimed_at_once() {
    let queue = FakeQueue::new(Some(1), None);
    let started = Instant::now();
    let claimed = claim_waiting(&queue, no_shutdown(), Duration::from_secs(300), allowed)
        .await
        .unwrap();
    assert!(matches!(claimed, Claimed::Done(Some(_))), "{claimed:?}");
    assert_eq!(queue.attempts(), 2);
    // Read after the attempt, the head would already include the landing and the wait would
    // sleep to its deadline before the next attempt.
    assert_eq!(
        started.elapsed(),
        Duration::ZERO,
        "the wait slept past the task"
    );
}

#[tokio::test(start_paused = true)]
async fn the_deadline_is_fixed_once_and_ends_with_no_task() {
    let queue = FakeQueue::new(None, Some(Duration::from_secs(7)));
    let started = Instant::now();
    let claimed = claim_waiting(&queue, no_shutdown(), Duration::from_secs(30), allowed)
        .await
        .unwrap();
    assert!(matches!(claimed, Claimed::Done(None)), "{claimed:?}");
    assert_eq!(started.elapsed(), Duration::from_secs(30));
    // At 0, 7, 14, 21 and 28 s, then once more at the deadline.
    assert_eq!(queue.attempts(), 6);
}

#[tokio::test(start_paused = true)]
async fn no_wait_tries_once() {
    let queue = FakeQueue::new(None, None);
    let claimed = claim_waiting(&queue, no_shutdown(), Duration::ZERO, allowed)
        .await
        .unwrap();
    assert!(matches!(claimed, Claimed::Done(None)));
    assert_eq!(queue.attempts(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_caller_no_longer_allowed_after_a_wake_claims_nothing() {
    let queue = FakeQueue::new(None, Some(Duration::from_secs(1)));
    let claimed = claim_waiting(&queue, no_shutdown(), Duration::from_secs(30), || async {
        Ok(false)
    })
    .await
    .unwrap();
    assert!(matches!(claimed, Claimed::NoLongerAllowed), "{claimed:?}");
    assert_eq!(queue.attempts(), 1);
}

#[tokio::test(start_paused = true)]
async fn shutdown_ends_the_wait() {
    let queue = FakeQueue::new(None, None);
    let (tx, rx) = watch::channel(false);
    let wait = claim_waiting(&queue, rx, Duration::from_secs(300), allowed);
    let flip = async {
        tokio::task::yield_now().await;
        tx.send(true).unwrap();
        pending::<()>().await;
    };
    let claimed = tokio::select! {
        claimed = wait => claimed.unwrap(),
        () = flip => unreachable!(),
    };
    assert!(matches!(claimed, Claimed::Done(None)));
    // Answered at once: no claim after the shutdown wake.
    assert_eq!(queue.attempts(), 1);
}
