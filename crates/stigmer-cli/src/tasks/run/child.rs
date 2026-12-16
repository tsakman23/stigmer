//! The command's process: its environment, its own process group, and signals to that group.

use std::io::{self, IsTerminal, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;
use stigmer_core::task::Task;
use stigmer_core::BoardId;

/// What the runner adds to the command's environment: ids only, never the task's text, labels
/// or notes (another party's data, which the command reads with `stigmer tasks show`).
pub(crate) fn child_env(task: &Task, board: &BoardId) -> [(&'static str, String); 3] {
    [
        ("STIGMER_TASK", task.id.to_string()),
        ("STIGMER_BOARD", board.to_string()),
        ("STIGMER_CLAIM_EPOCH", task.claim_epoch.to_string()),
    ]
}

/// Starts `program args...` (no shell) as the leader of a new process group, so the whole
/// group can be stopped and a terminal's Ctrl-C reaches only the runner, which passes it on.
/// A terminal stdin is replaced by an empty one: a read from outside the terminal's process
/// group would stop the command (SIGTTIN) while the runner kept its lease alive.
pub(super) fn spawn(
    program: &str,
    args: &[String],
    env: &[(&'static str, String)],
) -> io::Result<Child> {
    let mut command = Command::new(program);
    command.args(args).process_group(0);
    for (name, value) in env {
        command.env(name, value);
    }
    if io::stdin().is_terminal() {
        command.stdin(Stdio::null());
    }
    command.spawn()
}

/// Sends `signal` (a name such as TERM) to every process in `group`, with the system's
/// `kill` (no unsafe code). A group already gone is not an error.
pub(super) fn signal_group(group: u32, signal: &str) {
    let ran = Command::new("kill")
        .args(["-s", signal, "--", &format!("-{group}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if let Err(e) = ran {
        // Nothing useful is left to do if stderr itself cannot be written.
        let _ = writeln!(
            io::stderr(),
            "stigmer: cannot run kill ({e}); stop the command with: kill -s {signal} -- -{group}"
        );
    }
}

/// Calls `on_signal` with the name of each SIGINT, SIGTERM or SIGHUP the runner gets, from a
/// thread, instead of letting the signal end the runner.
pub(super) fn catch_signals(on_signal: impl Fn(&'static str) + Send + 'static) -> io::Result<()> {
    let mut signals = Signals::new([SIGINT, SIGTERM, SIGHUP])?;
    std::thread::spawn(move || {
        for signal in signals.forever() {
            on_signal(match signal {
                SIGINT => "INT",
                SIGHUP => "HUP",
                _ => "TERM",
            });
        }
    });
    Ok(())
}
