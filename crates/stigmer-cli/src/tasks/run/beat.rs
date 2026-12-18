//! The heartbeat thread: keeps the claim's lease alive while the command runs.

use std::io::{self, Write};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use crate::exit::{CliError, Exit};
use crate::retry::{next_delay, FIRST_RETRY};

/// How long the runner waits for a heartbeat in flight before its final call: one request's
/// time limit and a margin.
const JOIN_WITHIN: Duration = Duration::from_secs(40);

/// How often the runner heartbeats: a fifth of the lease, so four can fail in a row before it
/// ends.
pub(super) fn interval(lease: Duration) -> Duration {
    lease / 5
}

/// Refusals that no retry can fix: a heartbeat refused so loses the claim at once
/// (`stale_claim` and `wrong_state` are then checked: the command may have settled the task
/// itself).
const LOST_AT_ONCE: [&str; 7] = [
    "stale_claim",
    "wrong_state",
    "forbidden",
    "unauthorized",
    "not_found",
    "board_archived",
    "invalid_input",
];

/// Whether no retry can fix `err` (see `LOST_AT_ONCE`); anything else may pass.
/// Keep in step with the CLI's general rule, `CliError::retry` (exit.rs).
pub(super) fn retry_cannot_fix(err: &CliError) -> bool {
    LOST_AT_ONCE.contains(&err.code)
}

/// Heartbeats with `beat` each time `tick` has waited an interval, until `tick` says stop
/// (`false`) or the claim is lost. One request at a time. A refusal in `LOST_AT_ONCE` loses
/// the claim; any other failure (the network, a 5xx, a bad answer, `rate_limited`) is tried
/// again (pausing with `tick`, so a stop is seen; at least the `Retry-After`) until the lease
/// would end, counted on the monotonic clock from `since` (when the claim request was sent)
/// and then from each heartbeat request that succeeded. `beat` gets the time left until then,
/// to bound its request, so a request that hangs cannot outlive the lease. Returns why the
/// claim was lost, or `None` when told to stop.
pub(super) fn keep_alive(
    since: Instant,
    lease: Duration,
    mut tick: impl FnMut(Duration) -> bool,
    mut beat: impl FnMut(Duration) -> Result<(), CliError>,
) -> Option<CliError> {
    let mut held_until = since.checked_add(lease);
    let (mut wait, mut retry) = (interval(lease), FIRST_RETRY);
    let mut last_failure: Option<CliError> = None;
    loop {
        let left = held_until.map_or(wait, |end| end.saturating_duration_since(Instant::now()));
        if !tick(wait.min(left)) {
            return None;
        }
        if held_until.is_some_and(|end| Instant::now() >= end) {
            return Some(lease_ran_out(last_failure.as_ref()));
        }
        let sent = Instant::now();
        let left = held_until.map_or(lease, |end| end.saturating_duration_since(sent));
        match beat(left) {
            Ok(()) => {
                held_until = sent.checked_add(lease);
                (wait, retry, last_failure) = (interval(lease), FIRST_RETRY, None);
            }
            Err(err) if retry_cannot_fix(&err) => return Some(err),
            Err(err) => {
                wait = retry.max(err.retry_after.unwrap_or_default());
                retry = next_delay(retry);
                // What the next pause will really be: never past the lease's end.
                let left =
                    held_until.map_or(wait, |end| end.saturating_duration_since(Instant::now()));
                wait = wait.min(left);
                // Nothing useful is left to do if stderr itself cannot be written.
                let _ = writeln!(
                    io::stderr(),
                    "stigmer: heartbeat failed: {}; retrying in {}s",
                    err.message(),
                    wait.as_secs_f64().ceil()
                );
                last_failure = Some(err);
            }
        }
    }
}

fn lease_ran_out(last: Option<&CliError>) -> CliError {
    let why = last.map_or(String::new(), |err| format!(" (last: {})", err.message()));
    CliError::new(
        Exit::Failure,
        "network",
        format!(
            "no heartbeat reached the server before the lease ended, so the claim may be gone{why}"
        ),
        "check the network and the server, then: stigmer tasks list --state claimed",
    )
}

/// The heartbeat thread.
pub(super) struct Beats {
    stop: Sender<()>,
    ended: Receiver<()>,
}

impl Beats {
    /// Stops the thread and waits (bounded) for a heartbeat in flight, so none can follow the
    /// runner's final call.
    pub(super) fn stop(self) {
        drop(self.stop);
        let _ = self.ended.recv_timeout(JOIN_WITHIN);
    }
}

/// Runs `keep_alive` on a thread with `beat`; `on_lost` gets the reason if the claim is
/// lost.
pub(super) fn start(
    since: Instant,
    lease: Duration,
    beat: impl FnMut(Duration) -> Result<(), CliError> + Send + 'static,
    on_lost: impl FnOnce(CliError) + Send + 'static,
) -> Beats {
    let (stop, stopped) = mpsc::channel::<()>();
    let (ended_tx, ended) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        // Dropped when the thread ends, which is what `Beats::stop` waits for.
        let _ended = ended_tx;
        let tick = |wait| matches!(stopped.recv_timeout(wait), Err(RecvTimeoutError::Timeout));
        if let Some(lost) = keep_alive(since, lease, tick, beat) {
            on_lost(lost);
        }
    });
    Beats { stop, ended }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ticker that lets `ticks` intervals pass, then says stop, recording each wait.
    fn ticker(ticks: usize, asked: &mut Vec<Duration>) -> impl FnMut(Duration) -> bool + '_ {
        move |wait| {
            asked.push(wait);
            asked.len() <= ticks
        }
    }

    #[test]
    fn heartbeats_come_every_fifth_of_the_lease_until_told_to_stop() {
        for (lease, every) in [(300, 60), (30, 6), (3600, 720)] {
            let mut asked = Vec::new();
            let mut beats = 0;
            let lost = keep_alive(
                Instant::now(),
                Duration::from_secs(lease),
                ticker(3, &mut asked),
                |_| {
                    beats += 1;
                    Ok(())
                },
            );
            assert!(lost.is_none());
            assert_eq!(beats, 3, "one heartbeat per interval");
            assert_eq!(asked, vec![Duration::from_secs(every); 4], "lease {lease}");
        }
    }

    #[test]
    fn a_refused_heartbeat_ends_the_loop_with_its_error() {
        let mut asked = Vec::new();
        let mut beats = 0;
        let lost = keep_alive(
            Instant::now(),
            Duration::from_secs(30),
            ticker(10, &mut asked),
            |_| {
                beats += 1;
                match beats {
                    1 => Ok(()),
                    _ => Err(CliError::new(Exit::Failure, "stale_claim", "ended", "stop")),
                }
            },
        );
        assert_eq!(lost.map(|e| e.code), Some("stale_claim"));
        assert_eq!(
            (beats, asked.len()),
            (2, 2),
            "no heartbeat after the refusal"
        );
    }

    #[test]
    fn a_stopped_loop_never_heartbeats() {
        let mut asked = Vec::new();
        let lost = keep_alive(
            Instant::now(),
            Duration::from_secs(30),
            ticker(0, &mut asked),
            |_| panic!("a heartbeat after stop"),
        );
        assert!(lost.is_none());
    }

    fn network() -> CliError {
        CliError::new(Exit::Failure, "network", "down", "retry")
    }

    #[test]
    fn the_lease_is_counted_from_the_claim_request() {
        // The claim request went out a whole lease ago: a failing heartbeat is not retried.
        let lease = Duration::from_secs(30);
        let since = Instant::now().checked_sub(lease).unwrap();
        let mut asked = Vec::new();
        let lost = keep_alive(since, lease, ticker(10, &mut asked), |_| Err(network()));
        assert_eq!(lost.map(|e| e.code), Some("network"));
        assert_eq!(asked.len(), 1, "no pause to retry: the lease had ended");
    }

    #[test]
    fn a_stop_during_retries_ends_the_loop_without_losing_the_claim() {
        let mut asked = Vec::new();
        let mut beats = 0;
        let lost = keep_alive(
            Instant::now(),
            Duration::from_secs(300),
            ticker(1, &mut asked),
            |_| {
                beats += 1;
                Err(network())
            },
        );
        assert!(lost.is_none(), "a stop is not a lost claim");
        assert_eq!((beats, asked.len()), (1, 2), "the retry pause saw the stop");
    }

    fn refused(code: &'static str) -> CliError {
        CliError::new(Exit::Failure, code, "no", "stop")
    }

    #[test]
    fn a_server_error_or_rate_limit_is_retried_and_a_success_keeps_the_claim() {
        let mut asked = Vec::new();
        let mut beats = 0;
        let lost = keep_alive(
            Instant::now(),
            Duration::from_secs(300),
            ticker(4, &mut asked),
            |_| {
                beats += 1;
                match beats {
                    1 => Err(refused("internal")),
                    2 => {
                        let mut limited = refused("rate_limited");
                        limited.retry_after = Some(Duration::from_secs(20));
                        Err(limited)
                    }
                    _ => Ok(()),
                }
            },
        );
        assert!(lost.is_none(), "{lost:?}");
        let secs: Vec<u64> = asked.iter().map(Duration::as_secs).collect();
        assert_eq!(secs, [60, 1, 20, 60, 60], "the Retry-After is honoured");
    }

    #[test]
    fn a_refusal_no_retry_can_fix_is_lost_at_once() {
        for code in LOST_AT_ONCE {
            let mut asked = Vec::new();
            let lost = keep_alive(
                Instant::now(),
                Duration::from_secs(30),
                ticker(10, &mut asked),
                |_| Err(refused(code)),
            );
            assert_eq!(lost.map(|e| e.code), Some(code));
            assert_eq!(asked.len(), 1, "{code}: retried");
        }
    }

    #[test]
    fn failures_until_the_lease_ends_lose_the_claim_naming_the_last() {
        // A short lease on the real clock: the ticker sleeps what it is asked, so the 1 s retry
        // pause is cut short at the lease's end, and then the claim is lost.
        let lease = Duration::from_millis(500);
        let (mut asked, mut beats) = (Vec::new(), 0);
        let tick = |wait| {
            asked.push(wait);
            std::thread::sleep(wait);
            true
        };
        let lost = keep_alive(Instant::now(), lease, tick, |_| {
            beats += 1;
            Err(refused("internal"))
        });
        let lost = lost.expect("the lease ran out");
        assert_eq!(lost.code, "network");
        assert!(lost.message().contains("(last: no)"), "{}", lost.message());
        assert_eq!(beats, 1);
        assert_eq!(asked.len(), 2, "{asked:?}");
        assert!(
            asked[1] < Duration::from_secs(1),
            "not cut short: {asked:?}"
        );
    }

    #[test]
    fn each_heartbeat_is_bounded_by_the_time_left_on_the_lease() {
        // The claim request went out a lease ago less 2 s: the heartbeat may take at most 2 s,
        // so one that hangs is cut off when the lease ends, not after the client's 30 s limit.
        let lease = Duration::from_secs(30);
        let since = Instant::now()
            .checked_sub(lease - Duration::from_secs(2))
            .unwrap();
        let (mut asked, mut bounds) = (Vec::new(), Vec::new());
        let lost = keep_alive(since, lease, ticker(2, &mut asked), |within| {
            bounds.push(within);
            Ok(())
        });
        assert!(lost.is_none());
        assert!(bounds[0] <= Duration::from_secs(2), "{bounds:?}");
        assert!(
            bounds[1] > Duration::from_secs(29),
            "a good heartbeat renews: {bounds:?}"
        );
    }
}
