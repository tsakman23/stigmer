//! The open-task limit and listing tasks.

use stigmer_core::task::{TaskError, TaskRef, TaskState, MAX_OPEN_TASKS};
use stigmer_core::{BoardId, MessageId};
use stigmer_store::{Entity, StoreError, TaskFilter, TaskStore};

use crate::support::{channel, label, ok, principal};
use crate::tasks_support::{agent, spec, NOW};

pub(crate) async fn the_open_task_limit_is_checked_at_creation<S: TaskStore>(store: S) {
    const SCENARIO: &str = "the_open_task_limit_is_checked_at_creation";
    let main = BoardId::main();
    let lead = agent("lead");
    let mut created = Vec::new();
    while created.len() < MAX_OPEN_TASKS {
        let batch = (0..100).map(|i| spec("eng", &format!("t{i}"))).collect();
        created.extend(ok(
            store.create_tasks(&main, &lead, batch, None, NOW).await,
            SCENARIO,
        ));
    }
    let head = crate::tasks_support::head_of(&store, &main, SCENARIO).await;
    let too_many = Err(StoreError::Task(TaskError::TooMany {
        what: "open tasks",
        max: MAX_OPEN_TASKS,
    }));
    assert_eq!(
        store
            .create_tasks(&main, &lead, vec![spec("eng", "one more")], None, NOW)
            .await,
        too_many,
        "{SCENARIO}"
    );
    assert_eq!(
        crate::tasks_support::head_of(&store, &main, SCENARIO).await,
        head,
        "{SCENARIO}"
    );
    // A final task no longer counts.
    let cancel = stigmer_core::task::TaskAction::Cancel;
    crate::tasks_support::act_ok(&store, &main, &created[0], &lead, cancel, NOW, SCENARIO).await;
    ok(
        store
            .create_tasks(&main, &lead, vec![spec("eng", "one more")], None, NOW)
            .await,
        format_args!("{SCENARIO}: room for one"),
    );
}

pub(crate) async fn list_tasks_filters_and_pages_in_creation_order<S: TaskStore>(store: S) {
    const SCENARIO: &str = "list_tasks_filters_and_pages_in_creation_order";
    let main = BoardId::main();
    let lead = agent("lead");
    let mut specs = Vec::new();
    for i in 0..7 {
        let mut s = spec(if i % 2 == 0 { "eng/db" } else { "ops" }, &format!("t{i}"));
        if i % 3 == 0 {
            s.labels = vec![label("area", "db"), label("prio", "high")];
        }
        if i == 5 {
            s.assignee = Some(principal("bob"));
        }
        specs.push(s);
    }
    let mut waiting = spec("eng", "waits");
    waiting.depends_on = vec![TaskRef::Key("first".into())];
    specs[0].key = Some("first".into());
    specs.push(waiting);
    let tasks = ok(
        store.create_tasks(&main, &lead, specs, None, NOW).await,
        SCENARIO,
    );
    let ids =
        |list: Vec<stigmer_core::task::Task>| list.into_iter().map(|t| t.id).collect::<Vec<_>>();
    let pick = |idx: &[usize]| idx.iter().map(|&i| tasks[i].id.clone()).collect::<Vec<_>>();
    let list = |filter: TaskFilter| {
        let store = &store;
        let main = &main;
        async move { ids(ok(store.list_tasks(main, &filter).await, SCENARIO)) }
    };
    let all = TaskFilter {
        limit: 100,
        ..TaskFilter::default()
    };
    assert_eq!(
        list(all.clone()).await,
        pick(&[0, 1, 2, 3, 4, 5, 6, 7]),
        "{SCENARIO}: all"
    );
    let by_channel = TaskFilter {
        channel_prefix: Some(channel("eng")),
        ..all.clone()
    };
    assert_eq!(
        list(by_channel).await,
        pick(&[0, 2, 4, 6, 7]),
        "{SCENARIO}: channel"
    );
    let by_labels = TaskFilter {
        labels: vec![label("prio", "high"), label("area", "db")],
        ..all.clone()
    };
    assert_eq!(
        list(by_labels).await,
        pick(&[0, 3, 6]),
        "{SCENARIO}: every label"
    );
    let by_assignee = TaskFilter {
        assignee: Some(principal("bob")),
        ..all.clone()
    };
    assert_eq!(list(by_assignee).await, pick(&[5]), "{SCENARIO}: assignee");
    let by_state = TaskFilter {
        states: vec![TaskState::Waiting],
        ..all.clone()
    };
    assert_eq!(list(by_state).await, pick(&[7]), "{SCENARIO}: state");

    let mut seen = Vec::new();
    let mut page = TaskFilter {
        limit: 3,
        ..TaskFilter::default()
    };
    loop {
        let got = list(page.clone()).await;
        let Some(last) = got.last().cloned() else {
            break;
        };
        assert!(got.len() <= 3, "{SCENARIO}: page size");
        seen.extend(got);
        page.after = Some(last);
    }
    assert_eq!(
        seen,
        pick(&[0, 1, 2, 3, 4, 5, 6, 7]),
        "{SCENARIO}: pages cover each task once"
    );
    let zero = TaskFilter {
        limit: 0,
        ..TaskFilter::default()
    };
    assert_eq!(list(zero).await.len(), 1, "{SCENARIO}: limit clamps to 1");
    let unknown = ok(MessageId::generate(), SCENARIO);
    let bad_after = TaskFilter {
        after: Some(unknown.clone()),
        ..all
    };
    assert_eq!(
        store.list_tasks(&main, &bad_after).await,
        Err(StoreError::NotFound {
            entity: Entity::Task,
            id: unknown.to_string()
        }),
        "{SCENARIO}: an unknown after"
    );
}
