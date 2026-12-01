//! The session janitor: deletes expired and revoked browser sessions about once an hour, so the
//! sessions table does not grow without bound (ADR 0018). Deleting is housekeeping only: an
//! expired or revoked session is refused on every request whether or not its row is still there.

use std::sync::Arc;
use std::time::Duration;

use stigmer_api::Clock;
use stigmer_store::{IdentityStore, StoreError};
use tokio::sync::watch;
use tokio::time::MissedTickBehavior;

/// How often the janitor sweeps.
pub(crate) const SWEEP_EVERY: Duration = Duration::from_secs(60 * 60);

/// One sweep: deletes every session that expired or was revoked before `now_ms` and returns how
/// many were deleted.
pub(crate) async fn sweep<S: IdentityStore>(store: &S, now_ms: i64) -> Result<u64, StoreError> {
    store.delete_expired_sessions(now_ms).await
}

/// Sweeps at once and then every `SWEEP_EVERY` until `shutdown` turns true. A failed sweep is
/// reported on stderr (the kind of failure only) and retried at the next tick.
pub(crate) async fn run<S: IdentityStore>(
    store: Arc<S>,
    clock: Clock,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut ticks = tokio::time::interval(SWEEP_EVERY);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = shutdown.wait_for(|stop| *stop) => return,
            _ = ticks.tick() => {}
        }
        if sweep(&*store, clock()).await.is_err() {
            eprintln!("stigmerd: warning: deleting expired sessions failed; retrying in an hour");
        }
    }
}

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
