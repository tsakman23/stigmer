//! Helpers for the `tasks run` tests: a local board with a CLI user and a scratch directory,
//! and waiting on the processes a stand-in command starts.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use super::{finish, CliUser, Guard, Run, Stigmerd};

/// Long enough for any run here; the runner is killed if it takes longer.
pub const WITHIN: Duration = Duration::from_secs(30);

/// A local stigmerd, a CLI user and a scratch directory for the files commands write.
pub struct Board {
    pub server: Stigmerd,
    pub user: CliUser,
    dir: tempfile::TempDir,
}

impl Board {
    pub fn new() -> Self {
        Self {
            server: Stigmerd::local(),
            user: CliUser::new(),
            dir: tempfile::tempdir().unwrap(),
        }
    }

    pub fn args<'a>(&'a self, who: &'a str, args: &[&'a str]) -> Vec<&'a str> {
        let mut all = vec!["--url", self.server.url.as_str(), "--as", who];
        all.extend_from_slice(args);
        all
    }

    pub fn cli(&self, who: &str, args: &[&str]) -> Run {
        self.user.run(&self.args(who, args))
    }

    /// Creates a task and returns its id.
    pub fn create(&self, args: &[&str]) -> String {
        let mut all = vec!["--json", "tasks", "create"];
        all.extend_from_slice(args);
        let made = json(&self.cli("lead", &all));
        made["tasks"][0]["id"].as_str().unwrap().to_owned()
    }

    /// `tasks show --json`: the task, its brief and the replies.
    pub fn show(&self, id: &str) -> serde_json::Value {
        json(&self.cli("lead", &["--json", "tasks", "show", id]))
    }

    /// `tasks run` as bot with `args`, started but not awaited.
    pub fn runner(&self, args: &[&str]) -> Guard {
        let mut all = vec!["tasks", "run"];
        all.extend_from_slice(args);
        Guard::spawn(&mut self.user.cmd(&self.args("bot", &all)))
    }

    pub fn run(&self, args: &[&str]) -> Run {
        finish(self.runner(args), WITHIN)
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
}

pub fn json(run: &Run) -> serde_json::Value {
    assert_eq!(run.code, 0, "{run:?}");
    last_json(run)
}

/// The last line of stdout as JSON (the command's own output may come before it).
pub fn last_json(run: &Run) -> serde_json::Value {
    let line = run.stdout.lines().last().unwrap_or_default();
    serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {run:?}"))
}

/// The pid a command wrote to `path`, once it is there.
pub fn pid_in(path: &Path) -> String {
    let deadline = Instant::now() + WITHIN;
    loop {
        if let Ok(text) = std::fs::read_to_string(path) {
            if text.ends_with('\n') {
                return text.trim().to_owned();
            }
        }
        assert!(Instant::now() < deadline, "no pid in {}", path.display());
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn kill(args: &[&str]) -> bool {
    Command::new("kill")
        .args(args)
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

/// Waits (bounded) until no process has `pid`: a killed process is reaped by its parent
/// (or by init for an orphan) a moment after it dies. A survivor is killed before the test
/// fails.
pub fn assert_gone(pid: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while kill(&["-0", pid]) {
        if Instant::now() >= deadline {
            // The whole group, in case it leads one, then the process itself.
            kill(&["-s", "KILL", "--", &format!("-{pid}")]);
            kill(&["-s", "KILL", pid]);
            panic!("process {pid} was still running");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
