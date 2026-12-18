//! Helpers for the browser session tests: signing in, and requests that carry the cookie.

use axum::body::Body;
use axum::http::header::SET_COOKIE;
use axum::http::{Method, Request, StatusCode};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::{json, Value};
use stigmer_core::{hash_secret, parse_session_secret, Role};
use stigmer_store::Store;

use super::{
    audit, board, member_token, request, send, Net, Reply, SecurityEventKind, NOW,
    UNAUTHORIZED_BODY,
};

pub const HOUR: i64 = 3_600_000;
pub const COOKIE_ATTRS: &str = "Path=/; HttpOnly; Secure; SameSite=Strict";

/// A signed-in browser: its cookie value and the request token the server returned.
pub struct Browser {
    pub cookie: String,
    pub csrf: String,
    pub body: Value,
    pub set_cookie: String,
}

/// The request token for a cookie value, derived as ADR 0018 says.
pub fn expected_csrf(cookie: &str) -> String {
    let (_, secret) = parse_session_secret(cookie).unwrap();
    URL_SAFE_NO_PAD.encode(hash_secret(&format!("stigmer-csrf-v1:{secret}")))
}

pub fn sign_in_request(token: &str) -> Request<Body> {
    request(
        Method::POST,
        "/v1/session",
        None,
        Some(&json!({ "token": token })),
    )
}

pub async fn sign_in(net: &Net, token: &str) -> Browser {
    signed_in(send(&net.app, sign_in_request(token)).await)
}

/// The browser a successful sign-in reply set up.
pub fn signed_in(reply: Reply) -> Browser {
    assert_eq!(
        reply.status,
        StatusCode::OK,
        "sign-in refused: {}",
        reply.json()["error"]
    );
    let cookies: Vec<&str> = reply
        .headers
        .get_all(SET_COOKIE)
        .iter()
        .map(|v| v.to_str().unwrap())
        .collect();
    assert_eq!(cookies.len(), 1, "exactly one Set-Cookie");
    let set_cookie = cookies[0].to_owned();
    let pair = set_cookie.split(';').next().unwrap();
    let cookie = pair
        .strip_prefix("__Host-stigmer_session=")
        .expect("the cookie is named __Host-stigmer_session")
        .to_owned();
    let body = reply.json();
    let csrf = body["csrf"].as_str().expect("a csrf field").to_owned();
    Browser {
        cookie,
        csrf,
        body,
        set_cookie,
    }
}

/// The Set-Cookie attributes after the value, which hold no secret.
pub fn attributes(set_cookie: &str) -> &str {
    set_cookie.split_once("; ").map_or("", |(_, rest)| rest)
}

pub fn with_cookie(mut req: Request<Body>, cookie: &str) -> Request<Body> {
    req.headers_mut().insert(
        "cookie",
        format!("theme=dark; __Host-stigmer_session={cookie}")
            .parse()
            .unwrap(),
    );
    req
}

pub fn with_header(mut req: Request<Body>, name: &'static str, value: &str) -> Request<Body> {
    req.headers_mut().insert(name, value.parse().unwrap());
    req
}

pub fn cookie_get(uri: &str, cookie: &str) -> Request<Body> {
    with_cookie(request(Method::GET, uri, None, None), cookie)
}

pub fn cookie_post(cookie: &str, csrf: Option<&str>) -> Request<Body> {
    let req = with_cookie(
        request(
            Method::POST,
            "/v1/boards/main/messages",
            None,
            Some(&json!({"channel": "eng", "text": "from a browser"})),
        ),
        cookie,
    );
    match csrf {
        Some(token) => with_header(req, "x-stigmer-csrf", token),
        None => req,
    }
}

pub fn sign_out_request(cookie: &str, csrf: Option<&str>) -> Request<Body> {
    let req = with_cookie(request(Method::DELETE, "/v1/session", None, None), cookie);
    match csrf {
        Some(token) => with_header(req, "x-stigmer-csrf", token),
        None => req,
    }
}

pub async fn events_status(net: &Net, cookie: &str) -> StatusCode {
    send(&net.app, cookie_get("/v1/boards/main/events", cookie))
        .await
        .status
}

pub fn assert_plain_401(reply: &Reply, what: &str) {
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{what}");
    assert_eq!(reply.body, UNAUTHORIZED_BODY, "{what}");
    assert!(reply.headers.get(SET_COOKIE).is_none(), "{what}: no cookie");
}

/// A second board with a member whose token is returned.
pub async fn team_member(net: &Net, name: &str) -> String {
    let team = board("team");
    if net.store.get_board(&team).await.is_err() {
        net.store
            .create_board(&team, None, audit(SecurityEventKind::BoardCreated, NOW))
            .await
            .unwrap();
    }
    member_token(&net.store, &team, name, Role::Member).await
}
