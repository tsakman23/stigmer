//! The claim the runner holds: finishing it, telling a lost claim from one the command settled
//! itself, and reporting how the run ended.

use std::io::{self, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use stigmer_core::task::{BlockReason, Task, TaskState};

use crate::client::Client;
use crate::commands::print_out;
use crate::ctx::Ctx;
use crate::exit::{CliError, Exit};
use crate::retry::{retrying_when, retrying_with};
use crate::tasks::act::Verb;

use super::beat::retry_cannot_fix;

/// A call that ends the runner's claim.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    Complete,
    Fail,
    Release,
}

impl Action {
    fn route(self) -> &'static str {
        match self {
            Action::Complete => "complete",
            Action::Fail => "fail",
            Action::Release => "release",
        }
    }
}

/// How a run ended, as reported: `name` is the JSON `outcome`.
pub(super) struct Outcome {
    pub(super) name: &'static str,
    pub(super) exit: Option<i32>,
    pub(super) detail: String,
}

pub(super) fn outcome(name: &'static str, exit: Option<i32>, detail: impl Into<String>) -> Outcome {
    Outcome {
        name,
        exit,
        detail: detail.into(),
    }
}

/// How a finishing call went.
pub(super) enum Sent {
    Answered(Result<(), CliError>),
    /// A signal came while it waited to retry.
    Interrupted,
}

/// The claim the runner holds.
pub(super) struct Held {
    pub(super) client: Arc<Client>,
    pub(super) id: String,
    /// The task as the claim answered: its holder (this runner's principal), epoch and expiry
    /// count name the claim.
    pub(super) claimed: Task,
    pub(super) lease: Duration,
}

impl Held {
    pub(super) fn route(&self, action: &str) -> String {
        self.client
            .board_route(&format!("tasks/{}/{action}", self.id))
    }

    /// One finishing call with the epoch and `note` (none when empty). Only a refused
    /// connection (the request never left) is retried, until the lease would end, pausing with
    /// `pause` (false: stop): any other failure may have been applied, and a stale answer must
    /// never be retried into success.
    pub(super) fn send(
        &self,
        action: Action,
        note: &str,
        mut pause: impl FnMut(Duration) -> bool,
    ) -> Sent {
        let verb = Verb::Finish {
            name: action.route(),
            epoch: self.claimed.claim_epoch,
            note: (!note.is_empty()).then(|| note.to_owned()),
        };
        let body = match verb.request() {
            Ok((_, body)) => body,
            Err(err) => return Sent::Answered(Err(err)),
        };
        let url = self.route(action.route());
        let mut interrupted = false;
        let sent = retrying_with(
            Instant::now().checked_add(self.lease),
            |wait| {
                interrupted = !pause(wait);
                !interrupted
            },
            || match self.client.post_json::<_, Task>(&url, &body) {
                Err(e) if e.code == "unavailable" => Err(e),
                other => Ok(other),
            },
        );
        if interrupted {
            return Sent::Interrupted;
        }
        Sent::Answered(match sent {
            Ok(Some(answer)) => answer.map(drop),
            Ok(None) => Err(CliError::new(
                Exit::Failure,
                "unavailable",
                format!(
                    "could not reach the server to {} the task before the lease ended",
                    action.route()
                ),
                "the task goes back to ready when the lease ends",
            )),
            Err(err) => Err(err),
        })
    }

    /// One finishing call, never retried.
    pub(super) fn send_once(&self, action: Action, note: &str) -> Result<(), CliError> {
        match self.send(action, note, |_| false) {
            Sent::Answered(answer) => answer,
            Sent::Interrupted => Err(CliError::new(
                Exit::Failure,
                "unavailable",
                format!("could not reach the server to {} the task", action.route()),
                "the task goes back to ready when the lease ends",
            )),
        }
    }

    /// Whether the command settled the task itself (read from the server): see `settled`. A
    /// failed read is retried as a heartbeat is (anything but a refusal no retry can fix), for
    /// at most one lease; a task that still cannot be read counts as lost.
    pub(super) fn settled_by_command(&self) -> bool {
        let url = self.client.board_route(&format!("tasks/{}", self.id));
        let pause = |wait| {
            std::thread::sleep(wait);
            true
        };
        let read = retrying_when(
            Instant::now().checked_add(self.lease),
            pause,
            |err| !retry_cannot_fix(err),
            || self.client.get::<Task>(&url),
        );
        matches!(read, Ok(Some(task)) if settled(&task, &self.claimed))
    }

    /// Releases the task without retrying, saying so if that fails (the lease ends anyway).
    pub(super) fn give_back(&self, note: &str) -> bool {
        match self.send_once(Action::Release, note) {
            Ok(()) => true,
            Err(err) => {
                // Nothing useful is left to do if stderr itself cannot be written.
                let _ = writeln!(
                    io::stderr(),
                    "stigmer: could not release task {}: {}; it goes back to ready when the lease ends",
                    self.id,
                    err.message()
                );
                false
            }
        }
    }
}

/// A refusal saying the claim is no longer live.
pub(super) fn claim_ended(err: &CliError) -> bool {
    matches!(err.code, "stale_claim" | "wrong_state")
}

/// True when the claim ended because its holder settled the task (the command, with the
/// runner's epoch): `now` still names the claim the runner got (`claimed`: same holder, epoch
/// and expiry count) and is done, failed, ready (released), or blocked for `needs_input` or
/// `awaiting_approval`. An expired lease keeps the holder and epoch but counts one more expiry
/// (the third blocks the task for `expired_too_often`), so it is a lost claim, as are another
/// claim, a cancel or anything else.
///
/// Known limit: if the command blocks the task and someone unblocks it before the runner reads
/// it, the task is ready (or waiting, for dependencies) under the same holder and epoch. A
/// person's unblock also resets `expiries` to 0, so a claim that came with expiries above 0
/// then reads as lost, and so does an unblock to waiting: the runner stops the command and
/// records nothing. Wrong but safe: the task is ready (or waiting) for a new claim either way.
pub(crate) fn settled(now: &Task, claimed: &Task) -> bool {
    let same_claim = claimed.claimed_by.is_some()
        && now.claimed_by == claimed.claimed_by
        && now.claim_epoch == claimed.claim_epoch
        && now.expiries == claimed.expiries;
    let ended_by_holder = match now.state {
        TaskState::Done | TaskState::Failed | TaskState::Ready => true,
        TaskState::Blocked => matches!(
            now.block_reason,
            Some(BlockReason::NeedsInput | BlockReason::AwaitingApproval)
        ),
        _ => false,
    };
    same_claim && ended_by_holder
}

/// One line on stderr, or the JSON outcome on stdout with --json.
pub(super) fn report(ctx: &Ctx, task: Option<&str>, outcome: &Outcome) -> Result<(), CliError> {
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

/// A plain line on stderr.
pub(super) fn say(line: &str) {
    // Nothing useful is left to do if stderr itself cannot be written.
    let _ = writeln!(io::stderr(), "stigmer: {line}");
}
