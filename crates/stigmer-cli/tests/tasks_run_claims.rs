//! End-to-end tests of `stigmer tasks run` against a scripted server: signals while the claim
//! is in flight, a claim lost to another worker or a cancel, and a task the command settled
//! itself. The test sees every request and chooses every answer; no test sleeps to synchronise.
#![cfg(unix)]

mod common;

use std::path::PathBuf;

use common::runner::{assert_gone, kill, last_json, pid_in, WITHIN};
use common::scripted::Scripted;
use common::{finish, CliUser, Collected, Guard, Run};

const ID: &str = "msg_0123456789abcdef01234567";

/// The bare task JSON in `state`, claim `epoch`, held by `holder`.
fn task(state: &str, epoch: u64, holder: &str) -> String {
    serde_json::json!({
        "id": ID, "channel": "eng", "state": state, "block_reason": null, "creator": "ann",
        "creator_kind": "human", "assignee": null, "claimed_by": holder, "claim_epoch": epoch,
        "lease_expires_at_ms": null, "expiries": 0, "depends_on": [], "labels": [],
        "revision": 2, "created_at_ms": 0, "updated_at_ms": 0
    })
    .to_string()
}

fn claimed() -> String {
    format!(r#"{{"task":{}}}"#, task("claimed", 1, "bot"))
}

fn refusal(code: &str) -> String {
    format!(r#"{{"error":{{"code":"{code}","message":"no"}}}}"#)
}

struct Scene {
    server: Scripted,
    user: CliUser,
    dir: tempfile::TempDir,
}

impl Scene {
    fn new() -> Self {
        Self {
            server: Scripted::start(),
            user: CliUser::new(),
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// `tasks run --json --lease 30s` as bot running `sh -c script`, with `extra` flags.
    fn runner(&self, extra: &[&str], script: &str) -> Guard {
        let mut args = vec![
            "--url",
            &self.server.url,
            "--as",
            "bot",
            "--json",
            "tasks",
            "run",
        ];
        args.extend_from_slice(&["--lease", "30s"]);
        args.extend_from_slice(extra);
        args.extend_from_slice(&["--", "sh", "-c", script]);
        Guard::spawn(&mut self.user.cmd(&args))
    }

    /// The next request, which must start with `line` (method and path); returns its body.
    fn expect(&self, line: &str) -> String {
        let (head, body) = self.server.request();
        assert!(head.starts_with(&format!("{line} ")), "{head}");
        body
    }

    fn answer(&self, status: u16, body: &str) {
        self.server.reply(Some((status, body)));
    }

    /// After the runner exited: nothing more was sent.
    fn assert_quiet(&self, run: &Run) {
        assert!(
            self.server.requests.try_recv().is_err(),
            "the runner sent more: {run:?}"
        );
    }
}

fn route(action: &str) -> String {
    format!("POST /v1/boards/main/tasks/{ID}/{action}")
}

fn read_task() -> String {
    format!("GET /v1/boards/main/tasks/{ID}")
}

/// A signal while the claim request is held: the runner waits for its answer and releases the
/// task it got at once, without running the command.
#[test]
fn a_signal_during_the_claim_releases_the_task_it_got_and_runs_nothing() {
    let s = Scene::new();
    let ran = s.file("ran");
    let mut runner = s.runner(&["--wait", "60s"], &format!("echo ran > {}", ran.display()));
    let stderr = Collected::default();
    stderr.drain(runner.0.stderr.take().unwrap());
    s.expect("POST /v1/boards/main/tasks/claim");
    assert!(kill(&["-s", "TERM", &runner.0.id().to_string()]));
    stderr.wait_for("waiting for the claim request in flight to answer", WITHIN);
    s.answer(200, &claimed());
    let body = s.expect(&route("release"));
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body).unwrap(),
        serde_json::json!({"epoch": 1, "note": "the runner was stopped"})
    );
    s.answer(200, &task("ready", 1, "bot"));
    let run = finish(runner, WITHIN);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        last_json(&run),
        serde_json::json!({"task": ID, "outcome": "released", "exit": null})
    );
    assert!(!ran.exists(), "the command ran");
    s.assert_quiet(&run);
}

#[test]
fn a_signal_during_a_claim_that_gets_nothing_exits_one_quietly() {
    let s = Scene::new();
    let mut runner = s.runner(&["--wait", "60s"], "exit 0");
    let stderr = Collected::default();
    stderr.drain(runner.0.stderr.take().unwrap());
    s.expect("POST /v1/boards/main/tasks/claim");
    assert!(kill(&["-s", "TERM", &runner.0.id().to_string()]));
    stderr.wait_for("waiting for the claim request in flight to answer", WITHIN);
    s.answer(200, r#"{"task":null}"#);
    let run = finish(runner, WITHIN);
    assert_eq!((run.code, run.stdout.as_str()), (1, ""), "{run:?}");
    s.assert_quiet(&run);
}

/// The second heartbeat answers stale_claim and the task is now another worker's claim: the
/// runner stops the command's group and sends nothing more (no complete, no fail). Takes about
/// 12 s: heartbeats come every fifth of the shortest lease (30 s).
#[test]
fn a_claim_taken_over_by_another_worker_stops_the_command_and_records_nothing() {
    let s = Scene::new();
    let child = s.file("child");
    let script = format!(
        "echo $$ > {}; exec sleep 300 >/dev/null 2>&1",
        child.display()
    );
    let runner = s.runner(&[], &script);
    let body = s.expect("POST /v1/boards/main/tasks/claim");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body).unwrap()["lease_seconds"],
        30
    );
    s.answer(200, &claimed());
    let child = pid_in(&child);
    for (status, answer) in [
        (200, task("claimed", 1, "bot")),
        (409, refusal("stale_claim")),
    ] {
        let body = s.expect(&route("heartbeat"));
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&body).unwrap(),
            serde_json::json!({"epoch": 1, "lease_seconds": 30})
        );
        s.answer(status, &answer);
    }
    s.expect(&read_task());
    s.answer(200, &task("claimed", 2, "w2"));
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

/// The command blocked its own task (with the runner's epoch) and exited 0: the complete is
/// refused, the runner reads the task, sees the command settled it, and records nothing.
#[test]
fn a_task_the_command_blocked_itself_is_settled_and_not_completed() {
    let s = Scene::new();
    let runner = s.runner(&[], "exit 0");
    s.expect("POST /v1/boards/main/tasks/claim");
    s.answer(200, &claimed());
    s.expect(&route("complete"));
    s.answer(409, &refusal("wrong_state"));
    s.expect(&read_task());
    s.answer(200, &task("blocked", 1, "bot"));
    let run = finish(runner, WITHIN);
    assert_eq!(run.code, 0, "{run:?}");
    assert_eq!(
        last_json(&run),
        serde_json::json!({"task": ID, "outcome": "settled", "exit": 0})
    );
    s.assert_quiet(&run);
}

/// The command completed its own task and keeps running: the refused heartbeat does not stop
/// it, and once it exits nothing more is sent. About 6 s (the first heartbeat).
#[test]
fn a_command_that_completed_its_own_task_is_not_killed() {
    let s = Scene::new();
    let (go, finished) = (s.file("go"), s.file("finished"));
    let script = format!(
        "while [ ! -e {} ]; do sleep 0.1; done; echo yes > {}",
        go.display(),
        finished.display()
    );
    let runner = s.runner(&[], &script);
    s.expect("POST /v1/boards/main/tasks/claim");
    s.answer(200, &claimed());
    s.expect(&route("heartbeat"));
    s.answer(409, &refusal("wrong_state"));
    s.expect(&read_task());
    s.answer(200, &task("done", 1, "bot"));
    std::fs::write(&go, "").unwrap();
    let run = finish(runner, WITHIN);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(finished.exists(), "the command was stopped: {run:?}");
    assert_eq!(
        last_json(&run),
        serde_json::json!({"task": ID, "outcome": "settled", "exit": 0})
    );
    s.assert_quiet(&run);
}

/// A cancelled task is not the command's doing: the refused complete is a lost claim.
#[test]
fn a_task_cancelled_meanwhile_is_lost() {
    let s = Scene::new();
    let runner = s.runner(&[], "exit 0");
    s.expect("POST /v1/boards/main/tasks/claim");
    s.answer(200, &claimed());
    s.expect(&route("complete"));
    s.answer(409, &refusal("wrong_state"));
    s.expect(&read_task());
    s.answer(200, &task("cancelled", 1, "bot"));
    let run = finish(runner, WITHIN);
    assert_eq!(run.code, 1, "{run:?}");
    assert_eq!(
        last_json(&run),
        serde_json::json!({"task": ID, "outcome": "lost", "exit": 0})
    );
    s.assert_quiet(&run);
}
