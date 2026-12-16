//! The janitors: background sweeps that run on a timer until shutdown.
//!
//! The session sweep deletes expired and revoked browser sessions about once an hour, so the
//! sessions table does not grow without bound (ADR 0018). Deleting is housekeeping only: an
//! expired or revoked session is refused on every request whether or not its row is still there.
//!
//! The task sweep expires overdue task leases every `--task-sweep-seconds` (ADR 0023), so a
//! task whose worker died goes back to ready (or, the third time, to blocked) even when nobody
//! claims on its board. It runs in both modes and on every server sharing a database: each board
//! is swept under its own lock, so sweeps on several servers at once are safe, and the expiry
//! events it writes wake waiting claims the way any other event does.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use stigmer_api::Clock;
use stigmer_store::{IdentityStore, Mode, StoreError, TaskStore};
use tokio::sync::watch;
use tokio::time::MissedTickBehavior;

/// How often the session janitor sweeps.
pub(crate) const SWEEP_EVERY: Duration = Duration::from_secs(60 * 60);

/// One sweep: deletes every session that expired or was revoked before `now_ms` and returns how
/// many were deleted.
pub(crate) async fn sweep<S: IdentityStore>(store: &S, now_ms: i64) -> Result<u64, StoreError> {
    store.delete_expired_sessions(now_ms).await
}

/// One task sweep: expires every overdue lease on every live board as of `now_ms`.
pub(crate) async fn sweep_tasks<S: TaskStore>(store: &S, now_ms: i64) -> Result<(), StoreError> {
    store.expire_overdue(now_ms).await.map(drop)
}

/// Starts the sweeps `mode` needs, each ending with `shutdown`: the task sweep every
/// `task_every` in both modes, and the session sweep in network mode (local mode has no
/// sessions).
pub(crate) fn spawn<S: IdentityStore + TaskStore>(
    mode: Mode,
    store: &Arc<S>,
    clock: &Clock,
    task_every: Duration,
    shutdown: &watch::Receiver<bool>,
) {
    tokio::spawn(run_tasks(
        Arc::clone(store),
        Arc::clone(clock),
        task_every,
        shutdown.clone(),
    ));
    if mode == Mode::Network {
        tokio::spawn(run(Arc::clone(store), Arc::clone(clock), shutdown.clone()));
    }
}

/// Deletes sessions at once and then every `SWEEP_EVERY` until `shutdown` turns true.
pub(crate) async fn run<S: IdentityStore>(
    store: Arc<S>,
    clock: Clock,
    shutdown: watch::Receiver<bool>,
) {
    let failed = "stigmerd: warning: deleting expired sessions failed; retrying in an hour";
    every(SWEEP_EVERY, shutdown, failed, || {
        let (store, clock) = (Arc::clone(&store), Arc::clone(&clock));
        async move { sweep(&*store, clock()).await.map(drop) }
    })
    .await;
}

/// Expires overdue task leases at once and then every `period` until `shutdown` turns true.
pub(crate) async fn run_tasks<S: TaskStore>(
    store: Arc<S>,
    clock: Clock,
    period: Duration,
    shutdown: watch::Receiver<bool>,
) {
    let failed =
        "stigmerd: warning: expiring overdue task leases failed; retrying at the next sweep";
    every(period, shutdown, failed, || {
        let (store, clock) = (Arc::clone(&store), Arc::clone(&clock));
        async move { sweep_tasks(&*store, clock()).await }
    })
    .await;
}

/// Runs `work` at once and then every `period`, one run at a time (a run that overruns delays
/// the next tick instead of overlapping it), until `shutdown` turns true, which also ends a run
/// in progress. A failed run prints `failed` on stderr (never the error, which could quote
/// stored data) and the next tick tries again.
async fn every<F, Fut>(
    period: Duration,
    mut shutdown: watch::Receiver<bool>,
    failed: &str,
    mut work: F,
) where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<(), StoreError>>,
{
    let mut ticks = tokio::time::interval(period);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = shutdown.wait_for(|stop| *stop) => return,
            _ = ticks.tick() => {}
        }
        tokio::select! {
            _ = shutdown.wait_for(|stop| *stop) => return,
            result = work() => {
                if result.is_err() {
                    eprintln!("{failed}");
                }
            }
        }
    }
}

#[cfg(test)]
mod loop_tests;

#[cfg(test)]
mod task_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use stigmer_core::{generate_secret, generate_session_secret, SecretKind};
    use stigmer_store::{
        CredentialScope, NewCredential, SecurityEvent, SecurityEventKind, Session,
    };
    use stigmer_store_sqlite::SqliteStore;

    const NOW: i64 = 1_800_000_000_000;

    fn row(kind: SecurityEventKind, at_ms: i64) -> SecurityEvent {
        SecurityEvent {
            at_ms,
            kind,
            board: None,
            principal: None,
            detail: String::new(),
        }
    }

    /// A store with one instance credential and sessions expiring at each of `expiries`.
    async fn store_with_sessions(expiries: &[i64]) -> (SqliteStore, Vec<stigmer_core::SessionId>) {
        let store = SqliteStore::open_memory().await.unwrap();
        let token = generate_secret(SecretKind::Token).unwrap();
        let credential = NewCredential {
            id: token.id.clone(),
            secret_hash: token.hash,
            scope: CredentialScope::Instance,
            principal: stigmer_core::Principal::new("root").unwrap(),
            expires_at_ms: NOW * 2,
        };
        store
            .enable_network(
                credential,
                None,
                stigmer_store::EnableAudits {
                    mode: row(SecurityEventKind::ModeEnabled, NOW),
                    token: row(SecurityEventKind::InstanceTokenIssued, NOW),
                },
            )
            .await
            .unwrap();
        let mut ids = Vec::new();
        for &expires_at_ms in expiries {
            let secret = generate_session_secret().unwrap();
            let session = Session {
                id: secret.id.clone(),
                secret_hash: secret.hash,
                credential_id: token.id.clone(),
                created_at_ms: NOW,
                expires_at_ms,
                last_seen_ms: NOW,
                revoked_at_ms: None,
            };
            store
                .create_session(session, row(SecurityEventKind::SessionStarted, NOW))
                .await
                .unwrap();
            ids.push(secret.id);
        }
        (store, ids)
    }

    #[tokio::test]
    async fn a_sweep_deletes_expired_sessions_only() {
        let (store, ids) = store_with_sessions(&[NOW + 10, NOW + 20]).await;
        assert_eq!(sweep(&store, NOW + 10).await.unwrap(), 0, "not yet expired");
        assert_eq!(sweep(&store, NOW + 11).await.unwrap(), 1);
        assert!(store.find_session(&ids[0]).await.unwrap().is_none());
        assert!(store.find_session(&ids[1]).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn run_sweeps_at_once_and_stops_on_shutdown() {
        let (store, ids) = store_with_sessions(&[NOW + 10]).await;
        let store = Arc::new(store);
        let (stop, shutdown) = watch::channel(false);
        let task = tokio::spawn(run(Arc::clone(&store), Arc::new(|| NOW + 11), shutdown));
        // The first tick is immediate; wait on the outcome, bounded.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while store.find_session(&ids[0]).await.unwrap().is_some() {
            assert!(tokio::time::Instant::now() < deadline, "never swept");
            tokio::task::yield_now().await;
        }
        stop.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(10), task)
            .await
            .expect("the janitor stops on shutdown")
            .unwrap();
    }
}
