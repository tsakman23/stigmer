//! Blocks, cancels, notes and the audit rows of admin actions.

use stigmer_core::task::{BlockReason, TaskAction, TaskError, TaskState};
use stigmer_core::{BoardId, EventKind, PrincipalKind, Role};
use stigmer_store::{IdentityStore, NewNote, SecurityEventKind, StoreError, TaskChange, TaskStore};

use crate::support::{audit, label, log_of, ok, principal};
use crate::tasks_support::{
    act_ok, actor, admin, agent, claim_ok, create_one, head_of, human, reload, spec, LEASE, NOW,
};

/// Approval, too many expiries and a failed dependency are cleared by a person only; a question
/// by the creator, an admin or any person. Bridges never unblock.
pub(crate) async fn only_a_person_clears_an_approval<S: TaskStore>(store: S) {
    const SCENARIO: &str = "only_a_person_clears_an_approval";
    let main = BoardId::main();
    let (lead, w) = (agent("lead"), agent("w"));
    for reason in [BlockReason::AwaitingApproval, BlockReason::NeedsInput] {
        let task = create_one(&store, &main, &lead, spec("eng", "x"), SCENARIO).await;
        let held = claim_ok(&store, &main, &w, NOW, SCENARIO).await;
        let block = TaskAction::Block {
            epoch: held.claim_epoch,
            reason,
        };
        let blocked = act_ok(&store, &main, &held, &w, block, NOW, SCENARIO).await;
        assert_eq!(blocked.block_reason, Some(reason), "{SCENARIO}");
        let unblock = || {
            TaskChange::plain(TaskAction::Unblock {
                dependencies: vec![],
            })
        };
        // The admin goes last: for a question it clears the block.
        let refused = [
            (agent("other"), true),
            (actor("relay", PrincipalKind::Human, Role::Bridge), true),
            (w.clone(), true),
            (admin("boss"), reason == BlockReason::AwaitingApproval),
        ];
        for (who, refuse) in refused {
            let got = store.act(&main, &task.id, &who, unblock(), NOW).await;
            if refuse {
                assert!(
                    matches!(
                        got,
                        Err(StoreError::Task(
                            TaskError::NeedsHuman | TaskError::NotAllowed
                        ))
                    ),
                    "{SCENARIO}: {reason:?} by {}: {got:?}",
                    who.principal
                );
            } else {
                assert!(got.is_ok(), "{SCENARIO}: {reason:?} by {}", who.principal);
            }
        }
        let agent_try = store
            .act(&main, &task.id, &agent("other"), unblock(), NOW)
            .await;
        if reason == BlockReason::AwaitingApproval {
            assert_eq!(
                agent_try,
                Err(StoreError::Task(TaskError::NeedsHuman)),
                "{SCENARIO}"
            );
            let cleared = ok(
                store
                    .act(&main, &task.id, &human("ann"), unblock(), NOW)
                    .await,
                SCENARIO,
            );
            assert_eq!(
                cleared.state,
                TaskState::Ready,
                "{SCENARIO}: a person clears it"
            );
        }
        let now = reload(&store, &main, &task, SCENARIO).await;
        act_ok(
            &store,
            &main,
            &now,
            &lead,
            TaskAction::Cancel,
            NOW,
            SCENARIO,
        )
        .await;
    }
}

/// Cancelling a claimed task ends the lease: the holder's next heartbeat is stale.
pub(crate) async fn cancel_ends_a_lease<S: TaskStore>(store: S) {
    const SCENARIO: &str = "cancel_ends_a_lease";
    let main = BoardId::main();
    let (lead, w) = (agent("lead"), agent("w"));
    create_one(&store, &main, &lead, spec("eng", "x"), SCENARIO).await;
    let held = claim_ok(&store, &main, &w, NOW, SCENARIO).await;
    let cancelled = act_ok(
        &store,
        &main,
        &held,
        &lead,
        TaskAction::Cancel,
        NOW,
        SCENARIO,
    )
    .await;
    assert_eq!(
        (cancelled.state, cancelled.lease_expires_at_ms),
        (TaskState::Cancelled, None),
        "{SCENARIO}"
    );
    let beat = TaskChange::plain(TaskAction::Heartbeat {
        epoch: 1,
        lease_ms: LEASE,
    });
    assert_eq!(
        store.act(&main, &held.id, &w, beat, NOW).await,
        Err(StoreError::Task(TaskError::StaleClaim)),
        "{SCENARIO}"
    );
    let again = TaskChange::plain(TaskAction::Cancel);
    assert!(
        matches!(
            store.act(&main, &held.id, &lead, again, NOW).await,
            Err(StoreError::Task(TaskError::WrongState { .. }))
        ),
        "{SCENARIO}: final"
    );
}

/// A note is a reply by the actor in the task's thread, recorded after the action's event; a
/// replay posts no second note.
pub(crate) async fn a_note_is_a_reply_in_the_tasks_thread<S: TaskStore>(store: S) {
    const SCENARIO: &str = "a_note_is_a_reply_in_the_tasks_thread";
    let main = BoardId::main();
    let (lead, w) = (agent("lead"), agent("w"));
    let task = create_one(&store, &main, &lead, spec("eng/x", "x"), SCENARIO).await;
    let held = claim_ok(&store, &main, &w, NOW, SCENARIO).await;
    let note = ok(
        NewNote::new("all done <b>".into(), vec![label("result", "ok")]),
        SCENARIO,
    );
    let change = TaskChange {
        action: TaskAction::Complete { epoch: 1 },
        note: Some(note),
        audit: None,
    };
    let head = head_of(&store, &main, SCENARIO).await;
    ok(
        store.act(&main, &held.id, &w, change.clone(), NOW).await,
        SCENARIO,
    );
    let events = crate::tasks_support::events_since(&store, &main, head.as_ref(), SCENARIO).await;
    let kinds: Vec<_> = events.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        [EventKind::TaskCompleted, EventKind::MessageReplied],
        "{SCENARIO}"
    );
    let thread = ok(store.read_thread(&main, &task.id).await, SCENARIO);
    assert_eq!(thread.replies.len(), 1, "{SCENARIO}");
    let reply = &thread.replies[0];
    assert_eq!(
        (reply.text.as_str(), &reply.author),
        ("all done <b>", &w.principal),
        "{SCENARIO}"
    );
    assert_eq!(
        (reply.labels.clone(), reply.seq),
        (vec![label("result", "ok")], events[1].seq),
        "{SCENARIO}"
    );
    assert_eq!(events[1].message_id, reply.id, "{SCENARIO}");
    assert_eq!(
        (&events[1].thread_id, &events[1].channel),
        (&task.id, &task.channel),
        "{SCENARIO}"
    );
    // The retry answers success and posts nothing.
    let head = head_of(&store, &main, SCENARIO).await;
    ok(
        store.act(&main, &held.id, &w, change, NOW + 1).await,
        SCENARIO,
    );
    assert_eq!(
        head_of(&store, &main, SCENARIO).await,
        head,
        "{SCENARIO}: replay"
    );
}

/// An admin's cancel, reassign and unblock write their audit row with the change; a refused or
/// empty change writes none.
pub(crate) async fn admin_actions_write_their_audit_row<S: TaskStore + IdentityStore>(store: S) {
    const SCENARIO: &str = "admin_actions_write_their_audit_row";
    let main = BoardId::main();
    let (lead, boss) = (
        agent("lead"),
        actor("boss", PrincipalKind::Human, Role::Admin),
    );
    let row = |kind| Some(audit(kind, Some(&main), NOW));
    let task = create_one(&store, &main, &lead, spec("eng", "x"), SCENARIO).await;
    let with = |action, kind| TaskChange {
        action,
        note: None,
        audit: row(kind),
    };
    let assign = TaskAction::Assign {
        to: Some(principal("bob")),
    };
    ok(
        store
            .act(
                &main,
                &task.id,
                &boss,
                with(assign.clone(), SecurityEventKind::TaskReassigned),
                NOW,
            )
            .await,
        SCENARIO,
    );
    // Naming the same assignee again changes nothing and writes nothing.
    ok(
        store
            .act(
                &main,
                &task.id,
                &boss,
                with(assign, SecurityEventKind::TaskReassigned),
                NOW,
            )
            .await,
        SCENARIO,
    );
    // Refused: not blocked.
    let unblock = TaskAction::Unblock {
        dependencies: vec![],
    };
    assert!(store
        .act(
            &main,
            &task.id,
            &boss,
            with(unblock, SecurityEventKind::TaskUnblocked),
            NOW
        )
        .await
        .is_err());
    // A successful unblock of someone else's task writes its row.
    let other = create_one(&store, &main, &lead, spec("eng", "y"), SCENARIO).await;
    let w = agent("w");
    let held = act_ok(
        &store,
        &main,
        &other,
        &w,
        TaskAction::Claim {
            lease_ms: crate::tasks_support::LEASE,
        },
        NOW,
        SCENARIO,
    )
    .await;
    let block = TaskAction::Block {
        epoch: held.claim_epoch,
        reason: BlockReason::AwaitingApproval,
    };
    act_ok(&store, &main, &held, &w, block, NOW, SCENARIO).await;
    let unblock = TaskAction::Unblock {
        dependencies: vec![],
    };
    let cleared = ok(
        store
            .act(
                &main,
                &other.id,
                &boss,
                with(unblock, SecurityEventKind::TaskUnblocked),
                NOW,
            )
            .await,
        SCENARIO,
    );
    assert_eq!(cleared.state, TaskState::Ready, "{SCENARIO}: unblocked");
    ok(
        store
            .act(
                &main,
                &task.id,
                &boss,
                with(TaskAction::Cancel, SecurityEventKind::TaskCancelled),
                NOW,
            )
            .await,
        SCENARIO,
    );
    let kinds: Vec<_> = log_of(&store, SCENARIO)
        .await
        .into_iter()
        .map(|r| r.kind)
        .collect();
    assert_eq!(
        kinds,
        [
            SecurityEventKind::TaskReassigned,
            SecurityEventKind::TaskUnblocked,
            SecurityEventKind::TaskCancelled
        ],
        "{SCENARIO}"
    );
}
