//! End-to-end tests of `stigmer tasks run` stopping the command: `--timeout`, SIGTERM and
//! SIGKILL to the runner, and a claim lost mid-run (a scripted server). No test sleeps to
//! synchronise: each waits for a file the command writes, or for a process to go. Long-lived
//! stand-ins send their output to /dev/null, so one that wrongly survives cannot hold the
//! runner's pipes open and hide behind the wait for them.
#![cfg(unix)]

mod common;

use std::time::{Duration, Instant};

use common::runner::{assert_gone, json, kill, last_json, pid_in, Board, WITHIN};
use common::scripted::Scripted;
use common::{finish, CliUser, Guard};

#[test]
fn a_command_past_its_timeout_is_killed_with_its_group_and_the_task_fails() {
    let b = Board::new();
    let id = b.create(&["slow"]);
    let grandchild = b.file("grandchild");
    let script = format!(
        "sleep 300 >/dev/null 2>&1 & echo $! > {}; wait",
        grandchild.display()
    );
    let started = Instant::now();
    let run = b.run(&["--json", "--timeout", "2s", "--", "sh", "-c", &script]);
    assert_eq!(
        json(&run),
        serde_json::json!({"task": id, "outcome": "failed", "exit": null})
    );
    assert!(started.elapsed() < Duration::from_secs(20), "{run:?}");
    assert_gone(&pid_in(&grandchild));
    let shown = b.show(&id);
    assert_eq!(shown["task"]["state"], "failed");
    assert_eq!(shown["replies"][0]["text"], "timed out after 2s");
}

#[test]
fn sigterm_to_the_runner_stops_the_group_and_releases_the_task() {
    let b = Board::new();
    let id = b.create(&["interrupted"]);
    let (child, grandchild) = (b.file("child"), b.file("grandchild"));
    let script = format!(
        "echo $$ > {}; sleep 300 >/dev/null 2>&1 & echo $! > {}; wait",
        child.display(),
        grandchild.display()
    );
    let runner = b.runner(&["--json", "--", "sh", "-c", &script]);
    let (child, grandchild) = (pid_in(&child), pid_in(&grandchild));
    assert!(kill(&["-s", "TERM", &runner.0.id().to_string()]));
    let run = finish(runner, WITHIN);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(last_json(&run)["outcome"], "released", "{run:?}");
    assert_gone(&child);
    assert_gone(&grandchild);
    let shown = b.show(&id);
    assert_eq!(shown["task"]["state"], "ready");
    assert_eq!(shown["replies"][0]["text"], "the runner was stopped");
}

/// A runner killed with SIGKILL does nothing more: the task stays claimed and the command keeps
/// running in its own group (its output goes elsewhere, so it does not hold the runner's pipes
/// open). That the lease then expires and the task is claimed again needs
/// 40 s or more with the real server (a 30 s lease plus the grace); the M3 exit test (T9)
/// covers it.
#[test]
fn a_runner_killed_with_sigkill_leaves_the_task_claimed() {
    let b = Board::new();
    let id = b.create(&["abandoned"]);
    let child = b.file("child");
    let script = format!(
        "echo $$ > {}; exec sleep 300 >/dev/null 2>&1",
        child.display()
    );
    let runner = b.runner(&["--lease", "30s", "--", "sh", "-c", &script]);
    let child = pid_in(&child);
    assert!(kill(&["-s", "KILL", &runner.0.id().to_string()]));
    let run = finish(runner, WITHIN);
    assert_eq!(run.code, -1, "killed by a signal: {run:?}");
    let task = &b.show(&id)["task"];
    assert_eq!(
        (task["state"].as_str(), task["claimed_by"].as_str()),
        (Some("claimed"), Some("bot"))
    );
    assert!(kill(&["-0", &child]), "the command outlives the runner");
    assert!(kill(&["-s", "KILL", "--", &format!("-{child}")]));
    assert_gone(&child);
}

/// The task the scripted server hands out, as its bare task JSON.
const TASK: &str = r#"{"id":"msg_0123456789abcdef01234567","channel":"eng","state":"claimed","block_reason":null,"creator":"ann","creator_kind":"human","assignee":null,"claimed_by":"bot","claim_epoch":1,"lease_expires_at_ms":null,"expiries":0,"depends_on":[],"labels":[],"revision":2,"created_at_ms":0,"updated_at_ms":0}"#;

/// The second heartbeat answers stale_claim: the runner stops the command's group and sends
/// nothing more (no complete, no fail). Takes about 12 s: heartbeats come every fifth of the
/// shortest lease (30 s).
#[test]
fn a_stale_heartbeat_stops_the_command_and_records_nothing() {
    let server = Scripted::start();
    let dir = tempfile::tempdir().unwrap();
    let child = dir.path().join("child");
    let script = format!(
        "echo $$ > {}; exec sleep 300 >/dev/null 2>&1",
        child.display()
    );
    let user = CliUser::new();
    let runner = Guard::spawn(&mut user.cmd(&[
        "--url",
        &server.url,
        "--as",
        "bot",
        "--json",
        "tasks",
        "run",
        "--lease",
        "30s",
        "--",
        "sh",
        "-c",
        &script,
    ]));
    let (head, body) = server.request();
    assert!(
        head.starts_with("POST /v1/boards/main/tasks/claim "),
        "{head}"
    );
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body).unwrap()["lease_seconds"],
        30
    );
    server.reply(Some((200, &format!(r#"{{"task":{TASK}}}"#))));
    let child = pid_in(&child);
    for answer in [
        (200, TASK),
        (
            409,
            r#"{"error":{"code":"stale_claim","message":"the claim ended"}}"#,
        ),
    ] {
        let (head, body) = server.request();
        assert!(
            head.starts_with("POST /v1/boards/main/tasks/msg_0123456789abcdef01234567/heartbeat "),
            "{head}"
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({"epoch": 1, "lease_seconds": 30})
        );
        server.reply(Some(answer));
    }
    let run = finish(runner, WITHIN);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        last_json(&run),
        serde_json::json!({"task": "msg_0123456789abcdef01234567", "outcome": "lost", "exit": null})
    );
    assert!(run.stderr.contains(r#""code":"stale_claim""#), "{run:?}");
    assert_gone(&child);
    // The runner has exited, so a complete or fail would already have arrived.
    assert!(
        server.requests.try_recv().is_err(),
        "the runner sent more after losing the claim"
    );
}
