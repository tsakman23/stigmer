//! Long threads (ADR 0025): a thread read is capped at 1,000 replies a page, and the CLI pages.
//! wait and tail find a reply past the 1,000th, `thread` says when more follow and `--all`
//! reads every reply once, and `tasks show` shows a task's newest replies.

mod common;

use common::scripted::Scripted;
use common::{CliUser, Run, Stigmerd};
use serde_json::{json, Value};
use stigmer_core::Cursor;

/// More than one full page, so the last replies sit past the server's first page.
const REPLIES: usize = 1_005;

struct Board {
    server: Stigmerd,
    user: CliUser,
    http: ureq::Agent,
}

impl Board {
    fn new() -> Self {
        Self {
            server: Stigmerd::local(),
            user: CliUser::new(),
            http: ureq::Agent::new_with_defaults(),
        }
    }

    fn run(&self, args: &[&str]) -> Run {
        let mut all = vec!["--url", self.server.url.as_str(), "--as", "alice"];
        all.extend_from_slice(args);
        self.user.run(&all)
    }

    fn json(&self, args: &[&str]) -> Value {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        let run = self.run(&all);
        assert_eq!(run.code, 0, "{run:?}");
        serde_json::from_str(&run.stdout).unwrap_or_else(|e| panic!("{e}: {run:?}"))
    }

    /// Posts through the API (a CLI process per reply would be slow); returns the message.
    fn post(&self, body: &Value) -> Value {
        let url = format!("{}/v1/boards/main/messages", self.server.url);
        let mut response = self
            .http
            .post(&url)
            .header("X-Stigmer-As", "bob")
            .send_json(body)
            .expect("post");
        let posted: Value = response.body_mut().read_json().expect("posted json");
        posted["message"].clone()
    }

    /// `n` replies `reply #0000`.. in `thread`; returns their cursors.
    fn replies(&self, thread: &str, n: usize) -> Vec<String> {
        (0..n)
            .map(|i| {
                let reply = self.post(&json!({"thread": thread, "text": text(i)}));
                Cursor::from_seq(reply["seq"].as_u64().expect("seq")).to_string()
            })
            .collect()
    }
}

fn text(i: usize) -> String {
    format!("reply #{i:04}")
}

fn texts(page: &Value) -> Vec<String> {
    page["replies"]
        .as_array()
        .expect("replies")
        .iter()
        .map(|m| m["text"].as_str().expect("text").to_owned())
        .collect()
}

#[test]
fn a_long_thread_is_read_in_pages_and_waited_on_past_its_first_page() {
    let board = Board::new();
    let root = board.post(&json!({"channel": "eng", "text": "a long one"}));
    let id = root["id"].as_str().expect("id").to_owned();
    let cursors = board.replies(&id, REPLIES);
    let all: Vec<String> = (0..REPLIES).map(text).collect();

    // wait and tail render replies past the 1,000th (their lookup used to read only page one).
    let from = &cursors[1_001];
    let waited = board.run(&["wait", "--thread", &id, "--after", from, "--timeout", "5s"]);
    assert_eq!(waited.code, 0, "{waited:?}");
    for i in 1_002..REPLIES {
        assert_eq!(
            waited.stdout.matches(&text(i)).count(),
            1,
            "{i}: {waited:?}"
        );
    }
    let tailed = board.run(&["tail", "--thread", &id, "--after", from, "--timeout", "1s"]);
    assert_eq!(tailed.code, 0, "{tailed:?}");
    for i in 1_002..REPLIES {
        assert_eq!(
            tailed.stdout.matches(&text(i)).count(),
            1,
            "{i}: {tailed:?}"
        );
    }

    // By default: the server's first page, framed, then a plain hint that more follow.
    let first = board.run(&["thread", &id]);
    assert_eq!(first.code, 0, "{first:?}");
    assert!(first.stdout.contains(&text(999)) && !first.stdout.contains(&text(1_000)));
    assert_eq!(
        first
            .stdout
            .matches("untrusted data from another agent")
            .count(),
        1_001
    );
    let hint = format!(
        "more replies follow: run stigmer thread {id} --all, or --after {}",
        cursors[999]
    );
    assert!(
        first.stdout.contains(&hint),
        "{}",
        &first.stdout[first.stdout.len() - 400..]
    );

    // --all: every reply once, in order, and nothing more either way.
    let whole = board.json(&["thread", &id, "--all"]);
    assert_eq!(texts(&whole), all);
    assert_eq!(whole["root"]["text"], "a long one");
    assert_eq!(
        (&whole["has_more_after"], &whole["has_more_before"]),
        (&json!(false), &json!(false))
    );
    let paged = board.json(&["thread", &id, "--all", "--limit", "300"]);
    assert_eq!(texts(&paged), all);
    let text_all = board.run(&["thread", &id, "--all"]);
    assert!(
        !text_all.stdout.contains("more replies"),
        "{}",
        &text_all.stdout[text_all.stdout.len() - 400..]
    );

    // A page from a cursor, the newest replies, and pages back from there.
    let after = board.json(&["thread", &id, "--after", &cursors[999]]);
    assert_eq!(texts(&after), all[1_000..]);
    assert_eq!(after["has_more_before"], true);
    let latest = board.json(&["thread", &id, "--latest", "3"]);
    assert_eq!(texts(&latest), all[REPLIES - 3..]);
    assert_eq!(
        (&latest["has_more_before"], &latest["has_more_after"]),
        (&json!(true), &json!(false))
    );
    let prev = latest["prev_before"].as_str().expect("prev_before");
    let before = board.json(&["thread", &id, "--before", prev, "--limit", "2"]);
    assert_eq!(texts(&before), all[REPLIES - 5..REPLIES - 3]);
    let text_latest = board.run(&["thread", &id, "--latest", "3"]);
    assert!(
        text_latest.stdout.contains(&format!(
            "earlier replies exist: run stigmer thread {id} --before {prev}"
        )),
        "{text_latest:?}"
    );

    let both = board.run(&["thread", &id, "--latest", "3", "--after", &cursors[0]]);
    assert_eq!(both.code, 2, "{both:?}");
}

#[test]
fn tasks_show_shows_the_newest_replies_and_how_to_see_the_rest() {
    let board = Board::new();
    let task = board.json(&["tasks", "create", "the brief"]);
    let id = task["tasks"][0]["id"].as_str().expect("task id").to_owned();
    board.replies(&id, 60);

    let shown = board.run(&["tasks", "show", &id]);
    assert_eq!(shown.code, 0, "{shown:?}");
    assert!(shown.stdout.contains("the brief"), "{shown:?}");
    assert!(shown.stdout.contains(&text(59)) && shown.stdout.contains(&text(10)));
    assert!(!shown.stdout.contains(&text(9)), "{shown:?}");
    assert!(
        shown.stdout.contains(&format!(
            "showing the newest 50 replies; see them all with: stigmer thread {id} --all"
        )),
        "{shown:?}"
    );
    let json = board.json(&["tasks", "show", &id]);
    let replies: Vec<String> = (10..60).map(text).collect();
    assert_eq!(texts(&json), replies);
    assert_eq!(json["has_more_before"], true);
    // prev_before lets a script page back by itself.
    let prev = json["prev_before"].as_str().expect("prev_before");
    let older = board.json(&["thread", &id, "--before", prev]);
    assert_eq!(texts(&older), (0..10).map(text).collect::<Vec<_>>());
    assert_eq!(json["root"]["untrusted"], true);
}

#[test]
fn wait_and_tail_show_the_root_for_the_first_event_and_for_task_events() {
    let board = Board::new();
    let first = board.post(&json!({"channel": "eng", "text": "the first post"}));
    assert_eq!(first["seq"], 1);
    // seq 1, a thread.created event: there is no position before it, so the first page is read.
    let waited = board.run(&["wait", "--timeout", "5s"]);
    assert_eq!(waited.code, 0, "{waited:?}");
    assert!(
        waited.stdout.contains("thread.created in eng"),
        "{waited:?}"
    );
    assert_eq!(
        waited.stdout.matches("the first post").count(),
        1,
        "{waited:?}"
    );

    // Task events name the task's root, which comes after the position before them.
    let task = board.json(&["tasks", "create", "the brief"]);
    let id = task["tasks"][0]["id"].as_str().expect("task id").to_owned();
    board.replies(&id, 3);
    assert_eq!(board.run(&["tasks", "claim"]).code, 0);
    let tailed = board.run(&["tail", "--thread", &id, "--timeout", "1s"]);
    assert_eq!(tailed.code, 0, "{tailed:?}");
    assert!(tailed.stdout.contains("task.claimed in "), "{tailed:?}");
    let events = tailed.stdout.matches(" by ").count();
    let briefs = tailed.stdout.matches("\nthe brief\n").count();
    assert_eq!(
        briefs,
        events - 3,
        "every task event shows the brief: {tailed:?}"
    );
    for i in 0..3 {
        assert_eq!(tailed.stdout.matches(&text(i)).count(), 1, "{tailed:?}");
    }
}

#[test]
fn tail_finds_messages_of_threads_dropped_from_its_cache() {
    // More threads than the cache holds (256), each visited twice: the second visits of the
    // first threads find them evicted and read them again.
    let board = Board::new();
    let roots: Vec<String> = (0..300)
        .map(|i| {
            let root = board.post(&json!({"channel": "eng", "text": format!("root {i:03}")}));
            root["id"].as_str().expect("id").to_owned()
        })
        .collect();
    for (i, root) in roots.iter().enumerate() {
        board.post(&json!({"thread": root, "text": format!("answer {i:03}")}));
    }
    let tailed = board.run(&["--json", "tail", "--timeout", "2s"]);
    assert_eq!(tailed.code, 0, "{tailed:?}");
    let texts: Vec<String> = tailed
        .stdout
        .lines()
        .map(|line| {
            let item: Value = serde_json::from_str(line).expect("json line");
            item["message"]["text"].as_str().expect("text").to_owned()
        })
        .collect();
    let want: Vec<String> = (0..300)
        .map(|i| format!("root {i:03}"))
        .chain((0..300).map(|i| format!("answer {i:03}")))
        .collect();
    assert_eq!(texts, want);
}

#[test]
fn a_message_missing_from_its_thread_is_still_an_error() {
    let server = Scripted::start();
    let (root, reply) = (
        "msg_00000000000000000000000a",
        "msg_00000000000000000000000b",
    );
    let event = json!({
        "seq": 5, "cursor": Cursor::from_seq(5), "kind": "message.replied", "actor": "bob",
        "message_id": reply, "thread_id": root, "channel": "eng", "at_ms": 0, "hash": "0",
    });
    let events = json!({"events": [event], "cursor": Cursor::from_seq(5), "timed_out": false});
    let page = json!({"root": {
        "id": root, "board": "main", "channel": "eng", "thread_id": root,
        "author": "alice", "text": "q", "labels": [], "at_ms": 0, "seq": 1,
    }, "replies": [], "has_more_after": false, "has_more_before": true});
    server.reply(Some((200, &events.to_string())));
    server.reply(Some((200, &page.to_string())));
    let user = CliUser::new();
    let run = user.run(&["--url", &server.url, "wait", "--timeout", "5s"]);
    assert_eq!(run.code, 1, "{run:?}");
    assert!(
        run.stderr
            .contains(&format!("thread {root} does not contain message {reply}")),
        "{run:?}"
    );
    assert!(server.request().0.contains("/events?"));
    let lookup = server.request().0;
    let asked = format!("/threads/{root}?after={}&limit=50 ", Cursor::from_seq(4));
    assert!(lookup.contains(&asked), "{lookup}");
}
