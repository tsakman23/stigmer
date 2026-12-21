//! `wait` and `tail`: long-poll the event feed and print each event's message framed.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use serde::Serialize;
use stigmer_core::{
    parse_labels, BoardId, Cursor, Event, EventFilter, Message, MessageId, Thread, ThreadPosition,
    MAX_WAIT_SECS,
};

use crate::client::Client;
use crate::commands::{channel, message_id, parse_arg, print_out};
use crate::ctx::Ctx;
use crate::exit::{CliError, Exit};
use crate::render::render_message;
use crate::retry::{may_pass, retrying, retrying_when, sleep};

/// Filters and start position shared by `wait` and `tail`, as typed.
pub(crate) struct FeedArgs {
    pub(crate) channel: Option<String>,
    pub(crate) thread: Option<String>,
    pub(crate) label: Option<String>,
    pub(crate) after: Option<String>,
    pub(crate) from_now: bool,
}

/// Where the next events request starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Start {
    /// From the first event (no cursor).
    Beginning,
    /// After this cursor.
    After(Cursor),
    /// After the board's head as the server sees it on arrival (`from_now=true`).
    Now,
}

impl Start {
    /// The cursor to send as `after`, if any.
    pub(crate) fn after(&self) -> Option<&Cursor> {
        match self {
            Self::After(cursor) => Some(cursor),
            Self::Beginning | Self::Now => None,
        }
    }
}

/// Where the chunk after one sent from `sent` starts, given the cursor it returned.
///
/// Only the first chunk may ask for "now": every later one resumes from the cursor the server
/// resolved, so events landing between chunks are never skipped. A null cursor from a "now"
/// request means the board was empty, so starting from the beginning skips nothing.
fn next_start(sent: Start, returned: Option<Cursor>) -> Start {
    match (returned, sent) {
        (Some(cursor), _) => Start::After(cursor),
        (None, Start::Now) => Start::Beginning,
        (None, sent) => sent,
    }
}

impl FeedArgs {
    /// Validates every argument before any request.
    fn parse(self) -> Result<(EventFilter, Start), CliError> {
        let label = match self.label {
            Some(raw) => parse_arg(
                &raw,
                |raw| parse_labels(&[raw.to_owned()]),
                "pass the label as --label key=value",
            )?
            .into_iter()
            .next(),
            None => None,
        };
        let filter = EventFilter {
            channel_prefix: self.channel.as_deref().map(channel).transpose()?,
            thread: self.thread.as_deref().map(message_id).transpose()?,
            label,
        };
        let after = self
            .after
            .map(|raw| {
                parse_cursor(
                    raw,
                    "pass a cursor printed by wait or tail, or drop --after",
                )
            })
            .transpose()?;
        let start = match (after, self.from_now) {
            (Some(cursor), _) => Start::After(cursor),
            (None, true) => Start::Now,
            (None, false) => Start::Beginning,
        };
        Ok((filter, start))
    }
}

/// A cursor as typed, checked before any request; `hint` says where good ones come from.
pub(crate) fn parse_cursor(raw: String, hint: &str) -> Result<Cursor, CliError> {
    serde_json::from_value::<Cursor>(serde_json::Value::String(raw))
        .map_err(|e| CliError::new(Exit::Invalid, "invalid_cursor", e.to_string(), hint))
}

/// Seconds to ask the server to wait with `remaining` left: rounded up, at most
/// `MAX_WAIT_SECS`.
pub(crate) fn chunk_secs(remaining: Duration) -> u64 {
    let secs = remaining.as_secs();
    let secs = if remaining.subsec_nanos() > 0 {
        secs.saturating_add(1)
    } else {
        secs
    };
    secs.min(MAX_WAIT_SECS)
}

/// Parses `30s`, `5m`, `1h` or plain seconds.
pub(crate) fn parse_timeout(raw: &str) -> Result<Duration, String> {
    let bad = || format!("expected a duration like 30s, 5m, 1h or plain seconds, got {raw:?}");
    let (digits, unit_secs) = match raw.as_bytes().last() {
        Some(b's') => (&raw[..raw.len() - 1], 1),
        Some(b'm') => (&raw[..raw.len() - 1], 60),
        Some(b'h') => (&raw[..raw.len() - 1], 3_600),
        _ => (raw, 1),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let count: u64 = digits.parse().map_err(|_| bad())?;
    count
        .checked_mul(unit_secs)
        .map(Duration::from_secs)
        .ok_or_else(bad)
}

/// The command that continues a wait from `after` with the same filters.
fn resume_line(
    who: Option<&str>,
    board: &BoardId,
    after: Option<&Cursor>,
    filter: &EventFilter,
) -> String {
    let mut flags: Vec<(&str, String)> = Vec::new();
    if let Some(after) = after {
        flags.push(("--after", after.to_string()));
    }
    if let Some(channel) = &filter.channel_prefix {
        flags.push(("--channel", channel.to_string()));
    }
    if let Some(thread) = &filter.thread {
        flags.push(("--thread", thread.to_string()));
    }
    if let Some(label) = &filter.label {
        flags.push(("--label", format!("{}={}", label.key, label.value)));
    }
    let mut line = String::from("stigmer");
    if let Some(who) = who {
        line.push_str(&format!(" --as {}", shell_word(who)));
    }
    if *board != BoardId::main() {
        line.push_str(&format!(" --board {}", shell_word(board.as_str())));
    }
    line.push_str(" wait");
    for (name, value) in flags {
        line.push_str(&format!(" {name} {}", shell_word(&value)));
    }
    line
}

/// `value` as one POSIX shell word, single-quoted unless it is plainly safe.
fn shell_word(value: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "._/=:@%+-".contains(c);
    if value.chars().all(plain) {
        value.to_owned()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

/// The most threads `tail` keeps for message text; it runs for days, so the cache is bounded.
const THREAD_CACHE: usize = 256;
/// Replies one lookup reads from just before its event: the event's own reply comes first, and
/// the rest serve the next events of a batch, so a cached page stays small (at most 256 pages
/// of 51 messages).
const LOOKUP_REPLIES: u32 = 50;
/// How long past its deadline a wait may still retry fetching the text of events it already has.
const MESSAGE_GRACE: Duration = Duration::from_secs(30);

/// The deadline for fetching the text of events a wait already has: its own, but at least
/// `MESSAGE_GRACE` from `now`, so events that arrive just before the deadline still get their
/// text through a proxy's 502 instead of failing on the first one.
fn message_deadline(deadline: Option<Instant>, now: Instant) -> Option<Instant> {
    deadline.map(|deadline| {
        now.checked_add(MESSAGE_GRACE)
            .map_or(deadline, |grace| deadline.max(grace))
    })
}

/// Thread pages already fetched for message text, oldest fetch first, at most `THREAD_CACHE`
/// of at most one page each.
/// Only saves requests: a message missing from it is fetched again.
#[derive(Default)]
struct Threads(VecDeque<(MessageId, Thread)>);

impl Threads {
    fn message(&self, event: &Event) -> Option<Message> {
        let (_, thread) = self.0.iter().find(|(id, _)| *id == event.thread_id)?;
        std::iter::once(&thread.root)
            .chain(&thread.replies)
            .find(|message| message.id == event.message_id)
            .cloned()
    }

    /// Keeps `thread` as the newest entry, dropping its older copy, or the oldest thread when full.
    fn insert(&mut self, id: MessageId, thread: Thread) {
        self.0.retain(|(cached, _)| *cached != id);
        if self.0.len() >= THREAD_CACHE {
            self.0.pop_front();
        }
        self.0.push_back((id, thread));
    }
}

/// The position just before `event`, so resuming from it shows `event` first.
fn just_before(event: &Event) -> Start {
    match event.seq.checked_sub(1).filter(|seq| *seq >= 1) {
        Some(seq) => Start::After(Cursor::from_seq(seq)),
        None => Start::Beginning,
    }
}

/// A position in the event feed plus the threads already fetched for message text.
struct Feed {
    client: Client,
    filter: EventFilter,
    start: Start,
    threads: Threads,
}

impl Feed {
    /// Long-polls in chunks of at most `MAX_WAIT_SECS` until events arrive or `deadline` passes
    /// (never, when None). An empty result means the deadline passed.
    fn next_batch(&mut self, deadline: Option<Instant>) -> Result<Vec<Event>, CliError> {
        loop {
            let secs = match deadline {
                Some(deadline) => chunk_secs(deadline.saturating_duration_since(Instant::now())),
                None => MAX_WAIT_SECS,
            };
            let response = self.client.events(&self.filter, &self.start, secs)?;
            self.start = next_start(
                std::mem::replace(&mut self.start, Start::Beginning),
                response.cursor,
            );
            if !response.events.is_empty() {
                return Ok(response.events);
            }
            if secs == 0 || deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Ok(Vec::new());
            }
        }
    }

    /// The message an event refers to. Events carry no text, so its thread is read from just
    /// before the event: the page holds the root, and the event's reply first (a reply's seq is
    /// its event's), then the replies after it, which later events of a batch find in the
    /// cache. Read again only when a message is missing from the cached page.
    fn message(&mut self, event: &Event) -> Result<Message, CliError> {
        if let Some(found) = self.threads.message(event) {
            return Ok(found);
        }
        let from = match just_before(event) {
            Start::After(cursor) => ThreadPosition::After(cursor),
            Start::Beginning | Start::Now => ThreadPosition::First,
        };
        let page = self
            .client
            .thread_page(&event.thread_id, &from, Some(LOOKUP_REPLIES))?;
        self.threads.insert(event.thread_id.clone(), page.thread);
        self.threads.message(event).ok_or_else(|| {
            CliError::new(
                Exit::Failure,
                "internal",
                format!(
                    "thread {} does not contain message {}",
                    event.thread_id, event.message_id
                ),
                "retry; if it persists, report this as a bug",
            )
        })
    }
}

/// A summary line, then the framed message.
fn render_event(event: &Event, message: &Message) -> String {
    format!(
        "{} in {} by {} (thread {})\n{}\n",
        event.kind.as_str(),
        event.channel,
        event.actor,
        event.thread_id,
        render_message(message)
    )
}

#[derive(Serialize)]
struct WaitOutput<'a> {
    events: &'a [Event],
    messages: &'a [Message],
    cursor: Option<&'a Cursor>,
}

/// The error of a wait that saw no matching event within `timeout` (exit 3); its JSON form
/// carries the resume `cursor` (null when there is none).
pub(crate) fn timed_out(timeout: Duration, resume: String, cursor: Option<&Cursor>) -> CliError {
    let cursor = cursor.map_or(serde_json::Value::Null, |c| {
        serde_json::Value::String(c.to_string())
    });
    CliError::new(
        Exit::Timeout,
        "timeout",
        format!("no matching events within {}s", timeout.as_secs()),
        resume,
    )
    .with_field("cursor", cursor)
}

/// `wait`: blocks until matching events arrive (exit 0) or `timeout` passes (exit 3).
pub(crate) fn wait(ctx: &Ctx, args: FeedArgs, timeout: Duration) -> Result<Exit, CliError> {
    let (filter, start) = args.parse()?;
    let mut feed = Feed {
        client: ctx.client()?,
        filter,
        start,
        threads: Threads::default(),
    };
    // A timeout too large to add to the clock waits until killed.
    let deadline = Instant::now().checked_add(timeout);
    let events = retrying_answers(deadline, || feed.next_batch(deadline))?;
    let resume = resume_line(
        ctx.who.as_deref(),
        &ctx.board,
        feed.start.after(),
        &feed.filter,
    );
    let mut tail = String::new();
    if let Some(cursor) = feed.start.after() {
        tail.push_str(&format!("cursor: {cursor}\n"));
    }
    tail.push_str(&format!("resume: {resume}\n"));

    if events.is_empty() {
        if !ctx.json {
            print_out(&tail)?;
        }
        return Err(timed_out(timeout, resume, feed.start.after()));
    }
    let fetch_by = message_deadline(deadline, Instant::now());
    let messages = events
        .iter()
        .map(|event| retrying_answers(fetch_by, || feed.message(event)))
        .collect::<Result<Vec<_>, _>>()?;
    let mut text: String = events
        .iter()
        .zip(&messages)
        .map(|(event, message)| render_event(event, message))
        .collect();
    text.push_str(&tail);
    let output = WaitOutput {
        events: &events,
        messages: &messages,
        cursor: feed.start.after(),
    };
    ctx.emit(&output, &text)?;
    Ok(Exit::Ok)
}

/// `op`, retrying until `deadline` the server's answers that may pass (a proxy's 502 during a
/// restart, say), then returning the last one; past the deadline the first failure is returned
/// unretried. A connection failure is returned at once, as
/// before, so a wait on a wrong or dead URL still fails fast instead of at its timeout.
fn retrying_answers<T>(
    deadline: Option<Instant>,
    mut op: impl FnMut() -> Result<T, CliError>,
) -> Result<T, CliError> {
    let mut passes = may_pass();
    let mut last = None;
    let got = retrying_when(
        deadline,
        sleep,
        |err| err.status.is_some() && passes(err),
        || op().inspect_err(|err| last = Some(err.clone())),
    )?;
    match (got, last) {
        (Some(value), _) => Ok(value),
        (None, Some(err)) => Err(err),
        // retrying_when gives up only after a failure, which `last` holds.
        (None, None) => Err(timed_out_retrying()),
    }
}

fn timed_out_retrying() -> CliError {
    CliError::new(
        Exit::Failure,
        "network",
        "the server did not answer before the timeout",
        "run the same command again",
    )
}

#[derive(Serialize)]
struct TailItem<'a> {
    event: &'a Event,
    message: &'a Message,
}

/// `tail`: prints events as they arrive until killed, or until `timeout` passes (exit 0).
/// With `--json` it prints one JSON object per event, one per line.
pub(crate) fn tail(ctx: &Ctx, args: FeedArgs, timeout: Option<Duration>) -> Result<Exit, CliError> {
    let (filter, start) = args.parse()?;
    let mut feed = Feed {
        client: ctx.client()?,
        filter,
        start,
        threads: Threads::default(),
    };
    let deadline = timeout.and_then(|timeout| Instant::now().checked_add(timeout));
    'feed: while let Some(events) = retrying(deadline, || feed.next_batch(deadline))? {
        for event in &events {
            let Some(message) = retrying(deadline, || feed.message(event))? else {
                // The cursor printed below must not pass an event that was never shown.
                feed.start = just_before(event);
                break 'feed;
            };
            let item = TailItem {
                event,
                message: &message,
            };
            ctx.emit(&item, &render_event(event, &message))?;
        }
        if events.is_empty() || deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            break;
        }
    }
    if let (false, Some(cursor)) = (ctx.json, feed.start.after()) {
        print_out(&format!("cursor: {cursor}\n"))?;
    }
    Ok(Exit::Ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use stigmer_core::{ChannelPath, Label};

    #[test]
    fn past_its_deadline_a_wait_reports_the_first_answer_unretried() {
        let mut calls = 0;
        let failed = retrying_answers(Some(Instant::now()), || -> Result<(), CliError> {
            calls += 1;
            let mut err = CliError::new(Exit::Failure, "internal", "m", "n");
            err.status = Some(502);
            Err(err)
        });
        assert_eq!((failed.unwrap_err().status, calls), (Some(502), 1));
    }

    #[test]
    fn fetching_message_text_gets_a_grace_past_the_deadline() {
        let now = Instant::now();
        let spent = Some(now);
        assert_eq!(message_deadline(spent, now), Some(now + MESSAGE_GRACE));
        let later = now + Duration::from_secs(120);
        assert_eq!(message_deadline(Some(later), now), Some(later));
        assert_eq!(message_deadline(None, now), None);
    }

    fn event_and_thread(n: u64) -> (Event, Thread) {
        let id = format!("msg_{n:024x}");
        let event = serde_json::json!({
            "seq": n, "cursor": Cursor::from_seq(n), "kind": "thread.created", "actor": "a",
            "message_id": id, "thread_id": id, "channel": "eng", "at_ms": 0, "hash": "0",
        });
        let thread = serde_json::json!({"root": {
            "id": id, "board": "main", "channel": "eng", "thread_id": id, "author": "a",
            "text": "t", "labels": [], "at_ms": 0, "seq": n,
        }, "replies": []});
        (
            serde_json::from_value(event).unwrap(),
            serde_json::from_value(thread).unwrap(),
        )
    }

    #[test]
    fn thread_cache_keeps_at_most_the_newest_threads() {
        let mut threads = Threads::default();
        let all: Vec<_> = (1..=1_000).map(event_and_thread).collect();
        for (event, thread) in &all {
            threads.insert(event.thread_id.clone(), thread.clone());
            assert!(threads.0.len() <= THREAD_CACHE);
        }
        assert_eq!(threads.0.len(), THREAD_CACHE);
        let kept = all.len() - THREAD_CACHE;
        assert!(
            threads.message(&all[kept - 1].0).is_none(),
            "oldest dropped"
        );
        assert!(threads.message(&all[kept].0).is_some());
        assert!(threads.message(&all[999].0).is_some());
        // A refetched thread replaces its copy and becomes the newest.
        let (event, thread) = &all[kept];
        threads.insert(event.thread_id.clone(), thread.clone());
        assert_eq!(threads.0.len(), THREAD_CACHE);
        assert_eq!(threads.0.back().map(|(id, _)| id), Some(&event.thread_id));
    }

    #[test]
    fn just_before_resumes_at_the_event() {
        let (first, _) = event_and_thread(1);
        assert_eq!(just_before(&first), Start::Beginning);
        let (third, _) = event_and_thread(3);
        assert_eq!(just_before(&third), Start::After(Cursor::from_seq(2)));
    }

    #[test]
    fn wait_timeout_loop_chunks_are_planned_correctly() {
        assert_eq!(chunk_secs(Duration::ZERO), 0);
        assert_eq!(chunk_secs(Duration::from_millis(1)), 1);
        assert_eq!(chunk_secs(Duration::from_millis(1_500)), 2);
        assert_eq!(chunk_secs(Duration::from_secs(30)), 30);
        assert_eq!(chunk_secs(Duration::from_secs(300)), 300);
        assert_eq!(chunk_secs(Duration::from_secs(301)), 300);
        // A 12 minute wait in which nothing arrives asks for 300 s, 300 s, then 120 s.
        let mut remaining = Duration::from_secs(720);
        let mut chunks = vec![];
        while !remaining.is_zero() {
            let secs = chunk_secs(remaining);
            chunks.push(secs);
            remaining = remaining.saturating_sub(Duration::from_secs(secs));
        }
        assert_eq!(chunks, vec![300, 300, 120]);
    }

    #[test]
    fn chunks_never_exceed_the_server_wait_limit() {
        let over = Duration::from_secs(MAX_WAIT_SECS + 1);
        assert_eq!(chunk_secs(over), MAX_WAIT_SECS);
        assert_eq!(chunk_secs(Duration::MAX), MAX_WAIT_SECS);
    }

    #[test]
    fn timeout_accepts_suffixes_and_plain_seconds() {
        assert_eq!(parse_timeout("30s"), Ok(Duration::from_secs(30)));
        assert_eq!(parse_timeout("5m"), Ok(Duration::from_secs(300)));
        assert_eq!(parse_timeout("1h"), Ok(Duration::from_secs(3_600)));
        assert_eq!(parse_timeout("45"), Ok(Duration::from_secs(45)));
        assert_eq!(parse_timeout("0"), Ok(Duration::ZERO));
        for bad in ["", "s", "5x", "-1", "1.5m", "5 m", "99999999999999999999h"] {
            assert!(parse_timeout(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn chunk_planner_never_resends_from_now_after_first_chunk() {
        let c1 = Cursor::from_seq(4);
        let c2 = Cursor::from_seq(9);
        // First chunk asked from now and the board had events: continue after its cursor.
        let second = next_start(Start::Now, Some(c1.clone()));
        assert_eq!(second, Start::After(c1.clone()));
        // A chunk that times out with the same cursor keeps it.
        let third = next_start(second, Some(c1.clone()));
        assert_eq!(third, Start::After(c1.clone()));
        // A chunk that returns nothing keeps the position it sent.
        assert_eq!(next_start(third.clone(), None), third);
        // A chunk that returns events moves on.
        assert_eq!(next_start(third, Some(c2.clone())), Start::After(c2));
        for start in [Start::Now, Start::Beginning, Start::After(c1.clone())] {
            for returned in [None, Some(c1.clone())] {
                assert_ne!(next_start(start.clone(), returned), Start::Now);
            }
        }
    }

    #[test]
    fn chunk_planner_keeps_starting_from_beginning_when_first_cursor_is_null() {
        // The board was empty when the first chunk resolved "now": start from the beginning.
        let second = next_start(Start::Now, None);
        assert_eq!(second, Start::Beginning);
        assert_eq!(second.after(), None);
        assert_eq!(next_start(second, None), Start::Beginning);
        let c1 = Cursor::from_seq(1);
        assert_eq!(
            next_start(Start::Beginning, Some(c1.clone())),
            Start::After(c1)
        );
    }

    #[test]
    fn resume_line_repeats_the_filters_and_quotes_odd_values() {
        let filter = EventFilter {
            channel_prefix: Some(ChannelPath::new("eng").unwrap()),
            thread: None,
            label: Some(Label::new("note", "it's on").unwrap()),
        };
        let cursor = Cursor::from_seq(7);
        assert_eq!(
            resume_line(Some("bob"), &BoardId::main(), Some(&cursor), &filter),
            format!(
                "stigmer --as bob wait --after {cursor} --channel eng --label 'note=it'\\''s on'"
            )
        );
        assert_eq!(
            resume_line(None, &BoardId::main(), None, &EventFilter::default()),
            "stigmer wait"
        );
        let ops = BoardId::new("ops").unwrap();
        assert_eq!(
            resume_line(None, &ops, None, &EventFilter::default()),
            "stigmer --board ops wait"
        );
    }
}
