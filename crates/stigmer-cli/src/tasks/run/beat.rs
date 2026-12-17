//! The heartbeat thread: keeps the claim's lease alive while the command runs.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use crate::exit::{CliError, Exit};
use crate::retry::retrying_with;

/// How long the runner waits for a heartbeat in flight before its final call: one request's
/// time limit and a margin.
const JOIN_WITHIN: Duration = Duration::from_secs(40);

/// How often the runner heartbeats: a fifth of the lease, so four can fail in a row before it
/// ends.
pub(super) fn interval(lease: Duration) -> Duration {
    lease / 5
}

/// Heartbeats with `beat` each time `tick` has waited an interval, until `tick` says stop
/// (`false`) or the claim is lost. One request at a time; a transient network failure is
/// retried (pausing with `tick`, so a stop is seen) until the lease would end, counted from
/// `since` (when the claim request was sent) and then from each heartbeat request that
/// succeeded. Returns why the claim was lost (a refusal such as `stale_claim` or
/// `wrong_state`, or the lease running out), or `None` when told to stop.
pub(super) fn keep_alive(
    since: Instant,
    lease: Duration,
    mut tick: impl FnMut(Duration) -> bool,
    mut beat: impl FnMut() -> Result<(), CliError>,
) -> Option<CliError> {
    let mut held_until = since.checked_add(lease);
    let mut stopped = false;
    while tick(interval(lease)) {
        let sent = Instant::now();
        let pause = |wait| {
            let go = tick(wait);
            stopped = !go;
            go
        };
        match retrying_with(held_until, pause, &mut beat) {
            Ok(Some(())) => held_until = sent.checked_add(lease),
            Ok(None) if stopped => return None,
            Ok(None) => return Some(lease_ran_out()),
            Err(err) => return Some(err),
        }
    }
    None
}

fn lease_ran_out() -> CliError {
    CliError::new(
        Exit::Failure,
        "network",
        "no heartbeat reached the server before the lease ended, so the claim may be gone",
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
    beat: impl FnMut() -> Result<(), CliError> + Send + 'static,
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
                || {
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
            || {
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
            || panic!("a heartbeat after stop"),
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
        let lost = keep_alive(since, lease, ticker(10, &mut asked), || Err(network()));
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
            || {
                beats += 1;
                Err(network())
            },
        );
        assert!(lost.is_none(), "a stop is not a lost claim");
        assert_eq!((beats, asked.len()), (1, 2), "the retry pause saw the stop");
    }
}
