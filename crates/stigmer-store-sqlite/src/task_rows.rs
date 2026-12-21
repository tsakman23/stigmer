//! Task rows: reading, inserting and updating the `tasks` and `task_deps` tables.

use std::collections::HashMap;

use rusqlite::types::Value;
use rusqlite::{params_from_iter, Connection, OptionalExtension};
use stigmer_core::task::{BlockReason, Task, TaskId, TaskState, LEASE_GRACE_MS};
use stigmer_core::{BoardId, ChannelPath, IdempotencyKey, Label, MessageId, Principal};
use stigmer_store::{Entity, StoreError, TaskFilter};

use crate::members::parse_kind;
use crate::reads::channel_matches;
use crate::{backend, not_found};

const TASK_COLUMNS: &str = "SELECT t.id, t.channel, t.state, t.block_reason, t.creator,
        t.creator_kind, t.assignee, t.claimed_by, t.claim_epoch, t.lease_expires_at_ms,
        t.expiries, t.revision, t.created_at_ms, t.updated_at_ms
   FROM tasks t";

/// The task `id` of `board`, or `NotFound` with `Entity::Task`.
pub(crate) fn require(conn: &Connection, board: &BoardId, id: &TaskId) -> Result<Task, StoreError> {
    let mut params = Vec::new();
    let sql = format!(
        "{TASK_COLUMNS} WHERE t.board_id = {} AND t.id = {}",
        bind(&mut params, board.as_str()),
        bind(&mut params, id.as_str())
    );
    select(conn, &sql, &params)?
        .pop()
        .ok_or_else(|| not_found(Entity::Task, id))
}

/// The state of task `id` on `board`, or `None` if it is not a task there.
pub(crate) fn state_on(
    conn: &Connection,
    board: &BoardId,
    id: &TaskId,
) -> Result<Option<TaskState>, StoreError> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT state FROM tasks WHERE board_id = ?1 AND id = ?2",
            (board.as_str(), id.as_str()),
            |row| row.get(0),
        )
        .optional()
        .map_err(backend)?;
    raw.as_deref().map(parse_state).transpose()
}

/// The current state of each of `task`'s dependencies.
pub(crate) fn dep_states(
    conn: &Connection,
    board: &BoardId,
    task: &Task,
) -> Result<Vec<(TaskId, TaskState)>, StoreError> {
    Ok(dep_states_of(conn, board, std::slice::from_ref(task))?
        .pop()
        .unwrap_or_default())
}

/// The current state of each dependency of each of `tasks`, in their order, with
/// [`IDS_PER_QUERY`] dependencies per statement; one that is not a task of `board` is left out.
pub(crate) fn dep_states_of(
    conn: &Connection,
    board: &BoardId,
    tasks: &[Task],
) -> Result<Vec<Vec<(TaskId, TaskState)>>, StoreError> {
    let ids: Vec<&str> = tasks
        .iter()
        .flat_map(|t| t.depends_on.iter().map(TaskId::as_str))
        .collect();
    let mut states: HashMap<String, TaskState> = HashMap::new();
    for chunk in ids.chunks(IDS_PER_QUERY) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let mut stmt = conn
            .prepare(&format!(
                "SELECT id, state FROM tasks WHERE board_id = ? AND id IN ({marks})"
            ))
            .map_err(backend)?;
        let params = std::iter::once(board.as_str()).chain(chunk.iter().copied());
        let mut rows = stmt.query(params_from_iter(params)).map_err(backend)?;
        while let Some(row) = rows.next().map_err(backend)? {
            let state = parse_state(&row.get::<_, String>(1).map_err(backend)?)?;
            states.insert(row.get(0).map_err(backend)?, state);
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

/// Tasks of `board` matching `filter` (`after` resolved by the caller to `after_seq`), in
/// creation order, at most `limit`. `extra` is more SQL conditions on `t`, with its values.
pub(crate) fn matching(
    conn: &Connection,
    board: &BoardId,
    filter: &TaskFilter,
    extra: &str,
    extra_params: Vec<Value>,
    limit: u32,
) -> Result<Vec<Task>, StoreError> {
    let mut params = extra_params;
    let mut sql = format!(
        "{TASK_COLUMNS} WHERE t.board_id = {}{extra}",
        bind(&mut params, board.as_str())
    );
    if !filter.states.is_empty() {
        let states: Vec<String> = filter
            .states
            .iter()
            .map(|s| bind(&mut params, s.as_str()))
            .collect();
        sql.push_str(&format!(" AND t.state IN ({})", states.join(", ")));
    }
    if let Some(prefix) = &filter.channel_prefix {
        let param = bind(&mut params, prefix.as_str());
        sql.push_str(&format!(" AND {}", channel_matches("t.channel", &param)));
    }
    for label in &filter.labels {
        let (key, value) = (
            bind(&mut params, &label.key),
            bind(&mut params, &label.value),
        );
        sql.push_str(&format!(
            " AND EXISTS (SELECT 1 FROM labels l
                           WHERE l.message_id = t.id AND l.key = {key} AND l.value = {value})"
        ));
    }
    if let Some(assignee) = &filter.assignee {
        sql.push_str(&format!(
            " AND t.assignee = {}",
            bind(&mut params, assignee.as_str())
        ));
    }
    let limit = bind_value(&mut params, Value::Integer(i64::from(limit)));
    sql.push_str(&format!(" ORDER BY t.created_seq LIMIT {limit}"));
    select(conn, &sql, &params)
}

/// The claimed tasks of `board` whose lease ended before `now_ms` (or has no end), in creation order: the
/// candidates for `expire`, which applies the grace.
pub(crate) fn overdue(
    conn: &Connection,
    board: &BoardId,
    now_ms: i64,
) -> Result<Vec<Task>, StoreError> {
    let mut params = Vec::new();
    let extra = format!(
        " AND (t.lease_expires_at_ms IS NULL OR t.lease_expires_at_ms < {})",
        bind_value(&mut params, Value::Integer(now_ms))
    );
    let claimed = TaskFilter {
        states: vec![TaskState::Claimed],
        ..TaskFilter::default()
    };
    matching(conn, board, &claimed, &extra, params, u32::MAX)
}

/// Whether a claim on `board` is past its grace at `now_ms`, so that `expire` would end it. A
/// claim with no lease end counts as dead, as in `expire`: the schema does not forbid one.
pub(crate) fn any_dead_lease(
    conn: &Connection,
    board: &BoardId,
    now_ms: i64,
) -> Result<bool, StoreError> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM tasks WHERE board_id = ?1 AND state = 'claimed'
                           AND (lease_expires_at_ms IS NULL OR lease_expires_at_ms < ?2))",
        (board.as_str(), now_ms.saturating_sub(LEASE_GRACE_MS)),
        |row| row.get(0),
    )
    .map_err(backend)
}

/// The claim of `board` that `holder` took with `key`, if its lease is not dead at `now_ms`
/// (the opposite of [`any_dead_lease`]): what a keyed claim replays.
pub(crate) fn live_claim(
    conn: &Connection,
    board: &BoardId,
    holder: &Principal,
    key: &IdempotencyKey,
    now_ms: i64,
) -> Result<Option<Task>, StoreError> {
    let mut params = Vec::new();
    let extra = format!(
        " AND t.state = 'claimed' AND t.claimed_by = {} AND t.claim_key = {}
          AND t.lease_expires_at_ms >= {}",
        bind(&mut params, holder.as_str()),
        bind(&mut params, key.as_str()),
        bind_value(
            &mut params,
            Value::Integer(now_ms.saturating_sub(LEASE_GRACE_MS))
        )
    );
    Ok(matching(conn, board, &TaskFilter::default(), &extra, params, 1)?.pop())
}

/// Records `key` as the key of task `id`'s claim, just taken.
pub(crate) fn set_claim_key(
    conn: &Connection,
    id: &TaskId,
    key: &IdempotencyKey,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE tasks SET claim_key = ?1 WHERE id = ?2",
        (key.as_str(), id.as_str()),
    )
    .map_err(backend)?;
    Ok(())
}

/// The waiting tasks of `board` that depend on `id`, in creation order.
pub(crate) fn waiting_dependents(
    conn: &Connection,
    board: &BoardId,
    id: &TaskId,
) -> Result<Vec<Task>, StoreError> {
    let mut params = Vec::new();
    let extra = format!(
        " AND t.state = 'waiting'
          AND t.id IN (SELECT task_id FROM task_deps WHERE depends_on = {})",
        bind(&mut params, id.as_str())
    );
    matching(
        conn,
        board,
        &TaskFilter::default(),
        &extra,
        params,
        u32::MAX,
    )
}

/// The creation sequence of task `id` on `board`, or `NotFound` with `Entity::Task`.
pub(crate) fn created_seq(
    conn: &Connection,
    board: &BoardId,
    id: &TaskId,
) -> Result<i64, StoreError> {
    conn.query_row(
        "SELECT created_seq FROM tasks WHERE board_id = ?1 AND id = ?2",
        (board.as_str(), id.as_str()),
        |row| row.get(0),
    )
    .optional()
    .map_err(backend)?
    .ok_or_else(|| not_found(Entity::Task, id))
}

/// Inserts a new task row whose brief's event is `created_seq`. Its dependencies are written
/// by [`insert_deps`] once every task of the batch exists.
pub(crate) fn insert(
    conn: &Connection,
    board: &BoardId,
    task: &Task,
    created_seq: u64,
) -> Result<(), StoreError> {
    conn.execute(
        "INSERT INTO tasks (id, board_id, channel, created_seq, state, block_reason, creator,
                            creator_kind, assignee, claimed_by, claim_epoch, lease_expires_at_ms,
                            expiries, revision, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
        rusqlite::params![
            task.id.as_str(),
            board.as_str(),
            task.channel.as_str(),
            i64::try_from(created_seq).map_err(backend)?,
            task.state.as_str(),
            task.block_reason.map(BlockReason::as_str),
            task.creator.as_str(),
            task.creator_kind.as_str(),
            task.assignee.as_ref().map(Principal::as_str),
            task.claimed_by.as_ref().map(Principal::as_str),
            i64::try_from(task.claim_epoch).map_err(backend)?,
            task.lease_expires_at_ms,
            task.expiries,
            i64::try_from(task.revision).map_err(backend)?,
            task.created_at_ms,
            task.updated_at_ms,
        ],
    )
    .map_err(backend)?;
    Ok(())
}

/// Writes `task`'s dependencies, in order.
pub(crate) fn insert_deps(conn: &Connection, task: &Task) -> Result<(), StoreError> {
    for (position, dep) in task.depends_on.iter().enumerate() {
        conn.execute(
            "INSERT INTO task_deps (task_id, position, depends_on) VALUES (?1, ?2, ?3)",
            (
                task.id.as_str(),
                i64::try_from(position).map_err(backend)?,
                dep.as_str(),
            ),
        )
        .map_err(backend)?;
    }
    Ok(())
}

/// Writes `new` over `old`. The revision guard can only fail on a damaged database: every
/// writer holds the write lock. A new claim epoch drops the old claim's key.
pub(crate) fn update(conn: &Connection, old: &Task, new: &Task) -> Result<(), StoreError> {
    let updated = conn
        .execute(
            "UPDATE tasks SET state = ?1, block_reason = ?2, assignee = ?3, claimed_by = ?4,
                    claim_epoch = ?5, lease_expires_at_ms = ?6, expiries = ?7, revision = ?8,
                    updated_at_ms = ?9,
                    claim_key = CASE WHEN claim_epoch = ?5 THEN claim_key END
              WHERE id = ?10 AND revision = ?11",
            rusqlite::params![
                new.state.as_str(),
                new.block_reason.map(BlockReason::as_str),
                new.assignee.as_ref().map(Principal::as_str),
                new.claimed_by.as_ref().map(Principal::as_str),
                i64::try_from(new.claim_epoch).map_err(backend)?,
                new.lease_expires_at_ms,
                new.expiries,
                i64::try_from(new.revision).map_err(backend)?,
                new.updated_at_ms,
                old.id.as_str(),
                i64::try_from(old.revision).map_err(backend)?,
            ],
        )
        .map_err(backend)?;
    if updated != 1 {
        return Err(StoreError::Backend(format!(
            "task {} changed underneath",
            old.id
        )));
    }
    if new.depends_on != old.depends_on {
        conn.execute(
            "DELETE FROM task_deps WHERE task_id = ?1",
            [new.id.as_str()],
        )
        .map_err(backend)?;
        insert_deps(conn, new)?;
    }
    Ok(())
}

/// Binds `value` as the next numbered parameter and returns its placeholder.
pub(crate) fn bind(params: &mut Vec<Value>, value: &str) -> String {
    bind_value(params, Value::Text(value.to_owned()))
}

pub(crate) fn bind_value(params: &mut Vec<Value>, value: Value) -> String {
    params.push(value);
    format!("?{}", params.len())
}

/// Runs a `TASK_COLUMNS` query and rebuilds each task with its dependencies and labels.
fn select(conn: &Connection, sql: &str, params: &[Value]) -> Result<Vec<Task>, StoreError> {
    let mut stmt = conn.prepare(sql).map_err(backend)?;
    let mut rows = stmt.query(params_from_iter(params)).map_err(backend)?;
    let mut tasks = Vec::new();
    while let Some(row) = rows.next().map_err(backend)? {
        tasks.push(task_from_row(row)?);
    }
    drop(rows);
    fill(conn, &mut tasks)?;
    Ok(tasks)
}

/// Ids per statement in [`fill`]: well under SQLite's limit on bound parameters.
const IDS_PER_QUERY: usize = 500;

/// Fills in the dependencies and labels of `tasks` with two statements per
/// [`IDS_PER_QUERY`] tasks, not two per task (audit finding 11).
fn fill(conn: &Connection, tasks: &mut [Task]) -> Result<(), StoreError> {
    let mut deps: HashMap<String, Vec<TaskId>> = HashMap::new();
    let mut labels: HashMap<String, Vec<Label>> = HashMap::new();
    for chunk in tasks.chunks(IDS_PER_QUERY) {
        let ids: Vec<&str> = chunk.iter().map(|t| t.id.as_str()).collect();
        let marks = vec!["?"; ids.len()].join(", ");
        let mut stmt = conn
            .prepare(&format!(
                "SELECT task_id, depends_on FROM task_deps WHERE task_id IN ({marks})
                  ORDER BY task_id, position"
            ))
            .map_err(backend)?;
        let mut rows = stmt.query(params_from_iter(&ids)).map_err(backend)?;
        while let Some(row) = rows.next().map_err(backend)? {
            let dep =
                MessageId::new(&row.get::<_, String>(1).map_err(backend)?).map_err(backend)?;
            deps.entry(row.get(0).map_err(backend)?)
                .or_default()
                .push(dep);
        }
        let mut stmt = conn
            .prepare(&format!(
                "SELECT message_id, key, value FROM labels WHERE message_id IN ({marks})
                  ORDER BY rowid"
            ))
            .map_err(backend)?;
        let mut rows = stmt.query(params_from_iter(&ids)).map_err(backend)?;
        while let Some(row) = rows.next().map_err(backend)? {
            let (key, value): (String, String) =
                (row.get(1).map_err(backend)?, row.get(2).map_err(backend)?);
            let label = Label::new(&key, &value).map_err(backend)?;
            labels
                .entry(row.get(0).map_err(backend)?)
                .or_default()
                .push(label);
        }
    }
    for task in tasks {
        task.depends_on = deps.remove(task.id.as_str()).unwrap_or_default();
        task.labels = labels.remove(task.id.as_str()).unwrap_or_default();
    }
    Ok(())
}

/// Rebuilds a task from a `TASK_COLUMNS` row, re-validating what was stored; dependencies and
/// labels are filled in by the caller.
fn task_from_row(row: &rusqlite::Row<'_>) -> Result<Task, StoreError> {
    let text = |i: usize| row.get::<_, String>(i).map_err(backend);
    let opt = |i: usize| row.get::<_, Option<String>>(i).map_err(backend);
    let principal =
        |raw: Option<String>| raw.map(|p| Principal::new(&p).map_err(backend)).transpose();
    let count = |i: usize| -> Result<u64, StoreError> {
        u64::try_from(row.get::<_, i64>(i).map_err(backend)?).map_err(backend)
    };
    Ok(Task {
        id: MessageId::new(&text(0)?).map_err(backend)?,
        channel: ChannelPath::new(&text(1)?).map_err(backend)?,
        state: parse_state(&text(2)?)?,
        block_reason: opt(3)?.as_deref().map(parse_reason).transpose()?,
        creator: Principal::new(&text(4)?).map_err(backend)?,
        creator_kind: parse_kind(&text(5)?)?,
        assignee: principal(opt(6)?)?,
        claimed_by: principal(opt(7)?)?,
        claim_epoch: count(8)?,
        lease_expires_at_ms: row.get(9).map_err(backend)?,
        expiries: row.get(10).map_err(backend)?,
        depends_on: Vec::new(),
        labels: Vec::new(),
        revision: count(11)?,
        created_at_ms: row.get(12).map_err(backend)?,
        updated_at_ms: row.get(13).map_err(backend)?,
    })
}

fn parse_state(raw: &str) -> Result<TaskState, StoreError> {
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
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    use rusqlite::trace::{TraceEvent, TraceEventCodes};
    use stigmer_core::task::{Actor, NewTaskSpec, TaskRef};
    use stigmer_core::PrincipalKind;
    use stigmer_core::Role;
    use stigmer_store::TaskStore;

    use super::*;
    use crate::SqliteStore;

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

    /// A page of 200 tasks costs as many statements as a page of 10 (audit finding 11), and
    /// every task still has its own dependencies and labels, in order.
    #[tokio::test]
    async fn a_page_of_tasks_costs_the_same_statements_however_long() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("board.db");
        let store = SqliteStore::open(&path).await.unwrap();
        let main = BoardId::main();
        let lead = Actor {
            principal: Principal::new("lead").unwrap(),
            kind: PrincipalKind::Agent,
            role: Role::Member,
        };
        for batch in 0..2 {
            store
                .create_tasks(&main, &lead, specs(batch), None, 1)
                .await
                .unwrap();
        }
        let mut conn = Connection::open(&path).unwrap();
        let statements = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&statements);
        conn.trace_v2(
            TraceEventCodes::SQLITE_TRACE_STMT,
            Some(move |_: TraceEvent<'_>| {
                counter.fetch_add(1, Ordering::Relaxed);
            }),
        )
        .unwrap();
        let page = |limit| {
            statements.store(0, Ordering::Relaxed);
            let tasks = matching(&conn, &main, &TaskFilter::default(), "", vec![], limit).unwrap();
            (tasks, statements.load(Ordering::Relaxed))
        };
        let (few, few_cost) = page(10);
        let (all, all_cost) = page(200);
        assert_eq!((few.len(), all.len()), (10, 200));
        assert_eq!(all_cost, few_cost, "200 tasks cost what 10 do");
        assert_eq!(all_cost, 3, "the tasks, their dependencies, their labels");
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
