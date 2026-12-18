//! What `stigmer tasks` sends and how it handles the connection: query parameters, the
//! idempotency key of a create (kept across a retry), a claim cut off after sending (never
//! retried), and a claim the server holds open.

mod common;

use std::time::Duration;

use common::fixtures::header;
use common::scripted::Scripted;
use common::{finish, Capture, CliUser, Guard};

#[test]
fn list_and_claim_send_the_filters_and_create_sends_a_fresh_key_each_run() {
    let capture = Capture::start(200, r#"{"tasks":[]}"#);
    let user = CliUser::new();
    let run = user.run(&[
        "--url",
        &capture.url,
        "tasks",
        "list",
        "--ready",
        "--label",
        "a=b",
        "--for",
        "bob",
        "--limit",
        "3",
    ]);
    assert_eq!(
        (run.code, run.stdout.as_str()),
        (0, "no tasks\n"),
        "{run:?}"
    );
    let head = capture.request();
    assert!(
        head.starts_with("GET /v1/boards/main/tasks?state=ready&label=a%3Db&for=bob&limit=3 "),
        "{head}"
    );

    let created = Capture::start(201, r#"{"tasks":[]}"#);
    let mut keys = Vec::new();
    for _ in 0..2 {
        let run = user.run(&[
            "--url",
            &created.url,
            "--as",
            "lead",
            "tasks",
            "create",
            "brief",
        ]);
        assert_eq!(run.code, 0, "{run:?}");
        let head = created.request();
        assert!(head.starts_with("POST /v1/boards/main/tasks "), "{head}");
        keys.push(
            header(&head, "idempotency-key")
                .expect("an Idempotency-Key")
                .to_owned(),
        );
    }
    assert_ne!(keys[0], keys[1]);
    let run = user.run(&[
        "--url",
        &created.url,
        "--as",
        "lead",
        "tasks",
        "create",
        "--key",
        "k-1",
        "brief",
    ]);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(header(&created.request(), "idempotency-key"), Some("k-1"));
}

/// A claimed task as the server answers it.
const CLAIMED: &str = r#"{"task":{"id":"msg_0123456789abcdef01234567","channel":"eng","state":"claimed","block_reason":null,"creator":"ann","creator_kind":"human","assignee":null,"claimed_by":"bot","claim_epoch":1,"lease_expires_at_ms":null,"expiries":0,"depends_on":[],"labels":[],"revision":2,"created_at_ms":0,"updated_at_ms":0}}"#;

#[test]
fn create_retries_a_dropped_connection_with_the_same_key() {
    let server = Scripted::start();
    server.reply(None);
    server.reply(Some((201, r#"{"tasks":[]}"#)));
    let run = CliUser::new().run(&[
        "--url",
        &server.url,
        "--as",
        "lead",
        "tasks",
        "create",
        "brief",
    ]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(run.stderr.contains("retrying in 1s"), "{run:?}");
    let key = |head: &str| header(head, "idempotency-key").map(str::to_owned);
    let first = key(&server.request().0).expect("a key");
    assert_eq!(key(&server.request().0), Some(first));
}

#[test]
fn a_claim_cut_off_after_sending_is_not_retried_and_says_it_may_have_succeeded() {
    let server = Scripted::start();
    server.reply(None);
    let run = CliUser::new().run(&["--url", &server.url, "--as", "bot", "tasks", "claim"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert!(
        run.stderr.contains("the claim may have succeeded"),
        "{run:?}"
    );
    assert!(run.stderr.contains("not retried on purpose"), "{run:?}");
    assert!(
        run.stderr.contains(
            "next: check with: stigmer tasks list --state claimed (look for \"claimed by: bot\")"
        ),
        "{run:?}"
    );
    assert!(server
        .request()
        .0
        .starts_with("POST /v1/boards/main/tasks/claim "));
    // The CLI has exited, so any retry would already have arrived.
    assert!(server.requests.try_recv().is_err(), "the claim was retried");
}

/// The CLI asks the server to hold the claim, keeps the connection open while it does, and prints
/// the task the server answers with at the end. Deterministic: the server holds the request until
/// the test has checked it.
#[test]
fn a_waiting_claim_holds_its_request_open_and_prints_the_late_answer() {
    let server = Scripted::start();
    let user = CliUser::new();
    let mut claim = Guard::spawn(&mut user.cmd(&[
        "--url",
        &server.url,
        "--as",
        "bot",
        "tasks",
        "claim",
        "--wait",
        "60s",
        "--channel",
        "eng",
    ]));
    let (head, body) = server.request();
    assert!(
        head.starts_with("POST /v1/boards/main/tasks/claim "),
        "{head}"
    );
    let sent: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        sent,
        serde_json::json!({"filter": {"channel": "eng", "labels": []}, "wait_seconds": 60})
    );
    assert!(
        claim.0.try_wait().unwrap().is_none(),
        "the CLI gave up while the server held the claim"
    );
    server.reply(Some((200, CLAIMED)));
    let run = finish(claim, Duration::from_secs(20));
    assert_eq!(run.code, 0, "{run:?}");
    assert!(
        run.stdout
            .starts_with("claimed msg_0123456789abcdef01234567 with epoch 1\n"),
        "{run:?}"
    );
}

#[test]
fn create_retries_a_503_with_the_same_key_and_creates_once() {
    let server = Scripted::start();
    server.reply_with(503, "Retry-After: 1\r\n", "<html>PROXY-PAGE-TEXT</html>");
    server.reply(Some((201, r#"{"tasks":[]}"#)));
    let run = CliUser::new().run(&[
        "--url",
        &server.url,
        "--as",
        "lead",
        "tasks",
        "create",
        "brief",
    ]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(
        run.stderr
            .contains("stigmer: the server answered HTTP 503; retrying in 1s"),
        "{run:?}"
    );
    assert!(!run.stderr.contains("PROXY-PAGE-TEXT"), "{run:?}");
    let key = |head: &str| header(head, "idempotency-key").map(str::to_owned);
    let first = key(&server.request().0).expect("a key");
    assert_eq!(key(&server.request().0), Some(first));
    assert!(
        server.requests.try_recv().is_err(),
        "created more than once"
    );
}

#[test]
fn refusals_are_never_retried() {
    let json = |code: &str| format!(r#"{{"error":{{"code":"{code}","message":"m"}}}}"#);
    for (status, body, exit) in [
        (400, json("invalid_input"), 5),
        (400, "<html>bad request</html>".to_owned(), 1),
        (403, json("forbidden"), 7),
        (404, json("not_found"), 4),
        (409, json("conflict"), 1),
    ] {
        let server = Scripted::start();
        server.reply(Some((status, &body)));
        // What a retry would get.
        server.reply(Some((201, r#"{"tasks":[]}"#)));
        let run = CliUser::new().run(&[
            "--url",
            &server.url,
            "--as",
            "lead",
            "tasks",
            "create",
            "brief",
        ]);
        assert_eq!(run.code, exit, "{status} {body}: {run:?}");
        assert!(!run.stderr.contains("retrying"), "{status} {body}: {run:?}");
        server.request();
        assert!(
            server.requests.try_recv().is_err(),
            "{status} {body} was retried"
        );
    }
}

#[test]
fn a_claim_answered_503_is_not_retried_and_says_it_may_have_succeeded() {
    let server = Scripted::start();
    server.reply(Some((503, "<html>busy</html>")));
    // What a retry would get.
    server.reply(Some((200, CLAIMED)));
    let run = CliUser::new().run(&["--url", &server.url, "--as", "bot", "tasks", "claim"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert!(
        run.stderr.contains("the claim may have succeeded"),
        "{run:?}"
    );
    assert!(!run.stderr.contains("retrying"), "{run:?}");
    server.request();
    assert!(server.requests.try_recv().is_err(), "the claim was retried");
}
