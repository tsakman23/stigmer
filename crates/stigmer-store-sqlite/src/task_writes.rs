//! Task writes: each runs in one `BEGIN IMMEDIATE` transaction (the board lock), asks the core
//! rules what happens and records the result with its events (ADR 0023).

use rusqlite::Connection;
use stigmer_core::task::{
    check_claimer, dependent_move, expire, transition, Actor, Task, TaskAction, TaskId, Transition,
};
use stigmer_core::{BoardId, EventKind, IdempotencyKey, MessageId, NewMessage, Principal, Target};
use stigmer_store::{ConflictKind, Mode, StoreError, TaskChange, TaskFilter};

use crate::append::{append_event, Head, NewEvent};
use crate::backend;
use crate::boards::writable_head;
use crate::credentials::log_in_tx;
use crate::members::{immediate, mode};
use crate::notify::Notifier;
use crate::posts::append_message;
use crate::task_create::check_assignee;
use crate::task_rows::{self, bind, dep_states};

/// The new board head after a write, when it recorded any event: what waiters must hear.
pub(crate) type Moved = Option<(BoardId, u64)>;

/// Records task changes on one board inside a write transaction.
pub(crate) struct Writer<'a> {
    tx: &'a Connection,
    board: BoardId,
    pub(crate) head: Head,
    start: u64,
    now_ms: i64,
}

impl<'a> Writer<'a> {
    /// Refuses an unknown board (`NotFound`) or an archived one (`BoardArchived`) first.
    pub(crate) fn open(
        tx: &'a Connection,
        board: &BoardId,
        now_ms: i64,
    ) -> Result<Self, StoreError> {
        let (seq, hash) = writable_head(tx, board)?;
        Ok(Self {
            tx,
            board: board.clone(),
            head: Head { seq, hash },
            start: seq,
            now_ms,
        })
    }

    /// Writes the transition's task over `old` and appends its event, if any, by `actor`.
    pub(crate) fn record(
        &mut self,
        old: &Task,
        t: Transition,
        actor: &Principal,
    ) -> Result<Task, StoreError> {
        if t.task != *old {
            task_rows::update(self.tx, old, &t.task)?;
        }
        if let Some(kind) = t.event {
            self.event(kind, actor, &t.task)?;
        }
        Ok(t.task)
    }

    pub(crate) fn event(
        &mut self,
        kind: EventKind,
        actor: &Principal,
        task: &Task,
    ) -> Result<(), StoreError> {
        let new = NewEvent {
            kind,
            actor,
            message_id: &task.id,
            thread_id: &task.id,
            channel: &task.channel,
            at_ms: self.now_ms,
        };
        append_event(self.tx, &self.board, &mut self.head, &new).map(drop)
    }

    /// Expires every overdue claim on the board, oldest task first; an expiry names the holder.
    fn expire_overdue(&mut self) -> Result<Vec<TaskId>, StoreError> {
        let mut expired = Vec::new();
        // The core applies the grace; the query only narrows the candidates.
        for task in task_rows::overdue(self.tx, &self.board, self.now_ms)? {
            if let Some(t) = expire(&task, self.now_ms) {
                self.record(&task, t, &holder(&task))?;
                expired.push(task.id);
            }
        }
        Ok(expired)
    }

    /// Applies `dependent_move` to every waiting dependent of `finished`, oldest first.
    fn move_dependents(&mut self, finished: &Task, actor: &Principal) -> Result<(), StoreError> {
        // Each move changes only its own row, and turns a waiting task into a ready or blocked
        // one, which another dependent's move reads just like waiting (not done, not failed or
        // cancelled): so reading every row and dependency state first decides as reading each
        // just before its move would.
        let dependents = task_rows::waiting_dependents(self.tx, &self.board, &finished.id)?;
        let states = task_rows::dep_states_of(self.tx, &self.board, &dependents)?;
        for (dependent, states) in dependents.iter().zip(states) {
            if let Some(t) = dependent_move(dependent, &states, self.now_ms) {
                self.record(dependent, t, actor)?;
            }
        }
        Ok(())
    }

    pub(crate) fn moved(&self) -> Moved {
        (self.head.seq > self.start).then(|| (self.board.clone(), self.head.seq))
    }
}

/// See `TaskStore::claim_next`.
///
/// It looks before it locks (audit finding 5): a claim that would find nothing to claim and
/// no lease to expire answers `None` from one read transaction, without `BEGIN IMMEDIATE`;
/// so does a keyed claim asked again while its lease lives (it returns that claim). Here that
/// saves little: every call of this store already runs in turn on its one connection (the
/// mutex in `SqliteStore::run`), so an idle claim only skips an empty write transaction and its
/// expiry scan; the real gain is on Postgres, where it no longer queues on the board row. The
/// look can be stale. Stale "something" only costs the locked attempt, which decides as
/// before. Stale "nothing" misses no task (ADR 0005): the claim wait reads the board head
/// BEFORE each attempt, and whatever makes a task claimable after the look committed (created,
/// ready, released, expired by the sweep, unblocked, assigned) records an event above that
/// head, so the wait wakes at once and the next attempt sees it. A lease that runs out with no
/// event is seen by the look itself: both use `now_ms`.
pub(crate) fn claim_next(
    conn: &mut Connection,
    board: &BoardId,
    actor: &Actor,
    filter: &TaskFilter,
    lease_ms: i64,
    now_ms: i64,
    key: Option<&IdempotencyKey>,
) -> Result<(Option<Task>, Moved), StoreError> {
    {
        // One read transaction (no write lock) for the replay and the look.
        let look = conn.transaction().map_err(backend)?;
        // The same refusals, in the same order, as under the lock below.
        writable_head(&look, board)?;
        check_claimer(actor).map_err(StoreError::Task)?;
        if let Some(live) = replay(&look, board, actor, now_ms, key)? {
            return Ok((Some(live), None));
        }
        if !task_rows::any_dead_lease(&look, board, now_ms)?
            && claimable(&look, board, actor, filter, 1)?.is_empty()
        {
            return Ok((None, None));
        }
    }
    #[cfg(test)]
    tests::between_look_and_lock();
    let tx = immediate(conn)?;
    let mut w = Writer::open(&tx, board, now_ms)?;
    // Before the scan: a bridge learns nothing about the queue, and no expiry is rolled back.
    check_claimer(actor).map_err(StoreError::Task)?;
    w.expire_overdue()?;
    // Again under the lock: the same key may have claimed since the look.
    let claimed = match replay(&tx, board, actor, now_ms, key)? {
        Some(live) => Some(live),
        None => match claimable(&tx, board, actor, filter, 1)?.pop() {
            Some(task) => {
                let t = transition(&task, TaskAction::Claim { lease_ms }, actor, now_ms)
                    .map_err(StoreError::Task)?;
                let claimed = w.record(&task, t, &actor.principal)?;
                if let Some(key) = key {
                    task_rows::set_claim_key(&tx, &claimed.id, key)?;
                }
                Some(claimed)
            }
            None => None,
        },
    };
    let moved = w.moved();
    tx.commit().map_err(backend)?;
    Ok((claimed, moved))
}

/// The live claim `actor` took with `key`, returned as it is: a keyed claim asked again.
fn replay(
    conn: &Connection,
    board: &BoardId,
    actor: &Actor,
    now_ms: i64,
    key: Option<&IdempotencyKey>,
) -> Result<Option<Task>, StoreError> {
    match key {
        Some(key) => task_rows::live_claim(conn, board, &actor.principal, key, now_ms),
        None => Ok(None),
    }
}

/// The oldest ready tasks matching `filter` that `actor` may claim: for nobody or for them.
fn claimable(
    conn: &Connection,
    board: &BoardId,
    actor: &Actor,
    filter: &TaskFilter,
    limit: u32,
) -> Result<Vec<Task>, StoreError> {
    let mut params = Vec::new();
    let extra = format!(
        " AND t.state = 'ready' AND (t.assignee IS NULL OR t.assignee = {})",
        bind(&mut params, actor.principal.as_str())
    );
    let ready = TaskFilter {
        states: Vec::new(),
        ..filter.clone()
    };
    task_rows::matching(conn, board, &ready, &extra, params, limit)
}

/// See `TaskStore::act`. Wakes waiters itself, as a refused action can still commit an expiry.
pub(crate) fn act(
    conn: &mut Connection,
    board: &BoardId,
    id: &TaskId,
    actor: &Actor,
    change: TaskChange,
    now_ms: i64,
    notifier: &Notifier,
) -> Result<Task, StoreError> {
    let tx = immediate(conn)?;
    let mut w = Writer::open(&tx, board, now_ms)?;
    let found = task_rows::require(&tx, board, id)?;
    let (task, expired) = match expire(&found, now_ms) {
        Some(t) => (w.record(&found, t, &holder(&found))?, true),
        None => (found, false),
    };
    let t = match decide(&tx, board, &task, change.action, actor, now_ms) {
        Ok(t) => t,
        // A refusal keeps the expiry this call recorded (ADR 0023): commit it, then refuse.
        Err(refused @ StoreError::Task(_)) if expired => {
            let moved = w.moved();
            tx.commit().map_err(backend)?;
            wake(notifier, moved);
            return Err(refused);
        }
        Err(e) => return Err(e),
    };
    let recorded = t.event.is_some();
    let next = w.record(&task, t, &actor.principal)?;
    if recorded {
        if let Some(note) = change.note {
            let (text, labels) = note.into_parts();
            let target = Target::Reply {
                thread: next.id.clone(),
            };
            let msg = NewMessage::new(
                board.clone(),
                target,
                actor.principal.clone(),
                text,
                labels,
                None,
            )
            .map_err(backend)?;
            let note_id = MessageId::generate().map_err(backend)?;
            append_message(&tx, &mut w.head, note_id, msg, now_ms)?;
        }
        if let Some(audit) = &change.audit {
            log_in_tx(&tx, audit)?;
        }
        if next.state.is_final() {
            w.move_dependents(&next, &actor.principal)?;
        }
    }
    let moved = w.moved();
    tx.commit().map_err(backend)?;
    wake(notifier, moved);
    Ok(next)
}

/// What `action` does to `task`, or why it is refused; it writes nothing.
fn decide(
    tx: &Connection,
    board: &BoardId,
    task: &Task,
    action: TaskAction,
    actor: &Actor,
    now_ms: i64,
) -> Result<Transition, StoreError> {
    let action = match action {
        TaskAction::Unblock { .. } => TaskAction::Unblock {
            dependencies: dep_states(tx, board, task)?,
        },
        other => other,
    };
    let assign_to = match &action {
        TaskAction::Assign { to: Some(who) } => Some(who.clone()),
        _ => None,
    };
    let t = transition(task, action, actor, now_ms).map_err(StoreError::Task)?;
    if let (Some(_), Some(who)) = (&t.event, &assign_to) {
        check_assignee(tx, board, who, mode(tx)? == Mode::Network)?;
    }
    Ok(t)
}

/// Wakes the waiters of a board whose head a committed write moved.
pub(crate) fn wake(notifier: &Notifier, moved: Moved) {
    if let Some((board, seq)) = moved {
        notifier.bump(&board, seq);
    }
}

/// See `TaskStore::expire_overdue`. Each board in its own transaction, so one board that fails
/// neither stops the others nor holds the lock for the whole sweep; the first failure is returned
/// once every other board is done.
pub(crate) fn expire_all(
    conn: &mut Connection,
    now_ms: i64,
    notifier: &Notifier,
) -> Result<Vec<(BoardId, TaskId)>, StoreError> {
    let mut stmt = conn
        .prepare(
            "SELECT DISTINCT t.board_id FROM tasks t JOIN boards b ON b.id = t.board_id
              WHERE t.state = 'claimed'
                AND (t.lease_expires_at_ms IS NULL OR t.lease_expires_at_ms < ?1)
                AND b.archived_at_ms IS NULL
              ORDER BY t.board_id",
        )
        .map_err(backend)?;
    let boards = stmt
        .query_map([now_ms], |row| row.get::<_, String>(0))
        .map_err(backend)?
        .map(|raw| BoardId::new(&raw.map_err(backend)?).map_err(backend))
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    let (mut expired, mut failure) = (Vec::new(), None);
    for board in boards {
        match expire_board(conn, &board, now_ms) {
            Ok((ids, moved)) => {
                expired.extend(ids.into_iter().map(|id| (board.clone(), id)));
                if let Some((board, seq)) = moved {
                    notifier.bump(&board, seq);
                }
            }
            Err(e) => {
                failure.get_or_insert(e);
            }
        }
    }
    match failure {
        Some(e) => Err(e),
        None => Ok(expired),
    }
}

/// Expires the overdue claims of one board in one transaction. A board archived since the scan
/// is skipped.
fn expire_board(
    conn: &mut Connection,
    board: &BoardId,
    now_ms: i64,
) -> Result<(Vec<TaskId>, Moved), StoreError> {
    let tx = immediate(conn)?;
    let mut w = match Writer::open(&tx, board, now_ms) {
        Ok(w) => w,
        Err(StoreError::Conflict(ConflictKind::BoardArchived)) => return Ok((Vec::new(), None)),
        Err(e) => return Err(e),
    };
    let ids = w.expire_overdue()?;
    let moved = w.moved();
    tx.commit().map_err(backend)?;
    Ok((ids, moved))
}

/// The principal an expiry names: the holder whose lease ran out.
fn holder(task: &Task) -> Principal {
    task.claimed_by
        .clone()
        .unwrap_or_else(|| task.creator.clone())
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use rusqlite::trace::{TraceEvent, TraceEventCodes};
    use stigmer_core::task::{NewTaskSpec, TaskRef, LEASE_GRACE_MS, MIN_LEASE_MS};
    use stigmer_core::{ChannelPath, Label, PrincipalKind, Role};
    use stigmer_store::{Store, TaskStore};

    use super::*;
    use crate::SqliteStore;

    const NOW: i64 = 1_700_000_000_000;

    thread_local! {
        /// Run once, on this thread, by the next `claim_next` between its look and its lock.
        static GATE: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
            const { std::cell::RefCell::new(None) };
    }

    pub(super) fn between_look_and_lock() {
        if let Some(gate) = GATE.with(|g| g.borrow_mut().take()) {
            gate();
        }
    }

    /// Two claims with one key, interleaved at the worst point: both look (no replay yet, a
    /// task to claim), then the second claims all the way through before the first takes the
    /// lock. The first must replay the second's claim under the lock: one claim, one event, the
    /// same task for both, the other task left ready.
    #[tokio::test]
    async fn a_key_claimed_between_the_look_and_the_lock_is_replayed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("board.db");
        let store = SqliteStore::open(&path).await.unwrap();
        let main = BoardId::main();
        let tasks = store
            .create_tasks(
                &main,
                &agent("lead"),
                vec![spec("a", &[]), spec("b", &[])],
                None,
                NOW,
            )
            .await
            .unwrap();
        let head = store.head(&main).await.unwrap();
        let key = IdempotencyKey::new("attempt-1").unwrap();
        let (w, anything) = (agent("w"), TaskFilter::default());
        let mut other = Connection::open(&path).unwrap();
        let second = std::rc::Rc::new(std::cell::RefCell::new(None));
        {
            let (second, key, w, anything, main) = (
                second.clone(),
                key.clone(),
                w.clone(),
                anything.clone(),
                main.clone(),
            );
            GATE.with(|g| {
                *g.borrow_mut() = Some(Box::new(move || {
                    let got = claim_next(
                        &mut other,
                        &main,
                        &w,
                        &anything,
                        MIN_LEASE_MS,
                        NOW,
                        Some(&key),
                    );
                    *second.borrow_mut() = Some(got.unwrap().0);
                }));
            });
        }
        let mut conn = Connection::open(&path).unwrap();
        let (first, _) = claim_next(
            &mut conn,
            &main,
            &w,
            &anything,
            MIN_LEASE_MS,
            NOW,
            Some(&key),
        )
        .unwrap();
        let second = second.borrow_mut().take().expect("the gate ran");
        let ids = (
            first.map(|t| (t.id, t.claim_epoch)),
            second.map(|t| (t.id, t.claim_epoch)),
        );
        let one = Some((tasks[0].id.clone(), 1));
        assert_eq!(ids, (one.clone(), one), "both get the one claim");
        let kinds: Vec<_> = store
            .events_after(
                &main,
                head.as_ref(),
                &stigmer_core::EventFilter::default(),
                50,
            )
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.kind)
            .collect();
        assert_eq!(kinds, [EventKind::TaskClaimed], "one claim recorded");
        let b = store.get_task(&main, &tasks[1].id).await.unwrap();
        assert_eq!(
            b.state,
            stigmer_core::task::TaskState::Ready,
            "the other task is left"
        );
    }
    const DEAD: i64 = MIN_LEASE_MS + LEASE_GRACE_MS + 1;

    fn agent(name: &str) -> Actor {
        Actor {
            principal: Principal::new(name).unwrap(),
            kind: PrincipalKind::Agent,
            role: Role::Member,
        }
    }

    /// Task `key`, labelled, depending on the batch tasks `needs`.
    fn spec(key: &str, needs: &[&str]) -> NewTaskSpec {
        NewTaskSpec {
            key: Some(key.to_owned()),
            channel: ChannelPath::new("eng").unwrap(),
            text: format!("task {key}"),
            labels: vec![Label::new("k", key).unwrap()],
            depends_on: needs
                .iter()
                .map(|k| TaskRef::Key((*k).to_owned()))
                .collect(),
            assignee: None,
        }
    }

    /// A connection to `path` and the number of statements it has run that read the
    /// dependencies or labels of given tasks, or the states of given dependencies (one task's,
    /// or a batch's).
    fn traced(path: &Path) -> (Connection, Arc<AtomicUsize>) {
        let mut conn = Connection::open(path).unwrap();
        let reads = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&reads);
        conn.trace_v2(
            TraceEventCodes::SQLITE_TRACE_STMT,
            Some(move |event: TraceEvent<'_>| {
                if let TraceEvent::Stmt(_, sql) = event {
                    if sql.contains("FROM task_deps WHERE task_id")
                        || sql.contains("FROM labels WHERE message_id")
                        || sql.contains("state FROM tasks WHERE board_id")
                    {
                        counter.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }),
        )
        .unwrap();
        (conn, reads)
    }

    /// Reads of dependencies and labels by a claim that first expires `n` dead claims, by
    /// the sweep expiring `n`, and by completing a task with `n` waiting dependents.
    async fn reads_for(n: usize) -> [usize; 3] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("board.db");
        let store = SqliteStore::open(&path).await.unwrap();
        let main = BoardId::main();
        let keys: Vec<String> = (0..n).map(|i| format!("t{i}")).collect();
        let specs = keys.iter().map(|k| spec(k, &[])).collect();
        store
            .create_tasks(&main, &agent("lead"), specs, None, NOW)
            .await
            .unwrap();
        let anything = TaskFilter::default();
        let claim_all = |now: i64, count: usize| {
            let (store, main, anything) = (&store, &main, &anything);
            async move {
                for _ in 0..count {
                    let w = agent("w");
                    let claim = store.claim_next(main, &w, anything, MIN_LEASE_MS, now, None);
                    claim.await.unwrap().unwrap();
                }
            }
        };
        let (mut conn, reads) = traced(&path);

        claim_all(NOW, n).await;
        reads.store(0, Ordering::Relaxed);
        let claimed = claim_next(
            &mut conn,
            &main,
            &agent("x"),
            &anything,
            MIN_LEASE_MS,
            NOW + DEAD,
            None,
        );
        assert!(claimed.unwrap().0.is_some());
        let claim = reads.load(Ordering::Relaxed);

        claim_all(NOW + DEAD, n - 1).await;
        reads.store(0, Ordering::Relaxed);
        let swept = expire_all(&mut conn, NOW + 2 * DEAD, &Notifier::default()).unwrap();
        assert_eq!(swept.len(), n, "x's claim and the others");
        let sweep = reads.load(Ordering::Relaxed);

        let board = BoardId::new("deps").unwrap();
        let audit = stigmer_store::SecurityEvent {
            at_ms: NOW,
            kind: stigmer_store::SecurityEventKind::BoardCreated,
            board: Some(board.clone()),
            principal: None,
            detail: String::new(),
        };
        store.create_board(&board, None, audit).await.unwrap();
        let mut batch = vec![spec("d", &[])];
        batch.extend(keys.iter().map(|k| spec(k, &["d"])));
        store
            .create_tasks(&board, &agent("lead"), batch, None, NOW)
            .await
            .unwrap();
        let w = agent("w");
        let dep = store.claim_next(&board, &w, &anything, MIN_LEASE_MS, NOW, None);
        let dep = dep.await.unwrap().unwrap();
        reads.store(0, Ordering::Relaxed);
        let done = TaskChange::plain(TaskAction::Complete {
            epoch: dep.claim_epoch,
        });
        act(
            &mut conn,
            &board,
            &dep.id,
            &w,
            done,
            NOW,
            &Notifier::default(),
        )
        .unwrap();
        let moved = reads.load(Ordering::Relaxed);
        assert_eq!(
            store
                .list_tasks(
                    &board,
                    &TaskFilter {
                        states: vec![stigmer_core::task::TaskState::Ready],
                        limit: 200,
                        ..TaskFilter::default()
                    }
                )
                .await
                .unwrap()
                .len(),
            n,
            "every dependent moved"
        );
        [claim, sweep, moved]
    }

    /// A claim, the sweep and a finished task read dependencies and labels the same number of
    /// times whether they handle 5 tasks or 50 (audit finding 11): never once per task.
    #[tokio::test]
    async fn claims_sweeps_and_dependent_moves_read_rows_in_batches() {
        let (few, many) = (reads_for(5).await, reads_for(50).await);
        assert_eq!(
            few, many,
            "[claim, sweep, dependents] for 5 and for 50 tasks"
        );
    }
}
