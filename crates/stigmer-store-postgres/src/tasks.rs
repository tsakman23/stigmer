//! `TaskStore` for `PgStore`: reads here, in one read-only snapshot each; writes in
//! `task_writes` and `task_create`, rows in `task_rows`.

use std::future::Future;

use deadpool_postgres::Pool;
use stigmer_core::task::{Actor, NewTaskSpec, Task, TaskId};
use stigmer_core::{BoardId, IdempotencyKey};
use stigmer_store::{StoreError, TaskChange, TaskFilter, TaskStore, TASK_LIST_MAX_LIMIT};

use crate::error::db;
use crate::reads::{require_board, snapshot};
use crate::task_rows::{self, Page};
use crate::{pool, task_create, task_writes, PgStore};

impl TaskStore for PgStore {
    fn create_tasks(
        &self,
        board: &BoardId,
        actor: &Actor,
        specs: Vec<NewTaskSpec>,
        key: Option<IdempotencyKey>,
        now_ms: i64,
    ) -> impl Future<Output = Result<Vec<Task>, StoreError>> + Send {
        let (pool, board, actor) = (self.pool.clone(), board.clone(), actor.clone());
        async move { task_create::create(&pool, &board, &actor, specs, key, now_ms).await }
    }

    fn get_task(
        &self,
        board: &BoardId,
        id: &TaskId,
    ) -> impl Future<Output = Result<Task, StoreError>> + Send {
        let (pool, board, id) = (self.pool.clone(), board.clone(), id.clone());
        async move {
            let mut client = pool::client(&pool).await?;
            let tx = snapshot(&mut client).await?;
            require_board(&tx, &board).await?;
            let task = task_rows::require(&tx, &board, &id).await?;
            tx.commit().await.map_err(db)?;
            Ok(task)
        }
    }

    fn list_tasks(
        &self,
        board: &BoardId,
        filter: &TaskFilter,
    ) -> impl Future<Output = Result<Vec<Task>, StoreError>> + Send {
        let (pool, board, filter) = (self.pool.clone(), board.clone(), filter.clone());
        async move { list(&pool, &board, &filter).await }
    }

    fn claim_next(
        &self,
        board: &BoardId,
        actor: &Actor,
        filter: &TaskFilter,
        lease_ms: i64,
        now_ms: i64,
        key: Option<&IdempotencyKey>,
    ) -> impl Future<Output = Result<Option<Task>, StoreError>> + Send {
        let (pool, board) = (self.pool.clone(), board.clone());
        let (actor, filter, key) = (actor.clone(), filter.clone(), key.cloned());
        async move {
            task_writes::claim_next(
                &pool,
                &board,
                &actor,
                &filter,
                lease_ms,
                now_ms,
                key.as_ref(),
            )
            .await
        }
    }

    fn act(
        &self,
        board: &BoardId,
        id: &TaskId,
        actor: &Actor,
        change: TaskChange,
        now_ms: i64,
    ) -> impl Future<Output = Result<Task, StoreError>> + Send {
        let (pool, board, id, actor) =
            (self.pool.clone(), board.clone(), id.clone(), actor.clone());
        async move { task_writes::act(&pool, &board, &id, &actor, change, now_ms).await }
    }

    fn expire_overdue(
        &self,
        now_ms: i64,
    ) -> impl Future<Output = Result<Vec<(BoardId, TaskId)>, StoreError>> + Send {
        let pool = self.pool.clone();
        async move { task_writes::expire_all(&pool, now_ms).await }
    }
}

/// One snapshot, so the board check, the `after` task and the page agree.
async fn list(pool: &Pool, board: &BoardId, filter: &TaskFilter) -> Result<Vec<Task>, StoreError> {
    let mut client = pool::client(pool).await?;
    let tx = snapshot(&mut client).await?;
    require_board(&tx, board).await?;
    let after_seq = match &filter.after {
        Some(after) => task_rows::created_seq(&tx, board, after).await?,
        None => 0,
    };
    let page = Page {
        after_seq,
        claimer: None,
        limit: filter.limit.clamp(1, TASK_LIST_MAX_LIMIT),
    };
    let tasks = task_rows::matching(&tx, board, filter, &page).await?;
    tx.commit().await.map_err(db)?;
    Ok(tasks)
}
