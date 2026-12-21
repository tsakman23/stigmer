//! HTTP API tests against an in-memory SQLite store.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use axum::Router;
use http_body_util::BodyExt;
use serde_json::{json, Value};
use stigmer_api::{router, Action, AllowAll, ApiConfig, Authenticated, Authorize, Denied, Scope};
use stigmer_core::task::{Actor, NewTaskSpec, Task, TaskId};
use stigmer_core::{
    BoardId, BoardInfo, ChannelPath, ChannelSummary, Cursor, Event, EventFilter, IdempotencyKey,
    MessageId, NewMessage, Page, Posted, Principal, PrincipalKind, Role, SessionId, Target, Thread,
    ThreadSummary, TokenId, CHANNEL_LIST_DEFAULT_LIMIT, CHANNEL_LIST_MAX_LIMIT,
};
use stigmer_store::{
    Adoption, ChainReport, Consumed, Credential, EnableAudits, IdentityStore, Member, Mode,
    NewCredential, NewInvite, NewJoinCredential, SecurityEvent, Session, Store, StoreError,
    TaskChange, TaskFilter, TaskStore,
};
use stigmer_store_sqlite::SqliteStore;
use tokio::sync::watch;
use tower::ServiceExt;

struct Harness {
    app: Router,
    shutdown: watch::Sender<bool>,
}

async fn harness() -> Harness {
    let store = Arc::new(SqliteStore::open_memory().await.unwrap());
    let (tx, rx) = watch::channel(false);
    Harness {
        app: router(store, AllowAll, rx, ApiConfig::local()),
        shutdown: tx,
    }
}

async fn call(app: &Router, req: Request<Body>) -> (StatusCode, String) {
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

async fn call_json(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
    let (status, body) = call(app, req).await;
    (status, serde_json::from_str(&body).unwrap_or(Value::Null))
}

fn post_req(as_: Option<&str>, key: Option<&str>, body: Value) -> Request<Body> {
    let mut b = Request::builder()
        .method(Method::POST)
        .uri("/v1/boards/main/messages")
        .header("content-type", "application/json");
    if let Some(a) = as_ {
        b = b.header("x-stigmer-as", a);
    }
    if let Some(k) = key {
        b = b.header("idempotency-key", k);
    }
    b.body(Body::from(body.to_string())).unwrap()
}

fn get_req(uri: &str) -> Request<Body> {
    Request::builder().uri(uri).body(Body::empty()).unwrap()
}

#[tokio::test]
async fn post_new_thread_returns_201_and_event_cursor() {
    let h = harness().await;
    let (status, body) = call_json(
        &h.app,
        post_req(Some("alice"), None, json!({"channel": "eng/ops", "text": "hello", "labels": [{"key": "kind", "value": "bug"}]})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(body["replayed"], false);
    assert_eq!(body["message"]["author"], "alice");
    assert_eq!(body["message"]["channel"], "eng/ops");
    assert_eq!(body["event"]["seq"], 1);
    assert_eq!(
        body["message"]["seq"], 1,
        "the message carries its event's sequence"
    );
    assert!(body["event"]["cursor"].as_str().unwrap().starts_with("ev_"));
}

#[tokio::test]
async fn post_reply_lands_in_the_threads_channel() {
    let h = harness().await;
    let (_, root) = call_json(
        &h.app,
        post_req(Some("alice"), None, json!({"channel": "eng", "text": "q"})),
    )
    .await;
    let id = root["message"]["id"].as_str().unwrap().to_owned();
    let (status, reply) = call_json(
        &h.app,
        post_req(Some("bob"), None, json!({"thread": id, "text": "a"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(reply["message"]["channel"], "eng");
    assert_eq!(reply["event"]["kind"], "message.replied");
    let (status, thread) =
        call_json(&h.app, get_req(&format!("/v1/boards/main/threads/{id}"))).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(thread["root"]["text"], "q");
    assert_eq!(thread["replies"][0]["text"], "a");
    assert_eq!(reply["message"]["seq"], reply["event"]["seq"]);
    assert_eq!(thread["root"]["seq"], root["event"]["seq"]);
    assert_eq!(thread["replies"][0]["seq"], reply["event"]["seq"]);
    assert_eq!(thread["replies"][0]["seq"], 2);
}

#[tokio::test]
async fn post_with_missing_as_header_is_400_invalid_input() {
    let h = harness().await;
    let (status, body) = call_json(
        &h.app,
        post_req(None, None, json!({"channel": "eng", "text": "x"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalid_input");
    let (status, _) = call_json(
        &h.app,
        post_req(
            Some("Not Valid"),
            None,
            json!({"channel": "eng", "text": "x"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn post_over_10000_chars_is_413_too_large() {
    let h = harness().await;
    let text = "x".repeat(10_001);
    let (status, body) = call_json(
        &h.app,
        post_req(Some("alice"), None, json!({"channel": "eng", "text": text})),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(body["error"]["code"], "too_large");
}

#[tokio::test]
async fn post_body_over_256_kib_is_413_too_large() {
    let h = harness().await;
    let text = "x".repeat(300 * 1024);
    let (status, body) = call_json(
        &h.app,
        post_req(Some("alice"), None, json!({"channel": "eng", "text": text})),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(body["error"]["code"], "too_large");
}

#[tokio::test]
async fn replayed_post_returns_200() {
    let h = harness().await;
    let body = json!({"channel": "eng", "text": "once"});
    let (first, a) = call_json(&h.app, post_req(Some("alice"), Some("k-1"), body.clone())).await;
    // Moves the head on, so a replay reporting the head instead of its own sequence shows.
    post_to(&h.app, "eng", "between").await;
    let (second, b) = call_json(&h.app, post_req(Some("alice"), Some("k-1"), body)).await;
    assert_eq!(first, StatusCode::CREATED);
    assert_eq!(second, StatusCode::OK);
    assert_eq!(b["replayed"], true);
    assert_eq!(a["message"]["id"], b["message"]["id"]);
    assert_eq!(
        b["message"]["seq"], 1,
        "a replay keeps the original sequence"
    );
    let (status, _) = call_json(
        &h.app,
        post_req(
            Some("alice"),
            Some("bad key"),
            json!({"channel": "eng", "text": "x"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn malformed_or_ambiguous_post_bodies_are_400_invalid_input() {
    let h = harness().await;
    let id = "msg_0123456789abcdef01234567";
    let bodies = [
        json!({"text": "no target"}),
        json!({"channel": "eng", "thread": id, "text": "both"}),
        json!({"channel": "Bad//Path", "text": "x"}),
        json!({"channel": "eng", "text": "x", "extra": 1}),
        json!({"channel": "eng", "text": ""}),
        json!({"channel": "eng", "text": "a\0b"}),
        json!({"channel": "eng", "text": "x", "labels": [{"key": "kind", "value": "a\0b"}]}),
    ];
    for b in bodies {
        let (status, body) = call_json(&h.app, post_req(Some("alice"), None, b.clone())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{b}");
        assert_eq!(body["error"]["code"], "invalid_input", "{b}");
    }
    let req = Request::builder()
        .method(Method::POST)
        .uri("/v1/boards/main/messages")
        .header("x-stigmer-as", "alice")
        .body(Body::from("{not json"))
        .unwrap();
    let (status, body) = call_json(&h.app, req).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalid_input");
}

#[tokio::test]
async fn reply_to_unknown_thread_is_404_not_found() {
    let h = harness().await;
    let (status, body) = call_json(
        &h.app,
        post_req(
            Some("alice"),
            None,
            json!({"thread": "msg_0123456789abcdef01234567", "text": "x"}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "not_found");
}

#[tokio::test]
async fn any_board_other_than_main_is_404_not_found() {
    let h = harness().await;
    for uri in [
        "/v1/boards/other/channels?prefix=eng",
        "/v1/boards/other/channel-list",
        "/v1/boards/other/events",
    ] {
        let (status, body) = call_json(&h.app, get_req(uri)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        assert_eq!(body["error"]["code"], "not_found");
    }
    let req = Request::builder()
        .method(Method::POST)
        .uri("/v1/boards/other/messages")
        .header("x-stigmer-as", "alice")
        .body(Body::from(
            json!({"channel": "eng", "text": "x"}).to_string(),
        ))
        .unwrap();
    let (status, _) = call_json(&h.app, req).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn channels_lists_threads_under_a_prefix() {
    let h = harness().await;
    for (ch, text) in [("eng/ops", "one"), ("eng/dev", "two"), ("sales", "three")] {
        call(
            &h.app,
            post_req(Some("alice"), None, json!({"channel": ch, "text": text})),
        )
        .await;
    }
    let (status, body) = call_json(&h.app, get_req("/v1/boards/main/channels?prefix=eng")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["threads"].as_array().unwrap().len(), 2);
    let (status, body) = call_json(
        &h.app,
        get_req("/v1/boards/main/channels?prefix=eng&limit=1"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["threads"].as_array().unwrap().len(), 1);
    let (status, body) = call_json(&h.app, get_req("/v1/boards/main/channels?prefix=Bad//")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalid_input");
    let (status, _) = call_json(
        &h.app,
        get_req("/v1/boards/main/channels?prefix=eng&limit=abc"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn channel_list_lists_channels_with_activity_latest_first() {
    let h = harness().await;
    let (status, body) = call_json(&h.app, get_req("/v1/boards/main/channel-list")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"channels": []}), "an empty board");
    for (ch, text) in [("eng/ops", "one"), ("sales", "two"), ("eng/ops", "three")] {
        let (status, _) = call(
            &h.app,
            post_req(Some("alice"), None, json!({"channel": ch, "text": text})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
    }
    let (status, body) = call_json(&h.app, get_req("/v1/boards/main/channel-list")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({"channels": [
            {"path": "eng/ops", "thread_count": 2, "last_seq": 3},
            {"path": "sales", "thread_count": 1, "last_seq": 2},
        ]})
    );
    let (status, body) = call_json(
        &h.app,
        get_req("/v1/boards/main/channel-list?prefix=sales&limit=5"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({"channels": [{"path": "sales", "thread_count": 1, "last_seq": 2}]})
    );
    let (status, body) = call_json(&h.app, get_req("/v1/boards/main/channel-list?limit=1")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["channels"].as_array().unwrap().len(), 1);
    assert_eq!(body["channels"][0]["path"], "eng/ops");
}

#[tokio::test]
async fn channel_list_defaults_and_clamps_to_the_core_limits() {
    let h = harness().await;
    for i in 0..=CHANNEL_LIST_MAX_LIMIT {
        let (status, _) = call(
            &h.app,
            post_req(
                Some("alice"),
                None,
                json!({"channel": format!("c{i:04}"), "text": "x"}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
    }
    let count = |body: &Value| body["channels"].as_array().unwrap().len();
    let (_, body) = call_json(&h.app, get_req("/v1/boards/main/channel-list")).await;
    assert_eq!(
        count(&body),
        usize::try_from(CHANNEL_LIST_DEFAULT_LIMIT).unwrap(),
        "the default"
    );
    let (_, body) = call_json(&h.app, get_req("/v1/boards/main/channel-list?limit=100000")).await;
    assert_eq!(
        count(&body),
        usize::try_from(CHANNEL_LIST_MAX_LIMIT).unwrap(),
        "clamped"
    );
    let (_, body) = call_json(&h.app, get_req("/v1/boards/main/channel-list?limit=0")).await;
    assert_eq!(count(&body), 1, "clamped");
}

#[tokio::test]
async fn channel_list_with_bad_query_parameters_is_400() {
    let h = harness().await;
    for (query, field) in [
        // The answer names the field or lists the route's parameters, never the value sent.
        ("prefix=Bad//", "channel"),
        ("prefix=", "channel"),
        ("prefix=caf%C3%A9", "channel"),
        ("prefix=eng%0Aops", "channel"),
        ("limit=abc", "limit"),
        ("limit=-1", "limit"),
        (
            "before=msg_0123456789abcdef01234567",
            "takes prefix and limit",
        ),
        ("prefix=eng&bogus=1", "takes prefix and limit"),
    ] {
        let uri = format!("/v1/boards/main/channel-list?{query}");
        let (status, body) = call_json(&h.app, get_req(&uri)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(body["error"]["code"], "invalid_input", "{query}");
        let message = body["error"]["message"].as_str().unwrap();
        assert!(message.contains(field), "{query}: {message}");
    }
}

#[tokio::test]
async fn thread_read_of_bad_or_unknown_id() {
    let h = harness().await;
    let (status, body) = call_json(
        &h.app,
        get_req("/v1/boards/main/threads/msg_0123456789abcdef01234567"),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "not_found");
    let (status, body) = call_json(&h.app, get_req("/v1/boards/main/threads/garbage")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalid_input");
}

#[tokio::test]
async fn unknown_route_is_json_404() {
    let h = harness().await;
    let (status, body) = call_json(&h.app, get_req("/nope")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"]["code"], "not_found");
}

#[tokio::test]
async fn healthz_is_200() {
    let h = harness().await;
    let (status, body) = call(&h.app, get_req("/healthz")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "ok");
}

#[tokio::test]
async fn readyz_is_200_when_the_store_answers() {
    let h = harness().await;
    let (status, _) = call(&h.app, get_req("/readyz")).await;
    assert_eq!(status, StatusCode::OK);
}

#[derive(Clone)]
struct DenyAll;

impl Authorize for DenyAll {
    async fn check(&self, _: &Authenticated, _: Action, _: &Scope<'_>) -> Result<(), Denied> {
        Err(Denied)
    }
}

#[tokio::test]
async fn denied_authorizer_returns_403() {
    let store = Arc::new(SqliteStore::open_memory().await.unwrap());
    let (_tx, rx) = watch::channel(false);
    let app = router(store, DenyAll, rx, ApiConfig::local());
    let (status, body) = call_json(
        &app,
        post_req(Some("alice"), None, json!({"channel": "eng", "text": "x"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["code"], "forbidden");
    for uri in [
        "/v1/boards/main/channels?prefix=eng",
        "/v1/boards/main/channel-list",
        "/v1/boards/main/events",
    ] {
        let (status, body) = call_json(&app, get_req(uri)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{uri}");
        assert_eq!(body["error"]["code"], "forbidden");
    }
}

async fn events(app: &Router, query: &str) -> (StatusCode, Value) {
    call_json(app, get_req(&format!("/v1/boards/main/events{query}"))).await
}

async fn post_to(app: &Router, channel: &str, text: &str) -> Value {
    let (status, body) = call_json(
        app,
        post_req(
            Some("alice"),
            None,
            json!({"channel": channel, "text": text}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    body
}

#[tokio::test]
async fn events_without_timeout_returns_immediately_with_cursor_semantics() {
    let h = harness().await;
    let (status, body) = events(&h.app, "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body,
        json!({"events": [], "cursor": null, "timed_out": false})
    );

    let first = post_to(&h.app, "eng", "one").await;
    let second = post_to(&h.app, "eng", "two").await;
    let (_, body) = events(&h.app, "").await;
    assert_eq!(body["events"].as_array().unwrap().len(), 2);
    assert_eq!(body["cursor"], second["event"]["cursor"]);
    assert_eq!(body["timed_out"], false);

    // Nothing after the head: the cursor is the request's own.
    let after = second["event"]["cursor"].as_str().unwrap();
    let (_, body) = events(&h.app, &format!("?after={after}")).await;
    assert_eq!(body["events"], json!([]));
    assert_eq!(body["cursor"], after);

    // A filter that matches nothing: the request cursor still wins over the head.
    let c1 = first["event"]["cursor"].as_str().unwrap();
    let (_, body) = events(&h.app, &format!("?after={c1}&channel=sales")).await;
    assert_eq!(body["cursor"], c1);

    // No after cursor and nothing matching: the board's current head.
    let (_, body) = events(&h.app, "?channel=sales").await;
    assert_eq!(body["events"], json!([]));
    assert_eq!(body["cursor"], second["event"]["cursor"]);
}

#[tokio::test]
async fn events_filters_by_channel_thread_and_label() {
    let h = harness().await;
    let a = post_to(&h.app, "eng/ops", "a").await;
    post_to(&h.app, "sales", "b").await;
    call(
        &h.app,
        post_req(
            Some("alice"),
            None,
            json!({"channel": "eng", "text": "c", "labels": [{"key": "kind", "value": "bug"}]}),
        ),
    )
    .await;
    let (_, body) = events(&h.app, "?channel=eng").await;
    assert_eq!(body["events"].as_array().unwrap().len(), 2);
    let (_, body) = events(&h.app, "?label=kind%3Dbug").await;
    assert_eq!(body["events"].as_array().unwrap().len(), 1);
    let id = a["message"]["id"].as_str().unwrap();
    let (_, body) = events(&h.app, &format!("?thread={id}")).await;
    assert_eq!(body["events"].as_array().unwrap().len(), 1);
    let (_, body) = events(&h.app, "?limit=1").await;
    assert_eq!(body["events"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn events_with_bad_params_are_400_invalid_input() {
    let h = harness().await;
    for q in [
        "?channel=Bad//",
        "?thread=nope",
        "?label=nokv",
        "?timeout_s=abc",
        "?limit=-1",
    ] {
        let (status, body) = events(&h.app, q).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{q}");
        assert_eq!(body["error"]["code"], "invalid_input", "{q}");
    }
}

#[tokio::test]
async fn events_with_future_cursor_is_400_invalid_cursor_immediately() {
    let h = harness().await;
    post_to(&h.app, "eng", "one").await;
    let future = stigmer_core::Cursor::from_seq(99);
    for after in [future.as_str(), "garbage"] {
        let started = Instant::now();
        let (status, body) = events(&h.app, &format!("?after={after}&timeout_s=30")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{after}");
        assert_eq!(body["error"]["code"], "invalid_cursor", "{after}");
        assert!(started.elapsed() < Duration::from_secs(1), "{after}");
    }
}

#[tokio::test]
async fn events_wait_returns_when_another_post_lands() {
    let h = harness().await;
    let app = h.app.clone();
    let waiter = tokio::spawn(async move { events(&app, "?timeout_s=10").await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let posted = post_to(&h.app, "eng", "wake").await;
    let (status, body) = tokio::time::timeout(Duration::from_secs(3), waiter)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["timed_out"], false);
    assert_eq!(body["events"][0]["message_id"], posted["message"]["id"]);
    assert_eq!(body["cursor"], posted["event"]["cursor"]);
}

#[tokio::test]
async fn events_wait_times_out_with_timed_out_true() {
    let h = harness().await;
    let started = Instant::now();
    let (status, body) = events(&h.app, "?timeout_s=1").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["timed_out"], true);
    assert_eq!(body["events"], json!([]));
    assert!(started.elapsed() >= Duration::from_millis(900));
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn events_wait_ignores_wakeups_that_do_not_match_the_filter_and_keeps_waiting() {
    let h = harness().await;
    let app = h.app.clone();
    let started = Instant::now();
    let waiter = tokio::spawn(async move { events(&app, "?channel=eng&timeout_s=10").await });
    tokio::time::sleep(Duration::from_millis(150)).await;
    post_to(&h.app, "sales", "noise").await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(
        !waiter.is_finished(),
        "a non-matching post must not end the wait"
    );
    let posted = post_to(&h.app, "eng/ops", "signal").await;
    let (_, body) = tokio::time::timeout(Duration::from_secs(3), waiter)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(body["events"].as_array().unwrap().len(), 1);
    assert_eq!(body["events"][0]["message_id"], posted["message"]["id"]);
    assert!(started.elapsed() >= Duration::from_millis(500));
}

#[tokio::test]
async fn non_matching_wakeups_do_not_reset_the_deadline() {
    let h = harness().await;
    let app = h.app.clone();
    let waiter = tokio::spawn(async move {
        let started = Instant::now();
        let out = events(&app, "?channel=eng&timeout_s=1").await;
        (out, started.elapsed())
    });
    for _ in 0..6 {
        tokio::time::sleep(Duration::from_millis(300)).await;
        post_to(&h.app, "sales", "noise").await;
    }
    let ((_, body), elapsed) = waiter.await.unwrap();
    assert_eq!(body["timed_out"], true);
    assert_eq!(body["events"], json!([]));
    // Resuming from this cursor skips the noise that was already examined.
    assert!(body["cursor"].is_string());
    assert!(elapsed < Duration::from_millis(1500), "{elapsed:?}");
}

#[tokio::test]
async fn shutdown_signal_ends_wait_with_timed_out_true() {
    let h = harness().await;
    let app = h.app.clone();
    let started = Instant::now();
    let waiter = tokio::spawn(async move { events(&app, "?timeout_s=60").await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    h.shutdown.send(true).unwrap();
    let (status, body) = tokio::time::timeout(Duration::from_secs(3), waiter)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["timed_out"], true);
    assert!(started.elapsed() < Duration::from_secs(3));
}

#[tokio::test]
async fn dropping_the_request_cancels_the_wait() {
    let h = harness().await;
    let fut = events(&h.app, "?timeout_s=60");
    assert!(tokio::time::timeout(Duration::from_millis(200), fut)
        .await
        .is_err());
    // The router is still healthy afterwards.
    let (status, _) = events(&h.app, "").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn from_now_skips_history_and_returns_only_new_events() {
    let h = harness().await;
    post_to(&h.app, "eng", "old one").await;
    let old = post_to(&h.app, "eng", "old two").await;

    // Without a wait the request returns nothing, positioned at the current head.
    let (status, body) = events(&h.app, "?from_now=true").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["events"], json!([]));
    assert_eq!(body["cursor"], old["event"]["cursor"]);

    let app = h.app.clone();
    let waiter = tokio::spawn(async move { events(&app, "?from_now=true&timeout_s=10").await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let fresh = post_to(&h.app, "eng", "new").await;
    let (status, body) = tokio::time::timeout(Duration::from_secs(3), waiter)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["timed_out"], false);
    assert_eq!(body["events"].as_array().unwrap().len(), 1, "{body}");
    assert_eq!(body["events"][0]["message_id"], fresh["message"]["id"]);
    assert_eq!(body["cursor"], fresh["event"]["cursor"]);
}

#[tokio::test]
async fn from_now_with_after_is_400_invalid_input() {
    let h = harness().await;
    let posted = post_to(&h.app, "eng", "one").await;
    let after = posted["event"]["cursor"].as_str().unwrap();
    let (status, body) = events(&h.app, &format!("?from_now=true&after={after}")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalid_input");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("from_now") && message.contains("after"),
        "{message}"
    );
    let (status, body) = events(&h.app, "?from_now=yes").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalid_input");
}

#[tokio::test]
async fn from_now_on_empty_board_returns_the_first_event() {
    let h = harness().await;
    let (_, body) = events(&h.app, "?from_now=true").await;
    assert_eq!(
        body,
        json!({"events": [], "cursor": null, "timed_out": false})
    );
    let app = h.app.clone();
    let waiter = tokio::spawn(async move { events(&app, "?from_now=true&timeout_s=10").await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    let first = post_to(&h.app, "eng", "first").await;
    let (_, body) = tokio::time::timeout(Duration::from_secs(3), waiter)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(body["events"].as_array().unwrap().len(), 1, "{body}");
    assert_eq!(body["events"][0]["seq"], 1);
    assert_eq!(body["cursor"], first["event"]["cursor"]);
}

#[tokio::test]
async fn timed_out_wait_cursor_does_not_skip_later_events() {
    let h = harness().await;
    post_to(&h.app, "sales", "noise one").await;
    let noise = post_to(&h.app, "sales", "noise two").await;
    let (_, body) = events(&h.app, "?channel=eng&timeout_s=1").await;
    assert_eq!(body["timed_out"], true);
    assert_eq!(body["events"], json!([]));
    // The examined noise is behind the cursor.
    assert_eq!(body["cursor"], noise["event"]["cursor"]);
    let resume = body["cursor"].as_str().unwrap().to_owned();

    let signal = post_to(&h.app, "eng", "signal").await;
    let (status, body) = events(&h.app, &format!("?after={resume}&channel=eng")).await;
    assert_eq!(status, StatusCode::OK);
    let returned = body["events"].as_array().unwrap();
    assert_eq!(returned.len(), 1, "{body}");
    assert_eq!(returned[0]["message_id"], signal["message"]["id"]);
    assert_eq!(body["cursor"], signal["event"]["cursor"]);
}

#[tokio::test]
async fn timed_out_wait_on_empty_board_has_null_cursor_and_resume_sees_first_event() {
    let h = harness().await;
    let (_, body) = events(&h.app, "?timeout_s=1").await;
    assert_eq!(
        body,
        json!({"events": [], "cursor": null, "timed_out": true})
    );
    // A null cursor resumes with no `after`, from the beginning.
    let first = post_to(&h.app, "eng", "first").await;
    let (_, body) = events(&h.app, "").await;
    let returned = body["events"].as_array().unwrap();
    assert_eq!(returned.len(), 1, "{body}");
    assert_eq!(returned[0]["message_id"], first["message"]["id"]);
    assert_eq!(returned[0]["seq"], 1);
}

/// A store whose first events scan is followed, before the scan's result is returned, by a
/// post of `racer`: a matching event landing between the wait's scan and whatever it does next.
struct RacingStore {
    inner: SqliteStore,
    racer: Mutex<Option<NewMessage>>,
}

impl Store for RacingStore {
    fn create_board(
        &self,
        id: &BoardId,
        created_by: Option<&Principal>,
        audit: SecurityEvent,
    ) -> impl Future<Output = Result<BoardInfo, StoreError>> + Send {
        self.inner.create_board(id, created_by, audit)
    }

    fn get_board(
        &self,
        id: &BoardId,
    ) -> impl Future<Output = Result<BoardInfo, StoreError>> + Send {
        self.inner.get_board(id)
    }

    fn list_boards(&self) -> impl Future<Output = Result<Vec<BoardInfo>, StoreError>> + Send {
        self.inner.list_boards()
    }

    fn archive_board(
        &self,
        id: &BoardId,
        audit: SecurityEvent,
    ) -> impl Future<Output = Result<BoardInfo, StoreError>> + Send {
        self.inner.archive_board(id, audit)
    }

    fn post(&self, msg: NewMessage) -> impl Future<Output = Result<Posted, StoreError>> + Send {
        self.inner.post(msg)
    }

    fn verify_chain(
        &self,
        board: &BoardId,
    ) -> impl Future<Output = Result<ChainReport, StoreError>> + Send {
        self.inner.verify_chain(board)
    }

    fn read_channel(
        &self,
        board: &BoardId,
        prefix: &ChannelPath,
        page: Page,
    ) -> impl Future<Output = Result<Vec<ThreadSummary>, StoreError>> + Send {
        self.inner.read_channel(board, prefix, page)
    }

    fn list_channels(
        &self,
        board: &BoardId,
        prefix: Option<&ChannelPath>,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<ChannelSummary>, StoreError>> + Send {
        self.inner.list_channels(board, prefix, limit)
    }

    fn read_thread(
        &self,
        board: &BoardId,
        thread: &MessageId,
    ) -> impl Future<Output = Result<Thread, StoreError>> + Send {
        self.inner.read_thread(board, thread)
    }

    fn events_after(
        &self,
        board: &BoardId,
        after: Option<&Cursor>,
        filter: &EventFilter,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<Event>, StoreError>> + Send {
        let scan = self.inner.events_after(board, after, filter, limit);
        async move {
            let found = scan.await?;
            let racer = self.racer.lock().unwrap().take();
            if let Some(msg) = racer {
                self.inner.post(msg).await?;
            }
            Ok(found)
        }
    }

    fn head(
        &self,
        board: &BoardId,
    ) -> impl Future<Output = Result<Option<Cursor>, StoreError>> + Send {
        self.inner.head(board)
    }

    fn wait_past(
        &self,
        board: &BoardId,
        after: Option<&Cursor>,
        timeout: Duration,
    ) -> impl Future<Output = Result<bool, StoreError>> + Send {
        self.inner.wait_past(board, after, timeout)
    }
}

// Tasks pass straight through: the router serves the task routes too.
impl TaskStore for RacingStore {
    fn create_tasks(
        &self,
        board: &BoardId,
        actor: &Actor,
        specs: Vec<NewTaskSpec>,
        key: Option<IdempotencyKey>,
        now_ms: i64,
    ) -> impl Future<Output = Result<Vec<Task>, StoreError>> + Send {
        self.inner.create_tasks(board, actor, specs, key, now_ms)
    }

    fn get_task(
        &self,
        board: &BoardId,
        id: &TaskId,
    ) -> impl Future<Output = Result<Task, StoreError>> + Send {
        self.inner.get_task(board, id)
    }

    fn list_tasks(
        &self,
        board: &BoardId,
        filter: &TaskFilter,
    ) -> impl Future<Output = Result<Vec<Task>, StoreError>> + Send {
        self.inner.list_tasks(board, filter)
    }

    fn claim_next(
        &self,
        board: &BoardId,
        actor: &Actor,
        filter: &TaskFilter,
        lease_ms: i64,
        now_ms: i64,
        key: Option<&IdempotencyKey>,
    ) -> impl Future<Output = Result<Option<Task>, StoreError>> + Send {
        self.inner
            .claim_next(board, actor, filter, lease_ms, now_ms, key)
    }

    fn act(
        &self,
        board: &BoardId,
        id: &TaskId,
        actor: &Actor,
        change: TaskChange,
        now_ms: i64,
    ) -> impl Future<Output = Result<Task, StoreError>> + Send {
        self.inner.act(board, id, actor, change, now_ms)
    }

    fn expire_overdue(
        &self,
        now_ms: i64,
    ) -> impl Future<Output = Result<Vec<(BoardId, TaskId)>, StoreError>> + Send {
        self.inner.expire_overdue(now_ms)
    }
}

// The router needs the identity half of the backend too; it is passed straight through.
impl IdentityStore for RacingStore {
    fn mode(&self) -> impl Future<Output = Result<Mode, StoreError>> + Send {
        self.inner.mode()
    }

    fn enable_network_mode(
        &self,
        audit: SecurityEvent,
    ) -> impl Future<Output = Result<(), StoreError>> + Send {
        self.inner.enable_network_mode(audit)
    }

    fn enable_network(
        &self,
        credential: NewCredential,
        invite: Option<(NewInvite, SecurityEvent)>,
        audits: EnableAudits,
    ) -> impl Future<Output = Result<(), StoreError>> + Send {
        self.inner.enable_network(credential, invite, audits)
    }

    fn add_member(
        &self,
        board: &BoardId,
        name: &Principal,
        kind: PrincipalKind,
        role: Role,
        now_ms: i64,
    ) -> impl Future<Output = Result<Member, StoreError>> + Send {
        self.inner.add_member(board, name, kind, role, now_ms)
    }

    fn get_member(
        &self,
        board: &BoardId,
        name: &Principal,
    ) -> impl Future<Output = Result<Option<Member>, StoreError>> + Send {
        self.inner.get_member(board, name)
    }

    fn list_members(
        &self,
        board: &BoardId,
    ) -> impl Future<Output = Result<Vec<Member>, StoreError>> + Send {
        self.inner.list_members(board)
    }

    fn remove_member(
        &self,
        board: &BoardId,
        name: &Principal,
        audit: SecurityEvent,
    ) -> impl Future<Output = Result<(), StoreError>> + Send {
        self.inner.remove_member(board, name, audit)
    }

    fn list_local_authors(
        &self,
        board: &BoardId,
    ) -> impl Future<Output = Result<Vec<Principal>, StoreError>> + Send {
        self.inner.list_local_authors(board)
    }

    fn adopt_local_authors(
        &self,
        board: &BoardId,
        adoptions: &[Adoption],
        now_ms: i64,
    ) -> impl Future<Output = Result<u64, StoreError>> + Send {
        self.inner.adopt_local_authors(board, adoptions, now_ms)
    }

    fn create_credential(
        &self,
        credential: NewCredential,
        audit: SecurityEvent,
    ) -> impl Future<Output = Result<(), StoreError>> + Send {
        self.inner.create_credential(credential, audit)
    }

    fn find_credential(
        &self,
        id: &TokenId,
    ) -> impl Future<Output = Result<Option<Credential>, StoreError>> + Send {
        self.inner.find_credential(id)
    }

    fn touch_credential(
        &self,
        id: &TokenId,
        now_ms: i64,
    ) -> impl Future<Output = Result<(), StoreError>> + Send {
        self.inner.touch_credential(id, now_ms)
    }

    fn list_credentials(
        &self,
        board: &BoardId,
    ) -> impl Future<Output = Result<Vec<Credential>, StoreError>> + Send {
        self.inner.list_credentials(board)
    }

    fn revoke_credential(
        &self,
        id: &TokenId,
        audit: SecurityEvent,
    ) -> impl Future<Output = Result<(), StoreError>> + Send {
        self.inner.revoke_credential(id, audit)
    }

    fn revoke_board_credentials(
        &self,
        board: &BoardId,
        keep_admins: bool,
        now_ms: i64,
    ) -> impl Future<Output = Result<u64, StoreError>> + Send {
        self.inner
            .revoke_board_credentials(board, keep_admins, now_ms)
    }

    fn archive_board_revoking(
        &self,
        id: &BoardId,
        audit: SecurityEvent,
    ) -> impl Future<Output = Result<BoardInfo, StoreError>> + Send {
        self.inner.archive_board_revoking(id, audit)
    }

    fn revoke_instance_credentials_except(
        &self,
        keep: &TokenId,
        now_ms: i64,
    ) -> impl Future<Output = Result<u64, StoreError>> + Send {
        self.inner.revoke_instance_credentials_except(keep, now_ms)
    }

    fn replace_instance_credential(
        &self,
        credential: NewCredential,
        audit: SecurityEvent,
    ) -> impl Future<Output = Result<u64, StoreError>> + Send {
        self.inner.replace_instance_credential(credential, audit)
    }

    fn create_invite(
        &self,
        invite: NewInvite,
        audit: SecurityEvent,
    ) -> impl Future<Output = Result<(), StoreError>> + Send {
        self.inner.create_invite(invite, audit)
    }

    fn consume_invite(
        &self,
        id: &TokenId,
        secret_hash: &[u8; 32],
        name: &Principal,
        now_ms: i64,
        credential: NewJoinCredential,
    ) -> impl Future<Output = Result<Consumed, StoreError>> + Send {
        self.inner
            .consume_invite(id, secret_hash, name, now_ms, credential)
    }

    fn create_session(
        &self,
        session: Session,
        audit: SecurityEvent,
    ) -> impl Future<Output = Result<(), StoreError>> + Send {
        self.inner.create_session(session, audit)
    }

    fn find_session(
        &self,
        id: &SessionId,
    ) -> impl Future<Output = Result<Option<Session>, StoreError>> + Send {
        self.inner.find_session(id)
    }

    fn touch_session(
        &self,
        id: &SessionId,
        now_ms: i64,
    ) -> impl Future<Output = Result<(), StoreError>> + Send {
        self.inner.touch_session(id, now_ms)
    }

    fn revoke_session(
        &self,
        id: &SessionId,
        audit: SecurityEvent,
    ) -> impl Future<Output = Result<bool, StoreError>> + Send {
        self.inner.revoke_session(id, audit)
    }

    fn delete_expired_sessions(
        &self,
        before_ms: i64,
    ) -> impl Future<Output = Result<u64, StoreError>> + Send {
        self.inner.delete_expired_sessions(before_ms)
    }

    fn log_security(
        &self,
        event: SecurityEvent,
    ) -> impl Future<Output = Result<(), StoreError>> + Send {
        self.inner.log_security(event)
    }

    fn security_log(
        &self,
        limit: u32,
    ) -> impl Future<Output = Result<Vec<SecurityEvent>, StoreError>> + Send {
        self.inner.security_log(limit)
    }
}

/// A router over a board holding one `sales` post, whose first events scan races an `eng` post.
async fn racing_app() -> Router {
    let message = |channel: &str, text: &str| {
        NewMessage::new(
            BoardId::main(),
            Target::NewThread {
                channel: ChannelPath::new(channel).unwrap(),
            },
            Principal::new("alice").unwrap(),
            text.to_owned(),
            vec![],
            None,
        )
        .unwrap()
    };
    let inner = SqliteStore::open_memory().await.unwrap();
    inner.post(message("sales", "noise")).await.unwrap();
    let store = Arc::new(RacingStore {
        inner,
        racer: Mutex::new(Some(message("eng", "signal"))),
    });
    let (_tx, rx) = watch::channel(false);
    router(store, AllowAll, rx, ApiConfig::local())
}

#[tokio::test]
async fn post_landing_between_scan_and_return_is_not_skipped() {
    // A plain read whose scan finds nothing: the cursor must not move past the racing post.
    let app = racing_app().await;
    let (_, body) = events(&app, "?channel=eng").await;
    assert_eq!(body["events"], json!([]));
    let resume = body["cursor"].as_str().unwrap().to_owned();
    let (_, body) = events(&app, &format!("?after={resume}&channel=eng")).await;
    let returned = body["events"].as_array().unwrap();
    assert_eq!(returned.len(), 1, "the racing post was skipped: {body}");
    assert_eq!(returned[0]["seq"], 2);

    // A wait wakes for the racing post at once instead of sleeping through it.
    let app = racing_app().await;
    let started = Instant::now();
    let (_, body) = events(&app, "?channel=eng&timeout_s=2").await;
    assert_eq!(body["timed_out"], false, "{body}");
    assert_eq!(body["events"][0]["seq"], 2, "{body}");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn unknown_query_parameter_on_events_is_400() {
    let h = harness().await;
    for query in ["?fromnow=true", "?afte=ev_x", "?bogus=1"] {
        // The answer lists the parameters the route takes, never the unknown one sent.
        let (status, body) = events(&h.app, query).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(body["error"]["code"], "invalid_input", "{query}");
        let message = body["error"]["message"].as_str().unwrap();
        assert!(
            message.contains("takes after, from_now"),
            "{query}: {message}"
        );
    }
}

#[tokio::test]
async fn unknown_query_parameter_on_channels_is_400() {
    let h = harness().await;
    let (status, body) = call_json(
        &h.app,
        get_req("/v1/boards/main/channels?prefix=eng&bogus=1"),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "invalid_input");
    let message = body["error"]["message"].as_str().unwrap();
    assert!(!message.contains("bogus"), "{message}");
    assert!(
        message.contains("takes prefix, limit and before"),
        "{message}"
    );
}

async fn assert_error_body(app: &Router, req: Request<Body>, status: StatusCode, code: &str) {
    let resp = app.clone().oneshot(req).await.unwrap();
    assert_eq!(resp.status(), status);
    let ctype = resp
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();
    assert!(ctype.starts_with("application/json"), "{ctype}");
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["error"]["code"], code);
    assert!(body["error"]["message"].is_string());
}

#[tokio::test]
async fn wrong_method_on_messages_route_returns_405_error_body() {
    let h = harness().await;
    assert_error_body(
        &h.app,
        get_req("/v1/boards/main/messages"),
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
    )
    .await;
}

#[tokio::test]
async fn wrong_method_on_events_route_returns_405_error_body() {
    let h = harness().await;
    let req = Request::builder()
        .method(Method::POST)
        .uri("/v1/boards/main/events")
        .body(Body::empty())
        .unwrap();
    assert_error_body(
        &h.app,
        req,
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
    )
    .await;
}

#[tokio::test]
async fn invalid_utf8_path_segment_returns_400_error_body() {
    let h = harness().await;
    assert_error_body(
        &h.app,
        get_req("/v1/boards/main/threads/%FF"),
        StatusCode::BAD_REQUEST,
        "invalid_input",
    )
    .await;
    assert_error_body(
        &h.app,
        get_req("/v1/boards/%FF/events"),
        StatusCode::BAD_REQUEST,
        "invalid_input",
    )
    .await;
}

fn with_host(mut req: Request<Body>, host: &str) -> Request<Body> {
    req.headers_mut().insert("host", host.parse().unwrap());
    req
}

#[tokio::test]
async fn foreign_host_is_rejected_with_403_error_body() {
    let h = harness().await;
    let post = with_host(
        post_req(Some("alice"), None, json!({"channel": "eng", "text": "x"})),
        "attacker.example",
    );
    assert_error_body(&h.app, post, StatusCode::FORBIDDEN, "forbidden").await;
    let get = with_host(
        get_req("/v1/boards/main/channels?prefix=eng"),
        "attacker.example:7878",
    );
    assert_error_body(&h.app, get, StatusCode::FORBIDDEN, "forbidden").await;
}

#[tokio::test]
async fn localhost_and_loopback_hosts_are_accepted() {
    let h = harness().await;
    for host in ["localhost:7878", "127.0.0.1:1234", "[::1]:80", "LOCALHOST"] {
        let req = with_host(get_req("/v1/boards/main/channels?prefix=eng"), host);
        let (status, _) = call(&h.app, req).await;
        assert_eq!(status, StatusCode::OK, "host {host}");
    }
}

#[tokio::test]
async fn foreign_origin_is_rejected() {
    let h = harness().await;
    let mut req = with_host(
        post_req(Some("alice"), None, json!({"channel": "eng", "text": "x"})),
        "127.0.0.1:7878",
    );
    req.headers_mut()
        .insert("origin", "http://attacker.example".parse().unwrap());
    assert_error_body(&h.app, req, StatusCode::FORBIDDEN, "forbidden").await;

    let mut ok = with_host(get_req("/healthz"), "127.0.0.1:7878");
    ok.headers_mut()
        .insert("origin", "http://localhost:7878".parse().unwrap());
    let (status, _) = call(&h.app, ok).await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn healthz_also_enforces_host() {
    let h = harness().await;
    for path in ["/healthz", "/readyz"] {
        let req = with_host(get_req(path), "attacker.example");
        assert_error_body(&h.app, req, StatusCode::FORBIDDEN, "forbidden").await;
    }
}

/// An error answer never repeats what the client sent (AGENTS.md: message text is untrusted, and
/// a server message shown by a client must not carry attacker text). Each bad value holds MARKER;
/// the answer must name the field, never the value.
#[tokio::test]
async fn invalid_input_is_never_echoed() {
    const MARKER: &str = "ZQMARKER7";
    let h = harness().await;
    let long = MARKER.repeat(30);
    let unknown_id = "msg_00000000000000000badc0de";
    let post = |as_: &str, key: Option<&str>, body: Value| post_req(Some(as_), key, body);
    let raw_post = |body: &str| {
        Request::builder()
            .method(Method::POST)
            .uri("/v1/boards/main/messages")
            .header("content-type", "application/json")
            .header("x-stigmer-as", "alice")
            .body(Body::from(body.to_owned()))
            .unwrap()
    };
    let get = |q: &str| get_req(&format!("/v1/boards/main/{q}"));
    let cases: Vec<(&str, Request<Body>, &str)> = vec![
        (
            "post bad channel",
            post("alice", None, json!({"channel": MARKER, "text": "x"})),
            "channel",
        ),
        (
            "reply bad thread",
            post("alice", None, json!({"thread": MARKER, "text": "x"})),
            "thread",
        ),
        (
            "reply unknown thread",
            post("alice", None, json!({"thread": unknown_id, "text": "x"})),
            "thread",
        ),
        (
            "bad label key",
            post(
                "alice",
                None,
                json!({"channel": "eng", "text": "x", "labels": [{"key": MARKER, "value": "v"}]}),
            ),
            "label key",
        ),
        (
            "long label value",
            post(
                "alice",
                None,
                json!({"channel": "eng", "text": "x", "labels": [{"key": "k", "value": long}]}),
            ),
            "label value",
        ),
        (
            "labels of the wrong type",
            post(
                "alice",
                None,
                json!({"channel": "eng", "text": "x", "labels": MARKER}),
            ),
            "body",
        ),
        (
            "unknown body field",
            post(
                "alice",
                None,
                json!({"channel": "eng", "text": "x", MARKER: 1}),
            ),
            "body",
        ),
        (
            "broken json",
            raw_post(&format!("{{\"channel\": \"{MARKER}")),
            "body",
        ),
        (
            "bad author header",
            post(MARKER, None, json!({"channel": "eng", "text": "x"})),
            "principal",
        ),
        (
            "bad idempotency key",
            post(
                "alice",
                Some(&format!("{MARKER}!")),
                json!({"channel": "eng", "text": "x"}),
            ),
            "Idempotency-Key",
        ),
        (
            "channels bad prefix",
            get(&format!("channels?prefix={MARKER}")),
            "channel",
        ),
        (
            "channels bad before",
            get(&format!("channels?prefix=eng&before={MARKER}")),
            "before",
        ),
        (
            "channels bad limit",
            get(&format!("channels?prefix=eng&limit={MARKER}")),
            "limit",
        ),
        (
            "channels unknown parameter",
            get(&format!("channels?prefix=eng&{MARKER}=1")),
            "prefix, limit",
        ),
        (
            "channel list bad prefix",
            get(&format!("channel-list?prefix={MARKER}")),
            "channel",
        ),
        (
            "channel list bad limit",
            get(&format!("channel-list?limit={MARKER}")),
            "limit",
        ),
        (
            "channel list unknown parameter",
            get(&format!("channel-list?{MARKER}=1")),
            "prefix",
        ),
        (
            "thread bad id",
            get(&format!("threads/{MARKER}")),
            "thread id",
        ),
        (
            "thread unknown id",
            get(&format!("threads/{unknown_id}")),
            "thread",
        ),
        (
            "events bad cursor",
            get(&format!("events?after={MARKER}")),
            "cursor",
        ),
        (
            "events bad v1 cursor",
            get(&format!("events?after=ev_{MARKER}")),
            "cursor",
        ),
        (
            "events bad channel",
            get(&format!("events?channel={MARKER}")),
            "channel",
        ),
        (
            "events bad thread",
            get(&format!("events?thread={MARKER}")),
            "thread",
        ),
        (
            "events bad label key",
            get(&format!("events?label={MARKER}=v")),
            "label key",
        ),
        (
            "events label without =",
            get(&format!("events?label={MARKER}")),
            "key=value",
        ),
        (
            "events long label value",
            get(&format!("events?label=k={long}")),
            "label value",
        ),
        (
            "events bad limit",
            get(&format!("events?limit={MARKER}")),
            "limit",
        ),
        (
            "events bad timeout",
            get(&format!("events?timeout_s={MARKER}")),
            "timeout_s",
        ),
        (
            "events bad from_now",
            get(&format!("events?from_now={MARKER}")),
            "from_now",
        ),
        (
            "events unknown parameter",
            get(&format!("events?{MARKER}=1")),
            "after",
        ),
        (
            "create board bad name",
            Request::builder()
                .method(Method::POST)
                .uri("/v1/boards")
                .header("content-type", "application/json")
                .body(Body::from(json!({"name": MARKER}).to_string()))
                .unwrap(),
            "board name",
        ),
    ];
    let mut failures = Vec::new();
    for (what, req, names) in cases {
        let (status, body) = call(&h.app, req).await;
        let message: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        let message = message["error"]["message"].as_str().unwrap_or_default();
        let echoed =
            body.to_lowercase().contains(&MARKER.to_lowercase()) || body.contains(unknown_id);
        if !status.is_client_error() || echoed || !message.contains(names) {
            failures.push(format!("{what}: {status} {body} (should name {names:?})"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}
