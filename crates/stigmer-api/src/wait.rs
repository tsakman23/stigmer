//! The events read: a plain feed read, or a long poll that waits for a matching event.

use std::collections::HashMap;
use std::future::{pending, Future};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use stigmer_core::{BoardId, Cursor, EventFilter, EventsResponse, Principal, TokenId};
use stigmer_store::{Store, StoreError};

use crate::authz::Authenticated;
use crate::error::ApiError;
use tokio::sync::{watch, Semaphore, SemaphorePermit};
use tokio::time::Instant;

/// What an events read came to.
#[derive(Debug)]
pub(crate) enum Read {
    Events(EventsResponse),
    /// The caller stopped being allowed while the read waited (`still_allowed` said no).
    NoLongerAllowed,
}

/// What to read: the board, where to start, which events count and how long to wait.
#[derive(Debug)]
pub(crate) struct WaitRequest<'a> {
    pub(crate) board: &'a BoardId,
    pub(crate) after: Option<Cursor>,
    pub(crate) filter: &'a EventFilter,
    pub(crate) limit: u32,
    /// Zero reads once and returns; anything else is a long poll with this deadline.
    pub(crate) timeout: Duration,
}

/// Reads events after `request.after`. With `request.timeout > 0` and nothing to return, waits until a
/// matching event lands, the deadline passes, or `shutdown` flips to `true`. The deadline is
/// fixed once; wake-ups for events the filter rejects do not extend it.
///
/// After every wake `still_allowed` is asked again before anything is read or returned, so a
/// credential revoked, expired or removed while the request waited gets no events.
///
/// Dropping the returned future cancels the wait, so a client disconnect needs no cleanup.
pub(crate) async fn read_events<S, F, Fut>(
    store: &S,
    mut shutdown: watch::Receiver<bool>,
    request: WaitRequest<'_>,
    mut still_allowed: F,
) -> Result<Read, StoreError>
where
    S: Store,
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<bool, StoreError>>,
{
    let WaitRequest {
        board,
        after,
        filter,
        limit,
        timeout,
    } = request;
    let deadline = Instant::now() + timeout;
    // Where the next scan starts: the request's cursor, then the head read by the last pass that
    // found nothing, so a long wait woken by non-matching events does not rescan them every time.
    let mut scan_from = after.clone();
    loop {
        // Read the head first: everything up to it is examined by the query below, so if the
        // query comes back empty the wait can start from here, and so can the next scan.
        // Waiting from `after` instead would return at once for every non-matching event
        // already in the log.
        //
        // Invariant: a cursor returned without events (`after.or(head)` below) never lets a
        // resume skip a matching event. `after` was the request's own start. `head` is read
        // BEFORE the scan that found nothing, so every event at or below it was scanned and none
        // matched. An event committed after this read has a higher sequence number: it is
        // either seen by the next pass of this loop (`wait_past` returns at once because the
        // head has moved) or returned to the request that resumes from `head`. Reading the head
        // after the scan instead would let an event that lands between the two be skipped. The
        // same holds for the next pass, which scans from this `head` (`scan_from`).
        let head = store.head(board).await?;
        let events = store
            .events_after(board, scan_from.as_ref(), filter, limit)
            .await?;
        if let Some(last) = events.last() {
            let cursor = Some(last.cursor.clone());
            return Ok(Read::Events(EventsResponse {
                events,
                cursor,
                timed_out: false,
            }));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        let give_up = !timeout.is_zero() && (remaining.is_zero() || *shutdown.borrow());
        if timeout.is_zero() || give_up {
            return Ok(Read::Events(EventsResponse {
                events,
                cursor: after.or(head),
                timed_out: give_up,
            }));
        }
        if head.is_some() {
            scan_from.clone_from(&head);
        }
        tokio::select! {
            woke = store.wait_past(board, head.as_ref(), remaining) => { woke?; }
            _ = shutdown_changed(&mut shutdown) => {}
        }
        if !still_allowed().await? {
            return Ok(Read::NoLongerAllowed);
        }
    }
}

/// Who an open wait is counted against: the credential (a bearer token, or the token a browser
/// session was started from), or in local mode, which has no credentials and where every caller
/// shares the loopback trust domain, the name the caller claims (`X-Stigmer-As`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum WaitKey {
    Credential(TokenId),
    Principal(Principal),
}

impl WaitKey {
    fn of(who: &Authenticated) -> Self {
        match &who.credential {
            Some(id) => Self::Credential(id.clone()),
            None => Self::Principal(who.principal.clone()),
        }
    }
}

/// The open-wait slots: `Limits::max_waits` in all, and at most
/// `Limits::max_waits_per_credential` of them per `WaitKey`, so one credential cannot take
/// every slot from the others.
#[derive(Debug)]
pub(crate) struct WaitSlots {
    total: Semaphore,
    per_credential: usize,
    /// Slots held per key; a key is removed when it holds none, so the map stays as small as
    /// the waits in flight.
    held: Mutex<HashMap<WaitKey, usize>>,
}

impl WaitSlots {
    /// A `per_credential` of 0 counts as 1: a cap that refused every wait would be a broken
    /// server, not a limit.
    pub(crate) fn new(max_waits: usize, per_credential: usize) -> Self {
        Self {
            total: Semaphore::new(max_waits),
            per_credential: per_credential.max(1),
            held: Mutex::new(HashMap::new()),
        }
    }

    /// Nothing panics while the lock is held, so a poisoned map is still consistent.
    fn held(&self) -> MutexGuard<'_, HashMap<WaitKey, usize>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One open-wait slot: a global permit and one count against its key, both given back when it
/// is dropped (the response sent, the request cancelled, or a panic unwinding).
#[derive(Debug)]
pub(crate) struct WaitSlot<'a> {
    slots: &'a WaitSlots,
    key: WaitKey,
    _permit: SemaphorePermit<'a>,
}

impl Drop for WaitSlot<'_> {
    fn drop(&mut self) {
        let mut held = self.slots.held();
        let count = held.get_mut(&self.key);
        debug_assert!(count.is_some(), "a held slot's key is counted");
        if let Some(count) = count {
            *count = count.saturating_sub(1);
            if *count == 0 {
                held.remove(&self.key);
            }
        }
    }
}

/// The open-wait slot of a request that may wait (`timeout > 0`), held until its response is
/// sent or the request is dropped; none for a request that does not wait. 429 when every slot
/// is taken, or when `who`'s credential already holds its share. The events read and the task
/// claim share both caps. A refused request holds nothing.
pub(crate) fn acquire_wait_slot<'a>(
    slots: &'a WaitSlots,
    who: &Authenticated,
    timeout: Duration,
) -> Result<Option<WaitSlot<'a>>, ApiError> {
    if timeout.is_zero() {
        return Ok(None);
    }
    let permit = slots
        .total
        .try_acquire()
        .map_err(|_| ApiError::rate_limited(1))?;
    let key = WaitKey::of(who);
    let mut held = slots.held();
    let count = held.get(&key).copied().unwrap_or(0);
    if count >= slots.per_credential {
        return Err(ApiError::too_many_waits());
    }
    held.insert(key.clone(), count + 1);
    drop(held);
    Ok(Some(WaitSlot {
        slots,
        key,
        _permit: permit,
    }))
}

/// Resolves when the shutdown value changes; never resolves if the sender is gone.
pub(crate) async fn shutdown_changed(shutdown: &mut watch::Receiver<bool>) {
    if shutdown.changed().await.is_err() {
        pending::<()>().await;
    }
}

#[cfg(test)]
mod slot_tests;
#[cfg(test)]
mod tests;
