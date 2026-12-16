//! Helpers for the task route tests.

use std::time::Duration;

use axum::http::{Method, StatusCode};
use axum::Router;
use serde_json::{json, Value};
use stigmer_core::{BoardId, Principal, PrincipalKind, Role};
use stigmer_store::{CredentialScope, IdentityStore};

use super::{credential_in, request, send, Reply, DAY, NOW};

/// Makes `name` a member of `on` with `role` and `kind`, and returns a fresh token for them.
pub async fn member_of_kind<S: IdentityStore>(
    store: &S,
    on: &BoardId,
    name: &str,
    kind: PrincipalKind,
    role: Role,
) -> String {
    let principal = Principal::new(name).unwrap();
    store
        .add_member(on, &principal, kind, role, NOW)
        .await
        .unwrap();
    credential_in(store, CredentialScope::Board(on.clone()), name, NOW + DAY).await
}

pub fn tasks_uri(on: &str) -> String {
    format!("/v1/boards/{on}/tasks")
}

/// `POST /v1/boards/main/tasks` with `body`.
pub async fn create(app: &Router, token: &str, body: &Value) -> Reply {
    send(
        app,
        request(Method::POST, &tasks_uri("main"), Some(token), Some(body)),
    )
    .await
}

/// Creates one ready task in `eng` with `text` and returns its JSON.
pub async fn one_task(app: &Router, token: &str, text: &str) -> Value {
    let reply = create(
        app,
        token,
        &json!({"tasks": [{"channel": "eng", "text": text}]}),
    )
    .await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
    reply.json()["tasks"][0].clone()
}

/// `POST /v1/boards/main/tasks/{id}/{verb}` with `body`.
pub async fn act(app: &Router, token: &str, id: &Value, verb: &str, body: Value) -> Reply {
    let uri = format!("/v1/boards/main/tasks/{}/{verb}", id.as_str().unwrap());
    send(app, request(Method::POST, &uri, Some(token), Some(&body))).await
}

/// `POST /v1/boards/main/tasks/claim` with `body`.
pub async fn claim(app: &Router, token: &str, body: Value) -> Reply {
    send(
        app,
        request(
            Method::POST,
            "/v1/boards/main/tasks/claim",
            Some(token),
            Some(&body),
        ),
    )
    .await
}

/// Asserts the status and the error code of a refusal.
pub fn assert_refused(reply: &Reply, status: StatusCode, code: &str) {
    assert_eq!(reply.status, status, "{}", reply.body);
    assert_eq!(reply.json()["error"]["code"], code, "{}", reply.body);
}

/// Waits until `reached` holds, polling between yields; panics after an upper bound.
pub async fn until(what: &str, mut reached: impl FnMut() -> bool) {
    let done = tokio::time::timeout(Duration::from_secs(30), async {
        while !reached() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await;
    assert!(done.is_ok(), "never reached: {what}");
}

/// Every task route, as (method, uri, body), on a task `id` of board `main`.
pub fn task_routes(id: &str) -> Vec<(Method, String, Option<Value>)> {
    let on = |verb: &str| format!("/v1/boards/main/tasks/{id}/{verb}");
    vec![
        (
            Method::POST,
            tasks_uri("main"),
            Some(json!({"tasks": [{"channel": "eng", "text": "t"}]})),
        ),
        (Method::GET, tasks_uri("main"), None),
        (Method::GET, format!("/v1/boards/main/tasks/{id}"), None),
        (
            Method::POST,
            "/v1/boards/main/tasks/claim".to_owned(),
            Some(json!({})),
        ),
        (Method::POST, on("heartbeat"), Some(json!({"epoch": 1}))),
        (Method::POST, on("complete"), Some(json!({"epoch": 1}))),
        (Method::POST, on("fail"), Some(json!({"epoch": 1}))),
        (
            Method::POST,
            on("block"),
            Some(json!({"epoch": 1, "reason": "needs_input"})),
        ),
        (Method::POST, on("release"), Some(json!({"epoch": 1}))),
        (Method::POST, on("unblock"), Some(json!({}))),
        (Method::POST, on("assign"), Some(json!({"to": null}))),
        (Method::POST, on("cancel"), Some(json!({}))),
    ]
}
