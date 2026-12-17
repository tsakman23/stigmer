//! End-to-end tests of `stigmer tasks run` stopping the command against a real stigmerd:
//! `--timeout`, SIGTERM (once, twice, or answered by the command) and SIGKILL to the runner, and
//! no `kill` utility. Lost and settled claims are in tasks_run_claims.rs. No test sleeps to
//! synchronise: each waits for a file the command writes, or for a process to go. Long-lived
//! stand-ins send their output to /dev/null, so one that wrongly survives cannot hold the
//! runner's pipes open and hide behind the wait for them.
#![cfg(unix)]

mod common;

use std::time::{Duration, Instant};

use common::runner::{assert_gone, json, kill, last_json, pid_in, Board, WITHIN};
use common::{finish, Collected, Guard};

/// The runner started with its stderr collected while it runs.
fn watched(runner: &mut Guard) -> Collected {
    let stderr = Collected::default();
    stderr.drain(runner.0.stderr.take().unwrap());
    stderr
}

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
    assert!(started.elapsed() < Duration::from_secs(60), "{run:?}");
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

/// A second signal while the runner waits out the grace of the first: the group (which ignores
/// TERM) is KILLed at once and the task released, without waiting out the grace.
#[test]
fn a_second_signal_kills_the_group_at_once_and_releases_the_task() {
    let b = Board::new();
    let id = b.create(&["stubborn"]);
    let child = b.file("child");
    let script = format!(
        "trap '' TERM; echo $$ > {}; exec sleep 300 >/dev/null 2>&1",
        child.display()
    );
    let mut runner = b.runner(&["--json", "--", "sh", "-c", &script]);
    let stderr = watched(&mut runner);
    let child = pid_in(&child);
    let pid = runner.0.id().to_string();
    assert!(kill(&["-s", "TERM", &pid]));
    stderr.wait_for("passing SIGTERM on to the command's process group", WITHIN);
    assert!(kill(&["-s", "TERM", &pid]));
    let run = finish(runner, WITHIN);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(last_json(&run)["outcome"], "released", "{run:?}");
    assert!(
        stderr
            .text()
            .contains("a second signal: the command's process group is killed"),
        "{}",
        stderr.text()
    );
    assert_gone(&child);
    let shown = b.show(&id);
    assert_eq!(shown["task"]["state"], "ready");
    assert_eq!(shown["replies"][0]["text"], "the runner was stopped");
}

/// A command that answers the passed-on signal by exiting 0 within the grace has its exit
/// recorded as any exit is (completed), not a release; the runner still exits 1.
#[test]
fn a_command_that_exits_zero_on_the_signal_completes_the_task() {
    let b = Board::new();
    let id = b.create(&["graceful"]);
    let child = b.file("child");
    let script = format!(
        "trap 'exit 0' TERM; echo $$ > {}; sleep 300 >/dev/null 2>&1 & wait",
        child.display()
    );
    let runner = b.runner(&["--json", "--", "sh", "-c", &script]);
    let child = pid_in(&child);
    assert!(kill(&["-s", "TERM", &runner.0.id().to_string()]));
    let run = finish(runner, WITHIN);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        last_json(&run),
        serde_json::json!({"task": id, "outcome": "completed", "exit": 0})
    );
    assert_gone(&child);
    assert_eq!(b.show(&id)["task"]["state"], "done");
}

/// Without a `kill` utility the group cannot be signalled: the runner kills the command itself
/// and says that what it started may keep running.
#[test]
fn without_kill_the_runner_kills_the_command_itself_and_says_so() {
    let b = Board::new();
    let id = b.create(&["no kill"]);
    let child = b.file("child");
    let script = format!(
        "echo $$ > {}; exec /bin/sleep 300 >/dev/null 2>&1",
        child.display()
    );
    let args = ["--timeout", "2s", "--", "/bin/sh", "-c", &script];
    let mut all = vec!["tasks", "run"];
    all.extend_from_slice(&args);
    let mut cmd = b.user.cmd(&b.args("bot", &all));
    cmd.env("PATH", "/nonexistent");
    let runner = Guard::spawn(&mut cmd);
    let child = pid_in(&child);
    let run = finish(runner, WITHIN);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(
        run.stderr
            .contains("could not signal the command's process group"),
        "{run:?}"
    );
    assert_gone(&child);
    assert_eq!(b.show(&id)["task"]["state"], "failed");
}
