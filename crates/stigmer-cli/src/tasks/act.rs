//! The actions on one task: heartbeat, complete, fail, release, block, unblock, cancel, assign.

use serde_json::{Map, Value};
use stigmer_core::task::Task;

use super::view::emit_task;
use super::Finish;
use crate::commands::{message_id, principal};
use crate::ctx::Ctx;
use crate::exit::{CliError, Exit};

/// An action and the body fields it sends.
pub(crate) enum Verb {
    Heartbeat {
        epoch: u64,
        lease: Option<u64>,
    },
    /// Complete, fail or release (`name`).
    Finish {
        name: &'static str,
        epoch: u64,
        note: Option<String>,
    },
    Block {
        epoch: u64,
        reason: String,
        note: Option<String>,
    },
    Unblock {
        note: Option<String>,
    },
    Cancel,
    /// `None` clears the assignee.
    Assign {
        to: Option<String>,
    },
}

impl Verb {
    /// The route's action name and its JSON body.
    pub(crate) fn request(self) -> Result<(&'static str, Value), CliError> {
        let mut body = Map::new();
        let mut put = |name: &str, value: Value| {
            body.insert(name.to_owned(), value);
        };
        let name = match self {
            Verb::Heartbeat { epoch, lease } => {
                put("epoch", epoch.into());
                if let Some(secs) = lease {
                    put("lease_seconds", secs.into());
                }
                "heartbeat"
            }
            Verb::Finish { name, epoch, note } => {
                put("epoch", epoch.into());
                if let Some(note) = note {
                    put("note", note.into());
                }
                name
            }
            Verb::Block {
                epoch,
                reason,
                note,
            } => {
                put("epoch", epoch.into());
                put("reason", reason.into());
                if let Some(note) = note {
                    put("note", note.into());
                }
                "block"
            }
            Verb::Unblock { note } => {
                if let Some(note) = note {
                    put("note", note.into());
                }
                "unblock"
            }
            Verb::Cancel => "cancel",
            Verb::Assign { to } => {
                let to = to.as_deref().map(principal).transpose()?;
                put("to", to.map_or(Value::Null, |p| p.as_str().into()));
                "assign"
            }
        };
        Ok((name, Value::Object(body)))
    }
}

pub(crate) fn finish(ctx: &Ctx, name: &'static str, args: Finish) -> Result<Exit, CliError> {
    let verb = Verb::Finish {
        name,
        epoch: args.epoch.epoch,
        note: args.note.note,
    };
    act(ctx, &args.id, verb)
}

/// `tasks <action> ID ...`: one request; prints the task as it is afterwards.
pub(crate) fn act(ctx: &Ctx, id_arg: &str, verb: Verb) -> Result<Exit, CliError> {
    let id = message_id(id_arg)?;
    let (name, body) = verb.request()?;
    let (client, _) = ctx.writer(name)?;
    let url = client.board_route(&format!("tasks/{id}/{name}"));
    let task: Task = client.post_json(&url, &body)?;
    emit_task(ctx, &format!("{name} {id}: ok\n"), &task)?;
    Ok(Exit::Ok)
}
