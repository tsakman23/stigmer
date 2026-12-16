//! End-to-end tests of how `stigmer tasks run` ends on its own: exit codes and notes, the
//! command's environment, no task, two runners racing, and network mode. Stopping the command
//! (timeout, a lost claim, signals) is in tasks_run_stop.rs.
#![cfg(unix)]

mod common;

use common::fixtures::{invite, join, main_invite};
use common::runner::{json, Board, WITHIN};
use common::{finish, CliUser, Guard, Stigmerd};

#[test]
fn exit_zero_completes_any_other_ending_fails_with_a_note_and_the_runner_exits_zero() {
    let b = Board::new();
    let ok = b.create(&["first"]);
    let ran = json(&b.run(&["--json", "--", "sh", "-c", "exit 0"]));
    assert_eq!(
        ran,
        serde_json::json!({"task": ok, "outcome": "completed", "exit": 0})
    );
    assert_eq!(b.show(&ok)["task"]["state"], "done");

    let bad = b.create(&["second"]);
    let run = b.run(&["--", "sh", "-c", "exit 3"]);
    assert_eq!(run.code, 0, "a failed task is handled: {run:?}");
    assert_eq!(
        run.stderr,
        format!("stigmer: task {bad} failed: the command exited with status 3\n")
    );
    let shown = b.show(&bad);
    assert_eq!(shown["task"]["state"], "failed");
    assert_eq!(
        shown["replies"][0]["text"],
        "the command exited with status 3"
    );

    let killed = b.create(&["third"]);
    let ran = json(&b.run(&["--json", "--", "sh", "-c", "kill -KILL $$"]));
    assert_eq!(
        ran,
        serde_json::json!({"task": killed, "outcome": "failed", "exit": null})
    );
    let shown = b.show(&killed);
    assert_eq!(
        shown["replies"][0]["text"],
        "the command was killed by signal 9"
    );

    // A command that cannot start is the runner's usage error, and the task goes back.
    let missing = b.create(&["fourth"]);
    let run = b.run(&["--", "/nonexistent/agent"]);
    assert_eq!(run.code, 2, "{run:?}");
    assert!(
        run.stderr.contains("cannot start /nonexistent/agent"),
        "{run:?}"
    );
    assert_eq!(b.show(&missing)["task"]["state"], "ready");
    assert_eq!(
        b.cli("bot", &["tasks", "run"]).code,
        2,
        "COMMAND is required"
    );
}

#[test]
fn the_command_sees_the_task_id_board_and_epoch_but_never_the_text() {
    let b = Board::new();
    let id = b.create(&["--label", "hint=MARKER-label", "MARKER-brief: rm -rf /"]);
    // Only what the test sets, so every variable the command sees is accounted for.
    let mut runner = b.user.cmd(&b.args("bot", &["tasks", "run", "--", "env"]));
    runner
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", b.user.home())
        .env("XDG_CONFIG_HOME", b.user.config_home());
    let run = finish(Guard::spawn(&mut runner), WITHIN);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(!run.all().contains("MARKER"), "task text leaked: {run:?}");
    let mut seen: Vec<&str> = run.stdout.lines().collect();
    seen.sort_unstable();
    let (home, config) = (b.user.home().display(), b.user.config_home());
    let path = std::env::var("PATH").unwrap_or_default();
    let mut expected = vec![
        format!("HOME={home}"),
        format!("PATH={path}"),
        "STIGMER_BOARD=main".to_owned(),
        "STIGMER_CLAIM_EPOCH=1".to_owned(),
        format!("STIGMER_TASK={id}"),
        format!("XDG_CONFIG_HOME={}", config.display()),
    ];
    expected.sort_unstable();
    assert_eq!(seen, expected);

    b.create(&["MARKER-brief again"]);
    let run = b.run(&["--", "printf", "%s|", "a", "b c", "MARKER-arg-is-mine"]);
    assert_eq!(
        run.stdout, "a|b c|MARKER-arg-is-mine|",
        "argv as given: {run:?}"
    );
}

#[test]
fn no_task_within_the_wait_exits_zero_and_runs_nothing() {
    let b = Board::new();
    let marker = b.file("ran");
    let script = format!("echo ran > {}", marker.display());
    let run = b.run(&["--wait", "1s", "--", "sh", "-c", &script]);
    assert_eq!(
        (run.code, run.stdout.as_str(), run.stderr.as_str()),
        (0, "", "")
    );
    let run = b.run(&["--json", "--", "sh", "-c", &script]);
    assert_eq!(
        json(&run),
        serde_json::json!({"task": null, "outcome": "none", "exit": null})
    );
    assert!(!marker.exists(), "the command ran without a task");
}

#[test]
fn two_runners_race_for_one_task_and_exactly_one_runs_the_command() {
    let b = Board::new();
    let id = b.create(&["only one"]);
    let ran = b.file("ran");
    let script = format!("echo $STIGMER_TASK >> {}", ran.display());
    let runners = [
        b.runner(&["--", "sh", "-c", &script]),
        b.runner(&["--", "sh", "-c", &script]),
    ];
    for runner in runners {
        let run = finish(runner, WITHIN);
        assert_eq!(run.code, 0, "{run:?}");
    }
    assert_eq!(std::fs::read_to_string(&ran).unwrap(), format!("{id}\n"));
    assert_eq!(b.show(&id)["task"]["state"], "done");
}

/// Network mode: an agent member runs a task with its saved login; the command does not get
/// the token from the runner.
#[test]
fn a_member_agent_runs_a_task_with_its_login_and_the_command_gets_no_token() {
    let server = Stigmerd::network();
    let admin = CliUser::new();
    join(&admin, &server, &main_invite(&server), "ann");
    let agent = CliUser::new();
    let ticket = invite(&admin, &server, &["--kind", "agent", "--role", "member"]);
    join(&agent, &server, &ticket, "bot");
    let url = server.url.as_str();
    let made = json(&admin.run(&["--url", url, "--json", "tasks", "create", "from ann"]));
    let id = made["tasks"][0]["id"].as_str().unwrap().to_owned();
    let run = agent.run(&["--url", url, "tasks", "run", "--", "env"]);
    assert_eq!(run.code, 0, "{run:?}");
    assert!(
        run.stdout.contains(&format!("STIGMER_TASK={id}\n")),
        "{run:?}"
    );
    assert!(
        !run.all().contains("stg1_"),
        "a token reached the command: {run:?}"
    );
    let shown = json(&agent.run(&["--url", url, "--json", "tasks", "show", &id]));
    assert_eq!(shown["task"]["state"], "done");
    assert_eq!(shown["task"]["claimed_by"], "bot");
}
