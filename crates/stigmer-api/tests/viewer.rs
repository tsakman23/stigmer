//! The embedded viewer (ADR 0019): the page and its files, their security headers and cache
//! validators, and that the API's own routes and fallbacks are unchanged around them.

mod common;

use std::sync::Arc;

use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode};
use axum::Router;
use sha2::{Digest, Sha256};
use stigmer_api::{router, AllowAll, ApiConfig};
use stigmer_store_sqlite::SqliteStore;
use tokio::sync::watch;

use common::{send, Reply};

const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; \
                   img-src 'self' data:; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// (path, committed file, content type) for every viewer route.
const ASSETS: [(&str, &str, &str); 3] = [
    ("/", "index.html", "text/html; charset=utf-8"),
    ("/viewer/app.js", "app.js", "text/javascript; charset=utf-8"),
    ("/viewer/app.css", "app.css", "text/css; charset=utf-8"),
];

struct Local {
    app: Router,
    _shutdown: watch::Sender<bool>,
}

async fn local() -> Local {
    let store = Arc::new(SqliteStore::open_memory().await.unwrap());
    let (tx, rx) = watch::channel(false);
    Local {
        app: router(store, AllowAll, rx, ApiConfig::local()),
        _shutdown: tx,
    }
}

fn req(method: Method, uri: &str) -> Request<Body> {
    Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "127.0.0.1:7878")
        .body(Body::empty())
        .unwrap()
}

fn committed(name: &str) -> Vec<u8> {
    let path = format!("{}/assets/viewer/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("read {path}: {e}"))
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .unwrap_or_else(|| panic!("no {name} header"))
        .to_str()
        .unwrap()
}

/// Exactly one of each security header, with exactly the agreed value.
fn assert_security_headers(reply: &Reply, what: &str) {
    for (name, want) in [
        ("content-security-policy", CSP),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
    ] {
        let values: Vec<_> = reply.headers.get_all(name).iter().collect();
        assert_eq!(values.len(), 1, "{what}: one {name} header");
        assert_eq!(values[0], want, "{what}: {name}");
    }
}

fn strong_etag(bytes: &[u8]) -> String {
    let hex: String = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("\"{hex}\"")
}

#[tokio::test]
async fn the_page_is_html_with_the_security_headers() {
    let l = local().await;
    let reply = send(&l.app, req(Method::GET, "/")).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(
        header(&reply.headers, "content-type"),
        "text/html; charset=utf-8"
    );
    assert_security_headers(&reply, "/");
    assert_eq!(header(&reply.headers, "cache-control"), "no-cache");
}

#[tokio::test]
async fn every_viewer_file_is_the_committed_file_with_its_type_and_validator() {
    let l = local().await;
    for (path, file, content_type) in ASSETS {
        let reply = send(&l.app, req(Method::GET, path)).await;
        let bytes = committed(file);
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert_eq!(
            header(&reply.headers, "content-type"),
            content_type,
            "{path}"
        );
        assert_security_headers(&reply, path);
        assert_eq!(
            header(&reply.headers, "cache-control"),
            "no-cache",
            "{path}"
        );
        assert_eq!(
            header(&reply.headers, "etag"),
            strong_etag(&bytes),
            "{path}"
        );
        assert_eq!(
            reply.body.as_bytes(),
            bytes.as_slice(),
            "{path}: body is the committed {file}"
        );
    }
}

#[tokio::test]
async fn a_matching_if_none_match_is_a_304_without_a_body() {
    let l = local().await;
    for (path, file, _) in ASSETS {
        let etag = strong_etag(&committed(file));
        for presented in [
            etag.clone(),
            format!("W/{etag}"),
            format!("\"0000\", {etag}"),
            "*".to_owned(),
        ] {
            let mut request = req(Method::GET, path);
            request
                .headers_mut()
                .insert("if-none-match", presented.parse().unwrap());
            let reply = send(&l.app, request).await;
            assert_eq!(reply.status, StatusCode::NOT_MODIFIED, "{path} {presented}");
            assert!(reply.body.is_empty(), "{path} {presented}: no body");
            assert_eq!(header(&reply.headers, "etag"), etag, "{path}");
            assert_eq!(
                header(&reply.headers, "cache-control"),
                "no-cache",
                "{path}"
            );
            assert_security_headers(&reply, path);
        }
    }
}

#[tokio::test]
async fn a_stale_if_none_match_gets_the_file() {
    let l = local().await;
    let mut request = req(Method::GET, "/viewer/app.js");
    request
        .headers_mut()
        .insert("if-none-match", "\"stale\"".parse().unwrap());
    let reply = send(&l.app, request).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.body.as_bytes(), committed("app.js").as_slice());
}

#[tokio::test]
async fn head_answers_the_headers_without_a_body() {
    let l = local().await;
    for (path, file, content_type) in ASSETS {
        let reply = send(&l.app, req(Method::HEAD, path)).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert!(reply.body.is_empty(), "{path}: no body");
        assert_eq!(
            header(&reply.headers, "content-type"),
            content_type,
            "{path}"
        );
        assert_eq!(
            header(&reply.headers, "etag"),
            strong_etag(&committed(file))
        );
        assert_security_headers(&reply, path);
    }
}

#[tokio::test]
async fn unknown_api_paths_are_still_the_json_404() {
    let l = local().await;
    for path in ["/v1/nope", "/v1/", "/v1/boards/main/nope"] {
        let reply = send(&l.app, req(Method::GET, path)).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(header(&reply.headers, "content-type"), "application/json");
        assert_eq!(reply.json()["error"]["code"], "not_found", "{path}");
        assert!(
            reply.headers.get("content-security-policy").is_none(),
            "{path}"
        );
    }
}

#[tokio::test]
async fn other_unknown_paths_keep_the_existing_404() {
    let l = local().await;
    for path in [
        "/nope-not-api",
        "/viewer/",
        "/viewer/nope.js",
        "/index.html",
        "/viewer/app.js/x",
    ] {
        let reply = send(&l.app, req(Method::GET, path)).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(
            reply.body, r#"{"error":{"code":"not_found","message":"no such route"}}"#,
            "{path}"
        );
    }
}

#[tokio::test]
async fn wrong_methods_on_viewer_routes_are_the_existing_405() {
    let l = local().await;
    for (path, _, _) in ASSETS {
        for method in [Method::POST, Method::PUT, Method::DELETE] {
            let reply = send(&l.app, req(method.clone(), path)).await;
            assert_eq!(
                reply.status,
                StatusCode::METHOD_NOT_ALLOWED,
                "{method} {path}"
            );
            assert_eq!(
                reply.body,
                r#"{"error":{"code":"method_not_allowed","message":"method not allowed"}}"#,
                "{method} {path}"
            );
        }
    }
}

#[tokio::test]
async fn the_host_guard_covers_the_viewer() {
    let l = local().await;
    for (path, _, _) in ASSETS {
        let mut foreign = req(Method::GET, path);
        foreign
            .headers_mut()
            .insert("host", "attacker.example:7878".parse().unwrap());
        let reply = send(&l.app, foreign).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(reply.json()["error"]["code"], "forbidden", "{path}");

        let mut foreign_origin = req(Method::GET, path);
        foreign_origin
            .headers_mut()
            .insert("origin", "http://attacker.example".parse().unwrap());
        let reply = send(&l.app, foreign_origin).await;
        assert_eq!(reply.status, StatusCode::FORBIDDEN, "{path}");
    }
}

#[tokio::test]
async fn network_mode_serves_the_viewer_without_credentials_behind_the_peer_guard() {
    let net = common::network().await;
    for (path, file, _) in ASSETS {
        let reply = send(&net.app, common::request(Method::GET, path, None, None)).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert_eq!(reply.body.as_bytes(), committed(file).as_slice(), "{path}");
        assert_security_headers(&reply, path);

        let no_peer = req(Method::GET, path);
        let reply = send(&net.app, no_peer).await;
        assert_eq!(
            reply.status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "{path}: no peer address"
        );
    }
}
