//! Schema migrations, tracked with `PRAGMA user_version`.
//!
//! `MIGRATIONS[i]` takes the schema from version `i` to `i + 1`. Each migration is one
//! numbered file in the crate's `migrations/` directory, embedded at compile time.
//!
//! Append a new numbered file and a matching `include_str!` entry; never edit a shipped one.
//! The fingerprint test in `threads/tests.rs` pins the exact bytes of every shipped migration
//! and fails on any edit. Keep comments out of the `.sql` files for the same reason; they go
//! above the `include_str!` entry here.

use rusqlite::{Connection, TransactionBehavior};
use stigmer_core::{BoardId, GENESIS_HASH};
use stigmer_store::StoreError;

use crate::backend;

/// Ordered migration scripts, each applied in its own transaction.
pub(crate) const MIGRATIONS: &[&str] = &[
    // 1: boards, messages, labels and the event log.
    include_str!("../migrations/0001_init.sql"),
    // 2: idempotency keys, unique per board and author.
    include_str!("../migrations/0002_idempotency.sql"),
    // 3: indexes for thread reads and the event feed.
    include_str!("../migrations/0003_indexes.sql"),
    // 4: the kind of principal that wrote each message. Every M0 author is a self-declared
    // local name, so existing rows and new posts are 'local'. See docs/design.md section 12,
    // call 8: M1 maps local principals to real principals with an explicit migration command.
    // Kept out of the wire format and the core types.
    include_str!("../migrations/0004_author_kind.sql"),
    // 5: board lifecycle. Boards that predate it (only `main`) keep created_at_ms 0 and no
    // creator; a board made from now on is stamped when it is created.
    include_str!("../migrations/0005_board_lifecycle.sql"),
    // 6: identity (docs/superpowers/specs/2026-11-22-m1-networked-board-design.md, section 6).
    // Every data directory starts, or stays after an upgrade, in local mode. Roles live on
    // principals (board memberships), not on credentials. Secrets are stored only as their
    // 32-byte sha256; a credential with no board is the instance-admin credential.
    include_str!("../migrations/0006_identity.sql"),
    // 7: indexes for the per-board credential and member lookups.
    include_str!("../migrations/0007_identity_indexes.sql"),
    // 8: thread summaries (ADR 0015), one row per thread root, maintained by the post
    // transaction. The backfill gives every existing thread exactly the row the write path would
    // have produced: replies counted from messages, first_seq the root's event, last_seq the
    // thread's latest event, last_at_ms the time of that latest message (by sequence, not the
    // largest time), preview the first 200 characters of the root text. A root without an event
    // leaves a NULL and fails the migration rather than dropping the thread from listings.
    include_str!("../migrations/0008_threads.sql"),
    // 9: the kind (human, agent or bridge) of each message's author on its board, recorded by
    // the post transaction from the author's membership so it survives the member's removal
    // (ADR 0017). NULL for local authors and non-members. The backfill gives 'principal' rows
    // the kind of the member of that name on that board when the member still exists; other
    // rows, and rows whose author is no longer a member, stay NULL.
    include_str!("../migrations/0009_author_principal_kind.sql"),
    // 10: browser sessions (docs/superpowers/specs/2026-11-30-board-viewer-design.md, decision
    // 5). Each is started from a credential, which it references; only the 32-byte sha256 of its
    // secret is stored. The indexes serve ending every session of a credential and the janitor's
    // sweep of expired ones. No backfill: an upgraded data directory has no sessions.
    include_str!("../migrations/0010_sessions.sql"),
    // 11: tasks (ADR 0023). A task is a thread root (its id is the brief's message id) plus this
    // record; its labels are the brief's. `created_seq` is the sequence of the brief's event: it
    // orders listings and "oldest ready first" without wall-clock time. `task_deps` keeps each
    // task's dependencies in order, indexed by the task depended on so finishing a task finds
    // its dependents. `task_batches` remembers a keyed create (the sha256 fingerprint of the
    // request and the ids it made, space-separated in one text column: portable, and only ever
    // read whole) so a retry replays it. No backfill. Postgres (T3) uses BIGINT for the ms columns.
    include_str!("../migrations/0011_tasks.sql"),
    // 12: the idempotency key of a task's current claim (audit item 9, ADR 0023), so a worker
    // whose claim answer was lost can ask again and get the same claim back. NULL when the claim
    // had no key; any later claim of the task overwrites or clears it. Store-internal: never in
    // the task's JSON. No index: the replay looks up the board's claimed tasks through
    // `tasks_state` (board_id, state, ...), at most the board's open tasks. No backfill.
    include_str!("../migrations/0012_claim_key.sql"),
];

/// Brings the database up to the latest schema and makes sure board `main` exists.
pub(crate) fn migrate(conn: &mut Connection) -> Result<(), StoreError> {
    loop {
        // Read the version inside the write transaction so two processes cannot both apply a step.
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(backend)?;
        let version: i64 = tx
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(backend)?;
        let applied = usize::try_from(version)
            .map_err(|_| StoreError::Backend(format!("invalid schema version {version}")))?;
        if applied > MIGRATIONS.len() {
            return Err(StoreError::Backend(format!(
                "database schema version {applied} is newer than this build supports ({})",
                MIGRATIONS.len()
            )));
        }
        let Some(sql) = MIGRATIONS.get(applied) else {
            break;
        };
        tx.execute_batch(sql).map_err(backend)?;
        tx.pragma_update(None, "user_version", version + 1)
            .map_err(backend)?;
        tx.commit().map_err(backend)?;
    }
    conn.execute(
        "INSERT OR IGNORE INTO boards (id, head_seq, head_hash, created_at_ms)
         VALUES (?1, 0, ?2, ?3)",
        (
            BoardId::main().as_str(),
            GENESIS_HASH,
            stigmer_core::now_ms(),
        ),
    )
    .map_err(backend)?;
    Ok(())
}

#[cfg(test)]
mod tests;
