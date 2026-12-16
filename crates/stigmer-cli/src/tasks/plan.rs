//! `tasks create`: one task from TEXT and flags, or a batch from a plan file.
//!
//! A plan file is a JSON array of `{key, channel, text, labels, needs, for}` (only `text` is
//! required; `channel` defaults to `tasks`; `labels` as `"k=v"` strings, `needs` as keys of the
//! file or task ids). It is checked before any request; a refusal names the entry (counted from 1)
//! and the field, never the file's content. The shape is read by hand from a JSON value, since
//! serde's own messages quote the input.

use std::path::Path;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{Map, Value};
use stigmer_core::{
    check_text_and_labels, parse_labels, ChannelPath, IdempotencyKey, Label, MessageId, Principal,
    MAX_IDEMPOTENCY_KEY_CHARS,
};

use super::read::TasksResponse;
use super::view::emit_tasks;
use super::CreateArgs;
use crate::commands::{channel, message_id, parse_arg, principal};
use crate::ctx::Ctx;
use crate::exit::{CliError, Exit};
use crate::retry::retrying;

/// The channel of a task created without `--channel`.
pub(crate) const DEFAULT_CHANNEL: &str = "tasks";
/// How long create retries a network failure (with the same idempotency key).
const RETRY_FOR: Duration = Duration::from_secs(30);

/// The fields a plan entry may have.
const FIELDS: [&str; 6] = ["key", "channel", "text", "labels", "needs", "for"];

/// One entry of a plan file, as written.
struct PlanEntry {
    key: Option<String>,
    channel: Option<String>,
    text: String,
    labels: Vec<String>,
    needs: Vec<String>,
    assignee: Option<String>,
}

/// One task of the request body.
#[derive(Serialize, Debug, PartialEq, Eq)]
pub(crate) struct TaskInput {
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<String>,
    channel: ChannelPath,
    text: String,
    labels: Vec<Label>,
    needs: Vec<String>,
    #[serde(rename = "for", skip_serializing_if = "Option::is_none")]
    assignee: Option<Principal>,
}

#[derive(Serialize)]
pub(crate) struct CreateRequest {
    pub(crate) tasks: Vec<TaskInput>,
}

fn plan_error(message: String, next: &str) -> CliError {
    CliError::new(Exit::Invalid, "invalid_input", message, next)
}

const PLAN_HINT: &str = "a plan file is a JSON array of {key, channel, text, labels, needs, for}; \
only text is required; labels are \"k=v\" strings; run: stigmer tasks create --help";

/// Parses a plan file's bytes. Errors say where, never what.
pub(crate) fn parse_plan(raw: &[u8]) -> Result<Vec<TaskInput>, CliError> {
    let value: Value = serde_json::from_slice(raw).map_err(|e| {
        plan_error(
            format!(
                "plan file: not valid JSON (line {}, column {})",
                e.line(),
                e.column()
            ),
            PLAN_HINT,
        )
    })?;
    let Value::Array(entries) = value else {
        return Err(plan_error(
            "plan file: the top level is not a JSON array of entries".to_owned(),
            PLAN_HINT,
        ));
    };
    if entries.is_empty() {
        return Err(plan_error(
            "plan file: no tasks in it".to_owned(),
            PLAN_HINT,
        ));
    }
    entries
        .into_iter()
        .enumerate()
        .map(|(at, entry)| {
            plan_entry(entry).and_then(check_entry).map_err(|field| {
                plan_error(format!("plan file: entry {}: {field}", at + 1), PLAN_HINT)
            })
        })
        .collect()
}

/// An entry's fields by name and type; the error names the field, never its value.
fn plan_entry(value: Value) -> Result<PlanEntry, String> {
    let Value::Object(mut map) = value else {
        return Err("is not an object".to_owned());
    };
    if map.keys().any(|name| !FIELDS.contains(&name.as_str())) {
        return Err(format!("has a field other than {}", FIELDS.join(", ")));
    }
    Ok(PlanEntry {
        key: string(&mut map, "key")?,
        channel: string(&mut map, "channel")?,
        text: string(&mut map, "text")?.ok_or("text is missing")?,
        labels: strings(&mut map, "labels")?,
        needs: strings(&mut map, "needs")?,
        assignee: string(&mut map, "for")?,
    })
}

/// An optional string field; `null` or another type is refused.
fn string(map: &mut Map<String, Value>, name: &str) -> Result<Option<String>, String> {
    match map.remove(name) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(format!("{name} must be a string")),
    }
}

/// An optional array of strings; `null` or another type is refused.
fn strings(map: &mut Map<String, Value>, name: &str) -> Result<Vec<String>, String> {
    let wrong = || format!("{name} must be an array of strings");
    match map.remove(name) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .into_iter()
            .map(|item| match item {
                Value::String(s) => Ok(s),
                _ => Err(wrong()),
            })
            .collect(),
        Some(_) => Err(wrong()),
    }
}

/// An entry checked with stigmer-core's rules; the error names what is wrong in plain words.
fn check_entry(entry: PlanEntry) -> Result<TaskInput, String> {
    let raw = entry.channel.as_deref().unwrap_or(DEFAULT_CHANNEL);
    let channel = ChannelPath::new(raw.strip_suffix('/').unwrap_or(raw)).map_err(|_| {
        "channel is not a valid channel (segments of [a-z0-9._-] joined by /)".to_owned()
    })?;
    let labels = parse_labels(&entry.labels)
        .map_err(|_| "labels must be at most 32 \"k=v\" strings with valid keys and values")?;
    check_text_and_labels(&entry.text, &labels)
        .map_err(|_| "text must be 1 to 10000 characters, without NUL")?;
    let assignee = entry
        .assignee
        .as_deref()
        .map(Principal::new)
        .transpose()
        .map_err(|_| "for is not a valid name ([a-z0-9._-])".to_owned())?;
    Ok(TaskInput {
        key: entry.key,
        channel,
        text: entry.text,
        labels,
        needs: entry.needs,
        assignee,
    })
}

/// The one task TEXT and its flags describe, checked like a post.
fn single(args: &CreateArgs, text: &str) -> Result<TaskInput, CliError> {
    let channel = channel(args.channel.as_deref().unwrap_or(DEFAULT_CHANNEL))?;
    let labels = parse_labels(&args.labels)
        .map_err(|e| CliError::invalid(&e, "pass at most 32 labels as --label key=value"))?;
    check_text_and_labels(text, &labels).map_err(|e| {
        CliError::invalid(
            &e,
            "pass the brief as the TEXT argument, at most 10000 characters",
        )
    })?;
    let needs = args
        .needs
        .iter()
        .map(|raw| message_id(raw).map(|id| id.to_string()))
        .collect::<Result<_, _>>()?;
    Ok(TaskInput {
        key: None,
        channel,
        text: text.to_owned(),
        labels,
        needs,
        assignee: args.assignee.as_deref().map(principal).transpose()?,
    })
}

fn read_plan(path: &Path) -> Result<Vec<TaskInput>, CliError> {
    let raw = std::fs::read(path).map_err(|e| {
        CliError::new(
            Exit::Invalid,
            "invalid_input",
            format!("cannot read the plan file {}: {}", path.display(), e.kind()),
            "check the path given to --file",
        )
    })?;
    parse_plan(&raw)
}

/// `--key`, or a fresh key for this run, so a retry after a network failure never creates the
/// tasks twice.
pub(crate) fn idempotency_key(given: Option<&str>) -> Result<String, CliError> {
    match given {
        Some(raw) => parse_arg(
            raw,
            IdempotencyKey::new,
            &format!("keys are 1 to {MAX_IDEMPOTENCY_KEY_CHARS} characters of [A-Za-z0-9._:-]"),
        )
        .map(|_| raw.to_owned()),
        None => {
            let id = MessageId::generate().map_err(|e| CliError::invalid(&e, "retry"))?;
            Ok(format!("tasks-{}", id.as_str().trim_start_matches("msg_")))
        }
    }
}

/// `tasks create`: POST /tasks, retrying network failures for a while with the same key.
pub(crate) fn create(ctx: &Ctx, args: CreateArgs) -> Result<Exit, CliError> {
    let tasks = match (&args.file, &args.text) {
        (Some(path), _) => read_plan(path)?,
        (None, Some(text)) => vec![single(&args, text)?],
        (None, None) => {
            return Err(CliError::usage(
                "pass TEXT or --file",
                "run: stigmer tasks create --help",
            ))
        }
    };
    let key = idempotency_key(args.key.as_deref())?;
    let (client, _) = ctx.writer("create tasks")?;
    let url = client.board_route("tasks");
    let body = CreateRequest { tasks };
    let deadline = Instant::now().checked_add(RETRY_FOR);
    let created: Option<TasksResponse> = retrying(deadline, || {
        client.post_json_with(&url, &body, Some(&key), 0)
    })?;
    let created = created.ok_or_else(|| {
        CliError::new(
            Exit::Failure,
            "network",
            format!("could not reach the server for {}s", RETRY_FOR.as_secs()),
            format!("retry with --key {key}: the server then creates the tasks at most once"),
        )
    })?;
    emit_tasks(ctx, &created.tasks, "no tasks")?;
    Ok(Exit::Ok)
}
