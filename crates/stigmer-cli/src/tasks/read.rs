//! `tasks list`, `tasks show` and `tasks claim`.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use stigmer_core::task::Task;
use stigmer_core::{parse_labels, Cursor, Label, Message, ThreadPosition, MAX_WAIT_SECS};

use super::view::{emit_task, emit_tasks, now_ms, render_task};
use super::{ClaimArgs, Filter, ListArgs};
use crate::client::Client;
use crate::commands::{channel, message_id, principal};
use crate::ctx::Ctx;
use crate::exit::{CliError, Exit};
use crate::render::render_message;
use crate::wait::chunk_secs;

#[derive(Deserialize)]
pub(crate) struct TasksResponse {
    pub(crate) tasks: Vec<Task>,
}

#[derive(Deserialize)]
struct ClaimResponse {
    task: Option<Task>,
}

/// A filter's labels, checked by stigmer-core before any request.
fn labels(raw: &[String]) -> Result<Vec<Label>, CliError> {
    parse_labels(raw).map_err(|e| CliError::invalid(&e, "pass labels as --label key=value"))
}

/// `tasks list`: GET /tasks with the filters as query parameters.
pub(crate) fn list(ctx: &Ctx, args: ListArgs) -> Result<Exit, CliError> {
    let mut query: Vec<(&str, String)> = Vec::new();
    let states = if args.ready {
        vec!["ready".to_owned()]
    } else {
        args.state
    };
    query.extend(states.into_iter().map(|s| ("state", s)));
    if let Some(prefix) = args.filter.channel.as_deref().map(channel).transpose()? {
        query.push(("channel", prefix.to_string()));
    }
    for label in labels(&args.filter.labels)? {
        query.push(("label", format!("{}={}", label.key, label.value)));
    }
    if let Some(name) = args.assignee.as_deref().map(principal).transpose()? {
        query.push(("for", name.to_string()));
    }
    if let Some(limit) = args.limit {
        query.push(("limit", limit.to_string()));
    }
    if let Some(after) = args.after.as_deref().map(message_id).transpose()? {
        query.push(("after", after.to_string()));
    }
    let client = ctx.client()?;
    let listing: TasksResponse = client.get_query(&client.board_route("tasks"), &query)?;
    emit_tasks(ctx, &listing.tasks, "no tasks")?;
    Ok(Exit::Ok)
}

#[derive(Serialize)]
struct ShowOutput<'a> {
    task: &'a Task,
    root: &'a Message,
    replies: &'a [Message],
    has_more_before: bool,
    /// The cursor to read older replies with (`stigmer thread ID --before`); absent with no replies.
    #[serde(skip_serializing_if = "Option::is_none")]
    prev_before: Option<&'a Cursor>,
}

/// How many of a task's newest replies `tasks show` prints: its latest notes matter most.
const SHOW_REPLIES: u32 = 50;

/// `tasks show ID`: the task's block, then its brief and its newest replies, each framed.
pub(crate) fn show(ctx: &Ctx, id_arg: &str) -> Result<Exit, CliError> {
    let id = message_id(id_arg)?;
    let client = ctx.client()?;
    let task: Task = client.get(&client.board_route(&format!("tasks/{id}")))?;
    let page = client.thread_page(&id, &ThreadPosition::Latest, Some(SHOW_REPLIES))?;
    let thread = &page.thread;
    let mut text = render_task(&task, now_ms());
    text.push('\n');
    text.push_str(&render_message(&thread.root));
    text.push('\n');
    if page.has_more_before {
        text.push_str(&format!(
            "\nshowing the newest {SHOW_REPLIES} replies; see them all with: stigmer thread {id} --all\n"
        ));
    }
    for message in &thread.replies {
        text.push('\n');
        text.push_str(&render_message(message));
        text.push('\n');
    }
    let output = ShowOutput {
        task: &task,
        root: &thread.root,
        replies: &thread.replies,
        has_more_before: page.has_more_before,
        prev_before: page.prev_before.as_ref(),
    };
    ctx.emit(&output, &text)?;
    Ok(Exit::Ok)
}

#[derive(Serialize)]
struct ClaimFilter {
    #[serde(skip_serializing_if = "Option::is_none")]
    channel: Option<String>,
    labels: Vec<Label>,
}

#[derive(Serialize)]
struct ClaimRequest {
    filter: ClaimFilter,
    #[serde(skip_serializing_if = "Option::is_none")]
    lease_seconds: Option<u64>,
    wait_seconds: u64,
}

/// `tasks claim`: claims the oldest matching ready task, waiting up to `--wait` in requests
/// of at most `MAX_WAIT_SECS`. Nothing within the wait is exit 3, like a wait that times out.
pub(crate) fn claim(ctx: &Ctx, args: ClaimArgs) -> Result<Exit, CliError> {
    let (client, _) = ctx.writer("claim")?;
    let claimed = claim_next(
        ctx.who.as_deref(),
        &client,
        args.filter,
        args.lease,
        args.wait,
        &|| false,
    )?;
    let Some((task, _)) = claimed else {
        return Err(nothing_to_claim(args.wait));
    };
    let heading = format!("claimed {} with epoch {}\n", task.id, task.claim_epoch);
    emit_task(ctx, &heading, &task)?;
    Ok(Exit::Ok)
}

/// Claims the oldest ready task that matches `filter` with `client` as `who`, waiting up to
/// `wait`, with the moment its claim request was sent; `None` when none came, or once `stop`
/// says so (it is asked before each request). A claim cut off after sending is never retried.
pub(crate) fn claim_next(
    who: Option<&str>,
    client: &Client,
    filter: Filter,
    lease: Option<u64>,
    wait: Duration,
    stop: &dyn Fn() -> bool,
) -> Result<Option<(Task, Instant)>, CliError> {
    let Filter {
        channel: c,
        labels: l,
    } = filter;
    let filter = ClaimFilter {
        channel: c
            .as_deref()
            .map(channel)
            .transpose()?
            .map(|p| p.to_string()),
        labels: labels(&l)?,
    };
    let url = client.board_route("tasks/claim");
    let mut request = ClaimRequest {
        filter,
        lease_seconds: lease,
        wait_seconds: 0,
    };
    let deadline = Instant::now().checked_add(wait);
    claim_loop(deadline, stop, |secs| {
        request.wait_seconds = secs;
        let sent = Instant::now();
        let answer: Result<ClaimResponse, _> = client.post_json_with(&url, &request, None, secs);
        answer
            .map(|a| a.task.map(|task| (task, sent)))
            .map_err(|e| maybe_claimed(e, who))
    })
}

/// Calls `attempt` with the seconds the server may wait (rounded up, at most
/// `MAX_WAIT_SECS`) until it returns a task or `deadline` passes; without a deadline (a wait
/// too long for the clock) it never gives up. Gives up at once when `stop` says so.
pub(crate) fn claim_loop<T>(
    deadline: Option<Instant>,
    stop: &dyn Fn() -> bool,
    mut attempt: impl FnMut(u64) -> Result<Option<T>, CliError>,
) -> Result<Option<T>, CliError> {
    loop {
        if stop() {
            return Ok(None);
        }
        let secs = match deadline {
            Some(deadline) => chunk_secs(deadline.saturating_duration_since(Instant::now())),
            None => MAX_WAIT_SECS,
        };
        if let Some(found) = attempt(secs)? {
            return Ok(Some(found));
        }
        if secs == 0 || deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            return Ok(None);
        }
    }
}

/// A claim whose connection failed once the request may have reached the server (anything but a
/// refused connection), or that a server or proxy answered with an error that may pass (a 5xx;
/// a 429 is a refusal before any work), may have claimed a task. Saying so plainly matters
/// because the CLI does not retry on purpose: a retry could claim a second task while the first
/// sits held until its lease ends.
pub(crate) fn maybe_claimed(err: CliError, who: Option<&str>) -> CliError {
    if !err.may_have_taken_effect() {
        return err;
    }
    let name = who.unwrap_or("<your name>");
    CliError::new(
        err.exit,
        err.code,
        format!(
            "{}; the claim may have succeeded, and it was not retried on purpose (a retry could \
             claim a second task)",
            err.message()
        ),
        format!(
            "check with: stigmer tasks list --state claimed (look for \"claimed by: {name}\"), \
             or let the lease end and the task go back to ready"
        ),
    )
}

/// Exit 3 with the `timeout` code, as a wait that saw nothing.
pub(crate) fn nothing_to_claim(wait: Duration) -> CliError {
    CliError::new(
        Exit::Timeout,
        "timeout",
        format!("no task to claim within {}s", wait.as_secs()),
        "try again later, or wait longer with --wait 10m",
    )
}
