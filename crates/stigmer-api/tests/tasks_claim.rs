//! The claim long poll (ADR 0005) and the open-wait cap it shares with the events read, plus
//! untrusted task text: stored as given, never in an error.

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{json, Value};
use stigmer_core::Role;
use stigmer_store::IdentityStore;

/// An upper bound for a claim that must end early.
const BOUND: Duration = Duration::from_secs(20);

/// Starts a claim that waits up to `wait` seconds and returns its handle once it is waiting.
async fn waiting_claim(net: &Net, token: &str, body: Value) -> tokio::task::JoinHandle<Reply> {
    let before = net.store.waiters_for_tests(&board("main"));
    let (app, token) = (net.app.clone(), token.to_owned());
    let handle = tokio::spawn(async move { claim(&app, &token, body).await });
    until("the claim is waiting", || {
        net.store.waiters_for_tests(&board("main")) > before
    })
    .await;
    handle
}

async fn finished(handle: tokio::task::JoinHandle<Reply>) -> Reply {
    tokio::time::timeout(BOUND, handle)
        .await
        .expect("the claim ends early")
        .unwrap()
}

#[tokio::test]
async fn a_waiting_claim_takes_a_task_created_afterwards() {
    let net = network().await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let bob = member_token(&net.store, &board("main"), "bob", Role::Member).await;
    let waiting = waiting_claim(&net, &bob, json!({"wait_seconds": 300})).await;
    let task = one_task(&net.app, &ann, "new work").await;
    let reply = finished(waiting).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.json()["task"]["id"], task["id"]);
    assert_eq!(reply.json()["task"]["claimed_by"], "bob");
}

#[tokio::test]
async fn a_waiting_claim_takes_a_task_made_ready_afterwards() {
    let net = network().await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let bob = member_token(&net.store, &board("main"), "bob", Role::Member).await;
    let body = json!({"tasks": [
        {"key": "first", "channel": "eng", "text": "a"},
        {"channel": "eng", "text": "b", "needs": ["first"]}]});
    let tasks = create(&net.app, &ann, &body).await.json()["tasks"].clone();
    assert_eq!(
        claim(&net.app, &ann, json!({})).await.json()["task"]["id"],
        tasks[0]["id"]
    );
    // Only the waiting task is left: bob waits, and an unrelated post does not end his wait.
    let waiting = waiting_claim(&net, &bob, json!({"wait_seconds": 300})).await;
    let post = json!({"channel": "eng", "text": "chatter"});
    send(
        &net.app,
        request(
            Method::POST,
            "/v1/boards/main/messages",
            Some(&ann),
            Some(&post),
        ),
    )
    .await;
    act(
        &net.app,
        &ann,
        &tasks[0]["id"],
        "complete",
        json!({"epoch": 1}),
    )
    .await;
    let reply = finished(waiting).await;
    assert_eq!(reply.json()["task"]["id"], tasks[1]["id"], "{}", reply.body);
}

#[tokio::test]
async fn a_claim_that_finds_nothing_in_time_answers_no_task() {
    let net = network().await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let started = std::time::Instant::now();
    let reply = claim(
        &net.app,
        &ann,
        json!({"wait_seconds": 1, "filter": {"channel": "ops"}}),
    )
    .await;
    assert_eq!(
        (reply.status, reply.body.as_str()),
        (StatusCode::OK, r#"{"task":null}"#)
    );
    assert!(started.elapsed() >= Duration::from_secs(1));
    // A task outside the filter does not end the wait early either, and is left alone.
    let task = one_task(&net.app, &ann, "eng work").await;
    let reply = claim(
        &net.app,
        &ann,
        json!({"wait_seconds": 1, "filter": {"channel": "ops"}}),
    )
    .await;
    assert_eq!(reply.body, r#"{"task":null}"#);
    let read = get(
        &net,
        &format!("/v1/boards/main/tasks/{}", task["id"].as_str().unwrap()),
        &ann,
    )
    .await;
    assert_eq!(read.json()["state"], "ready");
}

#[tokio::test]
async fn claim_waits_share_the_open_wait_cap_and_a_dropped_one_gives_its_slot_back() {
    let net = network_with(stigmer_api::RoleAuthorize, |c| c.limits.max_waits = 1).await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let waiting = waiting_claim(&net, &ann, json!({"wait_seconds": 300})).await;
    let second = claim(&net.app, &ann, json!({"wait_seconds": 5})).await;
    assert_refused(&second, StatusCode::TOO_MANY_REQUESTS, "rate_limited");
    assert_eq!(second.headers.get("retry-after").unwrap(), "1");
    let events = get(&net, "/v1/boards/main/events?timeout_s=5", &ann).await;
    assert_refused(&events, StatusCode::TOO_MANY_REQUESTS, "rate_limited");
    // A claim that does not wait needs no slot.
    assert_eq!(
        claim(&net.app, &ann, json!({})).await.body,
        r#"{"task":null}"#
    );
    // The client goes away: its wait ends and its slot is free again.
    waiting.abort();
    assert!(waiting.await.err().is_some_and(|e| e.is_cancelled()));
    assert_eq!(net.store.waiters_for_tests(&board("main")), 0);
    let again = claim(&net.app, &ann, json!({"wait_seconds": 1})).await;
    assert_eq!(again.body, r#"{"task":null}"#);
}

#[tokio::test]
async fn a_credential_revoked_while_its_claim_waits_claims_nothing() {
    let net = network().await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let bob = member_token(&net.store, &board("main"), "bob", Role::Member).await;
    let waiting = waiting_claim(&net, &bob, json!({"wait_seconds": 300})).await;
    net.store
        .revoke_credential(&token_id(&bob), audit(SecurityEventKind::TokenRevoked, NOW))
        .await
        .unwrap();
    let task = one_task(&net.app, &ann, "not for bob").await;
    let reply = finished(waiting).await;
    assert_eq!(
        (reply.status, reply.body.as_str()),
        (StatusCode::UNAUTHORIZED, UNAUTHORIZED_BODY)
    );
    let read = get(
        &net,
        &format!("/v1/boards/main/tasks/{}", task["id"].as_str().unwrap()),
        &ann,
    )
    .await;
    assert_eq!(read.json()["state"], "ready");
}

#[tokio::test]
async fn markup_and_bidi_are_stored_as_given_and_never_echoed_in_errors() {
    let net = network().await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let sneaky = "<script>alert(1)</script>\u{202e}txt\u{200b}";
    let body = json!({"tasks": [{"channel": "eng", "text": sneaky,
        "labels": [{"key": "note", "value": sneaky}]}]});
    let task = create(&net.app, &ann, &body).await.json()["tasks"][0].clone();
    assert_eq!(task["labels"][0]["value"], sneaky);
    let id = task["id"].as_str().unwrap();
    let thread = get(&net, &format!("/v1/boards/main/threads/{id}"), &ann).await;
    assert_eq!(thread.json()["root"]["text"], sneaky);
    let long = format!("{sneaky}{}", "x".repeat(10_001));
    let refusals = [
        create(&net.app, &ann, &json!({"tasks": [{"channel": "eng", "text": "a", "labels": [{"key": sneaky, "value": "v"}]}]})).await,
        create(&net.app, &ann, &json!({"tasks": [{"channel": sneaky, "text": "a"}]})).await,
        create(&net.app, &ann, &json!({"tasks": [{"channel": "eng", "text": "a", "for": sneaky}]})).await,
        create(&net.app, &ann, &json!({"tasks": [{"channel": "eng", "text": "a", "labels": sneaky}]})).await,
        create(&net.app, &ann, &json!({"tasks": [{"channel": "eng", "text": long}]})).await,
        create(&net.app, &ann, &json!({"tasks": [{"channel": "eng", "text": "a", "needs": [sneaky]}]})).await,
        create(&net.app, &ann, &json!({"tasks": [{"key": sneaky, "channel": "eng", "text": "a"}]})).await,
        claim(&net.app, &ann, json!({"filter": {"labels": [{"key": sneaky, "value": "v"}]}})).await,
        claim(&net.app, &ann, json!({"filter": {"channel": sneaky}})).await,
        act(&net.app, &ann, &task["id"], "block", json!({"epoch": 1, "reason": sneaky})).await,
        act(&net.app, &ann, &task["id"], "assign", json!({"to": sneaky})).await,
        act(&net.app, &ann, &task["id"], "release", json!({"epoch": 1, "note": long})).await,
        act(&net.app, &ann, &task["id"], "release", json!({"epoch": 1, "note": sneaky})).await,
        get(&net, "/v1/boards/main/tasks?label=%3Cb%3E=v", &ann).await,
        get(&net, "/v1/boards/main/tasks?channel=%3Cb%3E", &ann).await,
    ];
    for reply in refusals {
        assert!(!reply.status.is_success(), "{}", reply.body);
        for piece in ["<script>", "\u{202e}", "\u{200b}", "<b>", "xxxx"] {
            assert!(
                !reply.body.contains(piece),
                "{:?} echoed: {}",
                piece,
                reply.body
            );
        }
    }
}

/// `POST /tasks/claim` with `body` and an `Idempotency-Key` header.
async fn keyed_claim(app: &axum::Router, token: &str, key: &str, body: Value) -> Reply {
    let mut req = request(
        Method::POST,
        "/v1/boards/main/tasks/claim",
        Some(token),
        Some(&body),
    );
    req.headers_mut()
        .insert("idempotency-key", key.parse().unwrap());
    send(app, req).await
}

/// A claim whose answer was lost can be asked again with its key: the same task comes back,
/// byte for byte, and the claim key never shows in the task's JSON. Without the key, or with
/// another one, the caller claims the next task.
#[tokio::test]
async fn a_keyed_claim_asked_again_answers_the_same_task() {
    let net = network().await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let bob = member_token(&net.store, &board("main"), "bob", Role::Member).await;
    let first = one_task(&net.app, &ann, "first").await;
    let second = one_task(&net.app, &ann, "second").await;
    let reply = keyed_claim(&net.app, &bob, "attempt-1", json!({})).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.json()["task"]["id"], first["id"]);
    assert!(!reply.body.contains("claim_key"), "{}", reply.body);
    assert!(!reply.body.contains("attempt-1"), "{}", reply.body);
    let again = keyed_claim(&net.app, &bob, "attempt-1", json!({})).await;
    assert_eq!((again.status, &again.body), (StatusCode::OK, &reply.body));
    let other = keyed_claim(&net.app, &bob, "attempt-2", json!({})).await;
    assert_eq!(other.json()["task"]["id"], second["id"], "{}", other.body);
}

/// A key the rules refuse is a 400 that does not repeat it; nothing is claimed.
#[tokio::test]
async fn a_malformed_claim_key_is_refused_without_echo() {
    let net = network().await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let task = one_task(&net.app, &ann, "x").await;
    let long = "k".repeat(129);
    for bad in ["has space", "semi;colon", long.as_str()] {
        let reply = keyed_claim(&net.app, &ann, bad, json!({})).await;
        assert_refused(&reply, StatusCode::BAD_REQUEST, "invalid_input");
        assert!(!reply.body.contains(bad), "{bad:?} echoed: {}", reply.body);
    }
    let read = get(
        &net,
        &format!("/v1/boards/main/tasks/{}", task["id"].as_str().unwrap()),
        &ann,
    )
    .await;
    assert_eq!(read.json()["state"], "ready");
}

/// A waiting claim with the key of a live claim answers it at once instead of waiting.
#[tokio::test]
async fn a_waiting_claim_with_a_live_key_answers_at_once() {
    let net = network().await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let bob = member_token(&net.store, &board("main"), "bob", Role::Member).await;
    let task = one_task(&net.app, &ann, "only").await;
    let held = keyed_claim(&net.app, &bob, "attempt-1", json!({})).await;
    assert_eq!(held.json()["task"]["id"], task["id"], "{}", held.body);
    let (app, bob) = (net.app.clone(), bob.clone());
    let again = tokio::spawn(async move {
        keyed_claim(&app, &bob, "attempt-1", json!({"wait_seconds": 300})).await
    });
    let reply = finished(again).await;
    assert_eq!((reply.status, &reply.body), (StatusCode::OK, &held.body));
}
