//! The open-wait cap per credential: one credential (in local mode, one claimed name) can hold
//! at most `Limits::max_waits_per_credential` waiting requests, so it cannot take every slot of
//! `Limits::max_waits` from the others. Events reads and claims count against both caps.

mod common;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use common::*;
use serde_json::json;
use stigmer_api::{router, AllowAll, ApiConfig};
use stigmer_core::Role;
use stigmer_store_sqlite::SqliteStore;
use tokio::sync::watch;
use tokio::task::JoinHandle;

const EVENTS_WAIT: &str = "/v1/boards/main/events?timeout_s=300";

/// The refusal of a wait over the per-credential cap: the global cap's shape, and a message
/// that says nothing about other callers' waits.
fn assert_over_cap(reply: &Reply) {
    assert_refused(reply, StatusCode::TOO_MANY_REQUESTS, "rate_limited");
    assert_eq!(reply.headers.get("retry-after").unwrap(), "1");
    assert_eq!(
        reply.json()["error"]["message"],
        "too many open waits for this credential; retry later"
    );
}

/// Starts `send(app, req)` and returns its handle once one more wait sleeps on `main`.
async fn waiting(store: &SqliteStore, app: &axum::Router, req: Request<Body>) -> JoinHandle<Reply> {
    let before = store.waiters_for_tests(&board("main"));
    let app = app.clone();
    let handle = tokio::spawn(async move { send(&app, req).await });
    until("the request is waiting", || {
        handle.is_finished() || store.waiters_for_tests(&board("main")) > before
    })
    .await;
    assert!(!handle.is_finished(), "the request did not wait");
    handle
}

fn events_wait(token: &str) -> Request<Body> {
    request(Method::GET, EVENTS_WAIT, Some(token), None)
}

fn claim_wait(token: &str) -> Request<Body> {
    let body = json!({"wait_seconds": 300});
    request(
        Method::POST,
        "/v1/boards/main/tasks/claim",
        Some(token),
        Some(&body),
    )
}

async fn end(handles: Vec<JoinHandle<Reply>>) {
    for h in handles {
        h.abort();
        assert!(h.await.err().is_some_and(|e| e.is_cancelled()));
    }
}

#[tokio::test]
async fn one_credential_at_its_cap_is_refused_while_another_still_waits() {
    let net = network().await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let bob = member_token(&net.store, &board("main"), "bob", Role::Member).await;
    // The default cap is 16: ann fills it with events waits and claims alike.
    let mut held = Vec::new();
    for i in 0..16 {
        let req = if i % 2 == 0 {
            events_wait(&ann)
        } else {
            claim_wait(&ann)
        };
        held.push(waiting(&net.store, &net.app, req).await);
    }
    assert_over_cap(&send(&net.app, events_wait(&ann)).await);
    assert_over_cap(&send(&net.app, claim_wait(&ann)).await);
    // Reads and claims that do not wait need no slot.
    let read = get(&net, "/v1/boards/main/events?timeout_s=0", &ann).await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);
    assert_eq!(
        claim(&net.app, &ann, json!({})).await.body,
        r#"{"task":null}"#
    );
    // Another credential still gets slots, for both kinds of wait.
    let bobs = vec![
        waiting(&net.store, &net.app, events_wait(&bob)).await,
        waiting(&net.store, &net.app, claim_wait(&bob)).await,
    ];
    // The refused requests held nothing: one of ann's waits ends and exactly one more fits.
    let first = held.remove(0);
    end(vec![first]).await;
    held.push(waiting(&net.store, &net.app, claim_wait(&ann)).await);
    assert_over_cap(&send(&net.app, events_wait(&ann)).await);
    end(held).await;
    end(bobs).await;
    assert_eq!(net.store.waiters_for_tests(&board("main")), 0);
}

#[tokio::test]
async fn the_global_cap_still_applies_below_the_per_credential_one() {
    let net = network_with(stigmer_api::RoleAuthorize, |c| c.limits.max_waits = 2).await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let bob = member_token(&net.store, &board("main"), "bob", Role::Member).await;
    let held = vec![
        waiting(&net.store, &net.app, events_wait(&ann)).await,
        waiting(&net.store, &net.app, claim_wait(&ann)).await,
    ];
    // Every slot is taken: bob gets the global refusal, not the per-credential one.
    let reply = send(&net.app, events_wait(&bob)).await;
    assert_refused(&reply, StatusCode::TOO_MANY_REQUESTS, "rate_limited");
    assert_eq!(
        reply.json()["error"]["message"],
        "too many requests; retry later"
    );
    end(held).await;
    end(vec![waiting(&net.store, &net.app, events_wait(&bob)).await]).await;
}

#[tokio::test]
async fn a_browser_session_counts_against_its_token() {
    let net = network_with(stigmer_api::RoleAuthorize, |c| {
        c.limits.max_waits_per_credential = 1;
    })
    .await;
    let ann = member_token(&net.store, &board("main"), "ann", Role::Member).await;
    let browser = sign_in(&net, &ann).await;
    let held = waiting(&net.store, &net.app, events_wait(&ann)).await;
    let reply = send(&net.app, cookie_get(EVENTS_WAIT, &browser.cookie)).await;
    assert_over_cap(&reply);
    end(vec![held]).await;
}

fn local_wait(as_name: Option<&str>) -> Request<Body> {
    let mut req = request(Method::GET, EVENTS_WAIT, None, None);
    if let Some(name) = as_name {
        req.headers_mut()
            .insert("x-stigmer-as", name.parse().unwrap());
    }
    req
}

#[tokio::test]
async fn in_local_mode_each_claimed_name_has_its_own_cap() {
    let store = Arc::new(SqliteStore::open_memory().await.unwrap());
    let (_tx, rx) = watch::channel(false);
    let mut config = ApiConfig::local();
    config.limits.max_waits_per_credential = 1;
    let app = router(Arc::clone(&store), AllowAll, rx, config);
    let alice = waiting(&store, &app, local_wait(Some("alice"))).await;
    assert_over_cap(&send(&app, local_wait(Some("alice"))).await);
    let others = vec![
        waiting(&store, &app, local_wait(Some("bob"))).await,
        // No name is `anonymous`, a name of its own.
        waiting(&store, &app, local_wait(None)).await,
    ];
    assert_over_cap(&send(&app, local_wait(Some("anonymous"))).await);
    end(vec![alice]).await;
    end(others).await;
}
