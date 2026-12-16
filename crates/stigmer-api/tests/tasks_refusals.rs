//! Task route refusals: a bad batch, an unknown task or board, an archived board.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{json, Value};
use stigmer_core::Role;
use stigmer_store::Store;

async fn count(net: &Net, token: &str) -> usize {
    let reply = get(net, "/v1/boards/main/tasks", token).await;
    reply.json()["tasks"].as_array().unwrap().len()
}

#[tokio::test]
async fn batch_refusals_are_plain_400s_and_write_nothing() {
    let net = network().await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let bridge = member_token(&net.store, &board("main"), "intake", Role::Bridge).await;
    let unknown = "msg_0123456789abcdef01234567";
    let many: Vec<Value> = (0..101)
        .map(|i| json!({"channel": "eng", "text": format!("t{i}")}))
        .collect();
    let cases = [
        (
            "a cycle",
            json!({"tasks": [
            {"key": "a", "channel": "eng", "text": "a", "needs": ["b"]},
            {"key": "b", "channel": "eng", "text": "b", "needs": ["a"]}]}),
        ),
        (
            "itself",
            json!({"tasks": [{"key": "a", "channel": "eng", "text": "a", "needs": ["a"]}]}),
        ),
        (
            "an unknown id",
            json!({"tasks": [{"channel": "eng", "text": "a", "needs": [unknown]}]}),
        ),
        (
            "an unknown key",
            json!({"tasks": [{"channel": "eng", "text": "a", "needs": ["nope"]}]}),
        ),
        (
            "a bridge assignee",
            json!({"tasks": [{"channel": "eng", "text": "a", "for": "intake"}]}),
        ),
        (
            "a stranger",
            json!({"tasks": [{"channel": "eng", "text": "a", "for": "nobody"}]}),
        ),
        ("too many", json!({"tasks": many})),
        ("none", json!({"tasks": []})),
        (
            "no text",
            json!({"tasks": [{"channel": "eng", "text": ""}]}),
        ),
        (
            "a bad key",
            json!({"tasks": [{"key": "Big Key", "channel": "eng", "text": "a"}]}),
        ),
        (
            "33 deps",
            json!({"tasks": [{"channel": "eng", "text": "a",
            "needs": (0..33).map(|i| format!("k{i}")).collect::<Vec<_>>()}]}),
        ),
        ("no channel", json!({"tasks": [{"text": "a"}]})),
    ];
    for (what, body) in cases {
        let reply = create(&net.app, &ann, &body).await;
        assert_refused(&reply, StatusCode::BAD_REQUEST, "invalid_input");
        assert!(
            reply.json()["error"]["message"]
                .as_str()
                .is_some_and(|m| !m.is_empty()),
            "{what}"
        );
    }
    let cancelled = one_task(&net.app, &bridge, "dropped").await;
    assert_eq!(
        act(&net.app, &bridge, &cancelled["id"], "cancel", json!({}))
            .await
            .status,
        StatusCode::OK
    );
    let on_cancelled =
        json!({"tasks": [{"channel": "eng", "text": "a", "needs": [cancelled["id"]]}]});
    assert_refused(
        &create(&net.app, &ann, &on_cancelled).await,
        StatusCode::BAD_REQUEST,
        "invalid_input",
    );
    assert_eq!(count(&net, &ann).await, 1, "only the cancelled task exists");
}

#[tokio::test]
async fn unknown_tasks_and_boards_are_the_same_404s() {
    let net = network().await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let unknown = "msg_0123456789abcdef01234567";
    let no_task = r#"{"error":{"code":"not_found","message":"no such task"}}"#;
    for id in [unknown, "not-an-id", "%3Cb%3E"] {
        assert_eq!(
            get(&net, &format!("/v1/boards/main/tasks/{id}"), &ann)
                .await
                .body,
            no_task
        );
        let uri = format!("/v1/boards/main/tasks/{id}/complete");
        let reply = send(
            &net.app,
            request(Method::POST, &uri, Some(&ann), Some(&json!({"epoch": 1}))),
        )
        .await;
        assert_eq!(reply.body, no_task, "{id}");
    }
    // `after` is a paging parameter: unknown or malformed, it is a plain 400, not a 404.
    for after in [unknown, "not-an-id", "%3Cb%3E"] {
        let reply = get(&net, &format!("/v1/boards/main/tasks?after={after}"), &ann).await;
        assert_refused(&reply, StatusCode::BAD_REQUEST, "invalid_input");
        assert_eq!(
            reply.json()["error"]["message"],
            "after must be the id of a task on this board"
        );
    }
    let other_board = get(&net, "/v1/boards/other/tasks", &ann).await;
    let other_thread = get(&net, "/v1/boards/other/channels?prefix=eng", &ann).await;
    assert_eq!(other_board.status, StatusCode::NOT_FOUND);
    assert_eq!(
        other_board.body, other_thread.body,
        "the same 404 as any board route"
    );
}

#[tokio::test]
async fn an_archived_board_refuses_task_writes_and_still_reads() {
    let net = network().await;
    let team = board("team");
    net.store
        .create_board(&team, None, audit(SecurityEventKind::BoardCreated, NOW))
        .await
        .unwrap();
    let ann = member_token(&net.store, &team, "ann", Role::Admin).await;
    let created = send(
        &net.app,
        request(
            Method::POST,
            &tasks_uri("team"),
            Some(&ann),
            Some(&json!({"tasks": [{"channel": "eng", "text": "a"}]})),
        ),
    )
    .await;
    let id = created.json()["tasks"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    net.store
        .archive_board(&team, audit(SecurityEventKind::BoardArchived, NOW))
        .await
        .unwrap();
    let again = send(
        &net.app,
        request(
            Method::POST,
            &tasks_uri("team"),
            Some(&ann),
            Some(&json!({"tasks": [{"channel": "eng", "text": "b"}]})),
        ),
    )
    .await;
    assert_refused(&again, StatusCode::CONFLICT, "board_archived");
    let claimed = send(
        &net.app,
        request(
            Method::POST,
            "/v1/boards/team/tasks/claim",
            Some(&ann),
            None,
        ),
    )
    .await;
    assert_refused(&claimed, StatusCode::CONFLICT, "board_archived");
    let cancel = send(
        &net.app,
        request(
            Method::POST,
            &format!("/v1/boards/team/tasks/{id}/cancel"),
            Some(&ann),
            None,
        ),
    )
    .await;
    assert_refused(&cancel, StatusCode::CONFLICT, "board_archived");
    let read = get(&net, &format!("/v1/boards/team/tasks/{id}"), &ann).await;
    assert_eq!(read.json()["state"], "ready", "{}", read.body);
}
