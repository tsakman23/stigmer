//! Browser sessions (ADR 0018): how a session ends. Revoking its token, archiving its board,
//! removing its member, idle and absolute expiry, and sign-out. Time comes from the test clock.
//!
//! No assertion message prints a session cookie, its secret or its request token.

mod common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use axum::http::header::SET_COOKIE;
use axum::http::{Method, StatusCode};
use common::*;
use stigmer_api::{ApiConfig, RoleAuthorize};
use stigmer_core::{parse_session_secret, BoardId, Principal, Role};
use stigmer_store::{IdentityStore, Store};

#[tokio::test]
async fn revoking_the_token_ends_every_session_made_from_it() {
    let net = network().await;
    let admin = member_token(&net.store, &BoardId::main(), "ann", Role::Admin).await;
    let token = member_token(&net.store, &BoardId::main(), "alice", Role::Member).await;
    let first = sign_in(&net, &token).await;
    let second = sign_in(&net, &token).await;
    let uri = format!("/v1/boards/main/tokens/{}", token_id(&token));
    assert_eq!(
        delete(&net, &uri, &admin).await.status,
        StatusCode::NO_CONTENT
    );
    for browser in [&first, &second] {
        let reply = send(
            &net.app,
            cookie_get("/v1/boards/main/events", &browser.cookie),
        )
        .await;
        assert_plain_401(&reply, "a session of a revoked token");
        let reply = send(&net.app, cookie_get("/v1/session", &browser.cookie)).await;
        assert_plain_401(&reply, "GET /v1/session of a revoked token");
    }
}

#[tokio::test]
async fn archiving_the_board_with_revocation_ends_its_sessions() {
    let net = network().await;
    let token = team_member(&net, "alice").await;
    let browser = sign_in(&net, &token).await;
    let team_events = "/v1/boards/team/events";
    assert_eq!(
        send(&net.app, cookie_get(team_events, &browser.cookie))
            .await
            .status,
        StatusCode::OK
    );
    let root = instance_token(&net.store).await;
    let reply = send(
        &net.app,
        request(Method::POST, "/v1/boards/team/archive", Some(&root), None),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let reply = send(&net.app, cookie_get(team_events, &browser.cookie)).await;
    assert_plain_401(&reply, "a session on a board archived with revocation");
}

#[tokio::test]
async fn a_session_ends_when_its_board_is_archived_even_if_the_token_is_not_revoked() {
    let net = network().await;
    let token = team_member(&net, "alice").await;
    let browser = sign_in(&net, &token).await;
    net.store
        .archive_board(&board("team"), audit(SecurityEventKind::BoardArchived, NOW))
        .await
        .unwrap();
    let reply = send(
        &net.app,
        cookie_get("/v1/boards/team/events", &browser.cookie),
    )
    .await;
    assert_plain_401(&reply, "a session on an archived board");
    // Bearer behaviour is unchanged: the unrevoked token still reads the archived board.
    assert_eq!(
        get(&net, "/v1/boards/team/events", &token).await.status,
        StatusCode::OK
    );
}

#[tokio::test]
async fn removing_the_member_ends_their_sessions() {
    let net = network().await;
    let token = member_token(&net.store, &BoardId::main(), "alice", Role::Member).await;
    let browser = sign_in(&net, &token).await;
    net.store
        .remove_member(
            &BoardId::main(),
            &Principal::new("alice").unwrap(),
            audit(SecurityEventKind::MemberRemoved, NOW),
        )
        .await
        .unwrap();
    let reply = send(
        &net.app,
        cookie_get("/v1/boards/main/events", &browser.cookie),
    )
    .await;
    assert_plain_401(&reply, "a session of a removed member");
}

#[tokio::test]
async fn idle_expiry_slides_and_absolute_expiry_holds() {
    let net = network_with(RoleAuthorize, |c| {
        c.limits.auth_failures_per_minute = 10_000;
        c.session_idle = Duration::from_secs(3_600);
        c.session_max = Duration::from_secs(3 * 3_600);
    })
    .await;
    let token = member_token(&net.store, &BoardId::main(), "alice", Role::Member).await;
    let browser = sign_in(&net, &token).await;
    assert_eq!(
        attributes(&browser.set_cookie),
        format!("{COOKIE_ATTRS}; Max-Age=10800")
    );
    assert_eq!(browser.body["expires_at_ms"], NOW + 3 * HOUR);
    // Used just inside the idle limit each time, it lives until the absolute limit.
    for step in 1..=3 {
        net.now.store(NOW + step * (HOUR - 1), Ordering::SeqCst);
        assert_eq!(
            events_status(&net, &browser.cookie).await,
            StatusCode::OK,
            "step {step}"
        );
    }
    net.now.store(NOW + 3 * HOUR, Ordering::SeqCst);
    assert_eq!(
        events_status(&net, &browser.cookie).await,
        StatusCode::UNAUTHORIZED,
        "absolute expiry"
    );
    // Left alone for the idle limit, a fresh session ends.
    let idle = sign_in(&net, &token).await;
    let started = NOW + 3 * HOUR;
    net.now.store(started + HOUR - 1, Ordering::SeqCst);
    assert_eq!(events_status(&net, &idle.cookie).await, StatusCode::OK);
    net.now.store(started + 2 * HOUR - 1, Ordering::SeqCst);
    assert_eq!(
        events_status(&net, &idle.cookie).await,
        StatusCode::UNAUTHORIZED,
        "idle expiry"
    );
}

#[tokio::test]
async fn the_default_limits_are_eight_hours_idle_and_seven_days() {
    let config = ApiConfig::network();
    assert_eq!(config.session_idle, Duration::from_secs(8 * 3_600));
    assert_eq!(config.session_max, Duration::from_secs(7 * 24 * 3_600));
    let net = network().await;
    let token = member_token(&net.store, &BoardId::main(), "alice", Role::Member).await;
    let browser = sign_in(&net, &token).await;
    net.now.store(NOW + 8 * HOUR - 1, Ordering::SeqCst);
    assert_eq!(events_status(&net, &browser.cookie).await, StatusCode::OK);
    net.now.store(NOW + 16 * HOUR - 1, Ordering::SeqCst);
    assert_eq!(
        events_status(&net, &browser.cookie).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn last_seen_is_touched_at_most_once_a_minute() {
    let net = network().await;
    let token = member_token(&net.store, &BoardId::main(), "alice", Role::Member).await;
    let browser = sign_in(&net, &token).await;
    let (id, _) = parse_session_secret(&browser.cookie).unwrap();
    let last_seen = || async {
        net.store
            .find_session(&id)
            .await
            .unwrap()
            .unwrap()
            .last_seen_ms
    };
    net.now.store(NOW + 59_999, Ordering::SeqCst);
    assert_eq!(events_status(&net, &browser.cookie).await, StatusCode::OK);
    assert_eq!(last_seen().await, NOW);
    net.now.store(NOW + 60_000, Ordering::SeqCst);
    assert_eq!(events_status(&net, &browser.cookie).await, StatusCode::OK);
    assert_eq!(last_seen().await, NOW + 60_000);
}

#[tokio::test]
async fn a_refused_cookie_request_does_not_count_as_use() {
    let net = network().await;
    let token = member_token(&net.store, &BoardId::main(), "alice", Role::Member).await;
    let browser = sign_in(&net, &token).await;
    let (id, _) = parse_session_secret(&browser.cookie).unwrap();
    let seen = || async {
        let session = net.store.find_session(&id).await.unwrap().unwrap();
        let credential = net
            .store
            .find_credential(&token_id(&token))
            .await
            .unwrap()
            .unwrap();
        (session.last_seen_ms, credential.last_seen_ms)
    };
    assert_eq!(seen().await, (NOW, Some(NOW)));
    net.now.store(NOW + 2 * 60_000, Ordering::SeqCst);
    let refused = [
        ("no request token", cookie_post(&browser.cookie, None)),
        (
            "another origin",
            with_header(
                with_header(
                    cookie_get("/v1/boards/main/events", &browser.cookie),
                    "host",
                    "localhost:7878",
                ),
                "origin",
                "http://127.0.0.1:7878",
            ),
        ),
    ];
    for (what, req) in refused {
        assert_eq!(
            send(&net.app, req).await.status,
            StatusCode::FORBIDDEN,
            "{what}"
        );
        assert_eq!(seen().await, (NOW, Some(NOW)), "{what} left no trace");
    }
    // An accepted request stamps both.
    assert_eq!(events_status(&net, &browser.cookie).await, StatusCode::OK);
    let later = NOW + 2 * 60_000;
    assert_eq!(seen().await, (later, Some(later)));
}

#[tokio::test]
async fn sign_out_ends_the_session_on_the_server_and_clears_the_cookie() {
    let net = network().await;
    let token = member_token(&net.store, &BoardId::main(), "alice", Role::Member).await;
    let browser = sign_in(&net, &token).await;
    let (id, _) = parse_session_secret(&browser.cookie).unwrap();
    let stored = net.store.find_session(&id).await.unwrap().unwrap();
    net.now.store(NOW + 5_000, Ordering::SeqCst);
    let reply = send(
        &net.app,
        sign_out_request(&browser.cookie, Some(&browser.csrf)),
    )
    .await;
    assert_eq!(reply.status, StatusCode::NO_CONTENT);
    assert_eq!(
        reply.headers.get(SET_COOKIE).unwrap(),
        &format!("__Host-stigmer_session=; {COOKIE_ATTRS}; Max-Age=0")
    );
    // The old cookie, replayed, is refused everywhere.
    assert_plain_401(
        &send(
            &net.app,
            cookie_get("/v1/boards/main/events", &browser.cookie),
        )
        .await,
        "a signed-out cookie",
    );
    assert_plain_401(
        &send(
            &net.app,
            sign_out_request(&browser.cookie, Some(&browser.csrf)),
        )
        .await,
        "signing out twice",
    );
    let ended = net.store.find_session(&id).await.unwrap().unwrap();
    assert_eq!(ended.revoked_at_ms, Some(NOW + 5_000));
    // The security log: started at the session's creation, ended at its revocation.
    let log = net.store.security_log(50).await.unwrap();
    let row = |kind| log.iter().find(|e| e.kind == kind).unwrap();
    let started = row(SecurityEventKind::SessionStarted);
    assert_eq!(started.at_ms, stored.created_at_ms);
    assert_eq!(started.board, Some(BoardId::main()));
    assert_eq!(started.principal.as_deref(), Some("alice"));
    assert!(started.detail.contains(&format!("session={id}")));
    let ended_row = row(SecurityEventKind::SessionEnded);
    assert_eq!(ended_row.at_ms, NOW + 5_000);
    assert!(ended_row.detail.contains(&format!("session={id}")));
    // The token itself still works: signing out ends the session only.
    assert_eq!(
        get(&net, "/v1/boards/main/events", &token).await.status,
        StatusCode::OK
    );
}
