//! `TaskStore` for SQLite: reads here, writes in `task_writes`, rows in `task_rows`.

use std::future::Future;
use std::sync::Arc;

use rusqlite::Connection;
use stigmer_core::task::{Actor, NewTaskSpec, Task, TaskId};
use stigmer_core::{BoardId, IdempotencyKey};
use stigmer_store::{StoreError, TaskChange, TaskFilter, TaskStore, TASK_LIST_MAX_LIMIT};

use crate::notify::Notifier;
use crate::task_create;
use crate::task_rows::{self, bind_value};
use crate::task_writes::{self, Moved};
use crate::{backend, boards, SqliteStore};

/// Wakes the waiters of a board whose head a committed write moved.
fn wake(notifier: &Notifier, moved: Moved) {
    if let Some((board, seq)) = moved {
        notifier.bump(&board, seq);
    }
}

impl TaskStore for SqliteStore {
    fn create_tasks(
        &self,
        board: &BoardId,
        actor: &Actor,
        specs: Vec<NewTaskSpec>,
        key: Option<IdempotencyKey>,
        now_ms: i64,
    ) -> impl Future<Output = Result<Vec<Task>, StoreError>> + Send {
        let (board, actor, notifier) = (board.clone(), actor.clone(), Arc::clone(&self.notifier));
        self.run(move |conn| {
            let (tasks, moved) = task_create::create(conn, &board, &actor, specs, key, now_ms)?;
            wake(&notifier, moved);
            Ok(tasks)
        })
    }

    fn get_task(
        &self,
        board: &BoardId,
        id: &TaskId,
    ) -> impl Future<Output = Result<Task, StoreError>> + Send {
        let (board, id) = (board.clone(), id.clone());
        self.run(move |conn| {
            let tx = conn.transaction().map_err(backend)?;
            boards::require(&tx, &board)?;
            task_rows::require(&tx, &board, &id)
        })
    }

    fn list_tasks(
        &self,
        board: &BoardId,
        filter: &TaskFilter,
    ) -> impl Future<Output = Result<Vec<Task>, StoreError>> + Send {
        let (board, filter) = (board.clone(), filter.clone());
        self.run(move |conn| list(conn, &board, &filter))
    }

    fn claim_next(
        &self,
        board: &BoardId,
        actor: &Actor,
        filter: &TaskFilter,
        lease_ms: i64,
        now_ms: i64,
    ) -> impl Future<Output = Result<Option<Task>, StoreError>> + Send {
        let (board, actor, filter) = (board.clone(), actor.clone(), filter.clone());
        let notifier = Arc::clone(&self.notifier);
        self.run(move |conn| {
            let (task, moved) =
                task_writes::claim_next(conn, &board, &actor, &filter, lease_ms, now_ms)?;
            wake(&notifier, moved);
            Ok(task)
        })
    }

    fn act(
        &self,
        board: &BoardId,
        id: &TaskId,
        actor: &Actor,
        change: TaskChange,
        now_ms: i64,
    ) -> impl Future<Output = Result<Task, StoreError>> + Send {
        let (board, id, actor) = (board.clone(), id.clone(), actor.clone());
        let notifier = Arc::clone(&self.notifier);
        self.run(move |conn| {
            let (task, moved) = task_writes::act(conn, &board, &id, &actor, change, now_ms)?;
            wake(&notifier, moved);
            Ok(task)
        })
    }

    fn expire_overdue(
        &self,
        now_ms: i64,
    ) -> impl Future<Output = Result<Vec<(BoardId, TaskId)>, StoreError>> + Send {
        let notifier = Arc::clone(&self.notifier);
        self.run(move |conn| task_writes::expire_all(conn, now_ms, &notifier))
    }
}

fn list(
    conn: &mut Connection,
    board: &BoardId,
    filter: &TaskFilter,
) -> Result<Vec<Task>, StoreError> {
    // One read transaction, so the board check, the `after` task and the page agree.
    let tx = conn.transaction().map_err(backend)?;
    boards::require(&tx, board)?;
    let mut params = Vec::new();
    let extra = match &filter.after {
        Some(after) => {
            let seq = task_rows::created_seq(&tx, board, after)?;
            let seq = bind_value(&mut params, rusqlite::types::Value::Integer(seq));
            format!(" AND t.created_seq > {seq}")
        }
        None => String::new(),
    };
    let limit = filter.limit.clamp(1, TASK_LIST_MAX_LIMIT);
    task_rows::matching(&tx, board, filter, &extra, params, limit)
}
