//! The heartbeat thread: keeps the claim's lease alive while the command runs.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use crate::exit::{CliError, Exit};
use crate::retry::retrying;

/// How often the runner heartbeats: a fifth of the lease, so four can fail in a row before it
/// ends.
pub(super) fn interval(lease: Duration) -> Duration {
    lease / 5
}

/// Heartbeats with `beat` each time `tick` has waited an interval, until `tick` says stop
/// (`false`) or the claim is lost. One request at a time; a transient network failure is
/// retried until the lease from the last good heartbeat would end. Returns why the claim was
/// lost (a refusal such as `stale_claim` or `wrong_state`, or the lease running out), or
/// `None` when told to stop.
pub(super) fn keep_alive(
    lease: Duration,
    mut tick: impl FnMut(Duration) -> bool,
    mut beat: impl FnMut() -> Result<(), CliError>,
) -> Option<CliError> {
    let mut held_until = Instant::now().checked_add(lease);
    while tick(interval(lease)) {
        match retrying(held_until, &mut beat) {
            Ok(Some(())) => held_until = Instant::now().checked_add(lease),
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

/// Runs `keep_alive` on a thread with `beat`; `on_lost` gets the reason if the claim is
/// lost. Dropping the returned sender stops the thread at its next wait.
pub(super) fn start(
    lease: Duration,
    beat: impl FnMut() -> Result<(), CliError> + Send + 'static,
    on_lost: impl FnOnce(CliError) + Send + 'static,
) -> Sender<()> {
    let (stop, stopped) = mpsc::channel::<()>();
    std::thread::spawn(move || {
        let tick = |wait| matches!(stopped.recv_timeout(wait), Err(RecvTimeoutError::Timeout));
        if let Some(lost) = keep_alive(lease, tick, beat) {
            on_lost(lost);
        }
    });
    stop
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
            let lost = keep_alive(Duration::from_secs(lease), ticker(3, &mut asked), || {
                beats += 1;
                Ok(())
            });
            assert!(lost.is_none());
            assert_eq!(beats, 3, "one heartbeat per interval");
            assert_eq!(asked, vec![Duration::from_secs(every); 4], "lease {lease}");
        }
    }

    #[test]
    fn a_refused_heartbeat_ends_the_loop_with_its_error() {
        let mut asked = Vec::new();
        let mut beats = 0;
        let lost = keep_alive(Duration::from_secs(30), ticker(10, &mut asked), || {
            beats += 1;
            match beats {
                1 => Ok(()),
                _ => Err(CliError::new(Exit::Failure, "stale_claim", "ended", "stop")),
            }
        });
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
        let lost = keep_alive(Duration::from_secs(30), ticker(0, &mut asked), || {
            panic!("a heartbeat after stop")
        });
        assert!(lost.is_none());
    }
}
