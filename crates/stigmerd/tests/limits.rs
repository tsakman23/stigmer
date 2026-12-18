//! The serve flags that set request limits: --max-waits, --max-waits-per-credential,
//! --auth-failures-per-minute and --join-per-minute, applied through the real server.

mod common;

use std::process::Command;
use std::time::{Duration, Instant};

use common::{http, run_bounded, start_with};

const BAD_JOIN: &str = r#"{"invite":"stgi1_0000000000000000_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","name":"ann"}"#;

fn network_data_dir(dir: &tempfile::TempDir) -> std::path::PathBuf {
    let data = dir.path().join("data");
    assert_eq!(run_bounded(&["admin", "enable-auth"], &data).code, Some(0));
    data
}

#[test]
fn auth_failures_per_minute_sets_the_failed_auth_budget() {
    let dir = tempfile::tempdir().expect("tempdir");
    let data = network_data_dir(&dir);
    let server = start_with(&data, &["--auth-failures-per-minute", "2"]);
    let auth = [("Authorization", "Bearer garbage")];
    let path = "/v1/boards/main/events?timeout_s=0";
    for _ in 0..2 {
        assert_eq!(http(&server.addr, "GET", path, &auth, "").0, 401);
    }
    assert_eq!(http(&server.addr, "GET", path, &auth, "").0, 429);
}

#[test]
fn join_per_minute_sets_the_join_budget() {
    let dir = tempfile::tempdir().expect("tempdir");
    let data = network_data_dir(&dir);
    let server = start_with(&data, &["--join-per-minute", "2"]);
    let json = [("Content-Type", "application/json")];
    for _ in 0..2 {
        assert_eq!(
            http(&server.addr, "POST", "/v1/join", &json, BAD_JOIN).0,
            401
        );
    }
    assert_eq!(
        http(&server.addr, "POST", "/v1/join", &json, BAD_JOIN).0,
        429
    );
}

/// A wait that holds its slot until a post wakes it (or 30 s pass).
fn spawn_long_wait(addr: &str) -> std::thread::JoinHandle<(u16, String)> {
    let addr = addr.to_owned();
    std::thread::spawn(move || http(&addr, "GET", "/v1/boards/main/events?timeout_s=30", &[], ""))
}

#[test]
fn max_waits_bounds_concurrent_waits() {
    let dir = tempfile::tempdir().expect("tempdir");
    let server = start_with(&dir.path().join("data"), &["--max-waits", "1"]);
    // Start two long waits at once: with one slot exactly one of them is refused at once (429)
    // and the other holds the slot. No probing and no race with a probe for the slot.
    let mut a = Some(spawn_long_wait(&server.addr));
    let mut b = Some(spawn_long_wait(&server.addr));
    let deadline = Instant::now() + Duration::from_secs(10);
    let first = loop {
        if a.as_ref().is_some_and(|h| h.is_finished()) {
            let (status, body) = a.take().expect("a").join().expect("refused wait");
            assert_eq!(status, 429, "only a refused wait ends this early: {body}");
            break b.take().expect("b");
        }
        if b.as_ref().is_some_and(|h| h.is_finished()) {
            let (status, body) = b.take().expect("b").join().expect("refused wait");
            assert_eq!(status, 429, "only a refused wait ends this early: {body}");
            break a.take().expect("a");
        }
        assert!(Instant::now() < deadline, "a second wait was never refused");
        std::thread::sleep(Duration::from_millis(1));
    };
    // A read that does not wait needs no slot.
    let (status, _) = http(
        &server.addr,
        "GET",
        "/v1/boards/main/events?timeout_s=0",
        &[],
        "",
    );
    assert_eq!(status, 200);
    // A post wakes the long wait, which returns the event.
    let (status, body) = http(
        &server.addr,
        "POST",
        "/v1/boards/main/messages",
        &[
            ("X-Stigmer-As", "alice"),
            ("Content-Type", "application/json"),
        ],
        r#"{"channel":"eng","text":"wake"}"#,
    );
    assert_eq!(status, 201, "{body}");
    let (status, body) = first.join().expect("first wait");
    assert_eq!(status, 200, "{body}");
    assert!(body.contains("thread.created"), "{body}");
}

/// A long wait made as `name` (`X-Stigmer-As`), which holds its slot until a post wakes it.
fn spawn_long_wait_as(addr: &str, name: &'static str) -> std::thread::JoinHandle<(u16, String)> {
    let addr = addr.to_owned();
    std::thread::spawn(move || {
        http(
            &addr,
            "GET",
            "/v1/boards/main/events?timeout_s=30",
            &[("X-Stigmer-As", name)],
            "",
        )
    })
}

/// Of two waits started at once, the one refused at once (429); returns the other, which holds
/// a slot. Fails if neither is refused within 10 s.
fn one_refused(
    a: std::thread::JoinHandle<(u16, String)>,
    b: std::thread::JoinHandle<(u16, String)>,
    who: &str,
) -> std::thread::JoinHandle<(u16, String)> {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (refused, held) = if a.is_finished() {
            (a, b)
        } else if b.is_finished() {
            (b, a)
        } else {
            assert!(
                Instant::now() < deadline,
                "{who}'s second wait was never refused"
            );
            std::thread::sleep(Duration::from_millis(1));
            continue;
        };
        let (status, body) = refused.join().expect("refused wait");
        assert_eq!(status, 429, "only a refused wait ends this early: {body}");
        return held;
    }
}

#[test]
fn max_waits_per_credential_bounds_one_callers_waits_only() {
    let dir = tempfile::tempdir().expect("tempdir");
    let server = start_with(
        &dir.path().join("data"),
        &["--max-waits-per-credential", "1"],
    );
    // Two waits by alice at once: exactly one is refused at once, the other holds her slot.
    let alice = one_refused(
        spawn_long_wait_as(&server.addr, "alice"),
        spawn_long_wait_as(&server.addr, "alice"),
        "alice",
    );
    // While alice holds hers, bob gets a slot of his own: of two waits by him, again exactly one
    // is refused, because the other holds his one slot (a refusal by the global cap or by a
    // shared key would refuse both).
    let bob = one_refused(
        spawn_long_wait_as(&server.addr, "bob"),
        spawn_long_wait_as(&server.addr, "bob"),
        "bob",
    );
    // A post by a third name wakes both held waits, which return the event.
    let (status, body) = http(
        &server.addr,
        "POST",
        "/v1/boards/main/messages",
        &[
            ("X-Stigmer-As", "carol"),
            ("Content-Type", "application/json"),
        ],
        r#"{"channel":"eng","text":"wake"}"#,
    );
    assert_eq!(status, 201, "{body}");
    for wait in [alice, bob] {
        let (status, body) = wait.join().expect("wait");
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("thread.created"), "{body}");
    }
}

#[test]
fn limit_flags_reject_out_of_range_values() {
    let dir = tempfile::tempdir().expect("tempdir");
    let data = dir.path().join("data");
    for (flag, value) in [
        ("--max-waits", "0"),
        ("--max-waits", "100001"),
        ("--max-waits-per-credential", "0"),
        ("--max-waits-per-credential", "100001"),
        ("--auth-failures-per-minute", "0"),
        ("--auth-failures-per-minute", "10001"),
        ("--join-per-minute", "0"),
        ("--join-per-minute", "10001"),
        ("--session-idle-hours", "0"),
        ("--session-idle-hours", "169"),
        ("--session-max-days", "0"),
        ("--session-max-days", "91"),
    ] {
        let out = run_bounded(&["serve", "--bind", "127.0.0.1:0", flag, value], &data);
        assert_eq!(out.code, Some(2), "{flag} {value}: {}", out.stderr);
        assert!(
            out.stderr.contains(&format!("'{value}'")),
            "{flag} {value}: {}",
            out.stderr
        );
        assert!(
            !out.stderr.contains("unexpected argument"),
            "{flag}: {}",
            out.stderr
        );
        assert!(out.stdout.is_empty());
        assert!(
            !data.exists(),
            "a refused start must not create the data dir"
        );
    }
}

#[test]
fn help_documents_the_limit_flags_and_their_defaults() {
    let out = Command::new(env!("CARGO_BIN_EXE_stigmerd"))
        .args(["serve", "--help"])
        .output()
        .expect("run help");
    let help = String::from_utf8_lossy(&out.stdout);
    // Each flag's default, and words its paragraph must use: claims share the wait caps.
    for (flag, default, words) in [
        ("--max-waits ", "[default: 256]", &["event", "claim"][..]),
        (
            "--max-waits-per-credential",
            "[default: 16]",
            &["claim"][..],
        ),
        ("--auth-failures-per-minute", "[default: 10]", &[][..]),
        ("--join-per-minute", "[default: 10]", &[][..]),
        ("--session-idle-hours", "[default: 8]", &[][..]),
        ("--session-max-days", "[default: 7]", &[][..]),
    ] {
        let line = help
            .lines()
            .position(|l| l.trim_start().starts_with(flag))
            .unwrap_or_else(|| panic!("{flag} missing from help: {help}"));
        // clap puts the default at the end of the flag's description, which ends at the next
        // flag's line (or a blank line), so one flag's text never vouches for another's.
        let paragraph: String = help
            .lines()
            .skip(line)
            .enumerate()
            .take_while(|(i, l)| {
                !l.trim().is_empty() && (*i == 0 || !l.trim_start().starts_with('-'))
            })
            .map(|(_, l)| l)
            .collect();
        assert!(paragraph.contains(default), "{flag}: {paragraph}");
        for word in words {
            assert!(
                paragraph.contains(word),
                "{flag} must mention {word}: {paragraph}"
            );
        }
    }
}
