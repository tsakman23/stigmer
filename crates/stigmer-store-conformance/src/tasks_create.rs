//! Creating, reading and listing tasks.

use stigmer_core::task::{TaskError, TaskRef, TaskState};
use stigmer_core::{BoardId, EventKind, IdempotencyKey, MessageId, PrincipalKind};
use stigmer_store::{ConflictKind, Entity, StoreError, TaskFilter, TaskStore};

use crate::support::{board, board_created, channel, label, ok};
use crate::tasks_support::{
    after, agent, create_one, events_since, keyed_spec, kinds_since, spec, NOW,
};

pub(crate) async fn create_posts_the_brief_and_reads_back<S: TaskStore>(store: S) {
    const SCENARIO: &str = "create_posts_the_brief_and_reads_back";
    let main = BoardId::main();
    let lead = agent("lead");
    let mut s = spec("eng/ops", "build the thing");
    s.labels = vec![label("area", "db")];
    let task = create_one(&store, &main, &lead, s, SCENARIO).await;

    assert_eq!(
        task.state,
        TaskState::Ready,
        "{SCENARIO}: no dependencies, so ready"
    );
    assert_eq!(task.channel, channel("eng/ops"), "{SCENARIO}");
    assert_eq!(task.creator, lead.principal, "{SCENARIO}");
    assert_eq!(task.creator_kind, PrincipalKind::Agent, "{SCENARIO}");
    assert_eq!(task.labels, vec![label("area", "db")], "{SCENARIO}");
    assert_eq!((task.claim_epoch, task.expiries), (0, 0), "{SCENARIO}");
    assert_eq!(
        (task.created_at_ms, task.updated_at_ms),
        (NOW, NOW),
        "{SCENARIO}"
    );
    assert_eq!(task.claimed_by, None, "{SCENARIO}");
    assert_eq!(
        store.get_task(&main, &task.id).await,
        Ok(task.clone()),
        "{SCENARIO}: get"
    );

    let thread = ok(store.read_thread(&main, &task.id).await, SCENARIO);
    assert_eq!(
        thread.root.text, "build the thing",
        "{SCENARIO}: the brief is the root"
    );
    assert_eq!(thread.root.author, lead.principal, "{SCENARIO}");
    assert_eq!(thread.root.labels, task.labels, "{SCENARIO}");
    assert!(thread.replies.is_empty(), "{SCENARIO}");

    let events = events_since(&store, &main, None, SCENARIO).await;
    let kinds: Vec<_> = events.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        [
            EventKind::ThreadCreated,
            EventKind::TaskCreated,
            EventKind::TaskReady
        ],
        "{SCENARIO}: brief, created, ready"
    );
    assert_eq!(
        thread.root.seq, events[0].seq,
        "{SCENARIO}: the brief's seq is its own event's"
    );
    for e in &events {
        assert_eq!(
            (&e.message_id, &e.thread_id),
            (&task.id, &task.id),
            "{SCENARIO}"
        );
        assert_eq!(
            (&e.channel, &e.actor),
            (&task.channel, &lead.principal),
            "{SCENARIO}"
        );
    }
}

pub(crate) async fn unknown_task_or_another_boards_task_is_not_found<S: TaskStore>(store: S) {
    const SCENARIO: &str = "unknown_task_or_another_boards_task_is_not_found";
    let main = BoardId::main();
    let other = board("other");
    ok(
        store
            .create_board(&other, None, board_created(&other, NOW))
            .await,
        SCENARIO,
    );
    let task = create_one(&store, &main, &agent("lead"), spec("eng", "x"), SCENARIO).await;
    let task_missing = |id: &MessageId| {
        Err(StoreError::NotFound {
            entity: Entity::Task,
            id: id.to_string(),
        })
    };
    assert_eq!(
        store.get_task(&other, &task.id).await,
        task_missing(&task.id),
        "{SCENARIO}"
    );
    let unknown = ok(MessageId::generate(), SCENARIO);
    assert_eq!(
        store.get_task(&main, &unknown).await,
        task_missing(&unknown),
        "{SCENARIO}"
    );
    // A plain thread is not a task.
    let post = ok(
        store
            .post(crate::support::new_thread("eng", "bob", "hi"))
            .await,
        SCENARIO,
    );
    assert_eq!(
        store.get_task(&main, &post.message.id).await,
        task_missing(&post.message.id),
        "{SCENARIO}: a thread that is not a task"
    );
    let nowhere = board("nowhere");
    assert!(
        matches!(
            store.get_task(&nowhere, &task.id).await,
            Err(StoreError::NotFound {
                entity: Entity::Board,
                ..
            })
        ),
        "{SCENARIO}: unknown board"
    );
}

pub(crate) async fn a_batch_wires_keys_and_waits_on_its_dependencies<S: TaskStore>(store: S) {
    const SCENARIO: &str = "a_batch_wires_keys_and_waits_on_its_dependencies";
    let main = BoardId::main();
    let lead = agent("lead");
    let base = create_one(&store, &main, &lead, spec("eng", "base"), SCENARIO).await;
    let mut d = keyed_spec("d", &["b", "c"]);
    d.depends_on.push(TaskRef::Id(base.id.clone()));
    // `b` names `c`, which comes later in the batch.
    let batch = vec![
        keyed_spec("a", &[]),
        keyed_spec("b", &["a", "c"]),
        keyed_spec("c", &[]),
        d,
    ];
    let head = crate::tasks_support::head_of(&store, &main, SCENARIO).await;
    let tasks = ok(
        store.create_tasks(&main, &lead, batch, None, NOW).await,
        SCENARIO,
    );
    let states: Vec<_> = tasks.iter().map(|t| t.state).collect();
    assert_eq!(
        states,
        [
            TaskState::Ready,
            TaskState::Waiting,
            TaskState::Ready,
            TaskState::Waiting
        ],
        "{SCENARIO}"
    );
    assert_eq!(
        tasks[1].depends_on,
        vec![tasks[0].id.clone(), tasks[2].id.clone()],
        "{SCENARIO}"
    );
    assert_eq!(
        tasks[3].depends_on,
        vec![tasks[1].id.clone(), tasks[2].id.clone(), base.id.clone()],
        "{SCENARIO}: keys and ids, in order"
    );
    use EventKind::{TaskCreated as C, TaskReady as R, ThreadCreated as T};
    assert_eq!(
        kinds_since(&store, &main, head.as_ref(), SCENARIO).await,
        [T, C, R, T, C, T, C, R, T, C],
        "{SCENARIO}: per task in batch order"
    );
    for t in &tasks {
        assert_eq!(
            store.get_task(&main, &t.id).await.as_ref(),
            Ok(t),
            "{SCENARIO}"
        );
    }
}

pub(crate) async fn a_refused_batch_writes_nothing<S: TaskStore>(store: S) {
    const SCENARIO: &str = "a_refused_batch_writes_nothing";
    let main = BoardId::main();
    let lead = agent("lead");
    let other = board("other");
    ok(
        store
            .create_board(&other, None, board_created(&other, NOW))
            .await,
        SCENARIO,
    );
    let elsewhere = create_one(&store, &other, &lead, spec("eng", "x"), SCENARIO).await;
    let cancelled = create_one(&store, &main, &lead, spec("eng", "x"), SCENARIO).await;
    let cancel = stigmer_core::task::TaskAction::Cancel;
    crate::tasks_support::act_ok(&store, &main, &cancelled, &lead, cancel, NOW, SCENARIO).await;
    let unknown = ok(MessageId::generate(), SCENARIO);
    let head = crate::tasks_support::head_of(&store, &main, SCENARIO).await;

    let cases = vec![
        (
            vec![keyed_spec("a", &["b"]), keyed_spec("b", &["a"])],
            TaskError::Cycle,
        ),
        (
            vec![keyed_spec("a", &["a"])],
            TaskError::SelfDependency { index: 0 },
        ),
        (
            vec![spec("eng", "ok"), after("x", &[&elsewhere])],
            TaskError::BadDependency { index: 1 },
        ),
        (
            vec![after("x", &[&cancelled])],
            TaskError::BadDependency { index: 0 },
        ),
        (
            vec![{
                let mut s = spec("eng", "x");
                s.depends_on = vec![TaskRef::Id(unknown)];
                s
            }],
            TaskError::BadDependency { index: 0 },
        ),
    ];
    for (n, (batch, expected)) in cases.into_iter().enumerate() {
        let result = store.create_tasks(&main, &lead, batch, None, NOW).await;
        assert_eq!(
            result,
            Err(StoreError::Task(expected)),
            "{SCENARIO}: case {n}"
        );
    }
    assert_eq!(
        crate::tasks_support::head_of(&store, &main, SCENARIO).await,
        head,
        "{SCENARIO}: no event, no brief"
    );
    let listed = ok(
        store
            .list_tasks(
                &main,
                &TaskFilter {
                    limit: 50,
                    ..TaskFilter::default()
                },
            )
            .await,
        SCENARIO,
    );
    assert_eq!(listed.len(), 1, "{SCENARIO}: only the cancelled task");
}

pub(crate) async fn create_with_a_key_replays_and_refuses_a_changed_request<S: TaskStore>(
    store: S,
) {
    const SCENARIO: &str = "create_with_a_key_replays_and_refuses_a_changed_request";
    let main = BoardId::main();
    let lead = agent("lead");
    let key = Some(ok(IdempotencyKey::new("plan-1"), SCENARIO));
    let batch = vec![keyed_spec("a", &[]), keyed_spec("b", &["a"])];
    let first = ok(
        store
            .create_tasks(&main, &lead, batch.clone(), key.clone(), NOW)
            .await,
        SCENARIO,
    );
    let head = crate::tasks_support::head_of(&store, &main, SCENARIO).await;
    let made = kinds_since(&store, &main, None, SCENARIO).await;
    assert!(
        made.contains(&EventKind::TaskReady),
        "{SCENARIO}: the batch recorded task.ready"
    );

    let again = ok(
        store
            .create_tasks(&main, &lead, batch.clone(), key.clone(), NOW + 5)
            .await,
        SCENARIO,
    );
    assert_eq!(again, first, "{SCENARIO}: the same tasks");
    assert_eq!(
        crate::tasks_support::head_of(&store, &main, SCENARIO).await,
        head,
        "{SCENARIO}: nothing written"
    );
    let since = crate::tasks_support::events_since(&store, &main, head.as_ref(), SCENARIO).await;
    assert!(
        since.is_empty(),
        "{SCENARIO}: no new event or sequence number"
    );

    let mut changed = batch.clone();
    changed[1].text.push('!');
    assert_eq!(
        store
            .create_tasks(&main, &lead, changed, key.clone(), NOW)
            .await,
        Err(StoreError::Conflict(ConflictKind::IdempotencyKeyReused)),
        "{SCENARIO}: a changed request"
    );
    // Another creator's key is their own.
    let other = ok(
        store
            .create_tasks(&main, &agent("other"), batch, key, NOW)
            .await,
        SCENARIO,
    );
    assert_ne!(other[0].id, first[0].id, "{SCENARIO}: keys are per creator");
}
