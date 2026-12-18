//! (a) A lead and a pool: a plan a -> (b, c) -> d created from the CLI, three worker processes
//! looping on `stigmer tasks run` with a stand-in command that logs when it starts and ends.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::one;
use crate::common::finish;
use crate::common::fleet::{until, Fleet};
use crate::common::runner::{json, last_json};

const WORKERS: usize = 3;
/// Upper bound for the whole plan to be worked through.
const PLAN_BOUND: Duration = Duration::from_secs(60);
/// Logs a start line, works a moment (so b and c can overlap), logs an end line.
const WORK: &str =
    r#"echo "start $STIGMER_TASK" >> "$1"; sleep 0.2; echo "end $STIGMER_TASK" >> "$1""#;

pub fn lead_and_pool(mut f: Fleet) {
    let plan = f.file("plan.json");
    let entries = serde_json::json!([
        {"key": "a", "channel": "build", "text": "Lay the foundation"},
        {"key": "b", "channel": "build", "text": "Raise the walls", "needs": ["a"]},
        {"key": "c", "channel": "build/roof", "text": "Frame the roof", "needs": ["a"]},
        {"key": "d", "channel": "build", "text": "Paint", "needs": ["b", "c"]},
    ]);
    std::fs::write(&plan, entries.to_string()).expect("write the plan");
    let made = json(&f.cli(
        0,
        "lead",
        &[
            "--json",
            "tasks",
            "create",
            "--file",
            plan.to_str().expect("utf-8 path"),
        ],
    ));
    let tasks = made["tasks"].as_array().expect("tasks");
    let ids: Vec<String> = tasks
        .iter()
        .map(|t| t["id"].as_str().expect("id").to_owned())
        .collect();
    let states: Vec<&str> = tasks.iter().map(|t| t["state"].as_str().unwrap()).collect();
    assert_eq!(states, ["ready", "waiting", "waiting", "waiting"]);
    let [a, b, c, d] = [&ids[0], &ids[1], &ids[2], &ids[3]];

    let log = f.file("work.log");
    let log_arg = log.to_str().expect("utf-8 path");
    let done = AtomicBool::new(false);
    let handled: Vec<String> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..WORKERS)
            .map(|n| {
                let (f, done) = (&f, &done);
                scope.spawn(move || {
                    let who = format!("w{n}");
                    let deadline = Instant::now() + PLAN_BOUND;
                    let mut handled = Vec::new();
                    while !done.load(Ordering::SeqCst) {
                        assert!(Instant::now() < deadline, "{who} never stopped");
                        let args = [
                            "--json", "tasks", "run", "--wait", "2s", "--", "sh", "-c", WORK, "sh",
                            log_arg,
                        ];
                        let run = finish(f.spawn(n, &who, &args), PLAN_BOUND);
                        assert_eq!(run.code, 0, "{run:?}");
                        let out = last_json(&run);
                        match out["outcome"].as_str() {
                            Some("none") => {}
                            Some("completed") => {
                                handled.push(out["task"].as_str().expect("task").to_owned());
                            }
                            other => panic!("{who}: outcome {other:?}: {run:?}"),
                        }
                    }
                    handled
                })
            })
            .collect();
        until("every task is done", PLAN_BOUND, || {
            let listed = json(&f.cli(0, "lead", &["--json", "tasks", "list"]));
            let tasks = listed["tasks"].as_array().expect("tasks").clone();
            (tasks.len() == 4 && tasks.iter().all(|t| t["state"] == "done")).then_some(())
        });
        done.store(true, Ordering::SeqCst);
        workers
            .into_iter()
            .flat_map(|w| w.join().expect("worker thread"))
            .collect()
    });

    // Every task ran once, by one worker.
    let mut ran = handled.clone();
    ran.sort();
    let mut expected = ids.clone();
    expected.sort();
    assert_eq!(
        ran, expected,
        "each task completed exactly once: {handled:?}"
    );

    // The stand-in commands' own log: each started once and ended once, in dependency order.
    let lines: Vec<String> = std::fs::read_to_string(&log)
        .expect("the work log")
        .lines()
        .map(str::to_owned)
        .collect();
    let at = |line: String| {
        let found: Vec<usize> = (0..lines.len()).filter(|&i| lines[i] == line).collect();
        assert_eq!(found.len(), 1, "{line:?} once in {lines:?}");
        found[0]
    };
    let (start, end) = (
        |id: &str| at(format!("start {id}")),
        |id: &str| at(format!("end {id}")),
    );
    assert!(end(a) < start(b) && end(a) < start(c), "{lines:?}");
    assert!(end(b) < start(d) && end(c) < start(d), "{lines:?}");

    // The event log agrees: one claim and one completion per task, each after its dependencies.
    let events = f.events();
    for id in &ids {
        one(&events, "task.claimed", id);
        one(&events, "task.completed", id);
    }
    let done_at = |id: &str| one(&events, "task.completed", id);
    let claimed_at = |id: &str| one(&events, "task.claimed", id);
    for after in [b, c] {
        assert!(done_at(a) < one(&events, "task.ready", after));
        assert!(done_at(a) < claimed_at(after));
    }
    assert!(done_at(b) < claimed_at(d) && done_at(c) < claimed_at(d));
    let checked = f.verify_chain("main");
    assert!(checked >= u64::try_from(events.len()).unwrap());
}
