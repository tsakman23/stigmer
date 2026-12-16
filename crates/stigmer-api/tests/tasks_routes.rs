//! The task routes in network mode: create, list, read, act, and every error answer.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{json, Value};
use stigmer_core::Role;
use stigmer_store::Store;

const TASK_FIELDS: [&str; 16] = [
    "id",
    "channel",
    "state",
    "block_reason",
    "creator",
    "creator_kind",
    "assignee",
    "claimed_by",
    "claim_epoch",
    "lease_expires_at_ms",
    "expiries",
    "depends_on",
    "labels",
    "revision",
    "created_at_ms",
    "updated_at_ms",
];

async fn list(net: &Net, token: &str, query: &str) -> Vec<Value> {
    let reply = get(net, &format!("/v1/boards/main/tasks{query}"), token).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    reply.json()["tasks"].as_array().unwrap().clone()
}

fn ids(tasks: &[Value]) -> Vec<Value> {
    tasks.iter().map(|t| t["id"].clone()).collect()
}

#[tokio::test]
async fn a_batch_is_created_listed_and_read_without_its_text() {
    let net = network().await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    member_token(&net.store, &board("main"), "bob", Role::Member).await;
    let body = json!({"tasks": [
        {"key": "build", "channel": "eng/ci", "text": "build it", "labels": [{"key": "area", "value": "ci"}]},
        {"channel": "ops", "text": "ship it", "needs": ["build"], "for": "bob"},
    ]});
    let reply = create(&net.app, &ann, &body).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
    let tasks = reply.json()["tasks"].as_array().unwrap().clone();
    let (build, ship) = (&tasks[0], &tasks[1]);
    let mut keys: Vec<&str> = build
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    let mut expected = TASK_FIELDS.to_vec();
    expected.sort_unstable();
    assert_eq!(keys, expected, "a task carries its state, never its text");
    assert_eq!(build["state"], "ready");
    assert_eq!(
        (build["creator"].as_str(), build["creator_kind"].as_str()),
        (Some("ann"), Some("human"))
    );
    assert_eq!(build["labels"], json!([{"key": "area", "value": "ci"}]));
    assert_eq!(ship["state"], "waiting");
    assert_eq!(ship["depends_on"], json!([build["id"]]));
    assert_eq!(ship["assignee"], "bob");

    // The brief is the thread's root message.
    let thread = get(
        &net,
        &format!("/v1/boards/main/threads/{}", build["id"].as_str().unwrap()),
        &ann,
    )
    .await;
    assert_eq!(thread.json()["root"]["text"], "build it");

    let one = get(
        &net,
        &format!("/v1/boards/main/tasks/{}", ship["id"].as_str().unwrap()),
        &ann,
    )
    .await;
    assert_eq!(one.json(), *ship);
    assert_eq!(ids(&list(&net, &ann, "").await), ids(&tasks));
    assert_eq!(
        ids(&list(&net, &ann, "?state=ready").await),
        [build["id"].clone()]
    );
    assert_eq!(
        ids(&list(&net, &ann, "?state=ready&state=waiting").await).len(),
        2
    );
    assert_eq!(
        ids(&list(&net, &ann, "?channel=eng").await),
        [build["id"].clone()]
    );
    assert_eq!(
        ids(&list(&net, &ann, "?label=area=ci").await),
        [build["id"].clone()]
    );
    assert_eq!(
        ids(&list(&net, &ann, "?for=bob").await),
        [ship["id"].clone()]
    );
    // Paging: oldest first, then after the last one seen.
    assert_eq!(
        ids(&list(&net, &ann, "?limit=1").await),
        [build["id"].clone()]
    );
    let after = format!("?limit=1&after={}", build["id"].as_str().unwrap());
    assert_eq!(ids(&list(&net, &ann, &after).await), [ship["id"].clone()]);
    // Like the other read routes, `limit` is clamped to 1..=200, not refused.
    assert_eq!(list(&net, &ann, "?limit=0").await.len(), 1);
    assert_eq!(list(&net, &ann, "?limit=100000").await.len(), 2);
    for bad in ["?state=sleeping", "?stat=ready", "?limit=x", "?label=nokey"] {
        let reply = get(&net, &format!("/v1/boards/main/tasks{bad}"), &ann).await;
        assert_refused(&reply, StatusCode::BAD_REQUEST, "invalid_input");
    }
}

#[tokio::test]
async fn a_retry_with_the_same_key_returns_the_same_tasks_and_writes_nothing() {
    let net = network().await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let body = json!({"tasks": [{"channel": "eng", "text": "once"}]});
    let keyed = |body: &Value| {
        let req = request(
            Method::POST,
            "/v1/boards/main/tasks",
            Some(&ann),
            Some(body),
        );
        with_header(req, "idempotency-key", "plan-1")
    };
    let first = send(&net.app, keyed(&body)).await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.body);
    let head = net.store.head(&board("main")).await.unwrap();
    let again = send(&net.app, keyed(&body)).await;
    assert_eq!(again.status, StatusCode::CREATED, "{}", again.body);
    assert_eq!(again.json()["tasks"], first.json()["tasks"]);
    assert_eq!(
        net.store.head(&board("main")).await.unwrap(),
        head,
        "a replay records nothing"
    );
    let other = send(
        &net.app,
        keyed(&json!({"tasks": [{"channel": "eng", "text": "twice"}]})),
    )
    .await;
    assert_refused(&other, StatusCode::CONFLICT, "conflict");
    assert_eq!(list(&net, &ann, "").await.len(), 1);
}

#[tokio::test]
async fn the_holder_works_a_claim_and_stale_or_wrong_requests_get_their_codes() {
    let net = network().await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let bob = member_token(&net.store, &board("main"), "bob", Role::Member).await;
    let task = one_task(&net.app, &ann, "work").await;
    let id = &task["id"];

    let claimed = claim(&net.app, &bob, json!({"lease_seconds": 60})).await;
    assert_eq!(claimed.status, StatusCode::OK, "{}", claimed.body);
    let held = claimed.json()["task"].clone();
    assert_eq!(
        (
            held["id"].clone(),
            held["state"].clone(),
            held["claim_epoch"].clone()
        ),
        (id.clone(), json!("claimed"), json!(1))
    );
    assert_eq!(held["lease_expires_at_ms"], NOW + 60_000);
    // Nothing else is ready: a claim that does not wait answers no task.
    assert_eq!(
        claim(&net.app, &ann, json!({})).await.body,
        r#"{"task":null}"#
    );

    let beat = act(
        &net.app,
        &bob,
        id,
        "heartbeat",
        json!({"epoch": 1, "lease_seconds": 120}),
    )
    .await;
    assert_eq!(
        beat.json()["lease_expires_at_ms"],
        NOW + 120_000,
        "{}",
        beat.body
    );
    let stale = act(&net.app, &bob, id, "heartbeat", json!({"epoch": 0})).await;
    assert_refused(&stale, StatusCode::CONFLICT, "stale_claim");
    let not_holder = act(&net.app, &ann, id, "complete", json!({"epoch": 1})).await;
    assert_refused(&not_holder, StatusCode::FORBIDDEN, "forbidden");
    let wrong = act(&net.app, &ann, id, "unblock", json!({})).await;
    assert_refused(&wrong, StatusCode::CONFLICT, "wrong_state");

    let done = act(
        &net.app,
        &bob,
        id,
        "complete",
        json!({"epoch": 1, "note": "all done"}),
    )
    .await;
    assert_eq!(done.json()["state"], "done", "{}", done.body);
    // A retried complete answers the same task and changes nothing (P2).
    let again = act(
        &net.app,
        &bob,
        id,
        "complete",
        json!({"epoch": 1, "note": "all done"}),
    )
    .await;
    assert_eq!(again.json(), done.json());
    let thread = get(
        &net,
        &format!("/v1/boards/main/threads/{}", id.as_str().unwrap()),
        &ann,
    )
    .await;
    let replies = thread.json()["replies"].as_array().unwrap().clone();
    assert_eq!(replies.len(), 1, "one note, posted once: {}", thread.body);
    assert_eq!(
        (replies[0]["text"].as_str(), replies[0]["author"].as_str()),
        (Some("all done"), Some("bob"))
    );
    let cancel_done = act(&net.app, &ann, id, "cancel", json!({})).await;
    assert_refused(&cancel_done, StatusCode::CONFLICT, "wrong_state");
}

#[tokio::test]
async fn malformed_requests_are_plain_400s() {
    let net = network().await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let task = one_task(&net.app, &ann, "work").await;
    let id = &task["id"];
    for (verb, body) in [
        ("heartbeat", json!({})),
        ("complete", json!({"epoch": 1, "to": "bob"})),
        ("block", json!({"epoch": 1})),
        ("block", json!({"epoch": 1, "reason": "expired_too_often"})),
        ("block", json!({"epoch": 1, "reason": "dependency_failed"})),
        ("heartbeat", json!({"epoch": 1, "lease_seconds": 10})),
        ("heartbeat", json!({"epoch": 1, "note": "hi"})),
        ("cancel", json!({"epoch": 1})),
        ("assign", json!({})),
        ("assign", json!({"to": "Not A Name"})),
        ("release", json!({"epoch": 1, "note": ""})),
        ("release", json!({"epoch": "one"})),
    ] {
        let reply = act(&net.app, &ann, id, verb, body.clone()).await;
        assert_refused(&reply, StatusCode::BAD_REQUEST, "invalid_input");
        assert!(
            !reply.body.contains("Not A Name"),
            "{verb} {body}: {}",
            reply.body
        );
    }
    for lease in [0, 29, 3601] {
        let reply = claim(&net.app, &ann, json!({"lease_seconds": lease})).await;
        assert_refused(&reply, StatusCode::BAD_REQUEST, "invalid_input");
    }
    let unknown_verb = act(&net.app, &ann, id, "explode", json!({})).await;
    assert_refused(&unknown_verb, StatusCode::NOT_FOUND, "not_found");
}
