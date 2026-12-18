//! End-to-end tests of `stigmer tasks run` against a scripted server: a lease that expired
//! under the runner (the task keeps its holder and epoch but counts one more expiry) is a lost
//! claim, never one the command settled; and how the runner treats a failed heartbeat. The test
//! sees every request and chooses every answer; no test sleeps to synchronise.
#![cfg(unix)]

mod common;

use common::finish;
use common::runner::{assert_gone, last_json, pid_in, WITHIN};
use common::scene::{claimed, read_task, refusal, route, task, task_with, Scene, ID};
use std::time::{Duration, Instant};

/// A command that writes its pid to `file` and then sleeps.
fn sleeper(s: &Scene, file: &str) -> (String, std::path::PathBuf) {
    let path = s.file(file);
    let script = format!(
        "echo $$ > {}; exec sleep 300 >/dev/null 2>&1",
        path.display()
    );
    (script, path)
}

/// The runner was suspended past its lease: the server put the task back to ready (same holder
/// and epoch, one more expiry) and refuses the heartbeat. That is a lost claim: the command's
/// group is stopped and nothing is recorded. About 6 s (the first heartbeat).
#[test]
fn a_lease_that_expired_under_the_runner_is_lost_and_the_command_stopped() {
    let s = Scene::new();
    let (script, pid) = sleeper(&s, "child");
    let runner = s.runner(&[], &script);
    s.expect("POST /v1/boards/main/tasks/claim");
    s.answer(200, &claimed());
    let child = pid_in(&pid);
    s.expect(&route("heartbeat"));
    s.answer(409, &refusal("stale_claim"));
    s.expect(&read_task());
    let expired = serde_json::json!({"expiries": 1});
    s.answer(200, &task_with("ready", 1, "bot", expired));
    let run = finish(runner, WITHIN);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        last_json(&run),
        serde_json::json!({"task": ID, "outcome": "lost", "exit": null})
    );
    assert!(run.stderr.contains(r#""code":"stale_claim""#), "{run:?}");
    assert_gone(&child);
    s.assert_quiet(&run);
}

/// The third expiry blocks the task for expired_too_often, keeping holder and epoch: the refused
/// complete is a lost claim, not one the command settled.
#[test]
fn a_task_blocked_for_expiring_too_often_is_lost() {
    let s = Scene::new();
    let runner = s.runner(&[], "exit 0");
    s.expect("POST /v1/boards/main/tasks/claim");
    s.answer(200, &claimed());
    s.expect(&route("complete"));
    s.answer(409, &refusal("stale_claim"));
    s.expect(&read_task());
    let blocked = serde_json::json!({"block_reason": "expired_too_often", "expiries": 3});
    s.answer(200, &task_with("blocked", 1, "bot", blocked));
    let run = finish(runner, WITHIN);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        last_json(&run),
        serde_json::json!({"task": ID, "outcome": "lost", "exit": 0})
    );
    s.assert_quiet(&run);
}

/// The command released its own task (same holder, epoch and expiry count): settled.
#[test]
fn a_task_the_command_released_itself_is_settled() {
    let s = Scene::new();
    let runner = s.runner(&[], "exit 0");
    s.expect("POST /v1/boards/main/tasks/claim");
    s.answer(200, &claimed());
    s.expect(&route("complete"));
    s.answer(409, &refusal("wrong_state"));
    s.expect(&read_task());
    s.answer(200, &task("ready", 1, "bot"));
    let run = finish(runner, WITHIN);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(
        last_json(&run),
        serde_json::json!({"task": ID, "outcome": "settled", "exit": 0})
    );
    s.assert_quiet(&run);
}

/// A heartbeat answered 503 (not JSON) and then rate_limited is tried again, and the claim holds
/// once one gets through: the command runs on and its exit is recorded. About 9 s.
#[test]
fn a_failed_heartbeat_is_retried_and_the_claim_kept() {
    let s = Scene::new();
    let go = s.file("go");
    let script = format!("while [ ! -e {} ]; do sleep 0.1; done", go.display());
    let runner = s.runner(&[], &script);
    s.expect("POST /v1/boards/main/tasks/claim");
    s.answer(200, &claimed());
    s.expect(&route("heartbeat"));
    // A proxy's own page: not JSON, but its Retry-After still counts.
    s.server.reply_with(
        503,
        "Retry-After: 3\r\n",
        "<html>Service Unavailable</html>",
    );
    for (status, answer) in [
        (429, refusal("rate_limited")),
        (200, task("claimed", 1, "bot")),
    ] {
        s.expect(&route("heartbeat"));
        s.answer(status, &answer);
    }
    std::fs::write(&go, "").unwrap();
    s.expect(&route("complete"));
    s.answer(200, &task("done", 1, "bot"));
    let run = finish(runner, WITHIN);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(
        last_json(&run),
        serde_json::json!({"task": ID, "outcome": "completed", "exit": 0})
    );
    assert!(run.stderr.contains("retrying in 3s"), "{run:?}");
    s.assert_quiet(&run);
}

/// A heartbeat the server never answers is cut off when the lease ends (30 s after the claim
/// was sent), not after the client's own 30 s limit (36 s): the claim is lost then.
#[test]
fn a_heartbeat_that_hangs_loses_the_claim_when_the_lease_ends() {
    let s = Scene::new();
    let (script, pid) = sleeper(&s, "child");
    let runner = s.runner(&[], &script);
    let started = Instant::now();
    s.expect("POST /v1/boards/main/tasks/claim");
    s.answer(200, &claimed());
    let child = pid_in(&pid);
    s.expect(&route("heartbeat"));
    let run = finish(runner, Duration::from_secs(60));
    let took = started.elapsed();
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        last_json(&run),
        serde_json::json!({"task": ID, "outcome": "lost", "exit": null})
    );
    assert!(took < Duration::from_secs(34), "lost after {took:?}");
    assert_gone(&child);
}

/// The command released its task and the settle read first meets a 503: it is read again, and
/// the task the command settled is not taken for a lost claim. About 1 s.
#[test]
fn a_failed_settle_read_is_retried() {
    let s = Scene::new();
    let runner = s.runner(&[], "exit 0");
    s.expect("POST /v1/boards/main/tasks/claim");
    s.answer(200, &claimed());
    s.expect(&route("complete"));
    s.answer(409, &refusal("wrong_state"));
    s.expect(&read_task());
    s.answer(503, "Service Unavailable");
    s.expect(&read_task());
    s.answer(200, &task("ready", 1, "bot"));
    let run = finish(runner, WITHIN);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(
        last_json(&run),
        serde_json::json!({"task": ID, "outcome": "settled", "exit": 0})
    );
    s.assert_quiet(&run);
}

/// A heartbeat refused with forbidden cannot be fixed by retrying: the claim is lost at once,
/// the command stopped, and nothing more is sent. About 6 s.
#[test]
fn a_forbidden_heartbeat_is_lost_at_once() {
    let s = Scene::new();
    let (script, pid) = sleeper(&s, "child");
    let runner = s.runner(&[], &script);
    s.expect("POST /v1/boards/main/tasks/claim");
    s.answer(200, &claimed());
    let child = pid_in(&pid);
    s.expect(&route("heartbeat"));
    s.answer(403, &refusal("forbidden"));
    let run = finish(runner, WITHIN);
    assert_eq!(run.code, 7, "{run:?}");
    assert_eq!(
        last_json(&run),
        serde_json::json!({"task": ID, "outcome": "lost", "exit": null})
    );
    assert_gone(&child);
    s.assert_quiet(&run);
}
