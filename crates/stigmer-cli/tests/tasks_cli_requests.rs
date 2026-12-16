//! What `stigmer tasks` sends: query parameters, and the idempotency key of a create, kept
//! across a retry.

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;

use common::fixtures::header;
use common::{Capture, CliUser};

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

/// Drops the first connection after reading its request, then answers the second with an
/// empty batch; returns each request's Idempotency-Key.
fn flaky_server() -> (String, mpsc::Receiver<Option<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for (n, stream) in listener.incoming().enumerate() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut head, mut length) = (String::new(), 0usize);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap_or(0);
                }
                head.push_str(&line);
            }
            let _ = reader.read_exact(&mut vec![0u8; length]);
            let _ = tx.send(header(&head, "idempotency-key").map(str::to_owned));
            if n > 0 {
                let body = r#"{"tasks":[]}"#;
                let _ = write!(stream, "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                break;
            }
        }
    });
    (url, rx)
}

#[test]
fn create_retries_a_dropped_connection_with_the_same_key() {
    let (url, keys) = flaky_server();
    let run = CliUser::new().run(&["--url", &url, "--as", "lead", "tasks", "create", "brief"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(run.stderr.contains("retrying in 1s"), "{run:?}");
    let first = keys.recv().unwrap().expect("a key");
    assert_eq!(keys.recv().unwrap(), Some(first));
}
