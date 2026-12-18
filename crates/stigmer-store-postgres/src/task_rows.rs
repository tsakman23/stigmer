//! Task rows: reading, inserting and updating the `tasks` and `task_deps` tables.

use stigmer_core::task::{BlockReason, Task, TaskId, TaskState, LEASE_GRACE_MS};
use stigmer_core::{BoardId, ChannelPath, MessageId, Principal};
use stigmer_store::{Entity, StoreError, TaskFilter};
use tokio_postgres::{Row, Transaction};

use crate::error::{backend, db, not_found};
use crate::identity_members::parse_kind;
use crate::posts::labels_of;
use crate::reads::channel_matches;

const TASK_COLUMNS: &str = "SELECT t.id, t.channel, t.state, t.block_reason, t.creator,
        t.creator_kind, t.assignee, t.claimed_by, t.claim_epoch, t.lease_expires_at_ms,
        t.expiries, t.revision, t.created_at_ms, t.updated_at_ms
   FROM tasks t";

/// Which tasks [`matching`] returns, beyond the caller's [`TaskFilter`].
pub(crate) struct Page<'a> {
    /// Only tasks created after this sequence (0: from the start).
    pub(crate) after_seq: i64,
    /// For a claim: only tasks for nobody or for this principal.
    pub(crate) claimer: Option<&'a Principal>,
    pub(crate) limit: u32,
}

/// The task `id` of `board`, or `NotFound` with `Entity::Task`.
pub(crate) async fn require(
    tx: &Transaction<'_>,
    board: &BoardId,
    id: &TaskId,
) -> Result<Task, StoreError> {
    let row = tx
        .query_opt(
            &format!("{TASK_COLUMNS} WHERE t.board_id = $1 AND t.id = $2"),
            &[&board.as_str(), &id.as_str()],
        )
        .await
        .map_err(db)?
        .ok_or_else(|| not_found(Entity::Task, id))?;
    complete(tx, task_from_row(&row)?).await
}

/// Whether a claim on `board` is past its grace at `now_ms`, so that `expire` would end it.
pub(crate) async fn any_dead_lease(
    tx: &Transaction<'_>,
    board: &BoardId,
    now_ms: i64,
) -> Result<bool, StoreError> {
    tx.query_one(
        "SELECT EXISTS (SELECT 1 FROM tasks WHERE board_id = $1 AND state = 'claimed'
                           AND lease_expires_at_ms < $2)",
        &[&board.as_str(), &now_ms.saturating_sub(LEASE_GRACE_MS)],
    )
    .await
    .map_err(db)?
    .try_get(0)
    .map_err(db)
}

/// The state of task `id` on `board`, or `None` if it is not a task there.
pub(crate) async fn state_on(
    tx: &Transaction<'_>,
    board: &BoardId,
    id: &TaskId,
) -> Result<Option<TaskState>, StoreError> {
    let row = tx
        .query_opt(
            "SELECT state FROM tasks WHERE board_id = $1 AND id = $2",
            &[&board.as_str(), &id.as_str()],
        )
        .await
        .map_err(db)?;
    row.map(|row| parse_state(row.try_get(0).map_err(db)?))
        .transpose()
}

/// The current state of each of `task`'s dependencies.
pub(crate) async fn dep_states(
    tx: &Transaction<'_>,
    board: &BoardId,
    task: &Task,
) -> Result<Vec<(TaskId, TaskState)>, StoreError> {
    let mut states = Vec::with_capacity(task.depends_on.len());
    for dep in &task.depends_on {
        if let Some(state) = state_on(tx, board, dep).await? {
            states.push((dep.clone(), state));
        }
    }
    Ok(states)
}

/// Tasks of `board` matching `filter` and `page`, in creation order. One statement: an unset
/// condition is a NULL or empty parameter that the condition lets through.
pub(crate) async fn matching(
    tx: &Transaction<'_>,
    board: &BoardId,
    filter: &TaskFilter,
    page: &Page<'_>,
) -> Result<Vec<Task>, StoreError> {
    let sql = format!(
        "{TASK_COLUMNS}
          WHERE t.board_id = $1
            AND (cardinality($2::text[]) = 0 OR t.state = ANY($2::text[]))
            AND ($3::text IS NULL OR {channel})
            AND NOT EXISTS (
                SELECT 1 FROM unnest($4::text[], $5::text[]) AS f(key, value)
                 WHERE NOT EXISTS (SELECT 1 FROM labels l WHERE l.message_id = t.id
                                      AND l.key = f.key AND l.value = f.value))
            AND ($6::text IS NULL OR t.assignee = $6)
            AND ($7::text IS NULL OR t.assignee IS NULL OR t.assignee = $7)
            AND t.created_seq > $8
          ORDER BY t.created_seq LIMIT $9",
        channel = channel_matches("t.channel", "$3"),
    );
    let states: Vec<&str> = filter.states.iter().map(|s| s.as_str()).collect();
    let keys: Vec<&str> = filter.labels.iter().map(|l| l.key.as_str()).collect();
    let values: Vec<&str> = filter.labels.iter().map(|l| l.value.as_str()).collect();
    let rows = tx
        .query(
            &sql,
            &[
                &board.as_str(),
                &states,
                &filter.channel_prefix.as_ref().map(ChannelPath::as_str),
                &keys,
                &values,
                &filter.assignee.as_ref().map(Principal::as_str),
                &page.claimer.map(Principal::as_str),
                &page.after_seq,
                &i64::from(page.limit),
            ],
        )
        .await
        .map_err(db)?;
    let mut tasks = Vec::with_capacity(rows.len());
    for row in &rows {
        tasks.push(complete(tx, task_from_row(row)?).await?);
    }
    Ok(tasks)
}

/// The creation sequence of task `id` on `board`, or `NotFound` with `Entity::Task`.
pub(crate) async fn created_seq(
    tx: &Transaction<'_>,
    board: &BoardId,
    id: &TaskId,
) -> Result<i64, StoreError> {
    tx.query_opt(
        "SELECT created_seq FROM tasks WHERE board_id = $1 AND id = $2",
        &[&board.as_str(), &id.as_str()],
    )
    .await
    .map_err(db)?
    .ok_or_else(|| not_found(Entity::Task, id))?
    .try_get(0)
    .map_err(db)
}

/// Inserts a new task row whose brief's event is `created_seq`. Its dependencies are written
/// by [`insert_deps`] once every task of the batch exists.
pub(crate) async fn insert(
    tx: &Transaction<'_>,
    board: &BoardId,
    task: &Task,
    created_seq: u64,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO tasks (id, board_id, channel, created_seq, state, block_reason, creator,
                            creator_kind, assignee, claimed_by, claim_epoch, lease_expires_at_ms,
                            expiries, revision, created_at_ms, updated_at_ms)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16)",
        &[
            &task.id.as_str(),
            &board.as_str(),
            &task.channel.as_str(),
            &i64::try_from(created_seq).map_err(backend)?,
            &task.state.as_str(),
            &task.block_reason.map(BlockReason::as_str),
            &task.creator.as_str(),
            &task.creator_kind.as_str(),
            &task.assignee.as_ref().map(Principal::as_str),
            &task.claimed_by.as_ref().map(Principal::as_str),
            &i64::try_from(task.claim_epoch).map_err(backend)?,
            &task.lease_expires_at_ms,
            &i64::from(task.expiries),
            &i64::try_from(task.revision).map_err(backend)?,
            &task.created_at_ms,
            &task.updated_at_ms,
        ],
    )
    .await
    .map_err(db)?;
    Ok(())
}

/// Writes `task`'s dependencies, in order.
pub(crate) async fn insert_deps(tx: &Transaction<'_>, task: &Task) -> Result<(), StoreError> {
    for (position, dep) in (0i32..).zip(&task.depends_on) {
        tx.execute(
            "INSERT INTO task_deps (task_id, position, depends_on) VALUES ($1, $2, $3)",
            &[&task.id.as_str(), &position, &dep.as_str()],
        )
        .await
        .map_err(db)?;
    }
    Ok(())
}

/// Writes `new` over `old`. The revision guard can only fail on a damaged database: every
/// writer holds the board's row lock.
pub(crate) async fn update(tx: &Transaction<'_>, old: &Task, new: &Task) -> Result<(), StoreError> {
    let updated = tx
        .execute(
            "UPDATE tasks SET state = $1, block_reason = $2, assignee = $3, claimed_by = $4,
                    claim_epoch = $5, lease_expires_at_ms = $6, expiries = $7, revision = $8,
                    updated_at_ms = $9
              WHERE id = $10 AND revision = $11",
            &[
                &new.state.as_str(),
                &new.block_reason.map(BlockReason::as_str),
                &new.assignee.as_ref().map(Principal::as_str),
                &new.claimed_by.as_ref().map(Principal::as_str),
                &i64::try_from(new.claim_epoch).map_err(backend)?,
                &new.lease_expires_at_ms,
                &i64::from(new.expiries),
                &i64::try_from(new.revision).map_err(backend)?,
                &new.updated_at_ms,
                &old.id.as_str(),
                &i64::try_from(old.revision).map_err(backend)?,
            ],
        )
        .await
        .map_err(db)?;
    if updated != 1 {
        return Err(StoreError::Backend(format!(
            "task {} changed underneath",
            old.id
        )));
    }
    if new.depends_on != old.depends_on {
        tx.execute(
            "DELETE FROM task_deps WHERE task_id = $1",
            &[&new.id.as_str()],
        )
        .await
        .map_err(db)?;
        insert_deps(tx, new).await?;
    }
    Ok(())
}

/// Fills in a task's dependencies and labels (the brief's).
async fn complete(tx: &Transaction<'_>, mut task: Task) -> Result<Task, StoreError> {
    let rows = tx
        .query(
            "SELECT depends_on FROM task_deps WHERE task_id = $1 ORDER BY position",
            &[&task.id.as_str()],
        )
        .await
        .map_err(db)?;
    task.depends_on = rows
        .iter()
        .map(|row| MessageId::new(row.try_get(0).map_err(db)?).map_err(backend))
        .collect::<Result<_, _>>()?;
    task.labels = labels_of(tx, task.id.as_str()).await?;
    Ok(task)
}

/// Rebuilds a task from a `TASK_COLUMNS` row, re-validating what was stored; dependencies and
/// labels are filled in by [`complete`].
fn task_from_row(row: &Row) -> Result<Task, StoreError> {
    let text = |i: usize| row.try_get::<_, &str>(i).map_err(db);
    let opt = |i: usize| row.try_get::<_, Option<&str>>(i).map_err(db);
    let principal = |raw: Option<&str>| raw.map(|p| Principal::new(p).map_err(backend)).transpose();
    let count = |i: usize| -> Result<u64, StoreError> {
        u64::try_from(row.try_get::<_, i64>(i).map_err(db)?).map_err(backend)
    };
    Ok(Task {
        id: MessageId::new(text(0)?).map_err(backend)?,
        channel: ChannelPath::new(text(1)?).map_err(backend)?,
        state: parse_state(text(2)?)?,
        block_reason: opt(3)?.map(parse_reason).transpose()?,
        creator: Principal::new(text(4)?).map_err(backend)?,
        creator_kind: parse_kind(text(5)?)?,
        assignee: principal(opt(6)?)?,
        claimed_by: principal(opt(7)?)?,
        claim_epoch: count(8)?,
        lease_expires_at_ms: row.try_get(9).map_err(db)?,
        expiries: u32::try_from(count(10)?).map_err(backend)?,
        depends_on: Vec::new(),
        labels: Vec::new(),
        revision: count(11)?,
        created_at_ms: row.try_get(12).map_err(db)?,
        updated_at_ms: row.try_get(13).map_err(db)?,
    })
}

pub(crate) fn parse_state(raw: &str) -> Result<TaskState, StoreError> {
    TaskState::ALL
        .iter()
        .copied()
        .find(|s| s.as_str() == raw)
        .ok_or_else(|| StoreError::Backend(format!("unknown task state {raw:?}")))
}

fn parse_reason(raw: &str) -> Result<BlockReason, StoreError> {
    BlockReason::ALL
        .iter()
        .copied()
        .find(|r| r.as_str() == raw)
        .ok_or_else(|| StoreError::Backend(format!("unknown block reason {raw:?}")))
}
