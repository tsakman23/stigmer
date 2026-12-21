//! The commands: validate arguments with stigmer-core, call the API, print the result.

use std::io::Write;

use stigmer_core::{
    BoardId, ChannelPath, ChannelSummary, CoreError, Cursor, MessageId, NewMessage, PostRequest,
    Posted, Principal, Target, ThreadPage, ThreadPosition, ThreadSummary, MAX_CHANNEL_SEGMENTS,
    MAX_IDEMPOTENCY_KEY_CHARS, MAX_LABELS, MAX_PRINCIPAL_CHARS, THREAD_PAGE_DEFAULT_LIMIT,
};

use crate::client::Client;
use crate::ctx::Ctx;
use crate::exit::{too_long_hint, CliError, Exit};
use crate::render::{render_message, render_preview};
use crate::wait::parse_cursor;

/// Characters of a thread's root text shown by `read`.
const PREVIEW_CHARS: usize = 80;

/// Fields of the JSON outputs that hold one message, thread summary or task (whose labels are
/// another party's text) written by another party.
const MESSAGE_FIELDS: [&str; 3] = ["message", "root", "task"];
/// Fields of the JSON outputs that hold a list of them.
const MESSAGE_LIST_FIELDS: [&str; 4] = ["messages", "replies", "threads", "tasks"];

/// Adds `"untrusted": true` to every message (and task) object in a top-level JSON output
/// (`Posted`, `Thread`, `ChannelsResponse`, the wait and tail outputs and the task outputs), so a
/// program reading `--json` sees that the text is data from another party.
pub(crate) fn mark_untrusted(output: &mut serde_json::Value) {
    let Some(fields) = output.as_object_mut() else {
        return;
    };
    let mut mark = |value: &mut serde_json::Value| {
        if let Some(object) = value.as_object_mut() {
            object.insert("untrusted".to_owned(), serde_json::Value::Bool(true));
        }
    };
    for name in MESSAGE_FIELDS {
        if let Some(value) = fields.get_mut(name) {
            mark(value);
        }
    }
    for name in MESSAGE_LIST_FIELDS {
        if let Some(serde_json::Value::Array(items)) = fields.get_mut(name) {
            items.iter_mut().for_each(&mut mark);
        }
    }
}

/// Writes to stdout and flushes, so a closed pipe is a reported failure, not a panic.
pub(crate) fn print_out(text: &str) -> Result<(), CliError> {
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|e| {
            CliError::new(
                Exit::Failure,
                "io",
                format!("cannot write to stdout: {e}"),
                "check where the output goes",
            )
        })
}

/// Parses `raw` with a stigmer-core constructor; a rejection is an invalid-input error
/// whose next step is `hint`.
pub(crate) fn parse_arg<T>(
    raw: &str,
    parse: impl FnOnce(&str) -> Result<T, CoreError>,
    hint: &str,
) -> Result<T, CliError> {
    parse(raw).map_err(|e| CliError::invalid(&e, hint))
}

/// Parses a board name.
pub(crate) fn board_id(raw: &str) -> Result<BoardId, CliError> {
    parse_arg(
        raw,
        BoardId::new,
        "board names are 1 to 64 characters of [a-z0-9._-], not only dots",
    )
}

pub(crate) fn principal(raw: &str) -> Result<Principal, CliError> {
    parse_arg(
        raw,
        Principal::new,
        &format!("names are 1 to {MAX_PRINCIPAL_CHARS} characters of [a-z0-9._-]"),
    )
}

/// Parses a channel argument; one trailing `/` is allowed (`research/` is `research`).
pub(crate) fn channel(raw: &str) -> Result<ChannelPath, CliError> {
    let trimmed = raw.strip_suffix('/').unwrap_or(raw);
    parse_arg(
        trimmed,
        ChannelPath::new,
        &format!(
            "channels are 1 to {MAX_CHANNEL_SEGMENTS} segments of [a-z0-9._-] joined by /, \
             for example eng/ops"
        ),
    )
}

fn core_hint(err: &CoreError) -> String {
    match err {
        CoreError::EmptyText => "pass the message text as an argument".to_owned(),
        CoreError::TooLong { .. } => too_long_hint(),
        CoreError::TooManyLabels { .. } | CoreError::BadLabel(_) => {
            format!("pass at most {MAX_LABELS} labels as --label key=value")
        }
        CoreError::BadIdempotencyKey(_) => {
            format!("keys are 1 to {MAX_IDEMPOTENCY_KEY_CHARS} characters of [A-Za-z0-9._:-]")
        }
        _ => "fix the arguments; run: stigmer --help".to_owned(),
    }
}

/// Text, labels and key of a write, validated by stigmer-core before any request.
pub(crate) struct WriteArgs {
    pub(crate) text: String,
    pub(crate) labels: Vec<String>,
    pub(crate) key: Option<String>,
}

fn validate(
    board: BoardId,
    target: Target,
    author: Principal,
    args: WriteArgs,
) -> Result<NewMessage, CliError> {
    let labels = stigmer_core::parse_labels(&args.labels)
        .map_err(|e| CliError::invalid(&e, core_hint(&e)))?;
    NewMessage::new(board, target, author, args.text, labels, args.key)
        .map_err(|e| CliError::invalid(&e, core_hint(&e)))
}

fn send(client: &Client, msg: NewMessage) -> Result<Posted, CliError> {
    let (channel, thread) = match msg.target {
        Target::NewThread { channel } => (Some(channel), None),
        Target::Reply { thread } => (None, Some(thread)),
    };
    let body = PostRequest {
        channel,
        thread,
        text: msg.text,
        labels: msg.labels,
    };
    client
        .post(&body, msg.idempotency_key.as_deref())
        .map_err(|err| match err.code {
            // A post conflicts only on its idempotency key.
            "conflict" => err.with_next("retry with a different --key"),
            _ => err,
        })
}

fn report_posted(ctx: &Ctx, posted: &Posted, first: String) -> Result<Exit, CliError> {
    let replayed = if posted.replayed { " (replayed)" } else { "" };
    // Labelled `event:`, not `cursor:`: it marks this write, and resuming a wait from it would
    // skip whatever others posted since that wait.
    let text = format!("{first}{replayed}\nevent: {}\n", posted.event.cursor);
    ctx.emit(posted, &text)?;
    Ok(Exit::Ok)
}

/// `post <channel> <text>`: starts a thread.
pub(crate) fn post(ctx: &Ctx, channel_arg: &str, args: WriteArgs) -> Result<Exit, CliError> {
    let (client, author) = ctx.writer("post")?;
    let target = Target::NewThread {
        channel: channel(channel_arg)?,
    };
    let posted = send(&client, validate(ctx.board.clone(), target, author, args)?)?;
    let m = &posted.message;
    let first = format!("posted {} in {} as {}", m.id, m.channel, m.author);
    report_posted(ctx, &posted, first)
}

pub(crate) fn message_id(raw: &str) -> Result<MessageId, CliError> {
    parse_arg(
        raw,
        MessageId::new,
        "ids look like msg_ and 24 hex digits; list threads with: stigmer read <channel>",
    )
}

/// `reply <thread> <text>`: answers in a thread.
pub(crate) fn reply(ctx: &Ctx, thread_arg: &str, args: WriteArgs) -> Result<Exit, CliError> {
    let (client, author) = ctx.writer("reply")?;
    let target = Target::Reply {
        thread: message_id(thread_arg)?,
    };
    let posted = send(&client, validate(ctx.board.clone(), target, author, args)?)?;
    let m = &posted.message;
    let first = format!(
        "replied {} in thread {} ({}) as {}",
        m.id, m.thread_id, m.channel, m.author
    );
    report_posted(ctx, &posted, first)
}

/// `read <channel-prefix>`: a summary line and a framed preview per thread.
pub(crate) fn read(ctx: &Ctx, prefix_arg: &str) -> Result<Exit, CliError> {
    let prefix = channel(prefix_arg)?;
    let listing = ctx.client()?.channels(&prefix)?;
    let text = if listing.threads.is_empty() {
        format!("no threads in {prefix}\n")
    } else {
        listing.threads.iter().map(summary_lines).collect()
    };
    ctx.emit(&listing, &text)?;
    Ok(Exit::Ok)
}

/// `channels [--prefix P] [--limit N]`: one line per channel, latest activity first. Channel
/// paths are validated names (`[a-z0-9._-]` segments), not text from another party, so they are
/// printed without a frame.
pub(crate) fn channels(
    ctx: &Ctx,
    prefix_arg: Option<&str>,
    limit: Option<u32>,
) -> Result<Exit, CliError> {
    let prefix = prefix_arg.map(channel).transpose()?;
    let listing = ctx.client()?.channel_list(prefix.as_ref(), limit)?;
    let text = match (&prefix, listing.channels.is_empty()) {
        (None, true) => "no channels\n".to_owned(),
        (Some(prefix), true) => format!("no channels under {prefix}\n"),
        (_, false) => listing.channels.iter().map(channel_line).collect(),
    };
    ctx.emit(&listing, &text)?;
    Ok(Exit::Ok)
}

/// `<path>  <n> threads`.
fn channel_line(summary: &ChannelSummary) -> String {
    let threads = match summary.thread_count {
        1 => "1 thread".to_owned(),
        n => format!("{n} threads"),
    };
    format!("{}  {threads}\n", summary.path)
}

/// `1 reply`, `2 replies`, `0 replies`.
fn reply_count(n: u64) -> String {
    if n == 1 {
        "1 reply".to_owned()
    } else {
        format!("{n} replies")
    }
}

/// `<id>  <channel>  <n> replies`, then the preview (cut to `PREVIEW_CHARS`) framed as
/// untrusted data.
fn summary_lines(summary: &ThreadSummary) -> String {
    let replies = reply_count(u64::from(summary.reply_count));
    let mut preview: String = summary
        .root_text_preview
        .chars()
        .take(PREVIEW_CHARS)
        .collect();
    if summary
        .root_text_preview
        .chars()
        .nth(PREVIEW_CHARS)
        .is_some()
    {
        preview.push('…');
    }
    format!(
        "{}  {}  {replies}\n{}\n",
        summary.thread_id,
        summary.channel,
        render_preview(&summary.thread_id, &preview)
    )
}

/// The most replies `thread --all` collects: once it holds this many it stops and says where
/// to go on, so one command cannot fill memory with an endless thread.
pub(crate) const ALL_REPLIES_MAX: usize = 50_000;

/// Which part of a thread `thread` shows, as typed; clap rejects the combinations that make
/// no sense (`--after` with `--before`, `--latest` with either or with `--limit`).
pub(crate) struct ThreadArgs {
    pub(crate) all: bool,
    pub(crate) limit: Option<u32>,
    pub(crate) after: Option<String>,
    pub(crate) before: Option<String>,
    pub(crate) latest: Option<u32>,
}

/// `thread <id>`: one page of the thread (ADR 0025), or every page with `--all`, every message
/// framed, oldest first, then where more replies are when there are.
pub(crate) fn thread(ctx: &Ctx, id_arg: &str, args: ThreadArgs) -> Result<Exit, CliError> {
    let id = message_id(id_arg)?;
    let cursor = |raw: Option<String>| {
        raw.map(|raw| parse_cursor(raw, "pass a cursor printed by stigmer thread or wait"))
            .transpose()
    };
    let (position, limit) = match (cursor(args.after)?, cursor(args.before)?, args.latest) {
        (Some(after), _, _) => (ThreadPosition::After(after), args.limit),
        (_, Some(before), _) => (ThreadPosition::Before(before), args.limit),
        (_, _, Some(n)) => (ThreadPosition::Latest, Some(n)),
        _ => (ThreadPosition::First, args.limit),
    };
    let client = ctx.client()?;
    let mut page = client.thread_page(&id, &position, limit)?;
    if args.all {
        let limit = limit.unwrap_or(THREAD_PAGE_DEFAULT_LIMIT);
        page = read_all(page, limit, ALL_REPLIES_MAX, |after, room| {
            client.thread_page(&id, &ThreadPosition::After(after.clone()), Some(room))
        })?;
    }
    let thread = &page.thread;
    let replies = u64::try_from(thread.replies.len()).unwrap_or(u64::MAX);
    let partial = page.has_more_after || page.has_more_before;
    let mut text = format!(
        "thread {} in {} ({}{})\n",
        thread.root.id,
        thread.root.channel,
        if partial { "showing " } else { "" },
        reply_count(replies)
    );
    for message in std::iter::once(&thread.root).chain(&thread.replies) {
        text.push('\n');
        text.push_str(&render_message(message));
        text.push('\n');
    }
    text.push_str(&page_notes(&id, &page, args.all));
    ctx.emit(&page, &text)?;
    Ok(Exit::Ok)
}

/// What `thread` prints after the messages: where the replies not shown are, if any.
fn page_notes(id: &MessageId, page: &ThreadPage, all: bool) -> String {
    let mut text = String::new();
    if let (true, Some(before)) = (page.has_more_before, &page.prev_before) {
        text.push_str(&format!(
            "\nearlier replies exist: run stigmer thread {id} --before {before}\n"
        ));
    }
    if let (true, Some(after)) = (page.has_more_after, &page.next_after) {
        text.push_str(&if all {
            format!(
                "\nstopped at {ALL_REPLIES_MAX} replies, the most --all shows; go on with: \
                 stigmer thread {id} --all --after {after}\n"
            )
        } else {
            format!("\nmore replies follow: run stigmer thread {id} --all, or --after {after}\n")
        });
    }
    text
}

/// `page` with the pages after it, read by `next(after, limit)` in pages of at most `limit`
/// replies, until the thread ends or `max` replies are held: a page never asks for more than
/// the room left, so the result holds at most `max` and its `next_after` is where to go on.
/// A server that makes no progress (a page saying more follow that is empty, or that starts at
/// or before a reply already held) is an error, never a loop.
fn read_all(
    mut page: ThreadPage,
    limit: u32,
    max: usize,
    mut next: impl FnMut(&Cursor, u32) -> Result<ThreadPage, CliError>,
) -> Result<ThreadPage, CliError> {
    while page.has_more_after && page.thread.replies.len() < max {
        let Some(after) = page.next_after.clone() else {
            break;
        };
        let room = u32::try_from(max - page.thread.replies.len()).unwrap_or(u32::MAX);
        let more = next(&after, room.min(limit))?;
        let last = page.thread.replies.last().map_or(0, |m| m.seq);
        if more.thread.replies.first().is_none_or(|m| m.seq <= last) {
            return Err(CliError::new(
                Exit::Failure,
                "internal",
                format!("the server returned no new replies after {after}"),
                "retry; if it persists, report this as a bug",
            ));
        }
        page.has_more_after = more.has_more_after;
        page.next_after = more.next_after;
        page.thread.replies.extend(more.thread.replies);
    }
    Ok(page)
}

#[cfg(test)]
mod tests {
    use super::*;
    use stigmer_core::{MAX_CHANNEL_SEGMENTS, MAX_MESSAGE_CHARS, MAX_PRINCIPAL_CHARS};

    /// A page of a thread whose replies have seqs 2..=`last`, holding `seqs`.
    fn page(seqs: std::ops::RangeInclusive<u64>, last: u64) -> ThreadPage {
        let message = |seq: u64| {
            let id = format!("msg_{seq:024x}");
            serde_json::json!({"id": id, "board": "main", "channel": "eng", "thread_id":
                "msg_000000000000000000000001", "author": "a", "text": "t", "labels": [],
                "at_ms": 0, "seq": seq})
        };
        let (first, end) = (*seqs.start(), *seqs.end());
        let replies: Vec<_> = seqs.map(message).collect();
        let mut json = serde_json::json!({"root": message(1), "replies": replies,
            "has_more_after": end < last, "has_more_before": first > 2});
        if !replies_empty(&json) {
            json["next_after"] = Cursor::from_seq(end).to_string().into();
            json["prev_before"] = Cursor::from_seq(first).to_string().into();
        }
        serde_json::from_value(json).unwrap()
    }

    fn replies_empty(json: &serde_json::Value) -> bool {
        json["replies"].as_array().is_none_or(Vec::is_empty)
    }

    fn seqs(page: &ThreadPage) -> Vec<u64> {
        page.thread.replies.iter().map(|m| m.seq).collect()
    }

    #[test]
    fn read_all_pages_after_each_next_after_and_never_holds_more_than_max() {
        let mut asked = Vec::new();
        let whole = read_all(page(2..=4, 10), 3, 100, |after, limit| {
            asked.push((after.seq().unwrap(), limit));
            let from = after.seq().unwrap() + 1;
            Ok(page(from..=(from + u64::from(limit) - 1).min(10), 10))
        })
        .unwrap();
        assert_eq!(seqs(&whole), (2..=10).collect::<Vec<_>>());
        assert_eq!(asked, [(4, 3), (7, 3)]);
        assert!(!whole.has_more_after);

        // At the bound: the last page asks only for the room left, and the notes say where to go on.
        let mut asked = Vec::new();
        let capped = read_all(page(2..=4, 10), 3, 5, |after, limit| {
            asked.push((after.seq().unwrap(), limit));
            let from = after.seq().unwrap() + 1;
            Ok(page(from..=from + u64::from(limit) - 1, 10))
        })
        .unwrap();
        assert_eq!(asked, [(4, 2)]);
        assert_eq!(seqs(&capped), [2, 3, 4, 5, 6]);
        assert!(capped.has_more_after);
        let id = MessageId::new("msg_000000000000000000000001").unwrap();
        let resume = Cursor::from_seq(6);
        assert_eq!(capped.next_after, Some(resume.clone()));
        assert_eq!(
            page_notes(&id, &capped, true),
            format!(
                "\nstopped at 50000 replies, the most --all shows; go on with: stigmer thread \
                 {id} --all --after {resume}\n"
            )
        );
    }

    #[test]
    fn read_all_refuses_a_server_that_makes_no_progress() {
        let stuck = |answer: ThreadPage| {
            let mut calls = 0;
            let got = read_all(page(2..=3, 10), 2, 100, |_, _| {
                calls += 1;
                Ok(answer.clone())
            });
            (got.map(|p| seqs(&p)), calls)
        };
        let mut empty = page(4..=4, 10);
        empty.thread.replies.clear();
        (empty.next_after, empty.prev_before) = (None, None);
        let (got, calls) = stuck(empty);
        assert_eq!(calls, 1);
        let err = got.unwrap_err();
        assert_eq!(err.code, "internal");
        assert!(err.message().contains("no new replies after"), "{err:?}");
        // The same page again (the cursor not moving on) is no progress either.
        let (got, calls) = stuck(page(2..=3, 10));
        assert!(got.is_err());
        assert_eq!(calls, 1);
        let (got, _) = stuck(page(3..=4, 10));
        assert!(got.is_err(), "a page overlapping what is held");
    }

    #[test]
    fn hints_quote_the_core_limits() {
        let too_long = CoreError::TooLong {
            max: MAX_MESSAGE_CHARS,
        };
        assert_eq!(
            core_hint(&too_long),
            format!("shorten the text to at most {MAX_MESSAGE_CHARS} characters")
        );
        let labels_hint = format!("pass at most {MAX_LABELS} labels as --label key=value");
        let too_many = CoreError::TooManyLabels { max: MAX_LABELS };
        assert_eq!(core_hint(&too_many), labels_hint);
        assert_eq!(core_hint(&CoreError::BadLabel("x".into())), labels_hint);
        assert_eq!(
            core_hint(&CoreError::BadIdempotencyKey("x".into())),
            format!("keys are 1 to {MAX_IDEMPOTENCY_KEY_CHARS} characters of [A-Za-z0-9._:-]")
        );
    }

    #[test]
    fn name_and_channel_hints_quote_the_core_limits() {
        let bad_name = CoreError::BadPrincipal("Bad".into());
        assert_eq!(
            principal("Bad"),
            Err(CliError::invalid(
                &bad_name,
                format!("names are 1 to {MAX_PRINCIPAL_CHARS} characters of [a-z0-9._-]")
            ))
        );
        let bad_channel = CoreError::BadChannel("Bad".into());
        assert_eq!(
            channel("Bad"),
            Err(CliError::invalid(
                &bad_channel,
                format!(
                    "channels are 1 to {MAX_CHANNEL_SEGMENTS} segments of [a-z0-9._-] joined by /, for example eng/ops"
                )
            ))
        );
    }
}
