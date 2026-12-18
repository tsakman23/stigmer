//! (b) A worker SIGKILLed mid-task and (c) many simultaneous claimers of one task.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::{create, one, seqs, show};
use crate::common::fleet::{until, Fleet};
use crate::common::runner::{assert_gone, json, kill, pid_in};
use crate::common::{finish, Guard, RUN_TIMEOUT};

/// P3: a lease counts as expired only this long after its stated end.
const GRACE_MS: i64 = 5_000;
/// Upper bound for the sweep to return the task: the 30 s lease, the grace and a margin.
const EXPIRY_BOUND: Duration = Duration::from_secs(60);
/// How late after the lease end and the grace the expiry may come: servers sweep every second.
const SWEEP_SLACK_MS: i64 = 8_000;
const CLAIMERS: usize = 16;
const ROUNDS: usize = 5;

/// Kills a process group when dropped, so a failing test leaves no stand-in command running.
struct GroupKill(String);

impl Drop for GroupKill {
    fn drop(&mut self) {
        kill(&["-s", "KILL", "--", &format!("-{}", self.0)]);
    }
}

fn now_ms() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock");
    i64::try_from(since.as_millis()).expect("ms fit")
}

pub fn killed_worker(mut f: Fleet) {
    let id = create(&f, "Reindex the archive");
    let pid_file = f.file("command.pid");
    let pid_arg = pid_file.to_str().expect("utf-8 path");
    // The stand-in command writes its pid (its process group's id: the runner makes it a group
    // leader) and sleeps far past the lease.
    let mut runner: Guard = f.spawn(
        0,
        "w1",
        &[
            "tasks",
            "run",
            "--lease",
            "30s",
            "--",
            "sh",
            "-c",
            r#"echo $$ > "$1"; exec sleep 600"#,
            "sh",
            pid_arg,
        ],
    );
    let command = pid_in(&pid_file);
    let _group = GroupKill(command.clone());
    let held = show(&f, 0, &id)["task"].clone();

    // A crash: the runner and the command's whole group die without a word to the server.
    runner.0.kill().expect("SIGKILL the runner");
    runner.0.wait().expect("reap the runner");
    assert!(
        kill(&["-s", "KILL", "--", &format!("-{command}")]),
        "kill the group"
    );
    assert_gone(&command);
    assert_eq!(
        (held["state"].as_str(), held["claimed_by"].as_str()),
        (Some("claimed"), Some("w1")),
        "{held}"
    );
    let lease_end = held["lease_expires_at_ms"].as_i64().expect("lease end");

    // It stays claimed until the lease and its grace have passed; then the sweep (every second
    // on every server) returns it to ready. Both servers are asked, in turn.
    let mut asked = 0;
    let freed_at = until("the sweep returns the task to ready", EXPIRY_BOUND, || {
        asked += 1;
        let task = show(&f, asked, &id)["task"].clone();
        let seen = now_ms();
        match task["state"].as_str() {
            Some("claimed") => None,
            Some("ready") => Some(seen),
            other => panic!("unexpected state {other:?}: {task}"),
        }
    });
    let due = lease_end + GRACE_MS;
    assert!(
        (due..=due + SWEEP_SLACK_MS).contains(&freed_at),
        "freed {freed_at}, lease end {lease_end}"
    );
    let events = f.events();
    let expired = one(&events, "task.expired", &id);
    let expired_event = events.iter().find(|e| e["seq"] == expired).expect("event");
    let expired_ms = expired_event["at_ms"].as_i64().expect("at_ms");
    assert!(
        (due..=due + SWEEP_SLACK_MS).contains(&expired_ms),
        "expired at {expired_ms}, lease end {lease_end}"
    );

    // Another worker, on the other server when there are two, claims it. The dead worker's
    // epoch is fenced off: a late write with it is refused, and the new claim stands.
    let claimed = json(&f.cli(1, "w2", &["--json", "tasks", "claim"]));
    assert_eq!(claimed["task"]["id"].as_str(), Some(id.as_str()));
    assert_eq!(claimed["task"]["claim_epoch"].as_u64(), Some(2));
    let late = f.cli(
        0,
        "w1",
        &["--json", "tasks", "complete", &id, "--epoch", "1"],
    );
    assert_eq!(late.code, 1, "{late:?}");
    let report: serde_json::Value = serde_json::from_str(late.stderr.trim()).expect("JSON error");
    assert_eq!(report["error"]["code"], "stale_claim", "{late:?}");
    let done = f.cli(1, "w2", &["tasks", "complete", &id, "--epoch", "2"]);
    assert_eq!(done.code, 0, "{done:?}");
    let task = show(&f, 0, &id)["task"].clone();
    assert_eq!(
        (task["state"].as_str(), task["claimed_by"].as_str()),
        (Some("done"), Some("w2")),
        "{task}"
    );
    assert_eq!(
        (task["claim_epoch"].as_u64(), task["expiries"].as_u64()),
        (Some(2), Some(1))
    );
    let events = f.events();
    assert_eq!(seqs(&events, "task.claimed", &id).len(), 2);
    assert!(expired < one(&events, "task.completed", &id));
    f.verify_chain("main");
}

pub fn many_claimers(mut f: Fleet) {
    let mut ids = Vec::new();
    for round in 0..ROUNDS {
        let id = create(&f, &format!("Contended task {round}"));
        // Spread over the servers, all held at a gate until every one of them is up, so the 16
        // claims are in flight together.
        let (ready, gate) = (
            f.file(&format!("ready-{round}")),
            f.file(&format!("gate-{round}")),
        );
        let claimers: Vec<Guard> = (0..CLAIMERS)
            .map(|n| {
                let args = ["--json", "tasks", "claim"];
                f.spawn_gated(n, &format!("c{n}"), &args, &ready, &gate)
            })
            .collect();
        let up = || std::fs::read_to_string(&ready).map_or(0, |text| text.lines().count());
        until("every claimer waits at the gate", RUN_TIMEOUT, || {
            (up() >= CLAIMERS).then_some(())
        });
        assert_eq!(up(), CLAIMERS, "all started before the gate opens");
        std::fs::write(&gate, "").expect("open the gate");
        let runs: Vec<_> = claimers
            .into_iter()
            .map(|c| finish(c, RUN_TIMEOUT))
            .collect();
        let (won, lost): (Vec<_>, Vec<_>) = runs.iter().partition(|run| run.code == 0);
        assert_eq!(won.len(), 1, "round {round}: {runs:?}");
        assert_eq!(json(won[0])["task"]["id"].as_str(), Some(id.as_str()));
        for run in lost {
            assert_eq!(run.code, 3, "a loser gets nothing to claim: {run:?}");
            assert!(run.stdout.is_empty(), "{run:?}");
        }
        ids.push(id);
    }
    let events = f.events();
    for id in &ids {
        one(&events, "task.claimed", id);
    }
    let claims = events
        .iter()
        .filter(|e| e["kind"] == "task.claimed")
        .count();
    assert_eq!(claims, ROUNDS);
    f.verify_chain("main");
}
