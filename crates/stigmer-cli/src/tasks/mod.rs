//! `stigmer tasks`: create, list, show, claim and act on the board's tasks (ADR 0023).
//!
//! Every brief, note and label is untrusted data: text output prints them only through the
//! neutraliser inside an untrusted-data frame, and `--json` marks every task and message
//! `"untrusted": true`. Outputs with `--json`: `create` and `list` print
//! `{"tasks": [Task]}`, `show` prints `{"task": Task, "root": Message, "replies": [Message],
//! "has_more_before": bool, "prev_before": cursor}` (the newest 50 replies; `has_more_before`
//! says older ones exist, and `prev_before`, absent with no replies, reads them),
//! `claim` and every action print `{"task": Task}`, where Task is the server's task JSON. A claim
//! that gets nothing exits 3 and prints no JSON on stdout (the error report goes to stderr).

mod act;
pub(crate) mod help;
mod plan;
mod read;
#[cfg(unix)]
mod run;
mod view;

#[cfg(all(test, unix))]
mod run_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod view_tests;

use std::path::PathBuf;
use std::time::Duration;

use clap::builder::PossibleValuesParser;
use clap::{ArgGroup, Subcommand};
use stigmer_core::task::{TaskState, MAX_LEASE_MS, MIN_LEASE_MS};

use crate::ctx::Ctx;
use crate::exit::{CliError, Exit};
use crate::wait::parse_timeout;

#[derive(Subcommand)]
pub(crate) enum TasksCommand {
    /// Create a task from TEXT, or a batch from a plan file; prints each task.
    #[command(after_help = help::CREATE)]
    Create(CreateArgs),
    /// List tasks, oldest first.
    List(ListArgs),
    /// Show a task: its state, then its brief and the newest 50 replies in its thread, framed.
    #[command(after_help = help::SHOW)]
    Show {
        /// Task id (msg_...).
        id: String,
    },
    /// Claim the oldest ready task that matches; prints it and its claim epoch. Exit 3 when
    /// none came within --wait.
    #[command(after_help = help::CLAIM)]
    Claim(ClaimArgs),
    /// Claim the next ready task and run COMMAND on it: exit 0 completes the task, anything
    /// else fails it. Exits 0 when no task came within --wait.
    #[command(after_help = help::RUN)]
    Run(RunArgs),
    /// Extend your claim's lease.
    Heartbeat {
        /// Task id (msg_...).
        id: String,
        #[command(flatten)]
        epoch: Epoch,
        /// The new lease from now, 30s to 1h (default 5m).
        #[arg(long, value_parser = parse_lease)]
        lease: Option<u64>,
    },
    /// Finish your claimed task as done.
    Complete(Finish),
    /// Finish your claimed task as failed.
    Fail(Finish),
    /// Give your claimed task back: it is ready for anyone again.
    Release(Finish),
    /// Block your claimed task until someone answers or approves.
    Block {
        /// Task id (msg_...).
        id: String,
        #[command(flatten)]
        epoch: Epoch,
        /// needs_input (a question) or awaiting_approval (only a person can unblock it).
        #[arg(long, value_parser = PossibleValuesParser::new(["needs_input", "awaiting_approval"]))]
        reason: String,
        #[command(flatten)]
        note: Note,
    },
    /// Unblock a task. An approval block (awaiting_approval) needs a person's token in network
    /// mode; in local mode every caller counts as a person, so the approval gate is advisory
    /// there.
    Unblock {
        /// Task id (msg_...).
        id: String,
        #[command(flatten)]
        note: Note,
    },
    /// Cancel a task (its creator or an admin).
    Cancel {
        /// Task id (msg_...).
        id: String,
    },
    /// Name who may claim a task, or clear the name (its creator or an admin).
    #[command(group(ArgGroup::new("assign_to").required(true).args(["assignee", "clear"])))]
    Assign {
        /// Task id (msg_...).
        id: String,
        /// Only this principal may claim it.
        #[arg(long = "for", value_name = "NAME")]
        assignee: Option<String>,
        /// Anyone may claim it.
        #[arg(long)]
        clear: bool,
    },
}

/// The source of a create: TEXT for one task, or --file for a batch (not both).
#[derive(clap::Args)]
#[command(group(ArgGroup::new("source").required(true).args(["text", "file"])))]
pub(crate) struct CreateArgs {
    /// The brief: what to do.
    pub(crate) text: Option<String>,
    /// The task's channel (default tasks).
    #[arg(long, conflicts_with = "file")]
    pub(crate) channel: Option<String>,
    /// A key=value label; repeat for more.
    #[arg(long = "label", value_name = "KEY=VALUE", conflicts_with = "file")]
    pub(crate) labels: Vec<String>,
    /// Only this principal may claim it.
    #[arg(long = "for", value_name = "NAME", conflicts_with = "file")]
    pub(crate) assignee: Option<String>,
    /// A task (msg_...) that must be done first; repeat for more.
    #[arg(long, value_name = "ID", conflicts_with = "file")]
    pub(crate) needs: Vec<String>,
    /// A JSON array of {key, channel, text, labels, needs, for}: only text is required, channel
    /// defaults to tasks, labels are "k=v" strings, needs are keys of the file or task ids.
    #[arg(long, value_name = "FILE")]
    pub(crate) file: Option<PathBuf>,
    /// Idempotency key: retrying with the same key returns the first result (one is made up
    /// for each run when unset, and reused when the CLI retries after a network failure).
    #[arg(long)]
    pub(crate) key: Option<String>,
}

#[derive(clap::Args)]
#[command(group(ArgGroup::new("states").args(["state", "ready"])))]
pub(crate) struct ListArgs {
    /// Only tasks in this state; repeat for more.
    #[arg(long, value_parser = PossibleValuesParser::new(TaskState::ALL.iter().map(|s| s.as_str())))]
    pub(crate) state: Vec<String>,
    /// Only ready tasks (the same as --state ready).
    #[arg(long)]
    pub(crate) ready: bool,
    #[command(flatten)]
    pub(crate) filter: Filter,
    /// Only tasks for this principal.
    #[arg(long = "for", value_name = "NAME")]
    pub(crate) assignee: Option<String>,
    /// At most this many tasks (the server allows 1 to 200; default 100).
    #[arg(long, value_name = "N")]
    pub(crate) limit: Option<u32>,
    /// Start after this task id (the last one of the previous page).
    #[arg(long, value_name = "ID")]
    pub(crate) after: Option<String>,
}

#[derive(clap::Args)]
pub(crate) struct ClaimArgs {
    #[command(flatten)]
    pub(crate) filter: Filter,
    /// How long the claim lasts without a heartbeat, 30s to 1h (default 5m).
    #[arg(long, value_parser = parse_lease)]
    pub(crate) lease: Option<u64>,
    /// Wait this long for a task (30s, 5m, 1h or plain seconds; default 0: do not wait).
    #[arg(long, default_value = "0", value_parser = parse_timeout)]
    pub(crate) wait: Duration,
}

#[derive(clap::Args)]
pub(crate) struct RunArgs {
    #[command(flatten)]
    pub(crate) filter: Filter,
    /// How long the claim lasts without a heartbeat, 30s to 1h (default 5m); the runner
    /// heartbeats every fifth of it while COMMAND runs.
    #[arg(long, value_parser = parse_lease)]
    pub(crate) lease: Option<u64>,
    /// Wait this long for a task (30s, 5m, 1h or plain seconds; default 0: do not wait).
    #[arg(long, default_value = "0", value_parser = parse_timeout)]
    pub(crate) wait: Duration,
    /// Stop COMMAND and fail the task after this long (default: no limit).
    #[arg(long, value_parser = parse_time_limit)]
    pub(crate) timeout: Option<Duration>,
    /// The command and its arguments, after --; run as given, without a shell.
    #[arg(last = true, required = true, value_name = "COMMAND")]
    pub(crate) command: Vec<String>,
}

/// Which tasks a list or claim considers.
#[derive(clap::Args)]
pub(crate) struct Filter {
    /// Only tasks under this channel prefix.
    #[arg(long)]
    pub(crate) channel: Option<String>,
    /// Only tasks with this key=value label; repeat for more (all must match).
    #[arg(long = "label", value_name = "KEY=VALUE")]
    pub(crate) labels: Vec<String>,
}

#[derive(clap::Args)]
pub(crate) struct Epoch {
    /// Your claim's epoch, as claim printed it.
    #[arg(long, value_name = "N")]
    pub(crate) epoch: u64,
}

#[derive(clap::Args)]
pub(crate) struct Note {
    /// A note posted as a reply in the task's thread.
    #[arg(long, value_name = "TEXT")]
    pub(crate) note: Option<String>,
}

#[derive(clap::Args)]
pub(crate) struct Finish {
    /// Task id (msg_...).
    pub(crate) id: String,
    #[command(flatten)]
    pub(crate) epoch: Epoch,
    #[command(flatten)]
    pub(crate) note: Note,
}

/// A lease as `30s`, `5m` or `1h`, in whole seconds within the server's range.
pub(crate) fn parse_lease(raw: &str) -> Result<u64, String> {
    let secs = parse_timeout(raw)?.as_secs();
    let (min, max) = (MIN_LEASE_MS / 1000, MAX_LEASE_MS / 1000);
    match i64::try_from(secs) {
        Ok(s) if (min..=max).contains(&s) => Ok(secs),
        _ => Err(format!("a lease is {min}s to {max}s (1h), got {raw:?}")),
    }
}

/// A time limit: a duration as `parse_timeout` reads it, but not zero.
pub(crate) fn parse_time_limit(raw: &str) -> Result<Duration, String> {
    match parse_timeout(raw)? {
        limit if limit.is_zero() => Err(format!("a time limit must be at least 1s, got {raw:?}")),
        limit => Ok(limit),
    }
}

#[cfg(unix)]
fn run_task(ctx: &Ctx, args: RunArgs) -> Result<Exit, CliError> {
    run::run(ctx, args)
}

/// `tasks run` needs process groups and Unix signals.
#[cfg(not(unix))]
fn run_task(_ctx: &Ctx, _args: RunArgs) -> Result<Exit, CliError> {
    Err(CliError::new(
        Exit::Failure,
        "unsupported",
        "tasks run is not supported on this platform",
        "run the worker loop by hand: see stigmer tasks --help",
    ))
}

pub(crate) fn run(ctx: &Ctx, command: TasksCommand) -> Result<Exit, CliError> {
    use act::Verb;
    match command {
        TasksCommand::Create(args) => plan::create(ctx, args),
        TasksCommand::List(args) => read::list(ctx, args),
        TasksCommand::Show { id } => read::show(ctx, &id),
        TasksCommand::Claim(args) => read::claim(ctx, args),
        TasksCommand::Run(args) => run_task(ctx, args),
        TasksCommand::Heartbeat { id, epoch, lease } => act::act(
            ctx,
            &id,
            Verb::Heartbeat {
                epoch: epoch.epoch,
                lease,
            },
        ),
        TasksCommand::Complete(f) => act::finish(ctx, "complete", f),
        TasksCommand::Fail(f) => act::finish(ctx, "fail", f),
        TasksCommand::Release(f) => act::finish(ctx, "release", f),
        TasksCommand::Block {
            id,
            epoch,
            reason,
            note,
        } => act::act(
            ctx,
            &id,
            Verb::Block {
                epoch: epoch.epoch,
                reason,
                note: note.note,
            },
        ),
        TasksCommand::Unblock { id, note } => act::act(ctx, &id, Verb::Unblock { note: note.note }),
        TasksCommand::Cancel { id } => act::act(ctx, &id, Verb::Cancel),
        TasksCommand::Assign {
            id,
            assignee,
            clear: _,
        } => act::act(ctx, &id, Verb::Assign { to: assignee }),
    }
}
