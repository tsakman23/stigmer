//! The command's process: its environment, its own process group, signals to that group, and
//! the signals the runner itself gets.

use std::io::{self, IsTerminal, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;
use stigmer_core::task::Task;
use stigmer_core::BoardId;

/// How often the watcher looks for the command's exit while it can also be asked to kill it.
const POLL: Duration = Duration::from_millis(50);

/// A signal the runner sends or receives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Signal {
    Int,
    Term,
    Hup,
    Kill,
}

impl Signal {
    /// The name `kill -s` takes.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Signal::Int => "INT",
            Signal::Term => "TERM",
            Signal::Hup => "HUP",
            Signal::Kill => "KILL",
        }
    }
}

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

/// The running command: its process group, and a way to kill the command itself when the group
/// cannot be signalled.
pub(super) struct Running {
    group: u32,
    kill: Sender<()>,
}

/// Watches `child` on a thread and calls `on_exit` with how it ended.
pub(super) fn watch(
    mut child: Child,
    on_exit: impl FnOnce(io::Result<ExitStatus>) + Send + 'static,
) -> Running {
    let group = child.id();
    let (kill, kill_asked) = mpsc::channel();
    std::thread::spawn(move || on_exit(wait_or_kill(&mut child, &kill_asked)));
    Running { group, kill }
}

/// Waits for `child`, killing it when asked. std cannot wait for an exit and for a request at
/// once, so this looks for the exit every `POLL` while it can still be asked.
fn wait_or_kill(child: &mut Child, kill_asked: &Receiver<()>) -> io::Result<ExitStatus> {
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        match kill_asked.recv_timeout(POLL) {
            Ok(()) => {
                let _ = child.kill();
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return child.wait(),
        }
    }
}

impl Running {
    /// Sends `signal` to the command's whole group. When that fails (no `kill` utility, or it
    /// refused), kills the command itself instead and says so: what it started may keep running.
    pub(super) fn signal(&self, signal: Signal) {
        if let Err(why) = signal_group(self.group, signal) {
            // Nothing useful is left to do if stderr itself cannot be written.
            let _ = writeln!(
                io::stderr(),
                "stigmer: could not signal the command's process group {} ({why}); killing the \
                 command itself, so processes it started may keep running: kill -KILL -- -{}",
                self.group,
                self.group
            );
            let _ = self.kill.send(());
        }
    }

    /// KILLs whatever is left of the command's group after the command ended; a group already
    /// empty is not an error. The group id is the command's pid, which is not reused while any
    /// member of the group lives; once the group is empty, a new group with the same id before
    /// this call would need the pid counter to come round within moments.
    pub(super) fn sweep(&self) {
        let _ = signal_group(self.group, Signal::Kill);
    }
}

/// `kill -s SIGNAL -- -GROUP` with the system's `kill` (no unsafe code).
fn signal_group(group: u32, signal: Signal) -> Result<(), String> {
    let status = Command::new("kill")
        .args(["-s", signal.name(), "--", &format!("-{group}")])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("cannot run kill: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("kill {status}"))
    }
}

/// Calls `on_signal` with each SIGINT, SIGTERM or SIGHUP the runner gets, from a thread,
/// instead of letting the signal end the runner.
pub(super) fn catch_signals(on_signal: impl Fn(Signal) + Send + 'static) -> io::Result<()> {
    let mut signals = Signals::new([SIGINT, SIGTERM, SIGHUP])?;
    std::thread::spawn(move || {
        for signal in signals.forever() {
            on_signal(match signal {
                SIGINT => Signal::Int,
                SIGHUP => Signal::Hup,
                _ => Signal::Term,
            });
        }
    });
    Ok(())
}
