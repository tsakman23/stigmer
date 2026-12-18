//! Task writes: each runs in one `BEGIN IMMEDIATE` transaction (the board lock), asks the core
//! rules what happens and records the result with its events (ADR 0023).

use rusqlite::Connection;
use stigmer_core::task::{
    check_claimer, dependent_move, expire, transition, Actor, Task, TaskAction, TaskId, Transition,
};
use stigmer_core::{BoardId, EventKind, MessageId, NewMessage, Principal, Target};
use stigmer_store::{ConflictKind, Mode, StoreError, TaskChange, TaskFilter};

use crate::append::{append_event, Head, NewEvent};
use crate::backend;
use crate::boards::writable_head;
use crate::credentials::log_in_tx;
use crate::members::{immediate, mode};
use crate::notify::Notifier;
use crate::posts::append_message;
use crate::task_create::check_assignee;
use crate::task_rows::{self, bind, bind_value, dep_states};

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
        let mut params = Vec::new();
        let board = bind(&mut params, self.board.as_str());
        let now = bind_value(&mut params, rusqlite::types::Value::Integer(self.now_ms));
        // The core applies the grace; this only narrows the candidates.
        let sql = format!(
            "SELECT id FROM tasks WHERE board_id = {board} AND state = 'claimed'
                AND lease_expires_at_ms < {now} ORDER BY created_seq"
        );
        let ids = ids_of(self.tx, &sql, &params)?;
        let mut expired = Vec::new();
        for id in ids {
            let task = task_rows::require(self.tx, &self.board, &id)?;
            if let Some(t) = expire(&task, self.now_ms) {
                self.record(&task, t, &holder(&task))?;
                expired.push(id);
            }
        }
        Ok(expired)
    }

    /// Applies `dependent_move` to every waiting dependent of `finished`, oldest first.
    fn move_dependents(&mut self, finished: &Task, actor: &Principal) -> Result<(), StoreError> {
        let mut stmt = self
            .tx
            .prepare(
                "SELECT t.id FROM task_deps d JOIN tasks t ON t.id = d.task_id
                  WHERE d.depends_on = ?1 AND t.state = 'waiting' ORDER BY t.created_seq",
            )
            .map_err(backend)?;
        let ids = stmt
            .query_map([finished.id.as_str()], |row| row.get::<_, String>(0))
            .map_err(backend)?
            .map(|raw| MessageId::new(&raw.map_err(backend)?).map_err(backend))
            .collect::<Result<Vec<_>, _>>()?;
        for id in ids {
            let dependent = task_rows::require(self.tx, &self.board, &id)?;
            let states = dep_states(self.tx, &self.board, &dependent)?;
            if let Some(t) = dependent_move(&dependent, &states, self.now_ms) {
                self.record(&dependent, t, actor)?;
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
/// no lease to expire answers `None` from plain reads, without the write lock that every post
/// on the board needs, so idle claim waiters woken by chat do not queue up the board's writers.
/// The look can be stale. Stale "something" only costs the locked attempt, which decides as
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
) -> Result<(Option<Task>, Moved), StoreError> {
    // The same refusals, in the same order, as under the lock below.
    writable_head(conn, board)?;
    check_claimer(actor).map_err(StoreError::Task)?;
    if !task_rows::any_dead_lease(conn, board, now_ms)?
        && claimable(conn, board, actor, filter, 1)?.is_empty()
    {
        return Ok((None, None));
    }
    let tx = immediate(conn)?;
    let mut w = Writer::open(&tx, board, now_ms)?;
    // Before the scan: a bridge learns nothing about the queue, and no expiry is rolled back.
    check_claimer(actor).map_err(StoreError::Task)?;
    w.expire_overdue()?;
    let candidate = claimable(&tx, board, actor, filter, 1)?.pop();
    let claimed = match candidate {
        Some(task) => {
            let t = transition(&task, TaskAction::Claim { lease_ms }, actor, now_ms)
                .map_err(StoreError::Task)?;
            Some(w.record(&task, t, &actor.principal)?)
        }
        None => None,
    };
    let moved = w.moved();
    tx.commit().map_err(backend)?;
    Ok((claimed, moved))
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

/// See `TaskStore::act`.
pub(crate) fn act(
    conn: &mut Connection,
    board: &BoardId,
    id: &TaskId,
    actor: &Actor,
    change: TaskChange,
    now_ms: i64,
) -> Result<(Task, Moved), StoreError> {
    let tx = immediate(conn)?;
    let mut w = Writer::open(&tx, board, now_ms)?;
    let found = task_rows::require(&tx, board, id)?;
    let task = match expire(&found, now_ms) {
        Some(t) => w.record(&found, t, &holder(&found))?,
        None => found,
    };
    let action = match change.action {
        TaskAction::Unblock { .. } => TaskAction::Unblock {
            dependencies: dep_states(&tx, board, &task)?,
        },
        other => other,
    };
    let assign_to = match &action {
        TaskAction::Assign { to: Some(who) } => Some(who.clone()),
        _ => None,
    };
    let t = transition(&task, action, actor, now_ms).map_err(StoreError::Task)?;
    let recorded = t.event.is_some();
    if let (true, Some(who)) = (recorded, &assign_to) {
        check_assignee(&tx, board, who, mode(&tx)? == Mode::Network)?;
    }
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
    Ok((next, moved))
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
              WHERE t.state = 'claimed' AND t.lease_expires_at_ms < ?1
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

fn ids_of(
    conn: &Connection,
    sql: &str,
    params: &[rusqlite::types::Value],
) -> Result<Vec<TaskId>, StoreError> {
    let mut stmt = conn.prepare(sql).map_err(backend)?;
    let ids = stmt
        .query_map(rusqlite::params_from_iter(params), |row| {
            row.get::<_, String>(0)
        })
        .map_err(backend)?
        .map(|raw| MessageId::new(&raw.map_err(backend)?).map_err(backend))
        .collect();
    ids
}
