//! Retrying failures that may pass (`CliError::retry`), for `tail`, `wait` and `tasks create`.

use std::io::Write;
use std::time::{Duration, Instant};

use crate::exit::{CliError, Retry};

/// The first pause before `tail` retries a failed request.
pub(crate) const FIRST_RETRY: Duration = Duration::from_secs(1);
/// The longest pause between retries.
const MAX_RETRY: Duration = Duration::from_secs(30);
/// How many times one call retries a server error (`Retry::Limited`) before reporting it.
const SERVER_ERROR_RETRIES: u32 = 3;
/// The longest `Retry-After` honoured, so a server or proxy asking for a day is still retried soon.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(300);

/// The pause before a retry: the backoff `delay`, or the server's `Retry-After` (at most
/// `MAX_RETRY_AFTER`) when that is longer.
fn pause_for(delay: Duration, retry_after: Option<Duration>) -> Duration {
    delay.max(retry_after.unwrap_or_default().min(MAX_RETRY_AFTER))
}

/// The pause after `delay`: doubled, at most `MAX_RETRY`.
pub(crate) fn next_delay(delay: Duration) -> Duration {
    delay.saturating_mul(2).min(MAX_RETRY)
}

/// Runs `op` until it succeeds, retrying failures that may pass with exponential backoff (at
/// least the server's `Retry-After`) and one stderr line per retry. Gives up only at
/// `deadline` (then `None`); without one it retries until the process is killed. A server
/// error is retried at most `SERVER_ERROR_RETRIES` times; any other failure is returned at once.
pub(crate) fn retrying<T>(
    deadline: Option<Instant>,
    op: impl FnMut() -> Result<T, CliError>,
) -> Result<Option<T>, CliError> {
    retrying_with(deadline, sleep, op)
}

/// A pause that sleeps and never ends the retries.
pub(crate) fn sleep(pause: Duration) -> bool {
    std::thread::sleep(pause);
    true
}

/// `CliError::retry` as a `retrying_when` filter: a server error passes at most
/// `SERVER_ERROR_RETRIES` times per filter.
pub(crate) fn may_pass() -> impl FnMut(&CliError) -> bool {
    let mut server_errors = 0;
    move |err| match err.retry() {
        Retry::Never => false,
        Retry::Limited => {
            server_errors += 1;
            server_errors <= SERVER_ERROR_RETRIES
        }
        Retry::Always => true,
    }
}

/// `retrying`, pausing between attempts with `pause`, which may end the retries early by
/// returning false (then `None`, as at the deadline).
pub(crate) fn retrying_with<T>(
    deadline: Option<Instant>,
    pause: impl FnMut(Duration) -> bool,
    op: impl FnMut() -> Result<T, CliError>,
) -> Result<Option<T>, CliError> {
    retrying_when(deadline, pause, may_pass(), op)
}

/// `retrying_with`, retrying the failures `may_pass` accepts instead of the network ones.
pub(crate) fn retrying_when<T>(
    deadline: Option<Instant>,
    mut pause: impl FnMut(Duration) -> bool,
    mut may_pass: impl FnMut(&CliError) -> bool,
    mut op: impl FnMut() -> Result<T, CliError>,
) -> Result<Option<T>, CliError> {
    let mut delay = FIRST_RETRY;
    loop {
        match op() {
            Ok(value) => return Ok(Some(value)),
            Err(err) if may_pass(&err) => {
                let next = pause_for(delay, err.retry_after);
                let wait = match deadline {
                    Some(deadline) => next.min(deadline.saturating_duration_since(Instant::now())),
                    None => next,
                };
                if wait.is_zero() {
                    return Ok(None);
                }
                // An answer's body is untrusted (a proxy's page, a server's text): only its status.
                let what = match err.status {
                    Some(status) => format!("the server answered HTTP {status}"),
                    None => err.message().to_owned(),
                };
                // Nothing useful is left to do if stderr itself cannot be written.
                let _ = writeln!(
                    std::io::stderr(),
                    "stigmer: {what}; retrying in {}s",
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
    fn retry_after_is_honoured_up_to_five_minutes() {
        let secs = Duration::from_secs;
        assert_eq!(pause_for(secs(1), None), secs(1));
        assert_eq!(pause_for(secs(1), Some(secs(3))), secs(3));
        assert_eq!(pause_for(secs(4), Some(secs(2))), secs(4));
        assert_eq!(pause_for(secs(1), Some(secs(86_400))), secs(300));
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
    fn a_server_error_is_retried_a_few_times_and_a_restart_until_it_passes() {
        let answered = |status| {
            let mut err = CliError::new(Exit::Failure, "internal", "m", "n");
            err.status = Some(status);
            err
        };
        let mut calls = 0;
        let failed = retrying_with(
            None,
            |_| true,
            || -> Result<(), CliError> {
                calls += 1;
                Err(answered(500))
            },
        );
        assert_eq!(failed.unwrap_err().status, Some(500));
        assert_eq!(calls, SERVER_ERROR_RETRIES + 1);
        let mut calls = 0;
        let passed = retrying_with(
            None,
            |_| true,
            || {
                calls += 1;
                if calls <= 10 {
                    Err(answered(503))
                } else {
                    Ok(calls)
                }
            },
        );
        assert_eq!(passed, Ok(Some(11)));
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
