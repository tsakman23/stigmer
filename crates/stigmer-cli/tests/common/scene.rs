//! A scene for the scripted `tasks run` tests: a scripted server, a CLI user, a scratch
//! directory, and the task JSON the server answers with.

use std::path::PathBuf;

use super::scripted::Scripted;
use super::{CliUser, Guard, Run};

pub const ID: &str = "msg_0123456789abcdef01234567";

/// The bare task JSON in `state`, claim `epoch`, held by `holder`.
pub fn task(state: &str, epoch: u64, holder: &str) -> String {
    task_with(state, epoch, holder, serde_json::json!({}))
}

/// `task` with the fields in `changes` (such as `expiries` or `block_reason`) replaced.
pub fn task_with(state: &str, epoch: u64, holder: &str, changes: serde_json::Value) -> String {
    let mut task = serde_json::json!({
        "id": ID, "channel": "eng", "state": state, "block_reason": null, "creator": "ann",
        "creator_kind": "human", "assignee": null, "claimed_by": holder, "claim_epoch": epoch,
        "lease_expires_at_ms": null, "expiries": 0, "depends_on": [], "labels": [],
        "revision": 2, "created_at_ms": 0, "updated_at_ms": 0
    });
    if let (Some(task), Some(changes)) = (task.as_object_mut(), changes.as_object()) {
        task.extend(changes.clone());
    }
    task.to_string()
}

pub fn claimed() -> String {
    format!(r#"{{"task":{}}}"#, task("claimed", 1, "bot"))
}

pub fn refusal(code: &str) -> String {
    format!(r#"{{"error":{{"code":"{code}","message":"no"}}}}"#)
}

pub struct Scene {
    pub server: Scripted,
    pub user: CliUser,
    pub dir: tempfile::TempDir,
}

impl Scene {
    pub fn new() -> Self {
        Self {
            server: Scripted::start(),
            user: CliUser::new(),
            dir: tempfile::tempdir().unwrap(),
        }
    }

    pub fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// `tasks run --json --lease 30s` as bot running `sh -c script`, with `extra` flags.
    pub fn runner(&self, extra: &[&str], script: &str) -> Guard {
        let mut args = vec![
            "--url",
            &self.server.url,
            "--as",
            "bot",
            "--json",
            "tasks",
            "run",
        ];
        args.extend_from_slice(&["--lease", "30s"]);
        args.extend_from_slice(extra);
        args.extend_from_slice(&["--", "sh", "-c", script]);
        Guard::spawn(&mut self.user.cmd(&args))
    }

    /// The next request, which must start with `line` (method and path); returns its body.
    pub fn expect(&self, line: &str) -> String {
        let (head, body) = self.server.request();
        assert!(head.starts_with(&format!("{line} ")), "{head}");
        body
    }

    pub fn answer(&self, status: u16, body: &str) {
        self.server.reply(Some((status, body)));
    }

    /// After the runner exited: nothing more was sent.
    pub fn assert_quiet(&self, run: &Run) {
        assert!(
            self.server.requests.try_recv().is_err(),
            "the runner sent more: {run:?}"
        );
    }
}

pub fn route(action: &str) -> String {
    format!("POST /v1/boards/main/tasks/{ID}/{action}")
}

pub fn read_task() -> String {
    format!("GET /v1/boards/main/tasks/{ID}")
}
