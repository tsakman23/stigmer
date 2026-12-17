//! Unit tests of `tasks run`: its arguments, the command's environment and exit notes.

use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use std::time::Duration;

use clap::error::ErrorKind;
use clap::CommandFactory;
use stigmer_core::task::{BlockReason, Task, TaskState, DEFAULT_LEASE_MS};
use stigmer_core::{BoardId, Principal};

use super::read::claim_loop;
use super::run::child::child_env;
use super::run::held::settled;
use super::run::{describe, DEFAULT_LEASE_SECS};
use super::tests::ID;
use super::{RunArgs, TasksCommand};
use crate::{Cli, Command};

fn parse(args: &[&str]) -> Result<RunArgs, clap::Error> {
    use clap::Parser;
    let mut all = vec!["stigmer", "tasks", "run"];
    all.extend_from_slice(args);
    match Cli::try_parse_from(all)?.command {
        Command::Tasks {
            command: TasksCommand::Run(args),
        } => Ok(args),
        _ => panic!("not tasks run"),
    }
}

fn refused(args: &[&str]) -> ErrorKind {
    match parse(args) {
        Ok(_) => panic!("{args:?} parsed"),
        Err(e) => e.kind(),
    }
}

#[test]
fn the_command_comes_after_the_separator_as_given() {
    let args = parse(&[
        "--channel",
        "eng",
        "--label",
        "a=b",
        "--lease",
        "1m",
        "--wait",
        "10m",
        "--timeout",
        "90s",
        "--",
        "agent",
        "--lease",
        "two words",
        "--",
    ])
    .unwrap();
    assert_eq!(args.command, ["agent", "--lease", "two words", "--"]);
    assert_eq!(args.filter.channel.as_deref(), Some("eng"));
    assert_eq!(args.filter.labels, ["a=b"]);
    assert_eq!(args.lease, Some(60));
    assert_eq!(args.wait, Duration::from_secs(600));
    assert_eq!(args.timeout, Some(Duration::from_secs(90)));
    let plain = parse(&["--", "agent"]).unwrap();
    assert_eq!(
        (plain.lease, plain.wait, plain.timeout),
        (None, Duration::ZERO, None)
    );
}

#[test]
fn a_missing_command_or_a_bad_value_is_a_usage_error() {
    assert_eq!(refused(&[]), ErrorKind::MissingRequiredArgument);
    assert_eq!(refused(&["--"]), ErrorKind::MissingRequiredArgument);
    assert_eq!(refused(&["agent"]), ErrorKind::UnknownArgument);
    for bad in [
        ["--wait", "5x"],
        ["--lease", "29s"],
        ["--lease", "2h"],
        ["--timeout", "0"],
        ["--timeout", "0s"],
        ["--timeout", "1.5m"],
        ["--timeout", "soon"],
    ] {
        assert_eq!(
            refused(&[bad[0], bad[1], "--", "agent"]),
            ErrorKind::ValueValidation,
            "{bad:?}"
        );
    }
    assert!(parse(&["--lease", "30s", "--", "agent"]).is_ok());
    assert!(parse(&["--lease", "1h", "--", "agent"]).is_ok());
}

#[test]
fn the_default_lease_is_the_servers() {
    assert_eq!(
        i64::try_from(DEFAULT_LEASE_SECS * 1000).unwrap(),
        DEFAULT_LEASE_MS
    );
}

/// A claimed task whose brief marker hides in every text field the task carries.
fn task() -> Task {
    serde_json::from_value(serde_json::json!({
        "id": ID, "channel": "eng", "state": "claimed", "block_reason": null,
        "creator": "ann", "creator_kind": "human", "assignee": null, "claimed_by": "bot",
        "claim_epoch": 7, "lease_expires_at_ms": null, "expiries": 0, "depends_on": [],
        "labels": [{"key": "brief", "value": "MARKER-run-env"}],
        "revision": 2, "created_at_ms": 0, "updated_at_ms": 0
    }))
    .unwrap()
}

#[test]
fn the_command_gets_the_task_id_board_and_epoch_and_nothing_else() {
    let board = BoardId::new("ops").unwrap();
    let env = child_env(&task(), &board);
    let pairs: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    assert_eq!(
        pairs,
        [
            ("STIGMER_TASK", ID),
            ("STIGMER_BOARD", "ops"),
            ("STIGMER_CLAIM_EPOCH", "7")
        ]
    );
    assert!(!format!("{env:?}").contains("MARKER"), "{env:?}");
}

#[test]
fn an_exit_note_says_the_status_or_the_signal() {
    let exited = |code: i32| Ok(ExitStatus::from_raw(code << 8));
    assert_eq!(
        describe(&exited(0)),
        (Some(0), "the command exited with status 0".to_owned())
    );
    assert_eq!(
        describe(&exited(3)),
        (Some(3), "the command exited with status 3".to_owned())
    );
    assert_eq!(
        describe(&Ok(ExitStatus::from_raw(9))),
        (None, "the command was killed by signal 9".to_owned())
    );
}

#[test]
fn the_help_names_the_environment_the_rule_and_every_ending() {
    let mut cli = Cli::command();
    let help = cli
        .find_subcommand_mut("tasks")
        .and_then(|t| t.find_subcommand_mut("run"))
        .unwrap()
        .render_long_help()
        .to_string();
    for needle in [
        "STIGMER_TASK",
        "STIGMER_BOARD",
        "STIGMER_CLAIM_EPOCH",
        "untrusted data",
        "STIGMER_TOKEN",
        "completed",
        "failed",
        "stale_claim",
        "released",
        "only while the runner lives",
        "kill -KILL -- -PID",
        "while true; do stigmer",
        "settled",
        "AFTER whatever",
        "setsid",
        "second signal",
    ] {
        assert!(help.contains(needle), "{needle:?} missing from: {help}");
    }
}

#[test]
fn help_and_readme_give_a_refused_heartbeat_its_own_exit_code() {
    let mut cli = Cli::command();
    let help = cli
        .find_subcommand_mut("tasks")
        .and_then(|t| t.find_subcommand_mut("run"))
        .unwrap()
        .render_long_help()
        .to_string();
    let readme = include_str!("../../../../README.md");
    for needle in ["the refusal's own exit code", "Retry-After"] {
        assert!(help.contains(needle), "{needle:?} missing from: {help}");
        assert!(
            readme.contains(needle),
            "{needle:?} missing from the README"
        );
    }
}

#[test]
fn a_task_counts_as_settled_by_the_command_only_under_the_runners_own_claim() {
    let bot = Principal::new("bot").unwrap();
    let other = Principal::new("w2").unwrap();
    let claimed = task();
    let with = |state: TaskState, reason: Option<BlockReason>| {
        let mut now = task();
        (now.state, now.block_reason) = (state, reason);
        now
    };
    let mut ended = vec![
        with(TaskState::Done, None),
        with(TaskState::Failed, None),
        with(TaskState::Ready, None),
    ];
    for reason in [BlockReason::NeedsInput, BlockReason::AwaitingApproval] {
        ended.push(with(TaskState::Blocked, Some(reason)));
    }
    for now in ended {
        let state = (now.state, now.block_reason);
        assert!(settled(&now, &claimed), "{state:?}");
        let mut newer = now.clone();
        newer.claim_epoch += 1;
        assert!(!settled(&newer, &claimed), "{state:?}: a newer claim");
        let mut expired = now.clone();
        expired.expiries += 1;
        assert!(!settled(&expired, &claimed), "{state:?}: an expired lease");
        let mut taken = now.clone();
        taken.claimed_by = Some(other.clone());
        assert!(!settled(&taken, &claimed), "{state:?}: another holder");
        let mut unknown = claimed.clone();
        unknown.claimed_by = None;
        let mut unheld = now.clone();
        unheld.claimed_by = None;
        assert!(!settled(&unheld, &unknown), "{state:?}: no holder known");
    }
    assert_eq!(claimed.claimed_by, Some(bot));
    for reason in [BlockReason::ExpiredTooOften, BlockReason::DependencyFailed] {
        let blocked = with(TaskState::Blocked, Some(reason));
        assert!(
            !settled(&blocked, &claimed),
            "{reason:?}: not the command's block"
        );
    }
    assert!(!settled(&with(TaskState::Blocked, None), &claimed));
    for state in [TaskState::Claimed, TaskState::Cancelled, TaskState::Waiting] {
        assert!(!settled(&with(state, None), &claimed), "{state:?}");
    }
}

/// Known limit (see `settled`): the command blocked its task and a person unblocked it before
/// the runner read it. The unblock resets the expiry count, so a claim that came with one
/// expiry reads as lost (the runner stops the command and records nothing), and an unblock
/// to waiting does too. With no expiry at the claim, ready reads as settled.
#[test]
fn a_task_unblocked_before_the_runner_reads_it_is_a_known_limit() {
    let mut claimed = task();
    claimed.expiries = 1;
    let mut unblocked = claimed.clone();
    (unblocked.state, unblocked.expiries) = (TaskState::Ready, 0);
    assert!(!settled(&unblocked, &claimed), "pins the known limit");
    unblocked.state = TaskState::Waiting;
    assert!(!settled(&unblocked, &claimed), "pins the known limit");
    claimed.expiries = 0;
    unblocked.state = TaskState::Ready;
    assert!(settled(&unblocked, &claimed));
}

#[test]
fn a_claim_loop_told_to_stop_sends_nothing() {
    let mut attempts = 0;
    let got: Option<()> = claim_loop(None, &|| true, |_| {
        attempts += 1;
        Ok(None)
    })
    .unwrap();
    assert_eq!((got, attempts), (None, 0));
}
