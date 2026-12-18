//! The M3 exit test's scenarios, each run on SQLite and on Postgres by `e2e_m3.rs`.

mod gate;
mod pool;
mod races;

pub use gate::{approval_gate, note_trail};
pub use pool::lead_and_pool;
pub use races::{killed_worker, many_claimers};

use crate::common::fleet::Fleet;
use crate::common::runner::json;

/// The events of the log that are `kind` for task `id`, as their sequence numbers.
pub fn seqs(events: &[serde_json::Value], kind: &str, id: &str) -> Vec<u64> {
    events
        .iter()
        .filter(|e| e["kind"] == kind && e["message_id"] == id)
        .map(|e| e["seq"].as_u64().expect("seq"))
        .collect()
}

/// The one event of `kind` for task `id`.
pub fn one(events: &[serde_json::Value], kind: &str, id: &str) -> u64 {
    let found = seqs(events, kind, id);
    assert_eq!(found.len(), 1, "{kind} for {id}: {found:?}");
    found[0]
}

/// Creates one task in channel `ops` through server 0 as the lead and returns its id.
pub fn create(f: &Fleet, text: &str) -> String {
    let made = json(&f.cli(
        0,
        "lead",
        &["--json", "tasks", "create", "--channel", "ops", text],
    ));
    made["tasks"][0]["id"].as_str().expect("task id").to_owned()
}

/// `tasks show --json` of `id` through server `n`: the task, its brief and replies.
pub fn show(f: &Fleet, n: usize, id: &str) -> serde_json::Value {
    json(&f.cli(n, "auditor", &["--json", "tasks", "show", id]))
}
