//! `tasks run`: claim the next task, run a command on it, and record how the command ended.
//!
//! The signal handlers go in first, so no signal finds the runner unprotected. The main thread
//! then waits for the claim (made on a thread), and once the command runs for the first of: the
//! command exiting, the claim ending (told by the heartbeat thread), `--timeout`, or SIGINT,
//! SIGTERM or SIGHUP to the runner (told by the signal thread). The command runs in its own
//! process group, which is what gets stopped.

mod beat;
pub(crate) mod child;
pub(crate) mod held;
mod worker;

use std::io;
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use stigmer_core::task::Task;

use self::beat::Beats;
use self::child::Signal;
use self::held::{outcome, report, say, Held};
use self::worker::Worker;
use super::act::Verb;
use super::read::claim_next;
use super::{Filter, RunArgs};
use crate::client::Client;
use crate::ctx::Ctx;
use crate::exit::{CliError, Exit};

/// The lease when --lease is not given: the server's default (`DEFAULT_LEASE_MS`).
pub(crate) const DEFAULT_LEASE_SECS: u64 = 300;
/// How long the command's group has after TERM (on --timeout or a lost claim) before KILL.
pub(crate) const TERM_GRACE: Duration = Duration::from_secs(5);
/// How long the command's group has after a signal the runner passed on before KILL.
pub(crate) const STOP_GRACE: Duration = Duration::from_secs(10);
pub(crate) const STOPPED_NOTE: &str = "the runner was stopped";

/// A claim's answer: the task, with when its request was sent, or none.
type ClaimAnswer = Result<Option<(Task, Instant)>, CliError>;

/// What the main thread waits for.
pub(crate) enum Event {
    Claimed(ClaimAnswer),
    Exited(io::Result<ExitStatus>),
    /// A heartbeat was refused, or none got through before the lease ended.
    Lost(CliError),
    Signal(Signal),
}

/// What the claim thread needs.
struct ClaimJob {
    who: Option<String>,
    filter: Filter,
    lease: u64,
    wait: Duration,
}

pub(crate) fn run(ctx: &Ctx, args: RunArgs) -> Result<Exit, CliError> {
    let (program, program_args) = args
        .command
        .split_first()
        .ok_or_else(|| CliError::usage("COMMAND is missing", "put it after --"))?;
    let lease = args.lease.unwrap_or(DEFAULT_LEASE_SECS);
    let (client, _) = ctx.writer("run a task")?;
    let client = Arc::new(client);
    let (events, received) = mpsc::channel();
    let signals = Arc::new(AtomicUsize::new(0));
    let (on_signal, count) = (events.clone(), Arc::clone(&signals));
    child::catch_signals(move |signal| {
        count.fetch_add(1, Ordering::SeqCst);
        let _ = on_signal.send(Event::Signal(signal));
    })
    .map_err(|e| {
        CliError::new(
            Exit::Failure,
            "internal",
            format!("cannot catch signals: {e}"),
            "report this as a bug",
        )
    })?;
    let job = ClaimJob {
        who: ctx.who.clone(),
        filter: args.filter,
        lease,
        wait: args.wait,
    };
    let Some((claimed, stopping)) = claim_watching(job, &client, &signals, &events, &received)
    else {
        say("stopped; a task the claim in flight got goes back to ready when its lease ends");
        return Ok(Exit::Failure);
    };
    let Some((task, since)) = claimed? else {
        if stopping {
            return Ok(Exit::Failure);
        }
        report(ctx, None, &outcome("none", None, ""))?;
        return Ok(Exit::Ok);
    };
    let held = Held {
        client,
        id: task.id.to_string(),
        claimed: task,
        lease: Duration::from_secs(lease),
    };
    if stopping {
        if held.give_back(STOPPED_NOTE) {
            report(
                ctx,
                Some(&held.id),
                &outcome("released", None, STOPPED_NOTE),
            )?;
        }
        return Ok(Exit::Failure);
    }
    let env = child::child_env(&held.claimed, &ctx.board);
    let command = match child::spawn(program, program_args, &env) {
        Ok(command) => command,
        Err(e) => {
            held.give_back("the runner could not start the command");
            return Err(CliError::usage(
                format!("cannot start {program}: {e}"),
                "check COMMAND after --; it runs as given, without a shell",
            ));
        }
    };
    let on_exit = events.clone();
    let running = child::watch(command, move |status| {
        let _ = on_exit.send(Event::Exited(status));
    });
    let beats = keep_alive(&held, since, events.clone());
    let deadline = args
        .timeout
        .and_then(|limit| Instant::now().checked_add(limit));
    let worker = Worker {
        ctx,
        held,
        running,
        received,
    };
    let (ending, settled) = worker.wait(deadline);
    // `events` lives until here, so the channel never disconnects while the worker waits.
    drop(events);
    worker.end(ending, settled, beats, args.timeout)
}

/// Claims on a thread while watching for signals. A first signal lets the claim request in
/// flight answer (a task it got can then be released) and starts no other; a second leaves at
/// once (`None`). Returns the claim's answer and whether a signal came.
fn claim_watching(
    job: ClaimJob,
    client: &Arc<Client>,
    signals: &Arc<AtomicUsize>,
    events: &Sender<Event>,
    received: &Receiver<Event>,
) -> Option<(ClaimAnswer, bool)> {
    let (client, count, answer) = (Arc::clone(client), Arc::clone(signals), events.clone());
    std::thread::spawn(move || {
        let stop = || count.load(Ordering::SeqCst) > 0;
        let lease = Some(job.lease);
        let claimed = claim_next(
            job.who.as_deref(),
            &client,
            job.filter,
            lease,
            job.wait,
            &stop,
        );
        let _ = answer.send(Event::Claimed(claimed));
    });
    let mut stopping = false;
    loop {
        match received.recv() {
            Ok(Event::Claimed(claimed)) => {
                // The counter, not the events seen so far: a signal may be counted (and the
                // claim skipped) before its event arrives here.
                return Some((claimed, signals.load(Ordering::SeqCst) > 0));
            }
            Ok(Event::Signal(_)) if !stopping => {
                stopping = true;
                say(
                    "stopping: waiting for the claim request in flight to answer, so a task it \
                     got can be released (a second signal leaves at once)",
                );
            }
            Ok(Event::Signal(_)) | Err(_) => return None,
            Ok(_) => {}
        }
    }
}

/// Starts the heartbeat thread; it tells `events` if the claim is lost.
fn keep_alive(held: &Held, since: Instant, events: Sender<Event>) -> Beats {
    let client = Arc::clone(&held.client);
    let url = held.route("heartbeat");
    let request = Verb::Heartbeat {
        epoch: held.claimed.claim_epoch,
        lease: Some(held.lease.as_secs()),
    }
    .request();
    let beat = move |within| {
        let (_, body) = request.clone()?;
        client
            .post_json_within::<_, Task>(&url, &body, within)
            .map(drop)
    };
    beat::start(since, held.lease, beat, move |lost| {
        let _ = events.send(Event::Lost(lost));
    })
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
