//! Task rows: reading, inserting and updating the `tasks` and `task_deps` tables.

use std::collections::HashMap;

use stigmer_core::task::{BlockReason, Task, TaskId, TaskState, LEASE_GRACE_MS};
use stigmer_core::{BoardId, ChannelPath, IdempotencyKey, Label, MessageId, Principal};
use stigmer_store::{Entity, StoreError, TaskFilter};
use tokio_postgres::types::ToSql;
use tokio_postgres::{Row, Transaction};

use crate::error::{backend, db, not_found};
use crate::identity_members::parse_kind;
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
    let sql = format!("{TASK_COLUMNS} WHERE t.board_id = $1 AND t.id = $2");
    select(tx, &sql, &[&board.as_str(), &id.as_str()])
        .await?
        .pop()
        .ok_or_else(|| not_found(Entity::Task, id))
}

/// The claimed tasks of `board` whose lease ended before `now_ms` (or has no end), in creation order: the
/// candidates for `expire`, which applies the grace.
pub(crate) async fn overdue(
    tx: &Transaction<'_>,
    board: &BoardId,
    now_ms: i64,
) -> Result<Vec<Task>, StoreError> {
    let sql = format!(
        "{TASK_COLUMNS} WHERE t.board_id = $1 AND t.state = 'claimed'
            AND (t.lease_expires_at_ms IS NULL OR t.lease_expires_at_ms < $2)
          ORDER BY t.created_seq"
    );
    select(tx, &sql, &[&board.as_str(), &now_ms]).await
}

/// Whether a claim on `board` is past its grace at `now_ms`, so that `expire` would end it. A
/// claim with no lease end counts as dead, as in `expire`: the schema does not forbid one.
pub(crate) async fn any_dead_lease(
    tx: &Transaction<'_>,
    board: &BoardId,
    now_ms: i64,
) -> Result<bool, StoreError> {
    counted();
    tx.query_one(
        "SELECT EXISTS (SELECT 1 FROM tasks WHERE board_id = $1 AND state = 'claimed'
                           AND (lease_expires_at_ms IS NULL OR lease_expires_at_ms < $2))",
        &[&board.as_str(), &now_ms.saturating_sub(LEASE_GRACE_MS)],
    )
    .await
    .map_err(db)?
    .try_get(0)
    .map_err(db)
}

/// The claim of `board` that `holder` took with `key`, if its lease is not dead at `now_ms`
/// (the opposite of [`any_dead_lease`]): what a keyed claim replays.
pub(crate) async fn live_claim(
    tx: &Transaction<'_>,
    board: &BoardId,
    holder: &Principal,
    key: &IdempotencyKey,
    now_ms: i64,
) -> Result<Option<Task>, StoreError> {
    let sql = format!(
        "{TASK_COLUMNS} WHERE t.board_id = $1 AND t.state = 'claimed' AND t.claimed_by = $2
            AND t.claim_key = $3 AND t.lease_expires_at_ms >= $4
          ORDER BY t.created_seq LIMIT 1"
    );
    let live_from = now_ms.saturating_sub(LEASE_GRACE_MS);
    let params: [&(dyn ToSql + Sync); 4] =
        [&board.as_str(), &holder.as_str(), &key.as_str(), &live_from];
    Ok(select(tx, &sql, &params).await?.pop())
}

/// Records `key` as the key of task `id`'s claim, just taken.
pub(crate) async fn set_claim_key(
    tx: &Transaction<'_>,
    id: &TaskId,
    key: &IdempotencyKey,
) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE tasks SET claim_key = $1 WHERE id = $2",
        &[&key.as_str(), &id.as_str()],
    )
    .await
    .map_err(db)?;
    Ok(())
}

/// The waiting tasks of `board` that depend on `id`, in creation order.
pub(crate) async fn waiting_dependents(
    tx: &Transaction<'_>,
    board: &BoardId,
    id: &TaskId,
) -> Result<Vec<Task>, StoreError> {
    let sql = format!(
        "{TASK_COLUMNS} WHERE t.board_id = $1 AND t.state = 'waiting'
            AND t.id IN (SELECT task_id FROM task_deps WHERE depends_on = $2)
          ORDER BY t.created_seq"
    );
    select(tx, &sql, &[&board.as_str(), &id.as_str()]).await
}

/// The state of task `id` on `board`, or `None` if it is not a task there.
pub(crate) async fn state_on(
    tx: &Transaction<'_>,
    board: &BoardId,
    id: &TaskId,
) -> Result<Option<TaskState>, StoreError> {
    counted();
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
    Ok(dep_states_of(tx, board, std::slice::from_ref(task))
        .await?
        .pop()
        .unwrap_or_default())
}

/// The current state of each dependency of each of `tasks`, in their order, in one statement;
/// one that is not a task of `board` is left out.
pub(crate) async fn dep_states_of(
    tx: &Transaction<'_>,
    board: &BoardId,
    tasks: &[Task],
) -> Result<Vec<Vec<(TaskId, TaskState)>>, StoreError> {
    let ids: Vec<&str> = tasks
        .iter()
        .flat_map(|t| t.depends_on.iter().map(TaskId::as_str))
        .collect();
    let mut states: HashMap<String, TaskState> = HashMap::new();
    if !ids.is_empty() {
        counted();
        let rows = tx
            .query(
                "SELECT id, state FROM tasks WHERE board_id = $1 AND id = ANY($2)",
                &[&board.as_str(), &ids],
            )
            .await
            .map_err(db)?;
        for row in &rows {
            let state = parse_state(row.try_get(1).map_err(db)?)?;
            states.insert(row.try_get(0).map_err(db)?, state);
        }
    }
    Ok(tasks
        .iter()
        .map(|t| {
            t.depends_on
                .iter()
                .filter_map(|d| states.get(d.as_str()).map(|s| (d.clone(), *s)))
                .collect()
        })
        .collect())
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
    select(
        tx,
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
}

/// The creation sequence of task `id` on `board`, or `NotFound` with `Entity::Task`.
pub(crate) async fn created_seq(
    tx: &Transaction<'_>,
    board: &BoardId,
    id: &TaskId,
) -> Result<i64, StoreError> {
    counted();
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
/// writer holds the board's row lock. A new claim epoch drops the old claim's key.
pub(crate) async fn update(tx: &Transaction<'_>, old: &Task, new: &Task) -> Result<(), StoreError> {
    let updated = tx
        .execute(
            "UPDATE tasks SET state = $1, block_reason = $2, assignee = $3, claimed_by = $4,
                    claim_epoch = $5, lease_expires_at_ms = $6, expiries = $7, revision = $8,
                    updated_at_ms = $9,
                    claim_key = CASE WHEN claim_epoch = $5 THEN claim_key END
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

/// Runs a `TASK_COLUMNS` query and rebuilds each task with its dependencies and labels (the
/// brief's): three statements however many tasks, not two more per task (audit finding 11).
async fn select(
    tx: &Transaction<'_>,
    sql: &str,
    params: &[&(dyn ToSql + Sync)],
) -> Result<Vec<Task>, StoreError> {
    counted();
    let rows = tx.query(sql, params).await.map_err(db)?;
    let mut tasks = rows
        .iter()
        .map(task_from_row)
        .collect::<Result<Vec<_>, _>>()?;
    if tasks.is_empty() {
        return Ok(tasks);
    }
    let ids: Vec<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
    let mut deps: HashMap<String, Vec<TaskId>> = HashMap::new();
    counted();
    let rows = tx
        .query(
            "SELECT task_id, depends_on FROM task_deps WHERE task_id = ANY($1)
              ORDER BY task_id, position",
            &[&ids],
        )
        .await
        .map_err(db)?;
    for row in &rows {
        let dep = MessageId::new(row.try_get(1).map_err(db)?).map_err(backend)?;
        deps.entry(row.try_get(0).map_err(db)?)
            .or_default()
            .push(dep);
    }
    let mut labels: HashMap<String, Vec<Label>> = HashMap::new();
    counted();
    let rows = tx
        .query(
            "SELECT message_id, key, value FROM labels WHERE message_id = ANY($1)
              ORDER BY message_id, position",
            &[&ids],
        )
        .await
        .map_err(db)?;
    for row in &rows {
        let label = Label::new(row.try_get(1).map_err(db)?, row.try_get(2).map_err(db)?)
            .map_err(backend)?;
        labels
            .entry(row.try_get(0).map_err(db)?)
            .or_default()
            .push(label);
    }
    for task in &mut tasks {
        task.depends_on = deps.remove(task.id.as_str()).unwrap_or_default();
        task.labels = labels.remove(task.id.as_str()).unwrap_or_default();
    }
    Ok(tasks)
}

#[cfg(test)]
thread_local! {
    /// Reads this module and thread pages have sent on this thread: a deterministic count for
    /// the tests that check a page or a loop costs a constant number of statements (Postgres's
    /// own table statistics count primitive index scans, which vary with the plan and the array
    /// size).
    pub(crate) static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Counts one read statement in [`READS`] (tests only; nothing otherwise). Thread reads count
/// theirs here too.
pub(crate) fn counted() {
    #[cfg(test)]
    READS.with(|n| n.set(n.get() + 1));
}

/// Test support: the reads counted on this thread since the last call.
#[cfg(test)]
pub(crate) fn take_reads() -> usize {
    READS.with(|n| n.replace(0))
}

/// Rebuilds a task from a `TASK_COLUMNS` row, re-validating what was stored; dependencies and
/// labels are filled in by [`select`].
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

#[cfg(test)]
mod tests {
    use stigmer_core::task::{Actor, NewTaskSpec, TaskRef};
    use stigmer_core::{PrincipalKind, Role};
    use stigmer_store::TaskStore;

    use super::*;
    use crate::testing::{database_url, TestSchema};
    use crate::PgStore;

    /// Two batches of 100: task `i` of a batch depends on task `i - 1` and has two labels.
    fn specs(batch: usize) -> Vec<NewTaskSpec> {
        (0..100)
            .map(|i| NewTaskSpec {
                key: Some(format!("k{i}")),
                channel: ChannelPath::new("eng").unwrap(),
                text: format!("task {batch}-{i}"),
                labels: vec![
                    Label::new("n", &i.to_string()).unwrap(),
                    Label::new("batch", &batch.to_string()).unwrap(),
                ],
                depends_on: (i > 0)
                    .then(|| TaskRef::Key(format!("k{}", i - 1)))
                    .into_iter()
                    .collect(),
                assignee: None,
            })
            .collect()
    }

    /// The page and how many read statements it sent.
    async fn page(client: &mut tokio_postgres::Client, limit: u32) -> (Vec<Task>, usize) {
        let tx = client.transaction().await.unwrap();
        let page = Page {
            after_seq: 0,
            claimer: None,
            limit,
        };
        take_reads();
        let tasks = matching(&tx, &BoardId::main(), &TaskFilter::default(), &page)
            .await
            .unwrap();
        let reads = take_reads();
        tx.rollback().await.unwrap();
        (tasks, reads)
    }

    /// A page of 200 tasks costs as many statements as a page of 10 (audit finding 11): the
    /// tasks, their dependencies, their labels. Every task still has its own dependencies and
    /// labels, in order.
    #[tokio::test]
    async fn a_page_of_tasks_reads_dependencies_and_labels_once() {
        const TEST: &str = "a_page_of_tasks_reads_dependencies_and_labels_once";
        let Some(url) = database_url(TEST).unwrap() else {
            return;
        };
        let schema = TestSchema::create(&url).await.unwrap();
        let store = PgStore::connect(schema.url(), schema.options())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let lead = Actor {
            principal: Principal::new("lead").unwrap(),
            kind: PrincipalKind::Agent,
            role: Role::Member,
        };
        for batch in 0..2 {
            store
                .create_tasks(&BoardId::main(), &lead, specs(batch), None, 1)
                .await
                .unwrap();
        }
        let mut client = schema.client().await.unwrap();
        let (few, few_scans) = page(&mut client, 10).await;
        let (all, all_scans) = page(&mut client, 200).await;
        assert_eq!((few.len(), all.len()), (10, 200));
        assert_eq!(all_scans, few_scans, "200 tasks cost what 10 do");
        assert_eq!(all_scans, 3, "the tasks, their dependencies, their labels");
        for (i, task) in all.iter().enumerate() {
            let (batch, n) = (i / 100, i % 100);
            let labels = vec![
                Label::new("n", &n.to_string()).unwrap(),
                Label::new("batch", &batch.to_string()).unwrap(),
            ];
            assert_eq!(task.labels, labels, "task {i}");
            let deps: Vec<TaskId> = (n > 0).then(|| all[i - 1].id.clone()).into_iter().collect();
            assert_eq!(task.depends_on, deps, "task {i}");
        }
    }
}
