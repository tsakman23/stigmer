//! Creating a batch of tasks (`TaskStore::create_tasks`).
//!
//! Keep in step with its Postgres twin, `crates/stigmer-store-postgres/src/task_create.rs`: the same steps, written once
//! per backend because the transaction and lock calls differ.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension};
use stigmer_core::task::{
    batch_fingerprint, check_batch, dependent_move, Actor, NewTaskSpec, Task, TaskError, TaskId,
    TaskRef, TaskState, MAX_OPEN_TASKS,
};
use stigmer_core::{BoardId, EventKind, IdempotencyKey, MessageId, NewMessage, Principal, Target};
use stigmer_store::{ConflictKind, Mode, StoreError};

use crate::backend;
use crate::members::{immediate, mode};
use crate::posts::append_message;
use crate::task_rows::{self, dep_states};
use crate::task_writes::{Moved, Writer};

/// See `TaskStore::create_tasks`.
pub(crate) fn create(
    conn: &mut Connection,
    board: &BoardId,
    actor: &Actor,
    specs: Vec<NewTaskSpec>,
    key: Option<IdempotencyKey>,
    now_ms: i64,
) -> Result<(Vec<Task>, Moved), StoreError> {
    let tx = immediate(conn)?;
    // The board first, so an unknown or archived board answers that, whatever the batch.
    let mut w = Writer::open(&tx, board, now_ms)?;
    check_batch(&specs).map_err(StoreError::Task)?;
    let fingerprint = key.as_ref().map(|_| batch_fingerprint(&specs));
    if let (Some(key), Some(fingerprint)) = (&key, &fingerprint) {
        if let Some(tasks) = replay(&tx, board, actor, key, fingerprint)? {
            return Ok((tasks, None));
        }
    }
    let open: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM tasks
              WHERE board_id = ?1 AND state IN ('waiting', 'ready', 'claimed', 'blocked')",
            [board.as_str()],
            |row| row.get(0),
        )
        .map_err(backend)?;
    if usize::try_from(open).map_err(backend)? + specs.len() > MAX_OPEN_TASKS {
        return Err(StoreError::Task(TaskError::TooMany {
            what: "open tasks",
            max: MAX_OPEN_TASKS,
        }));
    }
    let ids = specs
        .iter()
        .map(|_| MessageId::generate().map_err(backend))
        .collect::<Result<Vec<_>, _>>()?;
    let deps = resolve(&tx, board, &specs, &ids)?;
    let network = mode(&tx)? == Mode::Network;
    for spec in &specs {
        if let Some(who) = &spec.assignee {
            check_assignee(&tx, board, who, network)?;
        }
    }

    let mut tasks = Vec::with_capacity(specs.len());
    for ((spec, id), depends_on) in specs.into_iter().zip(ids).zip(deps) {
        let brief = NewMessage::new(
            board.clone(),
            Target::NewThread {
                channel: spec.channel.clone(),
            },
            actor.principal.clone(),
            spec.text,
            spec.labels.clone(),
            None,
        )
        .map_err(backend)?;
        let posted = append_message(&tx, &mut w.head, id.clone(), brief, now_ms)?;
        let task = Task {
            id,
            channel: spec.channel,
            state: TaskState::Waiting,
            block_reason: None,
            creator: actor.principal.clone(),
            creator_kind: actor.kind,
            assignee: spec.assignee,
            claimed_by: None,
            claim_epoch: 0,
            lease_expires_at_ms: None,
            expiries: 0,
            depends_on,
            labels: spec.labels,
            revision: 0,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        };
        task_rows::insert(&tx, board, &task, posted.event.seq)?;
        w.event(EventKind::TaskCreated, &actor.principal, &task)?;
        let states = dep_states(&tx, board, &task)?;
        let task = match dependent_move(&task, &states, now_ms) {
            Some(t) => w.record(&task, t, &actor.principal)?,
            None => task,
        };
        tasks.push(task);
    }
    // After every task of the batch exists, so a dependency on a later key has its row.
    for task in &tasks {
        task_rows::insert_deps(&tx, task)?;
    }
    if let (Some(key), Some(fingerprint)) = (&key, &fingerprint) {
        let ids: Vec<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
        tx.execute(
            "INSERT INTO task_batches (board_id, creator, idempotency_key, fingerprint, task_ids)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            (
                board.as_str(),
                actor.principal.as_str(),
                key.as_str(),
                fingerprint,
                ids.join(" "),
            ),
        )
        .map_err(backend)?;
    }
    let moved = w.moved();
    tx.commit().map_err(backend)?;
    Ok((tasks, moved))
}

/// The tasks an earlier create with this key made, as they are now; a different request is a
/// conflict.
fn replay(
    tx: &Connection,
    board: &BoardId,
    actor: &Actor,
    key: &IdempotencyKey,
    fingerprint: &str,
) -> Result<Option<Vec<Task>>, StoreError> {
    let stored: Option<(String, String)> = tx
        .query_row(
            "SELECT fingerprint, task_ids FROM task_batches
              WHERE board_id = ?1 AND creator = ?2 AND idempotency_key = ?3",
            (board.as_str(), actor.principal.as_str(), key.as_str()),
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(backend)?;
    let Some((stored, ids)) = stored else {
        return Ok(None);
    };
    if stored != fingerprint {
        return Err(StoreError::Conflict(ConflictKind::IdempotencyKeyReused));
    }
    ids.split(' ')
        .map(|raw| task_rows::require(tx, board, &MessageId::new(raw).map_err(backend)?))
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// Each spec's dependencies as ids: batch keys through `ids`, existing ids checked to be tasks
/// of the board that did not end failed or cancelled.
fn resolve(
    tx: &Connection,
    board: &BoardId,
    specs: &[NewTaskSpec],
    ids: &[TaskId],
) -> Result<Vec<Vec<TaskId>>, StoreError> {
    let by_key: HashMap<&str, &TaskId> = specs
        .iter()
        .zip(ids)
        .filter_map(|(spec, id)| spec.key.as_deref().map(|k| (k, id)))
        .collect();
    let mut all = Vec::with_capacity(specs.len());
    for (index, spec) in specs.iter().enumerate() {
        let mut deps = Vec::with_capacity(spec.depends_on.len());
        for dep in &spec.depends_on {
            match dep {
                TaskRef::Key(key) => {
                    let id = by_key
                        .get(key.as_str())
                        .ok_or(StoreError::Task(TaskError::UnknownKey { index }))?;
                    deps.push((*id).clone());
                }
                TaskRef::Id(id) => match task_rows::state_on(tx, board, id)? {
                    Some(TaskState::Failed | TaskState::Cancelled) | None => {
                        return Err(StoreError::Task(TaskError::BadDependency { index }))
                    }
                    Some(_) => deps.push(id.clone()),
                },
            }
        }
        all.push(deps);
    }
    Ok(all)
}

/// Network mode: `who` must be a member of the board who may claim (not a bridge by kind or
/// role). Local mode has no members and trusts every caller: any name passes.
pub(crate) fn check_assignee(
    tx: &Connection,
    board: &BoardId,
    who: &Principal,
    network: bool,
) -> Result<(), StoreError> {
    if !network {
        return Ok(());
    }
    let member: Option<(String, String)> = tx
        .query_row(
            "SELECT kind, role FROM principals WHERE board_id = ?1 AND name = ?2",
            (board.as_str(), who.as_str()),
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(backend)?;
    match member {
        Some((kind, role)) if kind != "bridge" && role != "bridge" => Ok(()),
        _ => Err(StoreError::Task(TaskError::BadAssignee)),
    }
}
