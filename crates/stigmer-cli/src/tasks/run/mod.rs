//! `tasks run`: claim the next task, run a command on it, and record how the command ended.
//!
//! The main thread waits for the first of: the command exiting, the claim being lost (told by
//! the heartbeat thread), `--timeout`, or SIGINT, SIGTERM or SIGHUP to the runner (told by the
//! signal thread). The command runs in its own process group, which is what gets stopped.

mod beat;
pub(crate) mod child;

use std::io::{self, Write};
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use stigmer_core::task::Task;

use super::act::Verb;
use super::read::claim_next;
use super::RunArgs;
use crate::client::Client;
use crate::commands::print_out;
use crate::ctx::Ctx;
use crate::exit::{CliError, Exit};
use crate::retry::retrying;

/// The lease when --lease is not given: the server's default (`DEFAULT_LEASE_MS`).
pub(crate) const DEFAULT_LEASE_SECS: u64 = 300;
/// How long the command's group has after TERM (on --timeout or a lost claim) before KILL.
const TERM_GRACE: Duration = Duration::from_secs(5);
/// How long the command's group has after a signal the runner passed on before KILL.
const STOP_GRACE: Duration = Duration::from_secs(10);

/// What the main thread waits for.
enum Event {
    Exited(io::Result<ExitStatus>),
    Lost(CliError),
    /// A signal to the runner, by name (INT, TERM or HUP).
    Signal(&'static str),
}

/// How a run ended, as reported: `name` is the JSON `outcome`.
struct Outcome {
    name: &'static str,
    exit: Option<i32>,
    detail: String,
}

/// The claim the runner holds.
struct Held {
    client: Arc<Client>,
    id: String,
    epoch: u64,
    lease: Duration,
}

pub(crate) fn run(ctx: &Ctx, args: RunArgs) -> Result<Exit, CliError> {
    let (program, program_args) = args
        .command
        .split_first()
        .ok_or_else(|| CliError::usage("COMMAND is missing", "put it after --"))?;
    let lease = args.lease.unwrap_or(DEFAULT_LEASE_SECS);
    let (client, _) = ctx.writer("run a task")?;
    let Some(task) = claim_next(ctx, &client, args.filter, Some(lease), args.wait)? else {
        report(ctx, None, &outcome("none", None, String::new()))?;
        return Ok(Exit::Ok);
    };
    let held = Held {
        client: Arc::new(client),
        id: task.id.to_string(),
        epoch: task.claim_epoch,
        lease: Duration::from_secs(lease),
    };
    let (events, received) = mpsc::channel();
    let on_signal = events.clone();
    let started = child::catch_signals(move |name| {
        let _ = on_signal.send(Event::Signal(name));
    })
    .and_then(|()| child::spawn(program, program_args, &child::child_env(&task, &ctx.board)));
    let mut command = match started {
        Ok(command) => command,
        Err(e) => {
            held.give_back("the runner could not start the command");
            return Err(CliError::usage(
                format!("cannot start {program}: {e}"),
                "check COMMAND after --; it runs as given, without a shell",
            ));
        }
    };
    let group = command.id();
    let on_exit = events.clone();
    std::thread::spawn(move || {
        let _ = on_exit.send(Event::Exited(command.wait()));
    });
    let stop_beats = held.keep_alive(events.clone());
    let deadline = args
        .timeout
        .and_then(|limit| Instant::now().checked_add(limit));
    // `events` stays alive here, so the channel never disconnects: None means the deadline.
    let first = match deadline {
        Some(deadline) => received
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .ok(),
        None => received.recv().ok(),
    };
    match first {
        Some(Event::Exited(status)) => {
            drop(stop_beats);
            held.record(ctx, &status)
        }
        Some(Event::Lost(err)) => {
            stop(&received, group, "TERM", TERM_GRACE);
            let detail = "the claim ended; the command was stopped and nothing recorded";
            report(
                ctx,
                Some(&held.id),
                &outcome("lost", None, detail.to_owned()),
            )?;
            Err(err)
        }
        Some(Event::Signal(name)) => {
            let status = stop(&received, group, name, STOP_GRACE);
            drop(stop_beats);
            let note = "the runner was stopped";
            let exit = status.as_ref().and_then(|s| describe(s).0);
            held.settle(
                ctx,
                "release",
                note,
                outcome("released", exit, note.to_owned()),
            )?;
            Ok(Exit::Failure)
        }
        None => {
            let status = stop(&received, group, "TERM", TERM_GRACE);
            drop(stop_beats);
            let secs = args.timeout.map_or(0, |limit| limit.as_secs());
            let note = format!("timed out after {secs}s");
            let exit = status.as_ref().and_then(|s| describe(s).0);
            held.settle(ctx, "fail", &note, outcome("failed", exit, note.clone()))?;
            Ok(Exit::Ok)
        }
    }
}

fn outcome(name: &'static str, exit: Option<i32>, detail: String) -> Outcome {
    Outcome { name, exit, detail }
}

/// The command's exit code, if it exited, and a plain note on how it ended.
pub(crate) fn describe(status: &io::Result<ExitStatus>) -> (Option<i32>, String) {
    match status {
        Ok(status) => match (status.code(), status.signal()) {
            (Some(code), _) => (Some(code), format!("the command exited with status {code}")),
            (None, Some(signal)) => (None, format!("the command was killed by signal {signal}")),
            (None, None) => (None, "the command ended without a status".to_owned()),
        },
        Err(e) => (None, format!("the runner lost track of the command: {e}")),
    }
}

/// Sends `signal` to the command's group and waits up to `grace` for the command; then KILLs
/// the group, which also ends any process the command left behind that ignored the signal.
fn stop(
    events: &Receiver<Event>,
    group: u32,
    signal: &str,
    grace: Duration,
) -> Option<io::Result<ExitStatus>> {
    child::signal_group(group, signal);
    let status = exit_within(events, grace);
    child::signal_group(group, "KILL");
    let status = status.or_else(|| exit_within(events, TERM_GRACE));
    if status.is_none() {
        // Nothing useful is left to do if stderr itself cannot be written.
        let _ = writeln!(
            io::stderr(),
            "stigmer: the command did not stop; stop it with: kill -KILL -- -{group}"
        );
    }
    status
}

/// The command's exit status if it ends within `within`; other events are dropped.
fn exit_within(events: &Receiver<Event>, within: Duration) -> Option<io::Result<ExitStatus>> {
    let until = Instant::now().checked_add(within)?;
    loop {
        match events.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(Event::Exited(status)) => return Some(status),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
}

/// One line on stderr, or the JSON outcome on stdout with --json.
fn report(ctx: &Ctx, task: Option<&str>, outcome: &Outcome) -> Result<(), CliError> {
    if ctx.json {
        let line = serde_json::json!({"task": task, "outcome": outcome.name, "exit": outcome.exit});
        return print_out(&format!("{line}\n"));
    }
    if let Some(task) = task {
        // Nothing useful is left to do if stderr itself cannot be written.
        let _ = writeln!(
            io::stderr(),
            "stigmer: task {task} {}: {}",
            outcome.name,
            outcome.detail
        );
    }
    Ok(())
}

impl Held {
    fn route(&self, action: &str) -> String {
        self.client
            .board_route(&format!("tasks/{}/{action}", self.id))
    }

    /// Starts the heartbeat thread; it tells `events` if the claim is lost.
    fn keep_alive(&self, events: mpsc::Sender<Event>) -> mpsc::Sender<()> {
        let client = Arc::clone(&self.client);
        let url = self.route("heartbeat");
        let lease = Some(self.lease.as_secs());
        let request = Verb::Heartbeat {
            epoch: self.epoch,
            lease,
        }
        .request();
        let beat = move || {
            let (_, body) = request.clone()?;
            client.post_json::<_, Task>(&url, &body).map(drop)
        };
        beat::start(self.lease, beat, move |lost| {
            let _ = events.send(Event::Lost(lost));
        })
    }

    /// Records how the command exited: complete on 0, fail with a note otherwise.
    fn record(&self, ctx: &Ctx, status: &io::Result<ExitStatus>) -> Result<Exit, CliError> {
        let (exit, how) = describe(status);
        if exit == Some(0) {
            self.settle(ctx, "complete", "", outcome("completed", exit, how))?;
        } else {
            self.settle(ctx, "fail", &how, outcome("failed", exit, how.clone()))?;
        }
        Ok(Exit::Ok)
    }

    /// Sends `action` (complete, fail or release) with the epoch and `note` (none when
    /// empty), then reports `done`. A stale answer is reported as lost, never retried.
    fn settle(
        &self,
        ctx: &Ctx,
        action: &'static str,
        note: &str,
        done: Outcome,
    ) -> Result<(), CliError> {
        match self.finish(action, note) {
            Ok(()) => report(ctx, Some(&self.id), &done),
            Err(err) => {
                if matches!(err.code, "stale_claim" | "wrong_state") {
                    let detail = format!("the claim had ended, so the {action} was refused");
                    report(ctx, Some(&self.id), &outcome("lost", done.exit, detail))?;
                }
                Err(err)
            }
        }
    }

    /// One finishing request. Only a refused connection (the request never left) is retried,
    /// until the lease would end: any other failure may have been applied, and a stale answer
    /// must never be retried into success.
    fn finish(&self, action: &'static str, note: &str) -> Result<(), CliError> {
        let note = (!note.is_empty()).then(|| note.to_owned());
        let verb = Verb::Finish {
            name: action,
            epoch: self.epoch,
            note,
        };
        let (_, body) = verb.request()?;
        let url = self.route(action);
        let sent = retrying(Instant::now().checked_add(self.lease), || {
            match self.client.post_json::<_, Task>(&url, &body) {
                Err(e) if e.code == "unavailable" => Err(e),
                other => Ok(other),
            }
        })?;
        sent.map_or_else(
            || {
                Err(CliError::new(
                    Exit::Failure,
                    "unavailable",
                    format!(
                        "could not reach the server to {action} the task before the lease ended"
                    ),
                    "the task goes back to ready when the lease ends",
                ))
            },
            |answer| answer.map(drop),
        )
    }

    /// Releases the task after the command could not start; the lease ends anyway if this fails.
    fn give_back(&self, note: &str) {
        if let Err(err) = self.finish("release", note) {
            // Nothing useful is left to do if stderr itself cannot be written.
            let _ = writeln!(
                io::stderr(),
                "stigmer: could not release task {}: {}; it goes back to ready when the lease ends",
                self.id,
                err.message()
            );
        }
    }
}
