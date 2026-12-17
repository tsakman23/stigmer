//! The runner while the command runs: waiting for what ends the run, stopping the command's
//! group, and recording the result.

use std::io;
use std::process::ExitStatus;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use super::beat::Beats;
use super::child::{Running, Signal};
use super::held::{claim_ended, outcome, report, say, Action, Held, Outcome, Sent};
use super::{describe, Event, STOPPED_NOTE, STOP_GRACE, TERM_GRACE};
use crate::ctx::Ctx;
use crate::exit::{CliError, Exit};

/// What ended the wait for the command.
pub(crate) enum Ending {
    Exited(io::Result<ExitStatus>),
    Lost(CliError),
    Signalled(Signal),
    TimedOut,
}

/// The command after a stop: how it ended (if it did), and whether a further signal cut the
/// grace short.
struct Stopped {
    status: Option<io::Result<ExitStatus>>,
    forced: bool,
}

fn exit_code(status: &Option<io::Result<ExitStatus>>) -> Option<i32> {
    status.as_ref().and_then(|status| describe(status).0)
}

/// The runner once the command runs.
pub(crate) struct Worker<'a> {
    pub(crate) ctx: &'a Ctx,
    pub(crate) held: Held,
    pub(crate) running: Running,
    pub(crate) received: Receiver<Event>,
}

impl Worker<'_> {
    /// Waits for what ends the run. A refused heartbeat is checked first: if the command
    /// settled the task itself the run goes on (and `settled` comes back true).
    pub(crate) fn wait(&self, deadline: Option<Instant>) -> (Ending, bool) {
        let mut settled = false;
        loop {
            let event = match deadline {
                Some(deadline) => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    match self.received.recv_timeout(left) {
                        Ok(event) => event,
                        Err(_) => return (Ending::TimedOut, settled),
                    }
                }
                None => match self.received.recv() {
                    Ok(event) => event,
                    Err(_) => return (Ending::TimedOut, settled),
                },
            };
            match event {
                Event::Exited(status) => return (Ending::Exited(status), settled),
                Event::Signal(signal) => return (Ending::Signalled(signal), settled),
                Event::Lost(_) if settled => {}
                Event::Lost(err) if claim_ended(&err) && self.held.settled_by_command() => {
                    settled = true;
                }
                Event::Lost(err) => return (Ending::Lost(err), settled),
                Event::Claimed(_) => {}
            }
        }
    }

    pub(crate) fn end(
        &self,
        ending: Ending,
        settled: bool,
        beats: Beats,
        timeout: Option<Duration>,
    ) -> Result<Exit, CliError> {
        match ending {
            Ending::Exited(status) => {
                beats.stop();
                self.record(&status, settled, Exit::Ok)
            }
            Ending::Lost(err) => {
                self.stop(Signal::Term, TERM_GRACE);
                let detail = "the claim ended; the command was stopped and nothing recorded";
                report(
                    self.ctx,
                    Some(&self.held.id),
                    &outcome("lost", None, detail),
                )?;
                Err(err)
            }
            Ending::TimedOut => {
                let stopped = self.stop(Signal::Term, TERM_GRACE);
                beats.stop();
                let exit = exit_code(&stopped.status);
                if stopped.forced {
                    return self.abandon();
                }
                if settled {
                    return self.report_settled(exit, Exit::Ok);
                }
                let secs = timeout.map_or(0, |limit| limit.as_secs());
                let note = format!("timed out after {secs}s");
                let failed = outcome("failed", exit, note.clone());
                self.finish(Action::Fail, &note, failed, Exit::Ok)
            }
            Ending::Signalled(signal) => {
                say(&format!(
                    "passing SIG{} on to the command's process group; a second signal kills it \
                     at once",
                    signal.name()
                ));
                let stopped = self.stop(signal, STOP_GRACE);
                beats.stop();
                if stopped.forced {
                    return self.abandon();
                }
                match &stopped.status {
                    // It exited on its own within the grace: record that, as for any exit.
                    Some(status @ Ok(s)) if s.code().is_some() => {
                        self.record(status, settled, Exit::Failure)
                    }
                    _ if settled => self.report_settled(None, Exit::Failure),
                    _ => {
                        let released = outcome("released", None, STOPPED_NOTE);
                        self.finish(Action::Release, STOPPED_NOTE, released, Exit::Failure)
                    }
                }
            }
        }
    }

    /// Records how the command exited: complete on 0, fail with a note otherwise; nothing when
    /// the command settled the task itself.
    fn record(
        &self,
        status: &io::Result<ExitStatus>,
        settled: bool,
        ok: Exit,
    ) -> Result<Exit, CliError> {
        let (exit, how) = describe(status);
        if settled {
            return self.report_settled(exit, ok);
        }
        if exit == Some(0) {
            self.finish(Action::Complete, "", outcome("completed", exit, how), ok)
        } else {
            let failed = outcome("failed", exit, how.clone());
            self.finish(Action::Fail, &how, failed, ok)
        }
    }

    /// Sends `action` and reports `done`, then exits `ok`. An answer that the claim ended is
    /// checked: settled by the command, or lost. A signal while it waits to retry abandons.
    fn finish(
        &self,
        action: Action,
        note: &str,
        done: Outcome,
        ok: Exit,
    ) -> Result<Exit, CliError> {
        let pause = |wait| !matches!(self.received.recv_timeout(wait), Ok(Event::Signal(_)));
        match self.held.send(action, note, pause) {
            Sent::Interrupted => self.abandon(),
            Sent::Answered(Ok(())) => {
                report(self.ctx, Some(&self.held.id), &done)?;
                Ok(ok)
            }
            Sent::Answered(Err(err)) if claim_ended(&err) && self.held.settled_by_command() => {
                self.report_settled(done.exit, ok)
            }
            Sent::Answered(Err(err)) => {
                if claim_ended(&err) {
                    let detail = "the claim had ended, so nothing was recorded";
                    report(
                        self.ctx,
                        Some(&self.held.id),
                        &outcome("lost", done.exit, detail),
                    )?;
                }
                Err(err)
            }
        }
    }

    fn report_settled(&self, exit: Option<i32>, ok: Exit) -> Result<Exit, CliError> {
        let detail = "the command settled the task itself; the runner recorded nothing";
        report(
            self.ctx,
            Some(&self.held.id),
            &outcome("settled", exit, detail),
        )?;
        Ok(ok)
    }

    /// Sends `signal` to the command's group and waits up to `grace` for the command (a further
    /// signal cuts that short); then KILLs the group, which also ends any process the command
    /// left behind that ignored the signal.
    fn stop(&self, signal: Signal, grace: Duration) -> Stopped {
        self.running.signal(signal);
        let until = Instant::now().checked_add(grace);
        let (mut status, mut forced) = (None, false);
        loop {
            let left = until.map_or(Duration::ZERO, |u| {
                u.saturating_duration_since(Instant::now())
            });
            match self.received.recv_timeout(left) {
                Ok(Event::Exited(exited)) => {
                    status = Some(exited);
                    break;
                }
                Ok(Event::Signal(_)) => {
                    forced = true;
                    break;
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        if status.is_some() {
            self.running.sweep();
        } else {
            self.running.signal(Signal::Kill);
            status = self.exit_within(TERM_GRACE);
        }
        if status.is_none() {
            say("the command did not stop; stop its process group with kill -KILL");
        }
        Stopped { status, forced }
    }

    /// The command's exit status if it ends within `within`; other events are dropped.
    fn exit_within(&self, within: Duration) -> Option<io::Result<ExitStatus>> {
        let until = Instant::now().checked_add(within)?;
        loop {
            match self
                .received
                .recv_timeout(until.saturating_duration_since(Instant::now()))
            {
                Ok(Event::Exited(status)) => return Some(status),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
    }

    /// A second signal: whatever is left of the group is KILLed, the task released with one
    /// try, and the runner exits 1.
    fn abandon(&self) -> Result<Exit, CliError> {
        say("a second signal: the command's process group is killed and the task released");
        self.running.sweep();
        if self.held.give_back(STOPPED_NOTE) {
            report(
                self.ctx,
                Some(&self.held.id),
                &outcome("released", None, STOPPED_NOTE),
            )?;
        }
        Ok(Exit::Failure)
    }
}
