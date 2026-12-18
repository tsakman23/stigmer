//! Network-mode authentication and the 401/403/404 policy.

mod common;

use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::json;
use stigmer_api::{
    router, Action, AllowAll, ApiConfig, Authenticated, Authorize, Denied, RoleAuthorize, Scope,
};
use stigmer_core::{BoardId, Principal, PrincipalKind, Role};
use stigmer_store::{CredentialScope, IdentityStore, Store};
use stigmer_store_sqlite::SqliteStore;
use tokio::sync::watch;

#[tokio::test]
async fn local_mode_behaves_as_m0() {
    let store = Arc::new(SqliteStore::open_memory().await.unwrap());
    let (_tx, rx) = watch::channel(false);
    let app = router(store, AllowAll, rx, ApiConfig::local());
    let mut post = request(
        Method::POST,
        "/v1/boards/main/messages",
        Some("stg1_not_a_token"),
        Some(&json!({"channel": "eng", "text": "hi"})),
    );
    post.headers_mut()
        .insert("x-stigmer-as", "alice".parse().unwrap());
    let reply = send(&app, post).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
    assert_eq!(reply.json()["message"]["author"], "alice");
    let reply = send(
        &app,
        request(Method::GET, "/v1/boards/main/events", None, None),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.json()["events"].as_array().unwrap().len(), 1);
    let missing_author = request(
        Method::POST,
        "/v1/boards/main/messages",
        None,
        Some(&json!({"channel": "eng", "text": "hi"})),
    );
    assert_eq!(
        send(&app, missing_author).await.status,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn network_mode_requires_a_token_on_every_route_except_health_and_join() {
    let net = network().await;
    let thread = seed_thread(&net.store, &BoardId::main()).await;
    for (method, uri, body) in board_routes("main", &thread) {
        let mut req = request(method.clone(), &uri, None, body.as_ref());
        // The local-mode header must not stand in for a token.
        req.headers_mut()
            .insert("x-stigmer-as", "alice".parse().unwrap());
        let reply = send(&net.app, req).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{method} {uri}");
        assert_eq!(reply.body, UNAUTHORIZED_BODY, "{method} {uri}");
    }
    for uri in ["/healthz", "/readyz"] {
        let reply = send(&net.app, request(Method::GET, uri, None, None)).await;
        assert_eq!(reply.status, StatusCode::OK, "{uri}");
    }
}

#[tokio::test]
async fn missing_malformed_unknown_expired_revoked_tokens_return_identical_401_bodies() {
    let net = network().await;
    let main = BoardId::main();
    let good = member_token(&net.store, &main, "alice", Role::Member).await;
    let expired = credential(
        &net.store,
        CredentialScope::Board(main.clone()),
        "alice",
        NOW,
    )
    .await;
    let revoked = member_token(&net.store, &main, "bob", Role::Member).await;
    net.store
        .revoke_credential(
            &token_id(&revoked),
            audit(SecurityEventKind::TokenRevoked, NOW),
        )
        .await
        .unwrap();
    let not_a_member = credential(
        &net.store,
        CredentialScope::Board(main.clone()),
        "carol",
        NOW + DAY,
    )
    .await;
    let unknown_id = format!("stg1_0000000000000000_{}", &good[good.len() - 43..]);
    // Change one secret character; to a different one, or one run in 64 would keep the token valid.
    let flipped = if good[good.len() - 43..].starts_with('A') {
        'B'
    } else {
        'A'
    };
    let wrong_secret = format!(
        "{}{flipped}{}",
        &good[..good.len() - 43],
        &good[good.len() - 42..]
    );
    let mut headers: Vec<Option<String>> = vec![
        None,
        Some("Basic YWxpY2U6cHc=".to_owned()),
        Some("Bearer".to_owned()),
        Some("Bearer garbage".to_owned()),
        Some(format!("Bearer stgi1_{}", &good["stg1_".len()..])),
    ];
    for token in [unknown_id, wrong_secret, expired, revoked, not_a_member] {
        headers.push(Some(format!("Bearer {token}")));
    }
    let mut first: Option<Reply> = None;
    for header in headers {
        let mut req = request(Method::GET, "/v1/boards/main/events", None, None);
        if let Some(h) = &header {
            req.headers_mut()
                .insert("authorization", h.parse().unwrap());
        }
        let reply = send(&net.app, req).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{header:?}");
        assert_eq!(reply.body, UNAUTHORIZED_BODY, "{header:?}");
        if let Some(f) = &first {
            assert_eq!(reply.headers, f.headers, "{header:?}");
        } else {
            first = Some(reply);
        }
    }
    // The good token still works: the failures above did not lock it out.
    let reply = send(
        &net.app,
        request(Method::GET, "/v1/boards/main/events", Some(&good), None),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
}

#[tokio::test]
async fn expiry_is_exclusive_of_the_expiry_instant() {
    let net = network().await;
    let main = BoardId::main();
    member_token(&net.store, &main, "alice", Role::Member).await;
    let token = credential(&net.store, CredentialScope::Board(main), "alice", NOW + 10).await;
    let get = || request(Method::GET, "/v1/boards/main/events", Some(&token), None);
    net.now.store(NOW + 9, Ordering::SeqCst);
    assert_eq!(send(&net.app, get()).await.status, StatusCode::OK);
    net.now.store(NOW + 10, Ordering::SeqCst);
    assert_eq!(send(&net.app, get()).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn valid_token_for_another_board_gets_404_on_every_board_route() {
    let net = network().await;
    let other = board("other");
    net.store
        .create_board(&other, None, audit(SecurityEventKind::BoardCreated, NOW))
        .await
        .unwrap();
    let other_thread = seed_thread(&net.store, &other).await;
    let token = member_token(&net.store, &BoardId::main(), "alice", Role::Admin).await;
    let mut bodies = Vec::new();
    for on in ["other", "ghost"] {
        for (method, uri, body) in board_routes(on, &other_thread) {
            let reply = send(
                &net.app,
                request(method.clone(), &uri, Some(&token), body.as_ref()),
            )
            .await;
            assert_eq!(reply.status, StatusCode::NOT_FOUND, "{method} {uri}");
            assert_eq!(reply.json()["error"]["code"], "not_found", "{method} {uri}");
            bodies.push(reply.body);
        }
    }
    // An existing and a missing board are indistinguishable.
    assert!(bodies.windows(2).all(|w| w[0] == w[1]), "{bodies:?}");
    // Nothing was posted to the other board.
    let head = net.store.head(&other).await.unwrap().unwrap();
    assert_eq!(head.seq().unwrap(), 1);
}

#[tokio::test]
async fn unknown_board_is_404_not_a_405_or_empty_list() {
    let net = network().await;
    let instance = credential(&net.store, CredentialScope::Instance, "root", NOW + DAY).await;
    let store = Arc::new(SqliteStore::open_memory().await.unwrap());
    let (_tx, rx) = watch::channel(false);
    let local = router(store, AllowAll, rx, ApiConfig::local());
    let thread = "msg_0123456789abcdef01234567";
    for (method, uri, body) in board_routes("ghost", thread) {
        let reply = send(
            &net.app,
            request(method.clone(), &uri, Some(&instance), body.as_ref()),
        )
        .await;
        assert_eq!(
            reply.status,
            StatusCode::NOT_FOUND,
            "network {method} {uri}"
        );
        assert_eq!(reply.json()["error"]["code"], "not_found");
        let mut req = request(method.clone(), &uri, None, body.as_ref());
        req.headers_mut()
            .insert("x-stigmer-as", "alice".parse().unwrap());
        let reply = send(&local, req).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "local {method} {uri}");
        assert_eq!(reply.json()["error"]["code"], "not_found");
    }
}

fn caller(scope: CredentialScope, role: Option<Role>) -> Authenticated {
    Authenticated {
        principal: Principal::new("alice").unwrap(),
        kind: PrincipalKind::Human,
        scope,
        role,
        credential: None,
    }
}

#[tokio::test]
async fn member_cannot_manage_and_gets_403() {
    let main = BoardId::main();
    let on_main = Scope::Board {
        board: &main,
        channel: None,
    };
    for role in [Role::Member, Role::Bridge] {
        let who = caller(CredentialScope::Board(main.clone()), Some(role));
        for action in [Action::ManageMembers, Action::ManageBoards] {
            assert_eq!(
                RoleAuthorize.check(&who, action, &on_main).await,
                Err(Denied)
            );
            assert_eq!(
                RoleAuthorize.check(&who, action, &Scope::Instance).await,
                Err(Denied)
            );
        }
    }
    // Over HTTP a member reads and posts on its own board.
    let net = network().await;
    let thread = seed_thread(&net.store, &main).await;
    let token = member_token(&net.store, &main, "bot", Role::Bridge).await;
    for (method, uri, body) in board_routes("main", &thread) {
        let reply = send(
            &net.app,
            request(method.clone(), &uri, Some(&token), body.as_ref()),
        )
        .await;
        assert!(reply.status.is_success(), "{method} {uri}: {}", reply.body);
    }
}

#[tokio::test]
async fn admin_can_read_and_post_but_instance_credential_gets_403_on_content() {
    let net = network().await;
    let main = BoardId::main();
    let thread = seed_thread(&net.store, &main).await;
    let admin = member_token(&net.store, &main, "alice", Role::Admin).await;
    let instance = credential(&net.store, CredentialScope::Instance, "root", NOW + DAY).await;
    for (method, uri, body) in board_routes("main", &thread) {
        let reply = send(
            &net.app,
            request(method.clone(), &uri, Some(&admin), body.as_ref()),
        )
        .await;
        assert!(
            reply.status.is_success(),
            "admin {method} {uri}: {}",
            reply.body
        );
        let reply = send(
            &net.app,
            request(method.clone(), &uri, Some(&instance), body.as_ref()),
        )
        .await;
        assert_eq!(
            reply.status,
            StatusCode::FORBIDDEN,
            "instance {method} {uri}"
        );
        assert_eq!(reply.json()["error"]["code"], "forbidden");
    }
}

#[tokio::test]
async fn author_comes_from_the_credential_not_the_header() {
    let net = network().await;
    let token = member_token(&net.store, &BoardId::main(), "alice", Role::Member).await;
    let mut req = request(
        Method::POST,
        "/v1/boards/main/messages",
        Some(&token),
        Some(&json!({"channel": "eng", "text": "hi"})),
    );
    req.headers_mut()
        .insert("x-stigmer-as", "mallory".parse().unwrap());
    let reply = send(&net.app, req).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
    assert_eq!(reply.json()["message"]["author"], "alice");
}

/// Every message names its author's kind on the board, as stored when it was posted (ADR 0017).
#[tokio::test]
async fn messages_carry_the_authors_kind_in_network_mode() {
    let net = network().await;
    let main = BoardId::main();
    let bot = Principal::new("bot").unwrap();
    net.store
        .add_member(&main, &bot, PrincipalKind::Agent, Role::Member, NOW)
        .await
        .unwrap();
    let bot_token = credential(
        &net.store,
        CredentialScope::Board(main.clone()),
        "bot",
        NOW + DAY,
    )
    .await;
    let alice = member_token(&net.store, &main, "alice", Role::Member).await;
    let post = |token: &str, key: &str, body: serde_json::Value| {
        let mut req = request(
            Method::POST,
            "/v1/boards/main/messages",
            Some(token),
            Some(&body),
        );
        req.headers_mut()
            .insert("idempotency-key", key.parse().unwrap());
        req
    };
    let root_body = json!({"channel": "eng", "text": "from the agent"});
    let root = send(&net.app, post(&bot_token, "k-1", root_body.clone())).await;
    assert_eq!(root.status, StatusCode::CREATED, "{}", root.body);
    let root = root.json();
    assert_eq!(root["message"]["author_kind"], "agent", "{root}");
    let thread = root["message"]["id"].as_str().unwrap().to_owned();
    let answer = send(
        &net.app,
        post(
            &alice,
            "k-2",
            json!({"thread": thread, "text": "from a person"}),
        ),
    )
    .await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.body);
    assert_eq!(answer.json()["message"]["author_kind"], "human");

    let read = get(&net, &format!("/v1/boards/main/threads/{thread}"), &alice).await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);
    let read = read.json();
    assert_eq!(read["root"]["author_kind"], "agent", "{read}");
    assert_eq!(read["replies"][0]["author_kind"], "human", "{read}");

    let replayed = send(&net.app, post(&bot_token, "k-1", root_body)).await;
    assert_eq!(replayed.status, StatusCode::OK, "{}", replayed.body);
    assert_eq!(
        replayed.json()["message"],
        root["message"],
        "a replay as posted"
    );

    net.store
        .remove_member(&main, &bot, audit(SecurityEventKind::MemberRemoved, NOW))
        .await
        .unwrap();
    let read = get(&net, &format!("/v1/boards/main/threads/{thread}"), &alice).await;
    assert_eq!(
        read.json()["root"]["author_kind"],
        "agent",
        "a removed member's messages keep their kind"
    );
}

/// Local mode has no members, so no message names a kind: the field is left out.
#[tokio::test]
async fn local_mode_messages_have_no_author_kind() {
    let store = Arc::new(SqliteStore::open_memory().await.unwrap());
    let (_tx, rx) = watch::channel(false);
    let app = router(store, AllowAll, rx, ApiConfig::local());
    let mut post = request(
        Method::POST,
        "/v1/boards/main/messages",
        None,
        Some(&json!({"channel": "eng", "text": "hi"})),
    );
    post.headers_mut()
        .insert("x-stigmer-as", "alice".parse().unwrap());
    let reply = send(&app, post).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
    let posted = reply.json();
    assert!(
        posted["message"].get("author_kind").is_none(),
        "no kind in local mode: {posted}"
    );
    let thread = posted["message"]["id"].as_str().unwrap();
    let read = send(
        &app,
        request(
            Method::GET,
            &format!("/v1/boards/main/threads/{thread}"),
            None,
            None,
        ),
    )
    .await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);
    assert!(
        read.json()["root"].get("author_kind").is_none(),
        "no kind in local mode: {}",
        read.body
    );
}

/// Denies everything, but only after yielding to the runtime: proves routes await the check.
#[derive(Clone)]
struct SlowDeny;

impl Authorize for SlowDeny {
    async fn check(&self, _: &Authenticated, _: Action, _: &Scope<'_>) -> Result<(), Denied> {
        tokio::task::yield_now().await;
        Err(Denied)
    }
}

#[tokio::test]
async fn authz_check_is_async_and_denied_maps_to_403() {
    let net = network_with(SlowDeny, |_| {}).await;
    let main = BoardId::main();
    let thread = seed_thread(&net.store, &main).await;
    let token = member_token(&net.store, &main, "alice", Role::Admin).await;
    for (method, uri, body) in board_routes("main", &thread) {
        let reply = send(
            &net.app,
            request(method.clone(), &uri, Some(&token), body.as_ref()),
        )
        .await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{method} {uri}");
        assert_eq!(reply.json()["error"]["code"], "forbidden");
    }
    let head = net.store.head(&main).await.unwrap().unwrap();
    assert_eq!(head.seq().unwrap(), 1, "a denied post must not be written");
}

#[tokio::test]
async fn touch_updates_last_seen() {
    let net = network().await;
    let token = member_token(&net.store, &BoardId::main(), "alice", Role::Member).await;
    let id = token_id(&token);
    assert_eq!(
        net.store
            .find_credential(&id)
            .await
            .unwrap()
            .unwrap()
            .last_seen_ms,
        None
    );
    net.now.store(NOW + 1234, Ordering::SeqCst);
    let reply = send(
        &net.app,
        request(Method::GET, "/v1/boards/main/events", Some(&token), None),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(
        net.store
            .find_credential(&id)
            .await
            .unwrap()
            .unwrap()
            .last_seen_ms,
        Some(NOW + 1234)
    );
}

/// Warning lines a test app has written.
type Warnings = Arc<std::sync::Mutex<Vec<String>>>;

/// A network-mode app over `inner` wrapped to count and fail credential stamps, with a clock the
/// test moves and its warning lines collected.
fn counting_app(
    inner: SqliteStore,
) -> (
    axum::Router,
    Arc<LogFailingStore>,
    Arc<std::sync::atomic::AtomicI64>,
    Warnings,
    watch::Sender<bool>,
) {
    let store = Arc::new(LogFailingStore::new(inner));
    let now = Arc::new(std::sync::atomic::AtomicI64::new(NOW));
    let clock = Arc::clone(&now);
    let warnings = Warnings::default();
    let sink = Arc::clone(&warnings);
    let mut config = ApiConfig::network();
    config.clock = Arc::new(move || clock.load(Ordering::SeqCst));
    config.warn = Arc::new(move |line| sink.lock().unwrap().push(line.to_owned()));
    config.limits.auth_failures_per_minute = 10_000;
    let (tx, rx) = watch::channel(false);
    let app = router(Arc::clone(&store), RoleAuthorize, rx, config);
    (app, store, now, warnings, tx)
}

/// A network-mode store with alice, a member of main, and her token.
async fn alice_store() -> (SqliteStore, String) {
    let inner = SqliteStore::open_memory().await.unwrap();
    inner
        .enable_network_mode(audit(SecurityEventKind::ModeEnabled, NOW))
        .await
        .unwrap();
    let token = member_token(&inner, &BoardId::main(), "alice", Role::Member).await;
    (inner, token)
}

/// Asserts no warning line repeats the token, its id or the browser's cookie or request token.
fn assert_no_secrets(warnings: &Warnings, token: &str, browser: &Browser) {
    let id = token_id(token).to_string();
    for line in warnings.lock().unwrap().iter() {
        for secret in [token, id.as_str(), &browser.cookie, &browser.csrf] {
            assert!(!line.contains(secret), "a warning repeats a secret: {line}");
        }
    }
}

/// A failed last-use stamp does not fail the request, alike for a bearer token and a browser
/// session (ADR 0024): the reply is the one a working stamp gives, and the failures are reported
/// in one warning line a minute, naming no secret.
#[tokio::test]
async fn a_failed_stamp_does_not_fail_the_request_alike_for_a_token_and_a_session() {
    let (inner, token) = alice_store().await;
    let (app, store, now, warnings, _tx) = counting_app(inner);
    let browser = signed_in(send(&app, sign_in_request(&token)).await);
    let events = || request(Method::GET, "/v1/boards/main/events", Some(&token), None);
    let lines = || warnings.lock().unwrap().len();
    now.store(NOW + 60_000, Ordering::SeqCst);
    store.fail_touch.store(true, Ordering::SeqCst);
    let touches = store.credential_touches.load(Ordering::SeqCst);
    let bearer = send(&app, events()).await;
    let cookie = send(&app, cookie_get("/v1/boards/main/events", &browser.cookie)).await;
    for _ in 0..3 {
        assert_eq!(send(&app, events()).await.status, StatusCode::OK);
    }
    assert_eq!(
        store.credential_touches.load(Ordering::SeqCst) - touches,
        5,
        "every request tried its stamp and it failed"
    );
    assert_eq!(bearer.status, StatusCode::OK, "{}", bearer.body);
    assert_eq!(cookie.status, StatusCode::OK, "{}", cookie.body);
    assert_eq!(lines(), 1, "one line however many failures: {warnings:?}");

    store.fail_touch.store(false, Ordering::SeqCst);
    let working = send(&app, events()).await;
    assert_eq!(working.status, StatusCode::OK);
    assert_eq!(bearer.body, working.body, "the reply a working stamp gives");
    let working = send(&app, cookie_get("/v1/boards/main/events", &browser.cookie)).await;
    assert_eq!(cookie.body, working.body, "the reply a working stamp gives");

    now.store(NOW + 120_000, Ordering::SeqCst);
    store.fail_touch.store(true, Ordering::SeqCst);
    assert_eq!(send(&app, events()).await.status, StatusCode::OK);
    assert_eq!(lines(), 2, "a minute later, the next line: {warnings:?}");
    assert_no_secrets(&warnings, &token, &browser);
    assert!(
        !warnings.lock().unwrap()[0].contains("touch failed"),
        "the backend's words stay out of the line: {warnings:?}"
    );
}

/// A credential deleted between a request's checks and its stamp: it was valid a moment ago, so
/// this request goes on as authenticated (ADR 0024); the next one is refused by the checks.
#[tokio::test]
async fn a_credential_gone_before_its_stamp_still_serves_that_request() {
    let (inner, token) = alice_store().await;
    let (app, store, now, warnings, _tx) = counting_app(inner);
    let browser = signed_in(send(&app, sign_in_request(&token)).await);
    now.store(NOW + 60_000, Ordering::SeqCst);
    store.touch_gone.store(true, Ordering::SeqCst);
    let bearer = send(
        &app,
        request(Method::GET, "/v1/boards/main/events", Some(&token), None),
    )
    .await;
    let cookie = send(&app, cookie_get("/v1/boards/main/events", &browser.cookie)).await;
    assert_eq!(bearer.status, StatusCode::OK, "{}", bearer.body);
    assert_eq!(cookie.status, StatusCode::OK, "{}", cookie.body);
    let lines = warnings.lock().unwrap().clone();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("not found"), "names the kind: {lines:?}");
    assert_no_secrets(&warnings, &token, &browser);
}

/// Only the stamp is best-effort: a credential that cannot be read still fails the request,
/// on both paths, and nothing is stamped.
#[tokio::test]
async fn a_failed_credential_read_still_fails_the_request() {
    let (inner, token) = alice_store().await;
    let (app, store, now, warnings, _tx) = counting_app(inner);
    let browser = signed_in(send(&app, sign_in_request(&token)).await);
    now.store(NOW + 60_000, Ordering::SeqCst);
    store.fail_find_credential.store(true, Ordering::SeqCst);
    let touches = store.credential_touches.load(Ordering::SeqCst);
    let bearer = send(
        &app,
        request(Method::GET, "/v1/boards/main/events", Some(&token), None),
    )
    .await;
    let cookie = send(&app, cookie_get("/v1/boards/main/events", &browser.cookie)).await;
    assert_eq!(bearer.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(cookie.status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(bearer.body, cookie.body, "the same error on both paths");
    assert!(
        !bearer.body.contains("credential read failed"),
        "{}",
        bearer.body
    );
    assert_eq!(store.credential_touches.load(Ordering::SeqCst), touches);
    assert!(warnings.lock().unwrap().is_empty(), "{warnings:?}");
}

/// Signing in commits the session before it stamps the credential: a failed stamp there must
/// not fail the sign-in (ADR 0024), whether the database failed or the credential is gone.
#[tokio::test]
async fn a_failed_stamp_at_sign_in_still_signs_in() {
    for gone in [false, true] {
        let (inner, token) = alice_store().await;
        let (app, store, _now, warnings, _tx) = counting_app(inner);
        let flag = if gone {
            &store.touch_gone
        } else {
            &store.fail_touch
        };
        flag.store(true, Ordering::SeqCst);
        let browser = signed_in(send(&app, sign_in_request(&token)).await);
        assert!(!browser.cookie.is_empty(), "a cookie is set");
        assert_eq!(
            store.credential_touches.load(Ordering::SeqCst),
            1,
            "gone={gone}"
        );
        let reply = send(&app, cookie_get("/v1/boards/main/events", &browser.cookie)).await;
        assert_eq!(
            reply.status,
            StatusCode::OK,
            "the session works, gone={gone}"
        );
        assert_eq!(warnings.lock().unwrap().len(), 1, "{warnings:?}");
        assert_no_secrets(&warnings, &token, &browser);
    }
}

/// Only the stamp is best-effort: a revoked, expired, removed or unknown token is refused with
/// the same reply whether or not stamps fail, and is never stamped.
#[tokio::test]
async fn refused_tokens_are_refused_alike_when_stamps_fail() {
    let (inner, _) = alice_store().await;
    let main = BoardId::main();
    let revoked = member_token(&inner, &main, "bob", Role::Member).await;
    inner
        .revoke_credential(
            &token_id(&revoked),
            audit(SecurityEventKind::TokenRevoked, NOW),
        )
        .await
        .unwrap();
    let expired = Principal::new("carol").unwrap();
    inner
        .add_member(&main, &expired, PrincipalKind::Agent, Role::Member, NOW)
        .await
        .unwrap();
    let expired = credential_in(&inner, CredentialScope::Board(main.clone()), "carol", NOW).await;
    let removed = member_token(&inner, &main, "dave", Role::Member).await;
    inner
        .remove_member(
            &main,
            &Principal::new("dave").unwrap(),
            audit(SecurityEventKind::MemberRemoved, NOW),
        )
        .await
        .unwrap();
    let unknown = stigmer_core::generate_secret(stigmer_core::SecretKind::Token)
        .unwrap()
        .full;
    let (app, store, now, warnings, _tx) = counting_app(inner);
    now.store(NOW + 60_000, Ordering::SeqCst);
    let events = |token: &str| request(Method::GET, "/v1/boards/main/events", Some(token), None);
    for refused in [&revoked, &expired, &removed, &unknown] {
        let healthy = send(&app, events(refused)).await;
        assert_eq!(healthy.status, StatusCode::UNAUTHORIZED);
        for flag in [&store.fail_touch, &store.touch_gone] {
            flag.store(true, Ordering::SeqCst);
            let failing = send(&app, events(refused)).await;
            flag.store(false, Ordering::SeqCst);
            assert_eq!(failing.status, healthy.status);
            assert_eq!(failing.body, healthy.body);
        }
    }
    assert_eq!(store.credential_touches.load(Ordering::SeqCst), 0);
    assert!(warnings.lock().unwrap().is_empty(), "{warnings:?}");
}

#[tokio::test]
async fn a_bearer_token_is_stamped_at_most_once_a_minute_and_never_when_refused() {
    let inner = SqliteStore::open_memory().await.unwrap();
    inner
        .enable_network_mode(audit(SecurityEventKind::ModeEnabled, NOW))
        .await
        .unwrap();
    let main = BoardId::main();
    let token = member_token(&inner, &main, "alice", Role::Member).await;
    let revoked = member_token(&inner, &main, "bob", Role::Member).await;
    inner
        .revoke_credential(
            &token_id(&revoked),
            audit(SecurityEventKind::TokenRevoked, NOW),
        )
        .await
        .unwrap();
    let expired = Principal::new("carol").unwrap();
    inner
        .add_member(&main, &expired, PrincipalKind::Agent, Role::Member, NOW)
        .await
        .unwrap();
    let expired = credential_in(&inner, CredentialScope::Board(main.clone()), "carol", NOW).await;
    let removed = member_token(&inner, &main, "dave", Role::Member).await;
    inner
        .remove_member(
            &main,
            &Principal::new("dave").unwrap(),
            audit(SecurityEventKind::MemberRemoved, NOW),
        )
        .await
        .unwrap();
    // Well formed, never stored.
    let unknown = stigmer_core::generate_secret(stigmer_core::SecretKind::Token)
        .unwrap()
        .full;
    let (app, store, now, _warnings, _tx) = counting_app(inner);
    let events = |token: &str| request(Method::GET, "/v1/boards/main/events", Some(token), None);
    let touches = || store.credential_touches.load(Ordering::SeqCst);

    assert_eq!(send(&app, events(&token)).await.status, StatusCode::OK);
    assert_eq!(touches(), 1, "first use is stamped");
    now.store(NOW + 59_999, Ordering::SeqCst);
    assert_eq!(send(&app, events(&token)).await.status, StatusCode::OK);
    assert_eq!(touches(), 1, "a second use within a minute is not");
    now.store(NOW + 60_000, Ordering::SeqCst);
    assert_eq!(send(&app, events(&token)).await.status, StatusCode::OK);
    assert_eq!(touches(), 2, "a use a minute later is");
    let seen = store
        .find_credential(&token_id(&token))
        .await
        .unwrap()
        .unwrap()
        .last_seen_ms;
    assert_eq!(seen, Some(NOW + 60_000));

    for refused in [&revoked, &expired, &removed, &unknown] {
        assert_eq!(
            send(&app, events(refused)).await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(touches(), 2, "a refused token is never stamped");
}

#[tokio::test]
async fn post_to_archived_board_is_409_board_archived() {
    let net = network().await;
    let ops = BoardId::new("ops").unwrap();
    net.store
        .create_board(&ops, None, audit(SecurityEventKind::BoardCreated, NOW))
        .await
        .unwrap();
    let token = member_token(&net.store, &ops, "alice", Role::Admin).await;
    net.store
        .archive_board(&ops, audit(SecurityEventKind::BoardArchived, NOW))
        .await
        .unwrap();
    let reply = send(
        &net.app,
        request(
            Method::POST,
            "/v1/boards/ops/messages",
            Some(&token),
            Some(&json!({"channel": "eng", "text": "late"})),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::CONFLICT, "{}", reply.body);
    assert_eq!(reply.json()["error"]["code"], "board_archived");
    let reply = send(
        &net.app,
        request(Method::GET, "/v1/boards/ops/events", Some(&token), None),
    )
    .await;
    assert_eq!(
        reply.status,
        StatusCode::OK,
        "archived boards stay readable"
    );
}

#[tokio::test]
async fn no_secret_in_any_error_body() {
    let net = network().await;
    let main = BoardId::main();
    let thread = seed_thread(&net.store, &main).await;
    let token = member_token(&net.store, &main, "alice", Role::Member).await;
    let secret = &token[token.len() - 43..];
    let corrupted = format!("{}{}", &token[..token.len() - 4], "AAAA");
    let corrupted_secret = &corrupted[corrupted.len() - 43..];
    let unparseable = format!("{token}!");
    let instance = credential(&net.store, CredentialScope::Instance, "root", NOW + DAY).await;
    let instance_secret = instance[instance.len() - 43..].to_owned();
    let mut probes: Vec<String> = vec![corrupted.clone(), unparseable.clone(), instance.clone()];
    probes.push(token.clone());
    for presented in &probes {
        for on in ["main", "other"] {
            for (method, uri, body) in board_routes(on, &thread) {
                let reply = send(
                    &net.app,
                    request(method.clone(), &uri, Some(presented), body.as_ref()),
                )
                .await;
                let shown = format!("{:?} {}", reply.headers, reply.body);
                for needle in [secret, corrupted_secret, instance_secret.as_str()] {
                    assert!(!shown.contains(needle), "{method} {uri} leaked: {shown}");
                }
            }
        }
    }
    for entry in net.store.security_log(100).await.unwrap() {
        for needle in [secret, corrupted_secret, instance_secret.as_str()] {
            assert!(!entry.detail.contains(needle), "{entry:?}");
        }
    }
}

#[tokio::test]
async fn removed_member_is_refused_on_the_very_next_request() {
    let net = network().await;
    let main = BoardId::main();
    let token = member_token(&net.store, &main, "alice", Role::Member).await;
    let get = || request(Method::GET, "/v1/boards/main/events", Some(&token), None);
    assert_eq!(send(&net.app, get()).await.status, StatusCode::OK);
    net.store
        .remove_member(
            &main,
            &Principal::new("alice").unwrap(),
            audit(SecurityEventKind::MemberRemoved, NOW),
        )
        .await
        .unwrap();
    let reply = send(&net.app, get()).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert_eq!(reply.body, UNAUTHORIZED_BODY);
}

/// Starts a long poll on main for `token` and checks that it is parked.
async fn parked_wait(net: &Net, token: &str) -> tokio::task::JoinHandle<Reply> {
    let (app, token) = (net.app.clone(), token.to_owned());
    let uri = "/v1/boards/main/events?from_now=true&timeout_s=30";
    let handle =
        tokio::spawn(
            async move { send(&app, request(Method::GET, uri, Some(&token), None)).await },
        );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!handle.is_finished(), "the wait must be parked");
    handle
}

async fn finished(handle: tokio::task::JoinHandle<Reply>) -> Reply {
    tokio::time::timeout(Duration::from_secs(5), handle)
        .await
        .expect("the wait must end once a post lands")
        .expect("wait task")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn revocation_ends_an_open_wait_with_401() {
    let net = network().await;
    let main = BoardId::main();
    let revoked = member_token(&net.store, &main, "alice", Role::Member).await;
    let kept = member_token(&net.store, &main, "bob", Role::Member).await;
    let (revoked_wait, kept_wait) = (
        parked_wait(&net, &revoked).await,
        parked_wait(&net, &kept).await,
    );
    net.store
        .revoke_credential(
            &token_id(&revoked),
            audit(SecurityEventKind::TokenRevoked, NOW),
        )
        .await
        .unwrap();
    seed_thread(&net.store, &main).await;

    let reply = finished(revoked_wait).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{}", reply.body);
    assert_eq!(reply.body, UNAUTHORIZED_BODY);
    let reply = finished(kept_wait).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.json()["events"].as_array().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn member_removal_ends_an_open_wait_with_401() {
    let net = network().await;
    let main = BoardId::main();
    let token = member_token(&net.store, &main, "alice", Role::Member).await;
    let waiting = parked_wait(&net, &token).await;
    net.store
        .remove_member(
            &main,
            &Principal::new("alice").unwrap(),
            audit(SecurityEventKind::MemberRemoved, NOW),
        )
        .await
        .unwrap();
    seed_thread(&net.store, &main).await;
    let reply = finished(waiting).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{}", reply.body);
    assert_eq!(reply.body, UNAUTHORIZED_BODY);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expiry_during_an_open_wait_ends_it_with_401() {
    let net = network().await;
    let main = BoardId::main();
    let token = member_token(&net.store, &main, "alice", Role::Member).await;
    let waiting = parked_wait(&net, &token).await;
    net.now.store(NOW + 2 * DAY, Ordering::SeqCst);
    seed_thread(&net.store, &main).await;
    let reply = finished(waiting).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{}", reply.body);
}
