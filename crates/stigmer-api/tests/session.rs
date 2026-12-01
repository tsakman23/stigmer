//! Browser sessions (ADR 0018): sign-in, the cookie, the request token and refusals.
//!
//! No assertion message prints a session cookie, its secret or its request token.

mod common;

use std::sync::Arc;

use axum::http::header::{CACHE_CONTROL, SET_COOKIE};
use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{json, Value};
use stigmer_api::{router, AllowAll, ApiConfig};
use stigmer_core::{parse_session_secret, BoardId, Role};
use stigmer_store::{CredentialScope, IdentityStore, Store};
use stigmer_store_sqlite::SqliteStore;
use tokio::sync::watch;

#[tokio::test]
async fn sign_in_sets_exactly_the_cookie_attributes_and_returns_the_request_token() {
    let net = network().await;
    member_token(&net.store, &BoardId::main(), "alice", Role::Member).await;
    // A token that outlives the session limit.
    let token = credential(
        &net.store,
        CredentialScope::Board(BoardId::main()),
        "alice",
        NOW + 30 * DAY,
    )
    .await;
    let reply = send(&net.app, sign_in_request(&token)).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(
        reply.headers.get(CACHE_CONTROL).unwrap(),
        "no-store",
        "the body holds the request token"
    );
    assert!(
        !reply
            .headers
            .keys()
            .any(|k| k.as_str().starts_with("access-control-")),
        "no CORS headers: same origin only"
    );
    let browser = sign_in(&net, &token).await;
    assert!(browser.cookie.starts_with("stgs1_"));
    assert!(parse_session_secret(&browser.cookie).is_ok());
    assert_eq!(
        attributes(&browser.set_cookie),
        format!("{COOKIE_ATTRS}; Max-Age=604800")
    );
    assert!(
        browser.csrf == expected_csrf(&browser.cookie),
        "csrf is base64url(sha256(\"stigmer-csrf-v1:\" + secret))"
    );
    let body = &browser.body;
    assert_eq!(body["principal"], "alice");
    assert_eq!(body["kind"], "human");
    assert_eq!(body["role"], "member");
    assert_eq!(body["scope"], json!({"board": "main"}));
    assert_eq!(body["expires_at_ms"], NOW + 7 * DAY);
    assert!(
        !browser.body.to_string().contains(&browser.cookie),
        "the cookie value is not in the body"
    );

    // The instance credential.
    let root = instance_token(&net.store).await;
    let browser = sign_in(&net, &root).await;
    assert_eq!(browser.body["scope"], json!({"instance": true}));
    assert_eq!(browser.body["role"], Value::Null);
    assert_eq!(browser.body["principal"], "root");

    // A session never outlives its credential: Max-Age counts to the earlier expiry.
    let short = credential(
        &net.store,
        CredentialScope::Board(BoardId::main()),
        "alice",
        NOW + DAY,
    )
    .await;
    let browser = sign_in(&net, &short).await;
    assert_eq!(browser.body["expires_at_ms"], NOW + DAY);
    assert_eq!(
        attributes(&browser.set_cookie),
        format!("{COOKIE_ATTRS}; Max-Age=86400")
    );
}

#[tokio::test]
async fn a_cookie_authenticates_reads_whoami_and_the_session_route() {
    let net = network().await;
    let token = member_token(&net.store, &BoardId::main(), "alice", Role::Admin).await;
    let browser = sign_in(&net, &token).await;
    assert_eq!(events_status(&net, &browser.cookie).await, StatusCode::OK);
    let me = send(&net.app, cookie_get("/v1/whoami", &browser.cookie)).await;
    assert_eq!(me.status, StatusCode::OK);
    assert_eq!(me.json()["principal"], "alice");
    let again = send(&net.app, cookie_get("/v1/session", &browser.cookie)).await;
    assert_eq!(again.status, StatusCode::OK);
    assert_eq!(again.headers.get(CACHE_CONTROL).unwrap(), "no-store");
    assert!(again.headers.get(SET_COOKIE).is_none());
    let body = again.json();
    for field in ["principal", "kind", "role", "scope", "expires_at_ms"] {
        assert_eq!(body[field], browser.body[field], "{field}");
    }
    assert!(
        body["csrf"] == browser.body["csrf"],
        "the same request token"
    );
    // A bearer token has no session to describe.
    let reply = send(
        &net.app,
        request(Method::GET, "/v1/session", Some(&token), None),
    )
    .await;
    assert_plain_401(&reply, "GET /v1/session with a bearer token");
}

#[tokio::test]
async fn writes_with_a_cookie_need_the_request_token() {
    let net = network().await;
    let token = member_token(&net.store, &BoardId::main(), "alice", Role::Member).await;
    let browser = sign_in(&net, &token).await;
    let wrong = expected_csrf(&sign_in(&net, &token).await.cookie);
    for (what, csrf) in [
        ("no request token", None),
        ("another session's", Some(&*wrong)),
    ] {
        let reply = send(&net.app, cookie_post(&browser.cookie, csrf)).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{what}");
        assert_eq!(reply.json()["error"]["code"], "forbidden", "{what}");
        let reply = send(&net.app, sign_out_request(&browser.cookie, csrf)).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "sign-out with {what}");
    }
    // Refused sign-outs left the session alone.
    assert_eq!(events_status(&net, &browser.cookie).await, StatusCode::OK);
    assert_eq!(net.store.head(&BoardId::main()).await.unwrap(), None);
    let reply = send(&net.app, cookie_post(&browser.cookie, Some(&browser.csrf))).await;
    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(reply.json()["message"]["author"], "alice");
    // Bearer writes need no request token, as before.
    let reply = send(
        &net.app,
        request(
            Method::POST,
            "/v1/boards/main/messages",
            Some(&token),
            Some(&json!({"channel": "eng", "text": "agent"})),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::CREATED);
}

#[tokio::test]
async fn a_bearer_token_and_a_cookie_together_are_refused_and_logged() {
    let net = network().await;
    let token = member_token(&net.store, &BoardId::main(), "alice", Role::Member).await;
    let browser = sign_in(&net, &token).await;
    let both = with_cookie(
        request(Method::GET, "/v1/boards/main/events", Some(&token), None),
        &browser.cookie,
    );
    assert_plain_401(&send(&net.app, both).await, "bearer and cookie");
    let log = net.store.security_log(10).await.unwrap();
    assert_eq!(log[0].kind, SecurityEventKind::AuthFailed);
    assert!(log[0].detail.contains(token_id(&token).as_str()));
    // Each alone still works.
    assert_eq!(events_status(&net, &browser.cookie).await, StatusCode::OK);
    assert_eq!(
        get(&net, "/v1/boards/main/events", &token).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn local_mode_has_no_sessions() {
    let store = Arc::new(SqliteStore::open_memory().await.unwrap());
    let (_tx, rx) = watch::channel(false);
    let app = router(store, AllowAll, rx, ApiConfig::local());
    for method in [Method::POST, Method::GET, Method::DELETE] {
        let body = (method == Method::POST).then(|| json!({"token": "stg1_x"}));
        let reply = send(
            &app,
            request(method.clone(), "/v1/session", None, body.as_ref()),
        )
        .await;
        assert_eq!(reply.status, StatusCode::CONFLICT, "{method}");
        assert_eq!(reply.json()["error"]["code"], "conflict", "{method}");
        assert_eq!(
            reply.json()["error"]["message"],
            "local mode has no sessions",
            "{method}"
        );
    }
    // Join and health stay as they were.
    assert_eq!(
        send(&app, request(Method::GET, "/healthz", None, None))
            .await
            .status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_cookie_request_whose_origin_is_not_the_host_is_refused() {
    let net = network().await;
    let token = member_token(&net.store, &BoardId::main(), "alice", Role::Member).await;
    let browser = sign_in(&net, &token).await;
    let write = |origin: &str| {
        with_header(
            with_header(
                cookie_post(&browser.cookie, Some(&browser.csrf)),
                "host",
                "localhost:7878",
            ),
            "origin",
            origin,
        )
    };
    // Both names pass the host guard, but the page is not the one the cookie came from.
    let reply = send(&net.app, write("http://127.0.0.1:7878")).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(reply.json()["error"]["code"], "forbidden");
    let reply = send(&net.app, write("http://evil.example")).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    let reply = send(&net.app, write("http://localhost:7878")).await;
    assert_eq!(reply.status, StatusCode::CREATED);
    // Reads are checked too: a page on another origin cannot read with the cookie either.
    let read = |origin: &str| {
        with_header(
            with_header(
                cookie_get("/v1/boards/main/events", &browser.cookie),
                "host",
                "localhost:7878",
            ),
            "origin",
            origin,
        )
    };
    let reply = send(&net.app, read("http://127.0.0.1:7878")).await;
    assert_eq!(reply.status, StatusCode::FORBIDDEN);
    assert_eq!(reply.json()["error"]["code"], "forbidden");
    let head = with_header(
        with_header(
            with_cookie(
                request(Method::HEAD, "/v1/boards/main/events", None, None),
                &browser.cookie,
            ),
            "host",
            "localhost:7878",
        ),
        "origin",
        "http://127.0.0.1:7878",
    );
    assert_eq!(send(&net.app, head).await.status, StatusCode::FORBIDDEN);
    assert_eq!(
        send(&net.app, read("http://localhost:7878")).await.status,
        StatusCode::OK
    );
    // No Origin header (a top-level navigation, a non-browser client) is fine.
    let plain = with_header(
        cookie_get("/v1/boards/main/events", &browser.cookie),
        "host",
        "localhost:7878",
    );
    assert_eq!(send(&net.app, plain).await.status, StatusCode::OK);
    // A bearer write is unchanged.
    let bearer = with_header(
        with_header(
            request(
                Method::POST,
                "/v1/boards/main/messages",
                Some(&token),
                Some(&json!({"channel": "eng", "text": "agent"})),
            ),
            "host",
            "localhost:7878",
        ),
        "origin",
        "http://127.0.0.1:7878",
    );
    assert_eq!(send(&net.app, bearer).await.status, StatusCode::CREATED);
}
