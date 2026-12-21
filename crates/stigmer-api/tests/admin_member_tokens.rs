//! A board admin issues a new token for an existing member, shown once (ADR 0026): the token
//! keeps the member's role and kind, old tokens stay as they are, a member holds at most
//! `MAX_LIVE_MEMBER_TOKENS` live tokens, and the secret appears nowhere but the answer.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::json;
use stigmer_core::{PrincipalKind, Role, MAX_LIVE_MEMBER_TOKENS, TOKEN_PREFIX};
use stigmer_store::IdentityStore;

fn issue_request(on: &str, name: &str, token: &str) -> axum::http::Request<axum::body::Body> {
    let uri = format!("/v1/boards/{on}/members/{name}/tokens");
    request(Method::POST, &uri, Some(token), None)
}

async fn issue(net: &Net, on: &str, name: &str, token: &str) -> Reply {
    send(&net.app, issue_request(on, name, token)).await
}

/// The token of a successful issue.
fn issued(reply: &Reply) -> String {
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
    reply.json()["token"].as_str().unwrap().to_owned()
}

/// A refusal never carries a token: the marker every token starts with is absent.
fn refused(reply: &Reply, status: StatusCode, code: &str) {
    assert_eq!(reply.status, status, "{}", reply.body);
    assert_eq!(reply.json()["error"]["code"], code, "{}", reply.body);
    assert!(!reply.body.contains(TOKEN_PREFIX), "{}", reply.body);
}

#[tokio::test]
async fn an_admin_issues_a_token_that_authenticates_as_the_member() {
    let net = network().await;
    let main = board("main");
    let admin = member_token(&net.store, &main, "ann", Role::Admin).await;
    let old = member_of_kind(
        &*net.store,
        &main,
        "bob",
        PrincipalKind::Agent,
        Role::Member,
    )
    .await;
    let root = instance_token(&net.store).await;
    for caller in [&admin, &root] {
        let reply = issue(&net, "main", "bob", caller).await;
        let token = issued(&reply);
        assert_eq!(
            reply.headers["cache-control"], "no-store",
            "it carries a secret"
        );
        let body = reply.json();
        let mut keys: Vec<_> = body.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            ["board", "expires_at_ms", "kind", "name", "role", "token"]
        );
        // The member's role and kind, never the caller's (an admin, a person, or no role).
        assert_eq!(
            [&body["board"], &body["name"], &body["role"], &body["kind"]],
            [
                &json!("main"),
                &json!("bob"),
                &json!("member"),
                &json!("agent")
            ]
        );
        assert_eq!(body["expires_at_ms"], NOW + 90 * DAY);
        let me = get(&net, "/v1/whoami", &token).await;
        assert_eq!(me.status, StatusCode::OK, "{}", me.body);
        let me = me.json();
        assert_eq!(
            [&me["principal"], &me["board"], &me["role"], &me["kind"]],
            [
                &json!("bob"),
                &json!("main"),
                &json!("member"),
                &json!("agent")
            ]
        );
        assert_eq!(me["instance_admin"], false);
        assert_eq!(
            get(&net, "/v1/boards/main/events", &token).await.status,
            StatusCode::OK
        );
    }
    // Not a rotation: the member's old token still works.
    assert_eq!(get(&net, "/v1/whoami", &old).await.status, StatusCode::OK);
}

#[tokio::test]
async fn an_unknown_member_gets_the_answer_removing_one_gets() {
    let net = network().await;
    let admin = member_token(&net.store, &board("main"), "ann", Role::Admin).await;
    let before = net.store.security_log(1_000).await.unwrap().len();
    for name in ["ghost", "Not%20a%20name"] {
        let removed = delete(&net, &format!("/v1/boards/main/members/{name}"), &admin).await;
        let reply = issue(&net, "main", name, &admin).await;
        refused(&reply, StatusCode::NOT_FOUND, "not_found");
        assert_eq!(reply.body, removed.body, "{name}");
    }
    assert_eq!(
        net.store.security_log(1_000).await.unwrap().len(),
        before,
        "a refusal writes no row"
    );
    let anon = request(
        Method::POST,
        "/v1/boards/main/members/ann/tokens",
        None,
        None,
    );
    assert_eq!(send(&net.app, anon).await.body, UNAUTHORIZED_BODY);
}

#[tokio::test]
async fn the_cap_refuses_one_more_live_token_and_a_revocation_frees_a_place() {
    let net = network().await;
    let main = board("main");
    let admin = member_token(&net.store, &main, "ann", Role::Admin).await;
    let old = member_token(&net.store, &main, "bob", Role::Member).await;
    let mut tokens = Vec::new();
    // Bob holds one token already.
    for _ in 1..MAX_LIVE_MEMBER_TOKENS {
        tokens.push(issued(&issue(&net, "main", "bob", &admin).await));
    }
    let before = net.store.security_log(1_000).await.unwrap().len();
    let over = issue(&net, "main", "bob", &admin).await;
    refused(&over, StatusCode::CONFLICT, "member_token_cap");
    assert_eq!(
        net.store.security_log(1_000).await.unwrap().len(),
        before,
        "a refusal writes no row"
    );
    let listed = get(&net, "/v1/boards/main/tokens", &admin).await.json();
    let bobs = listed["tokens"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["principal"] == "bob")
        .count();
    assert_eq!(bobs, MAX_LIVE_MEMBER_TOKENS as usize);

    let revoke = format!("/v1/boards/main/tokens/{}", token_id(&old));
    assert_eq!(
        delete(&net, &revoke, &admin).await.status,
        StatusCode::NO_CONTENT
    );
    tokens.push(issued(&issue(&net, "main", "bob", &admin).await));
    // The revoked token stays revoked; every issued one works.
    assert_eq!(get(&net, "/v1/whoami", &old).await.body, UNAUTHORIZED_BODY);
    for token in &tokens {
        assert_eq!(get(&net, "/v1/whoami", token).await.status, StatusCode::OK);
    }
    refused(
        &issue(&net, "main", "bob", &admin).await,
        StatusCode::CONFLICT,
        "member_token_cap",
    );
}

#[tokio::test]
async fn issuing_writes_one_row_naming_the_admin_and_the_member_never_the_secret() {
    let net = network().await;
    let main = board("main");
    let admin = member_token(&net.store, &main, "ann", Role::Admin).await;
    member_token(&net.store, &main, "bob", Role::Member).await;
    let before = net.store.security_log(1_000).await.unwrap().len();
    let req = from_peer(issue_request("main", "bob", &admin), "192.0.2.7");
    let token = issued(&send(&net.app, req).await);
    let log = net.store.security_log(1_000).await.unwrap();
    assert_eq!(log.len(), before + 1, "one row");
    let row = &log[0];
    assert_eq!(row.kind, SecurityEventKind::MemberTokenIssued);
    assert_eq!(row.board, Some(main));
    assert_eq!(row.principal.as_deref(), Some("ann"), "the admin did it");
    assert_eq!(
        row.detail,
        format!("source=192.0.2.7 token={} member=bob", token_id(&token))
    );
    let secret = &token[TOKEN_PREFIX.len() + 17..];
    assert!(!row.detail.contains(secret), "{row:?}");
}

#[tokio::test]
async fn a_browser_session_needs_the_request_token() {
    let net = network().await;
    let main = board("main");
    let admin = member_token(&net.store, &main, "ann", Role::Admin).await;
    member_token(&net.store, &main, "bob", Role::Member).await;
    let browser = sign_in(&net, &admin).await;
    let uri = "/v1/boards/main/members/bob/tokens";
    let bare = with_cookie(request(Method::POST, uri, None, None), &browser.cookie);
    let refused_reply = send(&net.app, bare).await;
    assert_ne!(
        refused_reply.status,
        StatusCode::CREATED,
        "{}",
        refused_reply.body
    );
    assert!(!refused_reply.body.contains(TOKEN_PREFIX));
    let with = with_header(
        with_cookie(request(Method::POST, uri, None, None), &browser.cookie),
        "x-stigmer-csrf",
        &browser.csrf,
    );
    issued(&send(&net.app, with).await);
    // One token from the setup and one from the request that carried the request token.
    let creds = net.store.list_credentials(&board("main")).await.unwrap();
    assert_eq!(
        creds
            .iter()
            .filter(|c| c.principal.as_str() == "bob")
            .count(),
        2
    );
}

#[tokio::test]
async fn a_removed_member_gets_the_answer_an_unknown_one_gets() {
    let net = network().await;
    let main = board("main");
    let admin = member_token(&net.store, &main, "ann", Role::Admin).await;
    member_token(&net.store, &main, "bob", Role::Member).await;
    let removed = delete(&net, "/v1/boards/main/members/bob", &admin).await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    let again = issue(&net, "main", "bob", &admin).await;
    let unknown = issue(&net, "main", "ghost", &admin).await;
    refused(&again, StatusCode::NOT_FOUND, "not_found");
    assert_eq!(
        again.body.replace("bob", "ghost"),
        unknown.body,
        "the same answer as for a name never seen"
    );
    let creds = net.store.list_credentials(&main).await.unwrap();
    assert!(
        creds
            .iter()
            .filter(|c| c.principal.as_str() == "bob")
            .all(|c| c.revoked_at_ms.is_some()),
        "no live token for a removed member"
    );
}

/// The route reads no body: whatever is sent, JSON or not, is ignored.
#[tokio::test]
async fn a_request_body_is_ignored() {
    let net = network().await;
    let main = board("main");
    let admin = member_token(&net.store, &main, "ann", Role::Admin).await;
    member_of_kind(
        &*net.store,
        &main,
        "bob",
        PrincipalKind::Agent,
        Role::Member,
    )
    .await;
    let body = json!({"role": "admin", "kind": "human", "label": "x"});
    let req = request(
        Method::POST,
        "/v1/boards/main/members/bob/tokens",
        Some(&admin),
        Some(&body),
    );
    let reply = send(&net.app, req).await;
    issued(&reply);
    assert_eq!(
        reply.json()["role"],
        "member",
        "the body cannot set the role"
    );
    assert_eq!(reply.json()["kind"], "agent");
    let mut junk = issue_request("main", "bob", &admin);
    *junk.body_mut() = axum::body::Body::from("not json");
    issued(&send(&net.app, junk).await);
}
