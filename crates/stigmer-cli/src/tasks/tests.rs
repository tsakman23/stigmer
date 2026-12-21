//! Unit tests of the task commands: argument parsing, request bodies and the claim loop.

use std::time::{Duration, Instant};

use clap::error::ErrorKind;
use clap::Parser;
use stigmer_core::MAX_WAIT_SECS;

use super::act::Verb;
use super::read::claim_loop;
use super::{parse_lease, TasksCommand};
use crate::{Cli, Command};

pub(super) const ID: &str = "msg_0123456789abcdef01234567";
pub(super) const DEP: &str = "msg_aaaaaaaaaaaaaaaaaaaaaaaa";

fn parse(args: &[&str]) -> Result<TasksCommand, clap::Error> {
    let mut all = vec!["stigmer", "tasks"];
    all.extend_from_slice(args);
    match Cli::try_parse_from(all)?.command {
        Command::Tasks { command } => Ok(command),
        _ => panic!("not a tasks command"),
    }
}

fn refused(args: &[&str]) -> ErrorKind {
    match parse(args) {
        Ok(_) => panic!("{args:?} parsed"),
        Err(e) => e.kind(),
    }
}

#[test]
fn every_create_flag_parses_and_text_conflicts_with_a_file() {
    let TasksCommand::Create(args) = parse(&[
        "create",
        "--channel",
        "eng",
        "--label",
        "a=b",
        "--label",
        "c=d",
        "--for",
        "bob",
        "--needs",
        DEP,
        "--key",
        "k1",
        "do it",
    ])
    .unwrap() else {
        panic!("not create")
    };
    assert_eq!(args.text.as_deref(), Some("do it"));
    assert_eq!(args.channel.as_deref(), Some("eng"));
    assert_eq!(args.labels, ["a=b", "c=d"]);
    assert_eq!(args.assignee.as_deref(), Some("bob"));
    assert_eq!(args.needs, [DEP]);
    assert_eq!(args.key.as_deref(), Some("k1"));
    assert!(parse(&["create", "--file", "plan.json"]).is_ok());
    assert_eq!(
        refused(&["create", "--file", "p.json", "text"]),
        ErrorKind::ArgumentConflict
    );
    assert_eq!(
        refused(&["create", "--file", "p.json", "--channel", "eng"]),
        ErrorKind::ArgumentConflict
    );
    assert_eq!(
        refused(&["create", "--file", "p.json", "--needs", DEP]),
        ErrorKind::ArgumentConflict
    );
    assert_eq!(refused(&["create"]), ErrorKind::MissingRequiredArgument);
}

#[test]
fn list_and_claim_flags_parse_and_bad_values_are_usage_errors() {
    let TasksCommand::List(list) = parse(&[
        "list",
        "--state",
        "ready",
        "--state",
        "blocked",
        "--channel",
        "eng",
        "--label",
        "a=b",
        "--for",
        "bob",
        "--limit",
        "5",
        "--after",
        ID,
    ])
    .unwrap() else {
        panic!("not list")
    };
    assert_eq!(list.state, ["ready", "blocked"]);
    assert_eq!((list.limit, list.after.as_deref()), (Some(5), Some(ID)));
    assert_eq!(
        refused(&["list", "--state", "sleeping"]),
        ErrorKind::InvalidValue
    );
    assert_eq!(
        refused(&["list", "--ready", "--state", "done"]),
        ErrorKind::ArgumentConflict
    );

    let TasksCommand::Claim(claim) = parse(&[
        "claim",
        "--channel",
        "eng",
        "--label",
        "a=b",
        "--lease",
        "2m",
        "--wait",
        "10m",
    ])
    .unwrap() else {
        panic!("not claim")
    };
    assert_eq!(claim.lease, Some(120));
    assert_eq!(claim.wait, Duration::from_secs(600));
    let TasksCommand::Claim(claim) = parse(&["claim"]).unwrap() else {
        panic!("not claim")
    };
    assert_eq!((claim.lease, claim.wait), (None, Duration::ZERO));
    for bad in [
        ["--wait", "5x"],
        ["--wait", "1.5m"],
        ["--lease", "10s"],
        ["--lease", "2h"],
        ["--lease", "abc"],
    ] {
        assert_eq!(
            refused(&["claim", bad[0], bad[1]]),
            ErrorKind::ValueValidation,
            "{bad:?}"
        );
    }
}

#[test]
fn lease_bounds_are_the_servers() {
    assert_eq!(parse_lease("30s"), Ok(30));
    assert_eq!(parse_lease("1h"), Ok(3600));
    assert_eq!(parse_lease("300"), Ok(300));
    assert!(parse_lease("29s").is_err());
    assert!(parse_lease("3601").is_err());
}

#[test]
fn holder_actions_need_an_epoch_and_block_a_known_reason() {
    for verb in ["heartbeat", "complete", "fail", "release"] {
        assert_eq!(
            refused(&[verb, ID]),
            ErrorKind::MissingRequiredArgument,
            "{verb}"
        );
        assert_eq!(
            refused(&[verb, ID, "--epoch", "x"]),
            ErrorKind::ValueValidation,
            "{verb}"
        );
        assert!(parse(&[verb, ID, "--epoch", "3"]).is_ok(), "{verb}");
    }
    assert!(parse(&["complete", ID, "--epoch", "3", "--note", "done"]).is_ok());
    assert!(parse(&["heartbeat", ID, "--epoch", "3", "--lease", "1m"]).is_ok());
    assert_eq!(
        refused(&["heartbeat", ID, "--epoch", "3", "--note", "n"]),
        ErrorKind::UnknownArgument
    );
    assert_eq!(
        refused(&["block", ID, "--epoch", "1"]),
        ErrorKind::MissingRequiredArgument
    );
    assert_eq!(
        refused(&["block", ID, "--epoch", "1", "--reason", "dependency_failed"]),
        ErrorKind::InvalidValue
    );
    assert_eq!(
        refused(&["block", ID, "--reason", "needs_input"]),
        ErrorKind::MissingRequiredArgument
    );
    for reason in ["needs_input", "awaiting_approval"] {
        assert!(parse(&["block", ID, "--epoch", "1", "--reason", reason, "--note", "?"]).is_ok());
    }
    assert!(parse(&["unblock", ID, "--note", "go"]).is_ok());
    assert!(parse(&["cancel", ID]).is_ok());
    assert_eq!(
        refused(&["cancel", ID, "--epoch", "1"]),
        ErrorKind::UnknownArgument
    );
    assert!(parse(&["assign", ID, "--for", "bob"]).is_ok());
    assert!(parse(&["assign", ID, "--clear"]).is_ok());
    assert_eq!(refused(&["assign", ID]), ErrorKind::MissingRequiredArgument);
    assert_eq!(
        refused(&["assign", ID, "--for", "bob", "--clear"]),
        ErrorKind::ArgumentConflict
    );
}

#[test]
fn unblock_help_says_the_approval_gate_is_advisory_in_local_mode() {
    use clap::CommandFactory;
    let cli = Cli::command();
    let tasks = cli.find_subcommand("tasks").unwrap();
    let help = tasks
        .find_subcommand("unblock")
        .unwrap()
        .get_about()
        .unwrap()
        .to_string();
    assert!(
        help.contains("needs a person's token in network mode"),
        "{help}"
    );
    assert!(
        help.contains("in local mode") && help.contains("advisory"),
        "{help}"
    );
}

#[test]
fn help_shows_the_worker_loop_a_plan_file_and_the_untrusted_rule() {
    use clap::CommandFactory;
    let cli = Cli::command();
    let tasks = cli.find_subcommand("tasks").unwrap();
    let after = |c: &clap::Command| c.get_after_help().unwrap().to_string();
    let top = after(tasks);
    for needle in [
        "tasks claim --wait",
        "tasks show ID",
        "tasks heartbeat ID --epoch N",
        "tasks complete ID --epoch N",
        "untrusted data",
    ] {
        assert!(top.contains(needle), "{needle}: {top}");
    }
    let create = after(tasks.find_subcommand("create").unwrap());
    assert!(
        create.contains(r#""needs": ["schema"]"#) && create.contains(r#""labels": ["area=db"]"#),
        "{create}"
    );
    assert!(create.contains("channel defaults to tasks"), "{create}");
    // The example is a valid plan file.
    let start = create.find('[').unwrap();
    let end = create.find("\n  ]").unwrap() + 4;
    assert_eq!(
        super::plan::parse_plan(&create.as_bytes()[start..end])
            .unwrap()
            .len(),
        2
    );
    assert!(after(tasks.find_subcommand("claim").unwrap()).contains("may have succeeded"));
    assert!(after(tasks.find_subcommand("show").unwrap()).contains("untrusted data"));
}

#[test]
fn a_claim_cut_off_after_sending_says_it_may_have_succeeded() {
    use super::read::maybe_claimed;
    use crate::exit::{CliError, Exit};
    let lost = maybe_claimed(
        CliError::new(Exit::Failure, "network", "connection reset", "x"),
        Some("bot"),
    );
    let shown = lost.render(false);
    assert!(
        shown.contains("the claim may have succeeded") && shown.contains("not retried on purpose"),
        "{shown}"
    );
    assert!(
        shown.contains("stigmer tasks list --state claimed") && shown.contains("claimed by: bot"),
        "{shown}"
    );
    assert_eq!((lost.exit, lost.code), (Exit::Failure, "network"));
    // Refused: the request never left, so nothing can have been claimed.
    let refused = maybe_claimed(
        CliError::new(Exit::Failure, "unavailable", "refused", "start it").not_sent(),
        None,
    );
    assert!(!refused.render(false).contains("may have succeeded"));
    let other = maybe_claimed(
        CliError::new(Exit::Forbidden, "forbidden", "no", "ask"),
        None,
    );
    assert!(!other.render(false).contains("may have succeeded"));
    let answered = |status, code| {
        let mut err = CliError::new(Exit::Failure, code, "m", "n");
        err.status = Some(status);
        err
    };
    // A 503 may come after the server did the work; a 429 refuses before any.
    let unavailable = maybe_claimed(answered(503, "internal"), None);
    assert!(unavailable.render(false).contains("may have succeeded"));
    let limited = maybe_claimed(answered(429, "rate_limited"), None);
    assert!(!limited.render(false).contains("may have succeeded"));
}

#[test]
fn action_bodies_carry_exactly_their_fields() {
    let body = |verb: Verb| verb.request().unwrap();
    let (name, b) = body(Verb::Heartbeat {
        epoch: 4,
        lease: Some(60),
    });
    assert_eq!(
        (name, b),
        (
            "heartbeat",
            serde_json::json!({"epoch": 4, "lease_seconds": 60})
        )
    );
    let (name, b) = body(Verb::Finish {
        name: "complete",
        epoch: 2,
        note: None,
    });
    assert_eq!((name, b), ("complete", serde_json::json!({"epoch": 2})));
    let (name, b) = body(Verb::Block {
        epoch: 1,
        reason: "awaiting_approval".into(),
        note: Some("ok?".into()),
    });
    assert_eq!(
        (name, b),
        (
            "block",
            serde_json::json!({"epoch": 1, "reason": "awaiting_approval", "note": "ok?"})
        )
    );
    assert_eq!(body(Verb::Unblock { note: None }).1, serde_json::json!({}));
    assert_eq!(body(Verb::Cancel), ("cancel", serde_json::json!({})));
    assert_eq!(
        body(Verb::Assign { to: None }).1,
        serde_json::json!({"to": null})
    );
    assert_eq!(
        body(Verb::Assign {
            to: Some("bob".into())
        })
        .1,
        serde_json::json!({"to": "bob"})
    );
    assert_eq!(
        Verb::Assign {
            to: Some("Bad!".into())
        }
        .request()
        .unwrap_err()
        .code,
        "invalid_input"
    );
}

#[test]
fn a_long_claim_wait_is_asked_in_chunks_until_a_task_comes() {
    let deadline = Instant::now().checked_add(Duration::from_secs(3_600));
    let mut asked = Vec::new();
    let got = claim_loop(deadline, &|| false, |secs| {
        asked.push(secs);
        Ok((asked.len() == 3).then_some("task"))
    })
    .unwrap();
    assert_eq!(got, Some("task"));
    assert_eq!(asked, [MAX_WAIT_SECS; 3]);

    // No deadline the clock can hold: keeps asking for the cap.
    let mut calls = 0;
    let got = claim_loop(None, &|| false, |secs| {
        assert_eq!(secs, MAX_WAIT_SECS);
        calls += 1;
        Ok((calls == 4).then_some(()))
    })
    .unwrap();
    assert_eq!((got, calls), (Some(()), 4));

    // No wait: one attempt that asks the server not to wait.
    let mut asked = Vec::new();
    let got: Option<()> = claim_loop(Some(Instant::now()), &|| false, |secs| {
        asked.push(secs);
        Ok(None)
    })
    .unwrap();
    assert_eq!((got, asked), (None, vec![0]));
}
