//! Browser sessions (ADR 0018): refusals. Every refused sign-in and cookie is the same 401, the
//! failed-authentication limit applies, and no secret reaches a response or the security log.
//!
//! No assertion message prints a session cookie, its secret or its request token.

mod common;

use std::sync::atomic::Ordering;
use std::sync::Arc;

use axum::http::header::SET_COOKIE;
use axum::http::{Method, StatusCode};
use common::*;
use serde_json::json;
use stigmer_api::{router, ApiConfig, RoleAuthorize};
use stigmer_core::{parse_session_secret, BoardId, Role};
use stigmer_store::{CredentialScope, IdentityStore, Store};
use stigmer_store_sqlite::SqliteStore;
use tokio::sync::watch;

#[tokio::test]
async fn every_refused_sign_in_is_the_same_401() {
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
    let archived = team_member(&net, "dave").await;
    net.store
        .archive_board(&board("team"), audit(SecurityEventKind::BoardArchived, NOW))
        .await
        .unwrap();
    let secret = &good[good.len() - 43..];
    let flipped = if secret.starts_with('A') { 'B' } else { 'A' };
    let wrong_secret = format!("{}{flipped}{}", &good[..good.len() - 43], &secret[1..]);
    let unknown_id = format!("stg1_0000000000000000_{secret}");
    let as_invite = format!("stgi1_{}", &good["stg1_".len()..]);
    let as_session = format!("stgs1_{}", &good["stg1_".len()..]);
    let refused = [
        "",
        "garbage",
        &as_invite,
        &as_session,
        &unknown_id,
        &wrong_secret,
        &expired,
        &revoked,
        &not_a_member,
        &archived,
    ];
    let mut first: Option<Reply> = None;
    for (i, token) in refused.iter().enumerate() {
        let reply = send(&net.app, sign_in_request(token)).await;
        assert_plain_401(&reply, &format!("refused token #{i}"));
        match &first {
            Some(f) => assert_eq!(reply.headers, f.headers, "refused token #{i}"),
            None => first = Some(reply),
        }
    }
    // A body that is not a sign-in request is a 400 that echoes nothing of it.
    for body in [json!({}), json!({"token": 5}), json!({"tokn": good})] {
        let reply = send(
            &net.app,
            request(Method::POST, "/v1/session", None, Some(&body)),
        )
        .await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert!(!reply.body.contains(secret), "the token is not echoed");
    }
    // The good token still signs in.
    sign_in(&net, &good).await;
}

#[tokio::test]
async fn an_unknown_session_and_a_wrong_secret_are_the_same_401() {
    let net = network().await;
    let token = member_token(&net.store, &BoardId::main(), "alice", Role::Member).await;
    let browser = sign_in(&net, &token).await;
    let secret = &browser.cookie[browser.cookie.len() - 43..];
    let flipped = if secret.starts_with('A') { 'B' } else { 'A' };
    let wrong_secret = format!(
        "{}{flipped}{}",
        &browser.cookie[..browser.cookie.len() - 43],
        &secret[1..]
    );
    let unknown_id = format!("stgs1_0000000000000000_{secret}");
    let as_token = format!("stg1_{}", &browser.cookie["stgs1_".len()..]);
    let cookies = [
        unknown_id,
        wrong_secret,
        as_token,
        "garbage".to_owned(),
        String::new(),
    ];
    let mut first: Option<Reply> = None;
    for (i, cookie) in cookies.iter().enumerate() {
        let reply = send(&net.app, cookie_get("/v1/boards/main/events", cookie)).await;
        assert_plain_401(&reply, &format!("cookie #{i}"));
        match &first {
            Some(f) => assert_eq!(reply.headers, f.headers, "cookie #{i}"),
            None => first = Some(reply),
        }
    }
    // The failures did not end the real session.
    assert_eq!(events_status(&net, &browser.cookie).await, StatusCode::OK);
}

#[tokio::test]
async fn the_failed_authentication_limit_applies_to_sign_in() {
    let net = network_with(RoleAuthorize, |_| {}).await;
    let budget = ApiConfig::network().limits.auth_failures_per_minute;
    let token = member_token(&net.store, &BoardId::main(), "alice", Role::Member).await;
    // Successful sign-ins cost nothing.
    for _ in 0..budget + 2 {
        sign_in(&net, &token).await;
    }
    for i in 0..budget {
        let reply = send(&net.app, sign_in_request("stg1_garbage")).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "attempt {i}");
    }
    let reply = send(&net.app, sign_in_request(&token)).await;
    assert_eq!(reply.status, StatusCode::TOO_MANY_REQUESTS);
    assert!(reply.headers.get("retry-after").is_some());
    let log = net.store.security_log(50).await.unwrap();
    assert!(log.iter().any(|e| e.kind == SecurityEventKind::AuthFailed));
    assert!(log.iter().any(|e| e.kind == SecurityEventKind::RateLimited));
    // Another source is not limited.
    let other = from_peer(sign_in_request(&token), "198.51.100.7");
    assert_eq!(send(&net.app, other).await.status, StatusCode::OK);
}

#[tokio::test]
async fn the_session_secret_never_appears_in_errors_or_the_security_log() {
    let net = network().await;
    let token = member_token(&net.store, &BoardId::main(), "alice", Role::Member).await;
    let browser = sign_in(&net, &token).await;
    let (_, secret) = parse_session_secret(&browser.cookie).unwrap();
    let wrong = format!("{}A", &browser.cookie[..browser.cookie.len() - 1]);
    let mut replies = vec![
        send(&net.app, cookie_post(&browser.cookie, None)).await,
        send(&net.app, cookie_post(&browser.cookie, Some("nope"))).await,
        send(&net.app, cookie_get("/v1/boards/main/events", &wrong)).await,
        send(
            &net.app,
            with_cookie(
                request(Method::GET, "/v1/boards/main/events", Some(&token), None),
                &browser.cookie,
            ),
        )
        .await,
        send(
            &net.app,
            cookie_get("/v1/boards/ghost/events", &browser.cookie),
        )
        .await,
    ];
    replies.push(
        send(
            &net.app,
            sign_out_request(&browser.cookie, Some(&browser.csrf)),
        )
        .await,
    );
    replies.push(send(&net.app, cookie_get("/v1/session", &browser.cookie)).await);
    let mut texts: Vec<(String, String)> = replies
        .iter()
        .enumerate()
        .map(|(i, r)| (format!("reply #{i}"), format!("{} {:?}", r.body, r.headers)))
        .collect();
    for event in net.store.security_log(100).await.unwrap() {
        texts.push(("a security log row".to_owned(), format!("{event:?}")));
    }
    for (what, text) in &texts {
        for (name, needle) in [
            ("the secret", secret.as_str()),
            ("the request token", browser.csrf.as_str()),
        ] {
            assert!(!text.contains(needle), "{name} leaked into {what}");
        }
    }
}

#[tokio::test]
async fn a_cookie_without_the_host_prefix_is_not_a_session() {
    let net = network().await;
    let token = member_token(&net.store, &BoardId::main(), "alice", Role::Member).await;
    let browser = sign_in(&net, &token).await;
    // The same valid value under the unprefixed name, as a sibling subdomain could plant it.
    let mut req = request(Method::GET, "/v1/boards/main/events", None, None);
    req.headers_mut().insert(
        "cookie",
        format!("stigmer_session={}", browser.cookie)
            .parse()
            .unwrap(),
    );
    let reply = send(&net.app, req).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert_eq!(reply.body, UNAUTHORIZED_BODY);
    // Under its real name it works.
    let reply = send(
        &net.app,
        cookie_get("/v1/boards/main/events", &browser.cookie),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
}

#[tokio::test]
async fn a_sign_in_whose_session_cannot_be_stored_is_refused_like_a_bad_token() {
    let inner = SqliteStore::open_memory().await.unwrap();
    inner
        .enable_network_mode(audit(SecurityEventKind::ModeEnabled, NOW))
        .await
        .unwrap();
    let token = member_token(&inner, &BoardId::main(), "alice", Role::Member).await;
    let store = Arc::new(LogFailingStore::new(inner));
    let mut config = ApiConfig::network();
    config.clock = Arc::new(|| NOW);
    config.limits.auth_failures_per_minute = 1;
    let (_tx, rx) = watch::channel(false);
    let app = router(Arc::clone(&store), RoleAuthorize, rx, config);
    // The credential vanishes between sign-in's check and the session insert.
    store.session_credential_gone.store(true, Ordering::SeqCst);
    let reply = send(&app, sign_in_request(&token)).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert_eq!(reply.body, UNAUTHORIZED_BODY);
    assert!(reply.headers.get(SET_COOKIE).is_none());
    // Logged as a failed authentication, naming the token's public id only.
    let log = store.security_log(10).await.unwrap();
    assert_eq!(log[0].kind, SecurityEventKind::AuthFailed);
    assert!(log[0].detail.contains(token_id(&token).as_str()));
    // And counted: the source's one failure is spent, so even a good sign-in is limited now.
    store.session_credential_gone.store(false, Ordering::SeqCst);
    let reply = send(&app, sign_in_request(&token)).await;
    assert_eq!(reply.status, StatusCode::TOO_MANY_REQUESTS);
}
