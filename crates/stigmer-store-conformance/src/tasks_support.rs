//! Builders and helpers shared by the task scenarios.

use std::panic::Location;

use stigmer_core::task::{
    Actor, NewTaskSpec, Task, TaskAction, TaskRef, LEASE_GRACE_MS, MIN_LEASE_MS,
};
use stigmer_core::{BoardId, Cursor, Event, EventFilter, EventKind, PrincipalKind, Role};
use stigmer_store::{TaskChange, TaskFilter, TaskStore};

use crate::support::{channel, fail, ok, ok_from, principal};

pub(crate) use crate::support::NOW;

/// The lease every scenario asks for: the shortest allowed.
pub(crate) const LEASE: i64 = MIN_LEASE_MS;

/// Time after a claim at which its lease is over, grace included.
pub(crate) const DEAD: i64 = LEASE + LEASE_GRACE_MS + 1;

#[track_caller]
pub(crate) fn actor(name: &str, kind: PrincipalKind, role: Role) -> Actor {
    Actor {
        principal: principal(name),
        kind,
        role,
    }
}

/// An agent member.
#[track_caller]
pub(crate) fn agent(name: &str) -> Actor {
    actor(name, PrincipalKind::Agent, Role::Member)
}

/// A person, member.
#[track_caller]
pub(crate) fn human(name: &str) -> Actor {
    actor(name, PrincipalKind::Human, Role::Member)
}

/// An agent admin.
#[track_caller]
pub(crate) fn admin(name: &str) -> Actor {
    actor(name, PrincipalKind::Agent, Role::Admin)
}

/// A bridge.
#[track_caller]
pub(crate) fn bridge(name: &str) -> Actor {
    actor(name, PrincipalKind::Bridge, Role::Bridge)
}

/// A task in `channel_path` with `text`, no key, labels, dependencies or assignee.
#[track_caller]
pub(crate) fn spec(channel_path: &str, text: &str) -> NewTaskSpec {
    NewTaskSpec {
        key: None,
        channel: channel(channel_path),
        text: text.to_owned(),
        labels: vec![],
        depends_on: vec![],
        assignee: None,
    }
}

/// A task in `eng` named `key` in its batch, depending on the batch tasks `needs`.
#[track_caller]
pub(crate) fn keyed_spec(key: &str, needs: &[&str]) -> NewTaskSpec {
    let mut s = spec("eng", &format!("task {key}"));
    s.key = Some(key.to_owned());
    s.depends_on = needs
        .iter()
        .map(|k| TaskRef::Key((*k).to_owned()))
        .collect();
    s
}

/// A spec depending on existing tasks.
#[track_caller]
pub(crate) fn after(text: &str, deps: &[&Task]) -> NewTaskSpec {
    let mut s = spec("eng", text);
    s.depends_on = deps.iter().map(|t| TaskRef::Id(t.id.clone())).collect();
    s
}

/// Creates one task on `board`, failing `scenario` on error.
#[track_caller]
pub(crate) fn create_one<'a, S: TaskStore>(
    store: &'a S,
    board: &'a BoardId,
    by: &'a Actor,
    spec: NewTaskSpec,
    scenario: &'a str,
) -> impl std::future::Future<Output = Task> + 'a {
    let caller = Location::caller();
    async move {
        let mut tasks = ok_from(
            caller,
            store.create_tasks(board, by, vec![spec], None, NOW).await,
            format_args!("{scenario}: create"),
        );
        match (tasks.pop(), tasks.is_empty()) {
            (Some(task), true) => task,
            _ => fail(format_args!(
                "{scenario}: one task back (called at {caller})"
            )),
        }
    }
}

/// Runs `action` by `by` at `now` with no note or audit row, failing `scenario` on error.
#[track_caller]
pub(crate) fn act_ok<'a, S: TaskStore>(
    store: &'a S,
    board: &'a BoardId,
    task: &'a Task,
    by: &'a Actor,
    action: TaskAction,
    now: i64,
    scenario: &'a str,
) -> impl std::future::Future<Output = Task> + 'a {
    let caller = Location::caller();
    async move {
        ok_from(
            caller,
            store
                .act(board, &task.id, by, TaskChange::plain(action), now)
                .await,
            format_args!("{scenario}: act"),
        )
    }
}

/// Claims the next task for `by` at `now`, which must exist.
#[track_caller]
pub(crate) fn claim_ok<'a, S: TaskStore>(
    store: &'a S,
    board: &'a BoardId,
    by: &'a Actor,
    now: i64,
    scenario: &'a str,
) -> impl std::future::Future<Output = Task> + 'a {
    let caller = Location::caller();
    async move {
        let claimed = ok_from(
            caller,
            store
                .claim_next(board, by, &TaskFilter::default(), LEASE, now, None)
                .await,
            format_args!("{scenario}: claim"),
        );
        claimed.unwrap_or_else(|| fail(format_args!("{scenario}: nothing to claim (at {caller})")))
    }
}

/// The board head now.
pub(crate) async fn head_of<S: TaskStore>(
    store: &S,
    board: &BoardId,
    scenario: &str,
) -> Option<Cursor> {
    ok(store.head(board).await, format_args!("{scenario}: head"))
}

/// Every event after `cursor` (all of them when `None`).
pub(crate) async fn events_since<S: TaskStore>(
    store: &S,
    board: &BoardId,
    cursor: Option<&Cursor>,
    scenario: &str,
) -> Vec<Event> {
    ok(
        store
            .events_after(board, cursor, &EventFilter::default(), 500)
            .await,
        format_args!("{scenario}: events"),
    )
}

/// The kinds of the events after `cursor`.
pub(crate) async fn kinds_since<S: TaskStore>(
    store: &S,
    board: &BoardId,
    cursor: Option<&Cursor>,
    scenario: &str,
) -> Vec<EventKind> {
    events_since(store, board, cursor, scenario)
        .await
        .into_iter()
        .map(|e| e.kind)
        .collect()
}

/// The task as stored now.
pub(crate) async fn reload<S: TaskStore>(
    store: &S,
    board: &BoardId,
    task: &Task,
    scenario: &str,
) -> Task {
    ok(
        store.get_task(board, &task.id).await,
        format_args!("{scenario}: get_task"),
    )
}

/// Checks that `board`'s whole chain verifies up to its head.
pub(crate) async fn chain_ok<S: TaskStore>(store: &S, board: &BoardId, scenario: &str) {
    let head = head_of(store, board, scenario).await;
    let checked = head.map_or(0, |c| ok(c.seq(), format_args!("{scenario}: head seq")));
    assert_eq!(
        store.verify_chain(board).await,
        Ok(crate::support::valid_chain(checked)),
        "{scenario}: the chain verifies"
    );
}

/// Every task of `board`, by pages.
pub(crate) async fn all_tasks<S: TaskStore>(
    store: &S,
    board: &BoardId,
    scenario: &str,
) -> Vec<Task> {
    let mut page = TaskFilter {
        limit: stigmer_store::TASK_LIST_MAX_LIMIT,
        ..TaskFilter::default()
    };
    let mut all: Vec<Task> = Vec::new();
    loop {
        let got = ok(
            store.list_tasks(board, &page).await,
            format_args!("{scenario}: list"),
        );
        let Some(last) = got.last() else {
            return all;
        };
        page.after = Some(last.id.clone());
        all.extend(got);
    }
}
