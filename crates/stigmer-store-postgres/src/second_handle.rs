//! Test support for the conformance suites and the wake-up tests: a second handle on a store's
//! database, and a view of the handle's notifier, listener and pool.

use std::future::Future;

use stigmer_core::BoardId;
use stigmer_store::{ChainReport, StoreError};

use crate::error::{backend, db};
use crate::{listener, pool, PgStore};

impl PgStore {
    /// Test support, not API: a new pool on the SAME database (and schema) as this store, with
    /// a (lazily started) listener, safety poll and notifier of its own, as a second server
    /// process would have.
    /// Opens one connection to check it, as [`PgStore::connect`] does.
    #[doc(hidden)]
    pub async fn second_handle_for_tests(&self) -> Result<PgStore, StoreError> {
        let mine = self.wakeups.setup();
        let pool = pool::build(&mine.config, &self.options)?;
        drop(pool.get().await.map_err(backend)?);
        let setup = listener::ListenerSetup {
            config: mine.config.clone(),
            tls: mine.tls,
            ca_bundle: mine.ca_bundle.clone(),
            target: mine.target.clone(),
            pool: pool.clone(),
            poll_interval: mine.poll_interval,
            on_poll_error: mine.on_poll_error.clone(),
        };
        Ok(PgStore::with_setup(pool, self.options.clone(), setup))
    }

    /// Test support, not API: the number of `wait_past` callers currently subscribed to
    /// `board`'s entry in this handle's notifier.
    #[doc(hidden)]
    pub fn waiters_for_tests(&self, board: &BoardId) -> usize {
        self.wakeups.notifier().receiver_count(board)
    }

    /// Test support, not API: the number of `wait_past` callers on `board` through this handle
    /// that have read the head and are sleeping, so only a wake-up can end them before their
    /// timeout. Wait for this, not for [`PgStore::waiters_for_tests`], before a post that must
    /// reach a waiter through the notifier: a subscribed wait may still read the head.
    #[doc(hidden)]
    pub fn sleeping_waiters_for_tests(&self, board: &BoardId) -> usize {
        self.wakeups.notifier().sleeping(board)
    }

    /// Test support, not API: the number of boards with a wake-up entry on this handle.
    #[doc(hidden)]
    pub fn notifier_entries_for_tests(&self) -> usize {
        self.wakeups.notifier().entry_count()
    }

    /// Test support, not API: the number of notifications for this store's schema that this
    /// handle's listener has handled.
    #[doc(hidden)]
    pub fn notifications_handled_for_tests(&self) -> u64 {
        self.wakeups.notifier().handled()
    }

    /// Test support, not API: the backend process id of this handle's listener connection,
    /// `None` while it is reconnecting.
    #[doc(hidden)]
    pub fn listener_pid_for_tests(&self) -> Option<i32> {
        self.wakeups.listener_pid()
    }

    /// Test support, not API: starts this handle's listener now, as its first sleeping wait
    /// would.
    #[doc(hidden)]
    pub async fn start_listener_for_tests(&self) -> Result<(), StoreError> {
        self.wakeups.ensure_started().await
    }

    /// Test support, not API: how many times this handle has started its listener.
    #[doc(hidden)]
    pub fn listener_starts_for_tests(&self) -> u64 {
        self.wakeups.starts()
    }

    /// Test support, not API: the number of pooled connections in use right now.
    #[doc(hidden)]
    pub fn pool_in_use_for_tests(&self) -> usize {
        let status = self.pool.status();
        status.size.saturating_sub(status.available)
    }

    /// Test support, not API: [`stigmer_store::Store::verify_chain`] with `batch` events per
    /// read, awaiting `between(checked)` after each full batch with no pooled connection held.
    #[doc(hidden)]
    pub async fn verify_chain_in_batches_for_tests<F, Fut>(
        &self,
        board: &BoardId,
        batch: u64,
        between: F,
    ) -> Result<ChainReport, StoreError>
    where
        F: FnMut(u64) -> Fut,
        Fut: Future<Output = ()>,
    {
        crate::chain::verify_chain_in_batches(&self.pool, board, batch, between).await
    }

    /// Test support, not API: overwrites the stored hash of `board`'s event `seq`.
    #[doc(hidden)]
    pub async fn corrupt_event_for_tests(
        &self,
        board: &BoardId,
        seq: u64,
    ) -> Result<(), StoreError> {
        self.tamper_for_tests(
            "UPDATE events SET hash = decode(repeat('ff', 32), 'hex')
              WHERE board_id = $1 AND seq = $2",
            board,
            seq,
        )
        .await
    }

    /// Test support, not API: deletes `board`'s event `seq`.
    #[doc(hidden)]
    pub async fn delete_event_for_tests(
        &self,
        board: &BoardId,
        seq: u64,
    ) -> Result<(), StoreError> {
        self.tamper_for_tests(
            "DELETE FROM events WHERE board_id = $1 AND seq = $2",
            board,
            seq,
        )
        .await
    }

    /// Runs `sql` on event `seq` of `board`; an error unless it changed exactly that row.
    async fn tamper_for_tests(
        &self,
        sql: &str,
        board: &BoardId,
        seq: u64,
    ) -> Result<(), StoreError> {
        let seq = i64::try_from(seq).map_err(backend)?;
        match pool::client(&self.pool)
            .await?
            .execute(sql, &[&board.as_str(), &seq])
            .await
            .map_err(db)?
        {
            1 => Ok(()),
            n => Err(StoreError::Backend(format!(
                "tampering changed {n} events, not 1"
            ))),
        }
    }
}
