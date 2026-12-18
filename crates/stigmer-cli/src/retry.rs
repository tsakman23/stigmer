//! Retrying transient network failures, for `tail`.

use std::io::Write;
use std::time::{Duration, Instant};

use crate::exit::CliError;

/// The first pause before `tail` retries a failed request.
pub(crate) const FIRST_RETRY: Duration = Duration::from_secs(1);
/// The longest pause between retries.
const MAX_RETRY: Duration = Duration::from_secs(30);

/// The pause after `delay`: doubled, at most `MAX_RETRY`.
pub(crate) fn next_delay(delay: Duration) -> Duration {
    delay.saturating_mul(2).min(MAX_RETRY)
}

/// Runs `op` until it succeeds, retrying transient network failures with exponential backoff
/// and one stderr line per retry. Gives up only at `deadline` (then `None`); without one it
/// retries until the process is killed. Any other failure is returned at once.
pub(crate) fn retrying<T>(
    deadline: Option<Instant>,
    op: impl FnMut() -> Result<T, CliError>,
) -> Result<Option<T>, CliError> {
    retrying_with(
        deadline,
        |pause| {
            std::thread::sleep(pause);
            true
        },
        op,
    )
}

/// `retrying`, pausing between attempts with `pause`, which may end the retries early by
/// returning false (then `None`, as at the deadline).
pub(crate) fn retrying_with<T>(
    deadline: Option<Instant>,
    pause: impl FnMut(Duration) -> bool,
    op: impl FnMut() -> Result<T, CliError>,
) -> Result<Option<T>, CliError> {
    retrying_when(deadline, pause, CliError::is_transient, op)
}

/// `retrying_with`, retrying the failures `may_pass` accepts instead of the network ones.
pub(crate) fn retrying_when<T>(
    deadline: Option<Instant>,
    mut pause: impl FnMut(Duration) -> bool,
    may_pass: impl Fn(&CliError) -> bool,
    mut op: impl FnMut() -> Result<T, CliError>,
) -> Result<Option<T>, CliError> {
    let mut delay = FIRST_RETRY;
    loop {
        match op() {
            Ok(value) => return Ok(Some(value)),
            Err(err) if may_pass(&err) => {
                let pause_for = delay.max(err.retry_after.unwrap_or_default());
                let wait = match deadline {
                    Some(deadline) => {
                        pause_for.min(deadline.saturating_duration_since(Instant::now()))
                    }
                    None => pause_for,
                };
                if wait.is_zero() {
                    return Ok(None);
                }
                // Nothing useful is left to do if stderr itself cannot be written.
                let _ = writeln!(
                    std::io::stderr(),
                    "stigmer: {}; retrying in {}s",
                    err.message(),
                    wait.as_secs_f64().ceil()
                );
                if !pause(wait) {
                    return Ok(None);
                }
                delay = next_delay(delay);
            }
            Err(err) => return Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exit::Exit;

    #[test]
    fn retry_delays_double_from_one_second_to_thirty() {
        let mut delay = FIRST_RETRY;
        let mut seen = vec![delay.as_secs()];
        for _ in 0..7 {
            delay = next_delay(delay);
            seen.push(delay.as_secs());
        }
        assert_eq!(seen, vec![1, 2, 4, 8, 16, 30, 30, 30]);
    }

    #[test]
    fn retrying_returns_other_errors_at_once_and_gives_up_at_the_deadline() {
        let mut calls = 0;
        let usage = retrying(None, || -> Result<(), CliError> {
            calls += 1;
            Err(CliError::usage("bad", "fix"))
        });
        assert_eq!(usage.unwrap_err().code, "usage");
        assert_eq!(calls, 1);
        let passed = Instant::now();
        let gave_up = retrying(Some(passed), || -> Result<(), CliError> {
            Err(CliError::new(Exit::Failure, "network", "down", "retry"))
        });
        assert_eq!(gave_up, Ok(None));
    }

    #[test]
    fn a_pause_that_says_stop_ends_the_retries() {
        let mut calls = 0;
        let stopped = retrying_with(
            None,
            |_| false,
            || -> Result<(), CliError> {
                calls += 1;
                Err(CliError::new(Exit::Failure, "network", "down", "retry"))
            },
        );
        assert_eq!((stopped, calls), (Ok(None), 1));
    }
}
