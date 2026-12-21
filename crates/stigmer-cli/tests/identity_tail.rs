//! tail against failing servers: transient failures are retried, permanent ones end it.

mod common;

use std::time::Duration;

use common::fixtures::{dead_url, tail_until_exit};
use common::scripted::Scripted;
use common::{CliUser, Collected, Guard, Stigmerd};
use serde_json::json;
use stigmer_core::Cursor;

#[test]
fn tail_retries_after_a_server_restart() {
    let mut server = Stigmerd::local();
    let user = CliUser::new();
    let url = server.url.clone();
    let post = |text: &str| user.run(&["--url", &url, "--as", "a", "post", "eng", text]);
    assert_eq!(post("before").code, 0);
    let mut tail = Guard::spawn(&mut user.cmd(&["--url", &url, "tail", "--channel", "eng"]));
    let (stdout, stderr) = (Collected::default(), Collected::default());
    stdout.drain(tail.0.stdout.take().unwrap());
    stderr.drain(tail.0.stderr.take().unwrap());
    stdout.wait_for("before", Duration::from_secs(10));

    server.restart_after(Duration::from_millis(1_500));
    let notes = stderr.wait_for("retrying in", Duration::from_secs(10));
    assert!(notes.lines().all(|l| l.starts_with("stigmer: ")), "{notes}");
    let posted = post("after");
    assert_eq!(posted.code, 0, "{posted:?}");
    stdout.wait_for("after", Duration::from_secs(40));
    assert!(tail.0.try_wait().unwrap().is_none(), "tail never gives up");
}

#[test]
fn tail_exits_on_a_certificate_error_instead_of_retrying() {
    let (server, _files, _pems) = Stigmerd::tls();
    let user = CliUser::new();
    let (run, took) = tail_until_exit(&user, &["--url", &server.url], Duration::from_secs(20));
    assert_eq!(run.code, 1, "{run:?}");
    assert!(took < Duration::from_secs(5), "took {took:?}");
    assert!(!run.stderr.contains("retrying"), "{run:?}");
    assert!(
        run.stderr.contains("next: for a private CA pass --ca-cert"),
        "{run:?}"
    );
}

#[test]
fn tail_exits_on_a_malformed_url() {
    let user = CliUser::new();
    let (run, took) = tail_until_exit(
        &user,
        &["--url", "http://exa mple.invalid"],
        Duration::from_secs(20),
    );
    assert_eq!(run.code, 2, "a usage error: {run:?}");
    assert!(took < Duration::from_secs(5), "took {took:?}");
    assert!(!run.stderr.contains("retrying"), "{run:?}");
}

#[test]
fn tail_still_retries_after_connection_refused() {
    let user = CliUser::new();
    let url = dead_url();
    let run = common::finish(
        Guard::spawn(&mut user.cmd(&["--url", &url, "tail", "--timeout", "3s"])),
        Duration::from_secs(20),
    );
    assert_eq!(run.code, 0, "tail gives up only at its deadline: {run:?}");
    assert!(run.stderr.contains("retrying in 1s"), "{run:?}");
    assert!(run.stderr.contains("retrying in 2s"), "{run:?}");
}

fn msg(seq: u64) -> String {
    format!("msg_{seq:024x}")
}

/// An events answer holding one new thread per seq in `seqs`.
fn events(seqs: std::ops::RangeInclusive<u64>) -> String {
    let last = *seqs.end();
    let events: Vec<_> = seqs
        .map(|seq| {
            json!({
                "seq": seq, "cursor": Cursor::from_seq(seq), "kind": "thread.created",
                "actor": "alice", "message_id": msg(seq), "thread_id": msg(seq),
                "channel": "eng", "at_ms": 0, "hash": "0",
            })
        })
        .collect();
    json!({"events": events, "cursor": Cursor::from_seq(last), "timed_out": false}).to_string()
}

fn thread(seq: u64) -> String {
    json!({"root": {
        "id": msg(seq), "board": "main", "channel": "eng", "thread_id": msg(seq),
        "author": "alice", "text": format!("note {seq}"), "labels": [], "at_ms": 0, "seq": seq,
    }, "replies": [], "has_more_after": false, "has_more_before": false})
    .to_string()
}

#[test]
fn tail_never_prints_a_cursor_past_an_unshown_event() {
    let server = Scripted::start();
    server.reply(Some((200, &events(1..=5))));
    server.reply(Some((200, &thread(1))));
    server.reply(Some((200, &thread(2))));
    // Every fetch of message 3's thread fails as a network failure would, until the deadline.
    for _ in 0..50 {
        server.reply(None);
    }
    let user = CliUser::new();
    let run = common::finish(
        Guard::spawn(&mut user.cmd(&["--url", &server.url, "tail", "--timeout", "2s"])),
        Duration::from_secs(20),
    );
    assert_eq!(run.code, 0, "{run:?}");
    assert!(run.stderr.contains("retrying in"), "{run:?}");
    assert!(
        run.stdout.contains("note 1") && run.stdout.contains("note 2"),
        "{run:?}"
    );
    assert!(!run.stdout.contains("note 3"), "{run:?}");
    let shown = Cursor::from_seq(2);
    assert!(
        run.stdout.ends_with(&format!("cursor: {shown}\n")),
        "{run:?}"
    );
    assert!(server.request().0.contains("/events?"));
    for seq in 1..=3 {
        assert!(server
            .request()
            .0
            .contains(&format!("/threads/{}", msg(seq))));
    }

    let resumed = Scripted::start();
    resumed.reply(Some((200, &events(3..=5))));
    for seq in 3..=5 {
        resumed.reply(Some((200, &thread(seq))));
    }
    let after = shown.to_string();
    let run = user.run(&[
        "--url",
        &resumed.url,
        "tail",
        "--after",
        &after,
        "--timeout",
        "0s",
    ]);
    assert_eq!(run.code, 0, "{run:?}");
    let head = resumed.request().0;
    assert!(head.contains(&format!("after={after}")), "{head}");
    for seq in 3..=5 {
        assert!(run.stdout.contains(&format!("note {seq}")), "{run:?}");
    }
}

/// A proxy's error page and a server's error text: untrusted, so never echoed while retrying.
const PROXY_PAGE: &str = "<html><body>PROXY-PAGE-TEXT</body></html>";
const SERVER_503: &str = r#"{"error":{"code":"internal","message":"SERVER-TEXT"}}"#;

/// A rolling restart behind a reverse proxy: a 502 with the proxy's HTML page, then a 503 that
/// asks for 3 seconds, then the event and its thread.
fn script_rolling_restart(server: &Scripted) {
    server.reply(Some((502, PROXY_PAGE)));
    server.reply_with(503, "Retry-After: 3\r\n", SERVER_503);
    server.reply(Some((200, &events(1..=1))));
    server.reply(Some((200, &thread(1))));
}

/// One line per retry naming only the status, the second after the server's Retry-After.
fn assert_retried_quietly(stderr: &str) {
    for line in [
        "stigmer: the server answered HTTP 502; retrying in 1s\n",
        "stigmer: the server answered HTTP 503; retrying in 3s\n",
    ] {
        assert!(stderr.contains(line), "{stderr}");
    }
    assert!(!stderr.contains("PROXY-PAGE-TEXT"), "{stderr}");
    assert!(!stderr.contains("SERVER-TEXT"), "{stderr}");
}

#[test]
fn tail_rides_out_a_rolling_restart_behind_a_proxy() {
    let server = Scripted::start();
    script_rolling_restart(&server);
    let user = CliUser::new();
    let mut tail = Guard::spawn(&mut user.cmd(&["--url", &server.url, "tail"]));
    let (stdout, stderr) = (Collected::default(), Collected::default());
    stdout.drain(tail.0.stdout.take().unwrap());
    stderr.drain(tail.0.stderr.take().unwrap());
    stdout.wait_for("note 1", Duration::from_secs(20));
    assert_retried_quietly(&stderr.wait_for("retrying in 3s", Duration::from_secs(5)));
    assert!(tail.0.try_wait().unwrap().is_none(), "tail keeps following");
}

#[test]
fn wait_rides_out_a_rolling_restart_behind_a_proxy() {
    let server = Scripted::start();
    script_rolling_restart(&server);
    let run = CliUser::new().run(&["--url", &server.url, "wait", "--timeout", "30s"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(run.stdout.contains("note 1"), "{run:?}");
    assert_retried_quietly(&run.stderr);
}

/// wait retries only a server's answers: a wrong or dead URL still fails at once.
#[test]
fn wait_still_fails_at_once_when_nothing_listens() {
    let user = CliUser::new();
    let started = std::time::Instant::now();
    let run = user.run(&["--url", &dead_url(), "wait", "--timeout", "30s"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert!(started.elapsed() < Duration::from_secs(10), "{run:?}");
    assert!(!run.stderr.contains("retrying"), "{run:?}");
}

/// A plain server error may be a bug rather than a blip: tail retries it 3 times, then stops.
#[test]
fn tail_stops_after_three_retries_of_a_plain_server_error() {
    let server = Scripted::start();
    for _ in 0..4 {
        server.reply(Some((500, PROXY_PAGE)));
    }
    // What a fifth request would get.
    server.reply(Some((200, &events(1..=1))));
    let user = CliUser::new();
    let run = common::finish(
        Guard::spawn(&mut user.cmd(&["--url", &server.url, "tail"])),
        Duration::from_secs(30),
    );
    assert_eq!(run.code, 1, "{run:?}");
    let retries = "stigmer: the server answered HTTP 500; retrying in";
    assert_eq!(run.stderr.matches(retries).count(), 3, "{run:?}");
    assert!(run.stderr.contains("HTTP 500"), "{run:?}");
    assert!(!run.stderr.contains("PROXY-PAGE-TEXT"), "{run:?}");
    for _ in 0..4 {
        server.request();
    }
    assert!(server.requests.try_recv().is_err(), "{run:?}");
}

/// Events that arrive as a wait's deadline passes still get their text through a proxy's 502.
#[test]
fn wait_fetches_text_through_a_502_after_its_deadline() {
    let server = Scripted::start();
    let user = CliUser::new();
    let wait = Guard::spawn(&mut user.cmd(&["--url", &server.url, "wait", "--timeout", "1s"]));
    assert!(server.request().0.contains("/events?"));
    // Not a synchronisation: the answer only has to come after the CLI's 1 s deadline.
    std::thread::sleep(Duration::from_millis(1_500));
    server.reply(Some((200, &events(1..=1))));
    server.reply(Some((502, PROXY_PAGE)));
    server.reply(Some((200, &thread(1))));
    let run = common::finish(wait, Duration::from_secs(20));
    assert_eq!(run.code, 0, "{run:?}");
    assert!(run.stdout.contains("note 1"), "{run:?}");
    assert!(
        run.stderr
            .contains("stigmer: the server answered HTTP 502; retrying in 1s"),
        "{run:?}"
    );
}
