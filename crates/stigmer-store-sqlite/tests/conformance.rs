//! Runs the shared conformance suites against SQLite, on file-backed stores.

use std::future::Future;
use std::sync::{Mutex, PoisonError};

use stigmer_core::BoardId;
use stigmer_store::{ChainReport, StoreError};
use stigmer_store_conformance::Fixture;
use stigmer_store_sqlite::SqliteStore;
use tempfile::TempDir;

/// Makes each store in its own temporary directory, and owns those directories for its whole
/// life, so no store outlives its file.
#[derive(Default)]
struct SqliteFixture {
    dirs: Mutex<Vec<TempDir>>,
}

impl Fixture for SqliteFixture {
    type Store = SqliteStore;

    /// SQLite is single-process: a second handle is another connection in the same process,
    /// sharing the first handle's in-process notifier.
    const CROSS_PROCESS_WAKE: bool = false;

    async fn fresh(&self) -> SqliteStore {
        let dir = tempfile::tempdir().expect("temporary directory");
        let path = dir.path().join("board.db");
        self.dirs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(dir);
        SqliteStore::open(&path).await.expect("file store opens")
    }

    async fn second_handle(&self, store: &SqliteStore) -> SqliteStore {
        store
            .second_handle_for_tests()
            .await
            .expect("second handle opens")
    }

    fn waiters(&self, store: &SqliteStore, board: &BoardId) -> usize {
        store.waiters_for_tests(board)
    }

    async fn verify_chain_in_batches<F, Fut>(
        &self,
        store: &SqliteStore,
        board: &BoardId,
        batch: u64,
        between: F,
    ) -> Result<ChainReport, StoreError>
    where
        F: FnMut(u64) -> Fut,
        Fut: Future<Output = ()>,
    {
        store
            .verify_chain_in_batches_for_tests(board, batch, between)
            .await
    }

    async fn corrupt_event(&self, board: &BoardId, seq: u64) {
        self.tamper(
            "UPDATE events SET hash = printf('%064d', 0) WHERE board_id = ?1 AND seq = ?2",
            (board.as_str(), i64::try_from(seq).expect("seq fits")),
        );
    }

    async fn delete_event(&self, board: &BoardId, seq: u64) {
        self.tamper(
            "DELETE FROM events WHERE board_id = ?1 AND seq = ?2",
            (board.as_str(), i64::try_from(seq).expect("seq fits")),
        );
    }

    async fn copy_event(&self, board: &BoardId, from: u64, to: i64) {
        self.tamper(
            "INSERT INTO events
                 (board_id, seq, kind, actor, message_id, thread_id, channel, at_ms, hash)
             SELECT board_id, ?3, kind, actor, message_id, thread_id, channel, at_ms, hash
               FROM events WHERE board_id = ?1 AND seq = ?2",
            (board.as_str(), i64::try_from(from).expect("seq fits"), to),
        );
    }
}

impl SqliteFixture {
    /// Runs `sql` on the database file of the store `fresh` made last, through a connection of
    /// its own (the store has no way to edit its log), and checks it changed exactly one row.
    fn tamper(&self, sql: &str, params: impl rusqlite::Params) {
        let dirs = self.dirs.lock().unwrap_or_else(PoisonError::into_inner);
        let dir = dirs.last().expect("a store was made");
        let changed = rusqlite::Connection::open(dir.path().join("board.db"))
            .expect("database opens")
            .execute(sql, params)
            .expect("tampering runs");
        assert_eq!(changed, 1, "tampering changes one event");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sqlite_store_passes_conformance_suite() {
    stigmer_store_conformance::run_all(&SqliteFixture::default()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sqlite_store_passes_task_suite() {
    stigmer_store_conformance::run_task_suite(&SqliteFixture::default()).await;
}
