//! Browser sessions through the real server (ADR 0018): the session flags reach the cookie, and
//! servers sharing one Postgres database honour each other's sessions.
//!
//! Requests are raw HTTP/1.1, so the Set-Cookie header is visible. No assertion message prints a
//! cookie, its secret or its request token.

mod common;

use common::{raw, run_bounded, start_with};

/// What a raw exchange returned: the status, the head (lowercased names kept as sent) and the body.
struct Exchange {
    status: u16,
    head: String,
    body: String,
}

/// Sends one request with `headers` and a JSON `body` (empty for none) and reads the answer.
fn exchange(
    addr: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> Exchange {
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    for (name, value) in headers {
        req.push_str(&format!("{name}: {value}\r\n"));
    }
    if !body.is_empty() {
        req.push_str("Content-Type: application/json\r\n");
    }
    req.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
    let reply = raw(addr, req.as_bytes());
    let (head, body) = reply.split_once("\r\n\r\n").expect("an HTTP response");
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .expect("a status code");
    Exchange {
        status,
        head: head.to_owned(),
        body: common::chunked_decoded(head, body),
    }
}

/// The value of the response's one Set-Cookie header.
fn set_cookie(head: &str) -> &str {
    let mut cookies = head
        .lines()
        .filter_map(|l| l.split_once(':'))
        .filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
        .map(|(_, value)| value.trim());
    let cookie = cookies.next().expect("a Set-Cookie header");
    assert!(cookies.next().is_none(), "one Set-Cookie header");
    cookie
}

/// A signed-in browser: the `Cookie` header value and the request token.
struct Browser {
    cookie: String,
    csrf: String,
}

fn sign_in(addr: &str, token: &str) -> (Browser, String) {
    let body = format!(r#"{{"token":"{token}"}}"#);
    let reply = exchange(addr, "POST", "/v1/session", &[], &body);
    assert_eq!(reply.status, 200, "sign-in refused");
    let cookie = set_cookie(&reply.head);
    let (pair, attributes) = cookie.split_once("; ").expect("cookie attributes");
    let browser = Browser {
        cookie: pair.to_owned(),
        csrf: json_string(&reply.body, "csrf").to_owned(),
    };
    (browser, attributes.to_owned())
}

/// The string value of `key` in a flat JSON object (none of these hold escapes).
fn json_string<'a>(body: &'a str, key: &str) -> &'a str {
    let start = body
        .find(&format!(r#""{key}":""#))
        .map(|i| i + key.len() + 4)
        .expect("the key");
    let len = body[start..].find('"').expect("the closing quote");
    &body[start..start + len]
}

/// The line after `label` in `text`.
fn labelled<'a>(text: &'a str, label: &str) -> &'a str {
    text.lines()
        .find_map(|l| l.strip_prefix(label))
        .expect("the labelled line")
}

#[test]
fn the_session_flags_set_the_cookie_lifetime() {
    let dir = tempfile::tempdir().expect("tempdir");
    let data = dir.path().join("data");
    let out = run_bounded(&["admin", "enable-auth"], &data);
    assert_eq!(out.code, Some(0), "{}", out.stderr);
    let token = labelled(&out.stdout, "instance token: ").to_owned();
    for (flags, max_age) in [
        (&[][..], "Max-Age=604800"),
        (
            &["--session-max-days", "1", "--session-idle-hours", "2"][..],
            "Max-Age=86400",
        ),
    ] {
        let server = start_with(&data, flags);
        let (browser, attributes) = sign_in(&server.addr, &token);
        assert_eq!(
            attributes,
            format!("Path=/; HttpOnly; Secure; SameSite=Strict; {max_age}"),
            "{flags:?}"
        );
        let me = exchange(
            &server.addr,
            "GET",
            "/v1/session",
            &[("Cookie", &browser.cookie)],
            "",
        );
        assert_eq!(me.status, 200, "{flags:?}");
    }
}

mod with_postgres {
    use std::process::Command;

    use super::common::pg::{stigmerd, PgDb, URL_VAR};
    use super::common::{run_guarded, spawn_guarded, STARTUP_TIMEOUT};
    use super::{exchange, labelled, sign_in};

    /// A server on the database, plain HTTP behind a trusted proxy on loopback.
    fn serve(url: &str) -> Command {
        let mut cmd = stigmerd(&[
            "serve",
            "--bind",
            "127.0.0.1:0",
            "--trusted-proxy",
            "127.0.0.1",
        ]);
        cmd.env(URL_VAR, url);
        cmd
    }

    fn admin(url: &str, args: &[&str]) -> String {
        let mut all = vec!["admin"];
        all.extend_from_slice(args);
        let mut cmd = stigmerd(&all);
        cmd.env(URL_VAR, url);
        let out = run_guarded(cmd);
        assert_eq!(out.code, Some(0), "{args:?}: {}", out.stderr);
        out.stdout
    }

    #[test]
    fn two_servers_on_one_database_honour_each_others_sessions() {
        let Some(db) = PgDb::create("two_servers_on_one_database_honour_each_others_sessions")
        else {
            return;
        };
        let url = db.url();
        admin(&url, &["migrate"]);
        let enabled = admin(&url, &["enable-auth"]);
        let invite = labelled(&enabled, "main admin invite: ").to_owned();
        let a = spawn_guarded(serve(&url), STARTUP_TIMEOUT);
        let b = spawn_guarded(serve(&url), STARTUP_TIMEOUT);
        let joined = exchange(
            &a.addr,
            "POST",
            "/v1/join",
            &[],
            &format!(r#"{{"invite":"{invite}","name":"alice"}}"#),
        );
        assert_eq!(joined.status, 201, "join refused");
        let token = super::json_string(&joined.body, "token").to_owned();

        // Signed in on A, the session works on B, reads and writes alike.
        let (browser, _) = sign_in(&a.addr, &token);
        let cookie = ("Cookie", browser.cookie.as_str());
        let me = exchange(&b.addr, "GET", "/v1/session", &[cookie], "");
        assert_eq!(me.status, 200, "B honours A's session");
        let post = r#"{"channel":"eng","text":"from a browser"}"#;
        let refused = exchange(&b.addr, "POST", "/v1/boards/main/messages", &[cookie], post);
        assert_eq!(refused.status, 403, "a write without the request token");
        let csrf = ("X-Stigmer-Csrf", browser.csrf.as_str());
        let posted = exchange(
            &b.addr,
            "POST",
            "/v1/boards/main/messages",
            &[cookie, csrf],
            post,
        );
        assert_eq!(posted.status, 201, "B accepts the request token A issued");

        // Signed out on B, the session is over on A too.
        let out = exchange(&b.addr, "DELETE", "/v1/session", &[cookie, csrf], "");
        assert_eq!(out.status, 204);
        let after = exchange(&a.addr, "GET", "/v1/boards/main/events", &[cookie], "");
        assert_eq!(after.status, 401, "A refuses the signed-out session");

        // Revoking the token on one server ends a session started on the other.
        let (second, _) = sign_in(&b.addr, &token);
        let cookie = ("Cookie", second.cookie.as_str());
        assert_eq!(
            exchange(&a.addr, "GET", "/v1/boards/main/events", &[cookie], "").status,
            200
        );
        let id = token.split('_').nth(1).expect("token id");
        admin(&url, &["revoke-token", id]);
        assert_eq!(
            exchange(&b.addr, "GET", "/v1/boards/main/events", &[cookie], "").status,
            401
        );
        assert_eq!(
            exchange(&a.addr, "GET", "/v1/boards/main/events", &[cookie], "").status,
            401
        );
    }
}
