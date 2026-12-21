//! Task writes: each runs in one transaction that locks the board row first (`SELECT ... FOR
//! UPDATE`, the lock every write on the board takes), asks the core rules what happens and
//! records the result with its events (ADR 0023). The NOTIFY that wakes other replicas is the
//! last statement before the commit, as in a post.

use deadpool_postgres::Pool;
use stigmer_core::task::{
    check_claimer, dependent_move, expire, transition, Actor, Task, TaskAction, TaskId, TaskState,
    Transition,
};
use stigmer_core::{BoardId, EventKind, IdempotencyKey, MessageId, NewMessage, Principal, Target};
use stigmer_store::{ConflictKind, Mode, StoreError, TaskChange, TaskFilter};
use tokio_postgres::Transaction;

use crate::append::{append_event, Head, NewEvent};
use crate::audit::log_in_tx;
use crate::boards::{check_writable, lock_writable_head};
use crate::error::{backend, db};
use crate::identity_security::mode_in;
use crate::listener::notify;
use crate::pool;
use crate::posts::append_message;
use crate::reads::snapshot;
use crate::task_create::check_assignee;
use crate::task_rows::{self, dep_states, Page};

/// Records task changes on one board inside a write transaction that holds its row lock.
pub(crate) struct Writer<'a> {
    tx: &'a Transaction<'a>,
    board: BoardId,
    pub(crate) head: Head,
    start: u64,
    now_ms: i64,
}

impl<'a> Writer<'a> {
    /// Locks the board row first; refuses an unknown board (`NotFound`) or an archived one
    /// (`BoardArchived`).
    pub(crate) async fn open(
        tx: &'a Transaction<'a>,
        board: &BoardId,
        now_ms: i64,
    ) -> Result<Self, StoreError> {
        let (seq, hash) = lock_writable_head(tx, board).await?;
        Ok(Self {
            tx,
            board: board.clone(),
            head: Head { seq, hash },
            start: seq,
            now_ms,
        })
    }

    /// Writes the transition's task over `old` and appends its event, if any, by `actor`.
    pub(crate) async fn record(
        &mut self,
        old: &Task,
        t: Transition,
        actor: &Principal,
    ) -> Result<Task, StoreError> {
        if t.task != *old {
            task_rows::update(self.tx, old, &t.task).await?;
        }
        if let Some(kind) = t.event {
            self.event(kind, actor, &t.task).await?;
        }
        Ok(t.task)
    }

    pub(crate) async fn event(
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
        append_event(self.tx, &self.board, &mut self.head, &new)
            .await
            .map(drop)
    }

    /// Expires every overdue claim on the board, oldest task first; an expiry names the holder.
    async fn expire_overdue(&mut self) -> Result<Vec<TaskId>, StoreError> {
        let mut expired = Vec::new();
        // The core applies the grace; the query only narrows the candidates.
        for task in task_rows::overdue(self.tx, &self.board, self.now_ms).await? {
            if let Some(t) = expire(&task, self.now_ms) {
                self.record(&task, t, &holder(&task)).await?;
                expired.push(task.id);
            }
        }
        Ok(expired)
    }

    /// Applies `dependent_move` to every waiting dependent of `finished`, oldest first.
    async fn move_dependents(
        &mut self,
        finished: &Task,
        actor: &Principal,
    ) -> Result<(), StoreError> {
        // Each move changes only its own row, and turns a waiting task into a ready or blocked
        // one, which another dependent's move reads just like waiting (not done, not failed or
        // cancelled): so reading every row and dependency state first decides as reading each
        // just before its move would.
        let dependents = task_rows::waiting_dependents(self.tx, &self.board, &finished.id).await?;
        let states = task_rows::dep_states_of(self.tx, &self.board, &dependents).await?;
        for (dependent, states) in dependents.iter().zip(states) {
            if let Some(t) = dependent_move(dependent, &states, self.now_ms) {
                self.record(dependent, t, actor).await?;
            }
        }
        Ok(())
    }

    /// The last statement before the commit: when the write recorded any event, tells every
    /// replica the new head (delivered only if the transaction commits).
    pub(crate) async fn notify(&self) -> Result<(), StoreError> {
        if self.head.seq > self.start {
            notify(self.tx, &self.board, self.head.seq).await?;
        }
        Ok(())
    }
}

/// See `TaskStore::claim_next`.
///
/// It looks before it locks (audit finding 5): in a read-only snapshot that takes no row lock,
/// a claim that would find nothing to claim and no lease to expire answers `None` without
/// queueing on the board row that every post locks, so idle claim waiters woken by chat do not
/// slow the board's writers. The look can be stale. Stale "something" only costs the locked
/// attempt, which decides as before. Stale "nothing" misses no task (ADR 0005): the claim wait
/// reads the board head BEFORE each attempt, and whatever makes a task claimable after the
/// look's snapshot (created, ready, released, expired by the sweep, unblocked, assigned)
/// commits an event above that head, so the wait wakes at once and the next attempt sees it. A
/// lease that runs out with no event is seen by the look itself: both use `now_ms`.
pub(crate) async fn claim_next(
    pool: &Pool,
    board: &BoardId,
    actor: &Actor,
    filter: &TaskFilter,
    lease_ms: i64,
    now_ms: i64,
    key: Option<&IdempotencyKey>,
) -> Result<Option<Task>, StoreError> {
    let mut client = pool::client(pool).await?;
    let ready = TaskFilter {
        states: vec![TaskState::Ready],
        ..filter.clone()
    };
    let first = Page {
        after_seq: 0,
        claimer: Some(&actor.principal),
        limit: 1,
    };
    {
        let look = snapshot(&mut client).await?;
        // The same refusals, in the same order, as under the lock below.
        check_writable(&look, board).await?;
        check_claimer(actor).map_err(StoreError::Task)?;
        if let Some(live) = replay(&look, board, actor, now_ms, key).await? {
            look.commit().await.map_err(db)?;
            return Ok(Some(live));
        }
        let worth_locking = task_rows::any_dead_lease(&look, board, now_ms).await?
            || !task_rows::matching(&look, board, &ready, &first)
                .await?
                .is_empty();
        look.commit().await.map_err(db)?;
        if !worth_locking {
            return Ok(None);
        }
    }
    let tx = client.transaction().await.map_err(db)?;
    let mut w = Writer::open(&tx, board, now_ms).await?;
    // Before the scan: a bridge learns nothing about the queue, and no expiry is rolled back.
    check_claimer(actor).map_err(StoreError::Task)?;
    w.expire_overdue().await?;
    // Again under the lock: the same key may have claimed since the look.
    let claimed = match replay(&tx, board, actor, now_ms, key).await? {
        Some(live) => Some(live),
        None => match task_rows::matching(&tx, board, &ready, &first).await?.pop() {
            Some(task) => {
                let t = transition(&task, TaskAction::Claim { lease_ms }, actor, now_ms)
                    .map_err(StoreError::Task)?;
                let claimed = w.record(&task, t, &actor.principal).await?;
                if let Some(key) = key {
                    task_rows::set_claim_key(&tx, &claimed.id, key).await?;
                }
                Some(claimed)
            }
            None => None,
        },
    };
    w.notify().await?;
    tx.commit().await.map_err(db)?;
    Ok(claimed)
}

/// The live claim `actor` took with `key`, returned as it is: a keyed claim asked again.
async fn replay(
    tx: &Transaction<'_>,
    board: &BoardId,
    actor: &Actor,
    now_ms: i64,
    key: Option<&IdempotencyKey>,
) -> Result<Option<Task>, StoreError> {
    match key {
        Some(key) => task_rows::live_claim(tx, board, &actor.principal, key, now_ms).await,
        None => Ok(None),
    }
}

/// See `TaskStore::act`.
pub(crate) async fn act(
    pool: &Pool,
    board: &BoardId,
    id: &TaskId,
    actor: &Actor,
    change: TaskChange,
    now_ms: i64,
) -> Result<Task, StoreError> {
    let mut client = pool::client(pool).await?;
    let tx = client.transaction().await.map_err(db)?;
    let mut w = Writer::open(&tx, board, now_ms).await?;
    let found = task_rows::require(&tx, board, id).await?;
    let (task, expired) = match expire(&found, now_ms) {
        Some(t) => (w.record(&found, t, &holder(&found)).await?, true),
        None => (found, false),
    };
    let t = match decide(&tx, board, &task, change.action, actor, now_ms).await {
        Ok(t) => t,
        // A refusal keeps the expiry this call recorded (ADR 0023): commit it, then refuse.
        Err(refused @ StoreError::Task(_)) if expired => {
            w.notify().await?;
            tx.commit().await.map_err(db)?;
            return Err(refused);
        }
        Err(e) => return Err(e),
    };
    let recorded = t.event.is_some();
    let next = w.record(&task, t, &actor.principal).await?;
    if recorded {
        if let Some(note) = change.note {
            let (text, labels) = note.into_parts();
            let target = Target::Reply {
                thread: next.id.clone(),
            };
            let author = actor.principal.clone();
            let msg = NewMessage::new(board.clone(), target, author, text, labels, None)
                .map_err(backend)?;
            let note_id = MessageId::generate().map_err(backend)?;
            append_message(&tx, &mut w.head, note_id, msg, now_ms).await?;
        }
        if let Some(audit) = &change.audit {
            log_in_tx(&tx, audit).await?;
        }
        if next.state.is_final() {
            w.move_dependents(&next, &actor.principal).await?;
        }
    }
    w.notify().await?;
    tx.commit().await.map_err(db)?;
    Ok(next)
}

/// What `action` does to `task`, or why it is refused; it writes nothing.
async fn decide(
    tx: &Transaction<'_>,
    board: &BoardId,
    task: &Task,
    action: TaskAction,
    actor: &Actor,
    now_ms: i64,
) -> Result<Transition, StoreError> {
    let action = match action {
        TaskAction::Unblock { .. } => TaskAction::Unblock {
            dependencies: dep_states(tx, board, task).await?,
        },
        other => other,
    };
    let assign_to = match &action {
        TaskAction::Assign { to: Some(who) } => Some(who.clone()),
        _ => None,
    };
    let t = transition(task, action, actor, now_ms).map_err(StoreError::Task)?;
    if let (Some(_), Some(who)) = (&t.event, &assign_to) {
        check_assignee(tx, board, who, mode_in(tx).await? == Mode::Network).await?;
    }
    Ok(t)
}

/// See `TaskStore::expire_overdue`. Each board in its own transaction, so one board that fails
/// neither stops the others nor holds a lock for the whole sweep; the first failure is returned
/// once every other board is done.
pub(crate) async fn expire_all(
    pool: &Pool,
    now_ms: i64,
) -> Result<Vec<(BoardId, TaskId)>, StoreError> {
    let boards = {
        let client = pool::client(pool).await?;
        let rows = client
            .query(
                "SELECT DISTINCT t.board_id FROM tasks t JOIN boards b ON b.id = t.board_id
                  WHERE t.state = 'claimed'
                    AND (t.lease_expires_at_ms IS NULL OR t.lease_expires_at_ms < $1)
                    AND b.archived_at_ms IS NULL
                  ORDER BY t.board_id",
                &[&now_ms],
            )
            .await
            .map_err(db)?;
        rows.iter()
            .map(|row| BoardId::new(row.try_get(0).map_err(db)?).map_err(backend))
            .collect::<Result<Vec<_>, _>>()?
    };
    let (mut expired, mut failure) = (Vec::new(), None);
    for board in boards {
        match expire_board(pool, &board, now_ms).await {
            Ok(ids) => expired.extend(ids.into_iter().map(|id| (board.clone(), id))),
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
async fn expire_board(
    pool: &Pool,
    board: &BoardId,
    now_ms: i64,
) -> Result<Vec<TaskId>, StoreError> {
    let mut client = pool::client(pool).await?;
    let tx = client.transaction().await.map_err(db)?;
    let mut w = match Writer::open(&tx, board, now_ms).await {
        Ok(w) => w,
        Err(StoreError::Conflict(ConflictKind::BoardArchived)) => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let ids = w.expire_overdue().await?;
    w.notify().await?;
    tx.commit().await.map_err(db)?;
    Ok(ids)
}

/// The principal an expiry names: the holder whose lease ran out.
fn holder(task: &Task) -> Principal {
    task.claimed_by
        .clone()
        .unwrap_or_else(|| task.creator.clone())
}

#[cfg(test)]
mod tests {
    use stigmer_core::task::{NewTaskSpec, TaskRef, LEASE_GRACE_MS, MIN_LEASE_MS};
    use stigmer_core::{ChannelPath, Label, PrincipalKind, Role};
    use stigmer_store::{SecurityEvent, SecurityEventKind, Store, TaskStore};

    use super::*;
    use crate::testing::{database_url, TestSchema};
    use crate::PgStore;

    const NOW: i64 = 1_700_000_000_000;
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

    /// Read statements `task_rows` sent (its deterministic counter, not Postgres's table
    /// statistics), in a transaction of the test's own: the locked part of a claim
    /// that expires `n` dead claims first (the expiry, then the oldest ready task), and the
    /// dependent moves after a task with `n` waiting dependents is done.
    async fn reads_for(url: &str, n: usize) -> [usize; 2] {
        let schema = TestSchema::create(url).await.unwrap();
        let store = PgStore::connect(schema.url(), schema.options())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let main = BoardId::main();
        let keys: Vec<String> = (0..n).map(|i| format!("t{i}")).collect();
        let specs = keys.iter().map(|k| spec(k, &[])).collect();
        let lead = agent("lead");
        store
            .create_tasks(&main, &lead, specs, None, NOW)
            .await
            .unwrap();
        let (w, x) = (agent("w"), agent("x"));
        let anything = TaskFilter::default();
        for _ in 0..n {
            let claim = store.claim_next(&main, &w, &anything, MIN_LEASE_MS, NOW, None);
            claim.await.unwrap().unwrap();
        }
        let mut client = schema.client().await.unwrap();

        let tx = client.transaction().await.unwrap();
        task_rows::take_reads();
        let mut writer = Writer::open(&tx, &main, NOW + DEAD).await.unwrap();
        assert_eq!(writer.expire_overdue().await.unwrap().len(), n);
        let ready = TaskFilter {
            states: vec![TaskState::Ready],
            ..TaskFilter::default()
        };
        let first = Page {
            after_seq: 0,
            claimer: Some(&x.principal),
            limit: 1,
        };
        let found = task_rows::matching(&tx, &main, &ready, &first)
            .await
            .unwrap();
        assert_eq!(found.len(), 1);
        let claim = task_rows::take_reads();
        tx.rollback().await.unwrap();

        let board = BoardId::new("deps").unwrap();
        let audit = SecurityEvent {
            at_ms: NOW,
            kind: SecurityEventKind::BoardCreated,
            board: Some(board.clone()),
            principal: None,
            detail: String::new(),
        };
        store.create_board(&board, None, audit).await.unwrap();
        let mut batch = vec![spec("d", &[])];
        batch.extend(keys.iter().map(|k| spec(k, &["d"])));
        store
            .create_tasks(&board, &lead, batch, None, NOW)
            .await
            .unwrap();
        let dep = store.claim_next(&board, &w, &anything, MIN_LEASE_MS, NOW, None);
        let dep = dep.await.unwrap().unwrap();
        let tx = client.transaction().await.unwrap();
        tx.execute(
            "UPDATE tasks SET state = 'done', lease_expires_at_ms = NULL WHERE id = $1",
            &[&dep.id.as_str()],
        )
        .await
        .unwrap();
        let finished = task_rows::require(&tx, &board, &dep.id).await.unwrap();
        task_rows::take_reads();
        let mut writer = Writer::open(&tx, &board, NOW).await.unwrap();
        writer
            .move_dependents(&finished, &w.principal)
            .await
            .unwrap();
        let moved = task_rows::take_reads();
        let now_ready = task_rows::matching(
            &tx,
            &board,
            &ready,
            &Page {
                after_seq: 0,
                claimer: None,
                limit: 200,
            },
        )
        .await
        .unwrap();
        assert_eq!(now_ready.len(), n, "every dependent moved");
        tx.rollback().await.unwrap();
        [claim, moved]
    }

    /// Expiry inside a claim (as in the sweep) and dependent moves send the same read
    /// statements for 5 tasks as for 50 (audit finding 11): never one per task. The claim:
    /// overdue tasks, their dependencies, their labels, then the same three for the one it
    /// takes. The moves: the dependents, their dependencies, their labels, and the states of
    /// those dependencies.
    #[tokio::test]
    async fn claims_and_dependent_moves_read_rows_in_batches() {
        const TEST: &str = "claims_and_dependent_moves_read_rows_in_batches";
        let Some(url) = database_url(TEST).unwrap() else {
            return;
        };
        let (few, many) = (reads_for(&url, 5).await, reads_for(&url, 50).await);
        assert_eq!(few, many, "[claim, dependents] for 5 and for 50 tasks");
        assert_eq!(few, [6, 4], "[claim, dependents]");
    }
}
