//! Task routes used from a browser session: reads need only the cookie, every write also needs
//! the session's request token (`X-Stigmer-Csrf`, ADR 0018), pinned route by route.

mod common;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use common::*;
use serde_json::{json, Value};
use stigmer_core::Role;

const NO_TOKEN: &str = "missing or wrong request token";

#[tokio::test]
async fn a_browser_session_needs_its_request_token_for_task_writes() {
    let net = network().await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let browser = sign_in(&net, &ann).await;
    let id = one_task(&net.app, &ann, "t").await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for (method, uri, body) in task_routes(&id) {
        let bare = with_cookie(
            request(method.clone(), &uri, None, body.as_ref()),
            &browser.cookie,
        );
        let reply = send(&net.app, bare).await;
        if method == Method::GET {
            assert_eq!(reply.status, StatusCode::OK, "{uri}: {}", reply.body);
            continue;
        }
        assert_refused(&reply, StatusCode::FORBIDDEN, "forbidden");
        assert_eq!(
            reply.json()["error"]["message"],
            "missing or wrong request token"
        );
    }
    let req = with_cookie(
        request(
            Method::POST,
            &tasks_uri("main"),
            None,
            Some(&json!({"tasks": [{"channel": "eng", "text": "b"}]})),
        ),
        &browser.cookie,
    );
    let reply = send(&net.app, with_header(req, "x-stigmer-csrf", &browser.csrf)).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
}

/// A cookie POST to `uri`, with the request token when `csrf` is given.
fn cookie_write(browser: &Browser, uri: &str, body: &Value, csrf: bool) -> Request<Body> {
    let req = with_cookie(
        request(Method::POST, uri, None, Some(body)),
        &browser.cookie,
    );
    if csrf {
        with_header(req, "x-stigmer-csrf", &browser.csrf)
    } else {
        req
    }
}

#[tokio::test]
async fn claim_and_heartbeat_by_cookie_need_the_request_token() {
    let net = network().await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let browser = sign_in(&net, &ann).await;
    let task = one_task(&net.app, &ann, "t").await;
    let id = task["id"].as_str().unwrap();
    let claim_uri = "/v1/boards/main/tasks/claim";

    let bare = send(
        &net.app,
        cookie_write(&browser, claim_uri, &json!({}), false),
    )
    .await;
    assert_refused(&bare, StatusCode::FORBIDDEN, "forbidden");
    assert_eq!(bare.json()["error"]["message"], NO_TOKEN);
    let read = get(&net, &format!("/v1/boards/main/tasks/{id}"), &ann).await;
    assert_eq!(
        read.json()["state"],
        "ready",
        "a refused claim claims nothing"
    );
    let claimed = send(
        &net.app,
        cookie_write(&browser, claim_uri, &json!({}), true),
    )
    .await;
    assert_eq!(claimed.status, StatusCode::OK, "{}", claimed.body);
    assert_eq!(claimed.json()["task"]["claimed_by"], "ann");

    let beat_uri = format!("/v1/boards/main/tasks/{id}/heartbeat");
    let beat = json!({"epoch": 1, "lease_seconds": 600});
    let bare = send(&net.app, cookie_write(&browser, &beat_uri, &beat, false)).await;
    assert_refused(&bare, StatusCode::FORBIDDEN, "forbidden");
    assert_eq!(bare.json()["error"]["message"], NO_TOKEN);
    let beaten = send(&net.app, cookie_write(&browser, &beat_uri, &beat, true)).await;
    assert_eq!(beaten.status, StatusCode::OK, "{}", beaten.body);
    assert_eq!(beaten.json()["lease_expires_at_ms"], NOW + 600_000);
}
