//! No error answer repeats what the client sent (AGENTS.md: message text is untrusted, and a
//! server message a client shows must not carry attacker text). Network mode; the local-mode
//! routes are covered by `invalid_input_is_never_echoed` in `api.rs`. Each bad value holds
//! MARKER; the answer is a 4xx that names the field or rule and never the value.

mod common;

use axum::body::Body;
use axum::http::{Method, Request};
use common::*;
use serde_json::{json, Value};
use stigmer_core::Role;

const MARKER: &str = "ZQMARKER7";

fn req(method: Method, uri: &str, token: Option<&str>, body: Option<Value>) -> Request<Body> {
    request(method, uri, token, body.as_ref())
}

/// A request with `body` sent as raw bytes, JSON or not.
fn raw(method: Method, uri: &str, token: &str, body: String) -> Request<Body> {
    let mut r = request(method, uri, Some(token), None);
    r.headers_mut()
        .insert("content-type", "application/json".parse().unwrap());
    *r.body_mut() = Body::from(body);
    r
}

#[tokio::test]
async fn network_refusals_never_echo_client_input() {
    let net = network().await;
    let root = instance_token(&net.store).await;
    let main = board("main");
    let admin = member_token(&net.store, &main, "ann", Role::Admin).await;
    let browser = sign_in(&net, &admin).await;
    let lower = MARKER.to_lowercase();
    let post_uri = "/v1/boards/main/messages";
    let tasks = "/v1/boards/main/tasks";
    let task = one_task(&net.app, &admin, "brief").await;
    let task_id = task["id"].as_str().unwrap().to_owned();
    let cases: Vec<(&str, Request<Body>, &str)> = vec![
        (
            "member name not a name",
            req(
                Method::DELETE,
                &format!("/v1/boards/main/members/{MARKER}"),
                Some(&admin),
                None,
            ),
            "member",
        ),
        (
            "member name unknown",
            req(
                Method::DELETE,
                &format!("/v1/boards/main/members/{lower}"),
                Some(&admin),
                None,
            ),
            "member",
        ),
        (
            "token id not an id",
            req(
                Method::DELETE,
                &format!("/v1/boards/main/tokens/{MARKER}"),
                Some(&admin),
                None,
            ),
            "token",
        ),
        (
            "invite bad kind",
            req(
                Method::POST,
                "/v1/boards/main/invites",
                Some(&admin),
                Some(json!({"kind": MARKER, "role": "member"})),
            ),
            "body",
        ),
        (
            "invite bad role",
            req(
                Method::POST,
                "/v1/boards/main/invites",
                Some(&admin),
                Some(json!({"kind": "agent", "role": MARKER})),
            ),
            "body",
        ),
        (
            "invite extra field",
            req(
                Method::POST,
                "/v1/boards/main/invites",
                Some(&admin),
                Some(json!({"kind": "agent", "role": "member", MARKER: 1})),
            ),
            "body",
        ),
        (
            "archive bad board",
            req(
                Method::POST,
                &format!("/v1/boards/{MARKER}/archive"),
                Some(&root),
                None,
            ),
            "board",
        ),
        (
            "archive unknown board",
            req(
                Method::POST,
                &format!("/v1/boards/{lower}/archive"),
                Some(&root),
                None,
            ),
            "board",
        ),
        (
            "read bad board",
            req(
                Method::GET,
                &format!("/v1/boards/{MARKER}"),
                Some(&root),
                None,
            ),
            "board",
        ),
        (
            "join bad invite",
            req(
                Method::POST,
                "/v1/join",
                None,
                Some(json!({"invite": MARKER, "name": "joe"})),
            ),
            "credentials",
        ),
        (
            "join extra field",
            req(
                Method::POST,
                "/v1/join",
                None,
                Some(json!({"invite": "x", "name": "joe", MARKER: 1})),
            ),
            "join request",
        ),
        (
            "sign-in bad token",
            req(
                Method::POST,
                "/v1/session",
                None,
                Some(json!({"token": MARKER})),
            ),
            "credentials",
        ),
        (
            "sign-in extra field",
            req(
                Method::POST,
                "/v1/session",
                None,
                Some(json!({"token": "x", MARKER: 1})),
            ),
            "session request",
        ),
        (
            "bad percent-encoding in a path",
            req(
                Method::GET,
                &format!("/v1/boards/main/threads/%FF{MARKER}"),
                Some(&admin),
                None,
            ),
            "path",
        ),
        (
            "task create bad channel",
            req(
                Method::POST,
                tasks,
                Some(&admin),
                Some(json!({"tasks": [{"channel": MARKER, "text": "x"}]})),
            ),
            "channel",
        ),
        (
            "task create extra field",
            req(
                Method::POST,
                tasks,
                Some(&admin),
                Some(json!({"tasks": [], MARKER: 1})),
            ),
            "body",
        ),
        (
            "task list bad state",
            req(
                Method::GET,
                &format!("{tasks}?state={MARKER}"),
                Some(&admin),
                None,
            ),
            "state",
        ),
        (
            "task list unknown parameter",
            req(
                Method::GET,
                &format!("{tasks}?{MARKER}=1"),
                Some(&admin),
                None,
            ),
            "parameter",
        ),
        (
            "task claim bad channel",
            req(
                Method::POST,
                &format!("{tasks}/claim"),
                Some(&admin),
                Some(json!({"filter": {"channel": MARKER}})),
            ),
            "channel",
        ),
        (
            "task act bad body",
            req(
                Method::POST,
                &format!("{tasks}/{task_id}/heartbeat"),
                Some(&admin),
                Some(json!({"epoch": MARKER})),
            ),
            "body",
        ),
        (
            "task act unknown task",
            req(
                Method::POST,
                &format!("{tasks}/{MARKER}/heartbeat"),
                Some(&admin),
                Some(json!({"epoch": 1})),
            ),
            "task",
        ),
        (
            "413 body",
            raw(
                Method::POST,
                post_uri,
                &admin,
                format!(
                    "{{\"channel\": \"eng\", \"text\": \"{}\"}}",
                    MARKER.repeat(40_000)
                ),
            ),
            "too large",
        ),
        (
            "404 fallback",
            req(Method::GET, &format!("/v1/{MARKER}"), Some(&admin), None),
            "route",
        ),
        (
            "405 fallback",
            req(
                Method::PUT,
                post_uri,
                Some(&admin),
                Some(json!({"text": MARKER})),
            ),
            "method",
        ),
        (
            "bad bearer token",
            req(Method::GET, "/v1/whoami", Some(MARKER), None),
            "credentials",
        ),
        (
            "bad cookie",
            with_cookie(req(Method::GET, "/v1/whoami", None, None), MARKER),
            "credentials",
        ),
        (
            "bad csrf header",
            with_header(cookie_post(&browser.cookie, None), "x-stigmer-csrf", MARKER),
            "request token",
        ),
    ];
    let mut failures = Vec::new();
    for (what, request, names) in cases {
        let reply = send(&net.app, request).await;
        let message = reply.json()["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let echoed = reply.body.to_lowercase().contains(&lower);
        if !reply.status.is_client_error() || echoed || !message.contains(names) {
            failures.push(format!(
                "{what}: {} {} (should name {names:?})",
                reply.status, reply.body
            ));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
