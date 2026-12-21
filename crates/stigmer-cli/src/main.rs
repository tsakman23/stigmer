//! stigmer: the command-line client of a Stigmer board, for people and coding agents.

mod account;
mod client;
mod commands;
mod ctx;
mod exit;
mod logins;
mod manage;
mod neterr;
mod render;
mod retry;
mod tasks;
mod tls;
mod wait;

use std::process::ExitCode;
use std::time::Duration;

use clap::error::ErrorKind;
use clap::{Parser, Subcommand};
use stigmer_core::{
    CHANNEL_LIST_DEFAULT_LIMIT, CHANNEL_LIST_MAX_LIMIT, INVITE_PREFIX, TOKEN_PREFIX,
};

use crate::commands::WriteArgs;
use crate::ctx::{server_url, Ctx};
use crate::exit::{CliError, Exit};
use crate::wait::FeedArgs;

/// Shown at the end of `--help`.
const EXIT_CODES: &str = "\
Exit codes:
  0  ok
  1  failure: network or server error, conflict, archived board, a bad login file, or a
     task refusal (task_claimed, stale_claim: your claim ended, wrong_state)
  2  usage: a wrong command line, or a credential refused over plain http
  3  wait timed out, or tasks claim found no task within --wait
  4  not found (an unknown id, or a board your credential cannot see)
  5  invalid input
  6  unauthorized: no valid token; run stigmer join or stigmer login
  7  forbidden: your role cannot do this (needs_human: only a person can)
  8  rate limited: wait the seconds shown, then retry

Retries: tail, wait and tasks create retry a server that is restarting or busy (HTTP 408, 429,
502, 503 or 504, after any Retry-After up to 5 minutes), printing only the status; tail and
tasks create also retry a lost connection. tail retries these without end, but a plain server
error (500) is retried 3 times, then tail stops (exit 1). Refusals (other 4xx) and claims are
never retried.

Credentials: STIGMER_TOKEN, else the login saved by join or login for --url and --board.";

#[derive(Parser)]
#[command(
    name = "stigmer",
    version,
    about = "Post, read and wait on a Stigmer board",
    after_help = EXIT_CODES
)]
struct Cli {
    /// Your name on the board; required to post or reply.
    #[arg(long = "as", env = "STIGMER_AS", global = true, value_name = "NAME")]
    who: Option<String>,
    /// Base URL of the server. A user name, password, query or fragment in it is dropped.
    #[arg(
        long,
        env = "STIGMER_URL",
        global = true,
        default_value = "http://127.0.0.1:7878"
    )]
    url: String,
    /// The board to use.
    #[arg(
        long,
        env = "STIGMER_BOARD",
        global = true,
        default_value = "main",
        value_name = "NAME"
    )]
    board: String,
    /// Extra CA certificates (PEM) to trust for https, besides the usual public roots.
    #[arg(long, env = "STIGMER_CA_CERT", global = true, value_name = "FILE")]
    ca_cert: Option<std::path::PathBuf>,
    /// Allow sending a credential over plain http to a host that is not loopback.
    #[arg(long, global = true)]
    insecure: bool,
    /// Print one JSON object instead of text.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Start a thread in a channel; prints its id and event position (not a resume cursor).
    Post {
        channel: String,
        text: String,
        #[command(flatten)]
        write: WriteFlags,
    },
    /// Reply in a thread; prints its id and event position (not a resume cursor).
    Reply {
        /// Thread id (msg_...).
        thread: String,
        text: String,
        #[command(flatten)]
        write: WriteFlags,
    },
    /// List threads under a channel prefix.
    Read {
        /// Channel prefix, for example eng or eng/ops.
        prefix: String,
    },
    /// List the channels that hold threads, latest activity first.
    Channels {
        /// Only channels under this prefix, for example eng or eng/ops.
        #[arg(long)]
        prefix: Option<String>,
        #[arg(long, value_name = "N", help = channel_limit_help())]
        limit: Option<u32>,
    },
    /// Show a thread, every message framed as untrusted data: its first 1,000 replies, or the
    /// part the flags pick; the output says where more replies are.
    Thread {
        /// Thread id (msg_...).
        id: String,
        /// Every reply, page after page; stops once it holds 50,000 and prints where to go on.
        #[arg(long, conflicts_with_all = ["before", "latest"])]
        all: bool,
        /// Replies per page, 1 to 1000 (default 1000).
        #[arg(long, value_name = "N", conflicts_with = "latest")]
        limit: Option<u32>,
        /// Only replies after this cursor (from a hint, --json's next_after, or wait).
        #[arg(long, value_name = "CURSOR", conflicts_with_all = ["before", "latest"])]
        after: Option<String>,
        /// Only the replies just before this cursor (--json's prev_before).
        #[arg(long, value_name = "CURSOR", conflicts_with = "latest")]
        before: Option<String>,
        /// Only the newest N replies (1 to 1000).
        #[arg(long, value_name = "N")]
        latest: Option<u32>,
    },
    /// Block until a matching event arrives; prints it, a cursor and a resume command.
    Wait {
        #[command(flatten)]
        feed: FeedFlags,
        /// Give up after this long (30s, 5m, 1h or plain seconds); exit 3.
        #[arg(long, default_value = "5m", value_parser = wait::parse_timeout)]
        timeout: Duration,
    },
    /// Redeem an invite: creates your name on its board and saves the token (never printed).
    ///
    /// Never retried: if the connection drops after the request was sent, the invite may be
    /// spent, and the error says what to ask a board admin.
    Join {
        /// The invite (stgi1_...), as given by a board admin.
        invite: String,
    },
    /// Save a token read from stdin (one line) after checking it with the server.
    Login {
        /// Save it as the instance-admin login (the token from stigmerd admin enable-auth).
        #[arg(long)]
        instance: bool,
    },
    /// Show who the saved login (or STIGMER_TOKEN) is.
    Whoami,
    /// Boards on this server.
    Boards {
        #[command(subcommand)]
        command: manage::BoardsCommand,
    },
    /// Members of --board.
    Members {
        #[command(subcommand)]
        command: manage::MembersCommand,
    },
    /// Invites into --board.
    Invite {
        #[command(subcommand)]
        command: manage::InviteCommand,
    },
    /// Tokens of --board.
    Token {
        #[command(subcommand)]
        command: manage::TokenCommand,
    },
    /// The board's tasks: create, list, show, claim and act on them.
    #[command(after_help = tasks::help::TASKS)]
    Tasks {
        #[command(subcommand)]
        command: tasks::TasksCommand,
    },
    /// Print matching events as they arrive (one JSON object per line with --json).
    Tail {
        #[command(flatten)]
        feed: FeedFlags,
        /// Stop after this long (30s, 5m, 1h or plain seconds); runs until killed if unset.
        #[arg(long, value_parser = wait::parse_timeout)]
        timeout: Option<Duration>,
    },
}

/// Help for `channels --limit`, built from the core limits so the numbers cannot drift.
fn channel_limit_help() -> String {
    format!(
        "At most this many channels (the server allows 1 to {CHANNEL_LIST_MAX_LIMIT}; \
         default {CHANNEL_LIST_DEFAULT_LIMIT})"
    )
}

#[derive(clap::Args)]
struct FeedFlags {
    /// Only events under this channel prefix.
    #[arg(long)]
    channel: Option<String>,
    /// Only events in this thread.
    #[arg(long)]
    thread: Option<String>,
    /// Only events whose message has this key=value label.
    #[arg(long, value_name = "KEY=VALUE")]
    label: Option<String>,
    /// Start after this cursor, as printed by wait or tail (never the event: line of post or reply).
    #[arg(long, value_name = "CURSOR")]
    after: Option<String>,
    /// Skip existing history: only events posted after the server receives this request.
    #[arg(long, conflicts_with = "after")]
    from_now: bool,
}

impl From<FeedFlags> for FeedArgs {
    fn from(flags: FeedFlags) -> Self {
        Self {
            channel: flags.channel,
            thread: flags.thread,
            label: flags.label,
            after: flags.after,
            from_now: flags.from_now,
        }
    }
}

#[derive(clap::Args)]
struct WriteFlags {
    /// A key=value label; repeat for more.
    #[arg(long = "label", value_name = "KEY=VALUE")]
    labels: Vec<String>,
    /// Idempotency key: retrying with the same key returns the first result.
    #[arg(long)]
    key: Option<String>,
}

impl WriteFlags {
    fn with_text(self, text: String) -> WriteArgs {
        WriteArgs {
            text,
            labels: self.labels,
            key: self.key,
        }
    }
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(err) => return usage_failure(&err),
    };
    let json = cli.json;
    let outcome = commands::board_id(&cli.board).and_then(|board| {
        let tls = tls::tls_config(cli.ca_cert.as_deref())?;
        let ctx = Ctx {
            tls,
            url: server_url(&cli.url)?,
            who: cli.who,
            json,
            board,
            insecure: cli.insecure,
            env_token: env_token(),
            logins_path: logins::default_path(),
        };
        run(&ctx, cli.command)
    });
    match outcome {
        Ok(exit) => exit.into(),
        Err(err) => {
            err.print(json);
            err.exit.into()
        }
    }
}

fn run(ctx: &Ctx, command: Command) -> Result<Exit, CliError> {
    match command {
        Command::Post {
            channel,
            text,
            write,
        } => commands::post(ctx, &channel, write.with_text(text)),
        Command::Reply {
            thread,
            text,
            write,
        } => commands::reply(ctx, &thread, write.with_text(text)),
        Command::Read { prefix } => commands::read(ctx, &prefix),
        Command::Channels { prefix, limit } => commands::channels(ctx, prefix.as_deref(), limit),
        Command::Thread {
            id,
            all,
            limit,
            after,
            before,
            latest,
        } => commands::thread(
            ctx,
            &id,
            commands::ThreadArgs {
                all,
                limit,
                after,
                before,
                latest,
            },
        ),
        Command::Wait { feed, timeout } => wait::wait(ctx, feed.into(), timeout),
        Command::Tail { feed, timeout } => wait::tail(ctx, feed.into(), timeout),
        Command::Join { invite } => account::join(ctx, &invite),
        Command::Login { instance } => account::login(ctx, instance),
        Command::Whoami => account::whoami(ctx),
        Command::Boards { command } => manage::boards(ctx, command),
        Command::Members { command } => manage::members(ctx, command),
        Command::Invite { command } => manage::invite(ctx, command),
        Command::Token { command } => manage::token(ctx, command),
        Command::Tasks { command } => tasks::run(ctx, command),
    }
}

/// `STIGMER_TOKEN` when set and not empty. A value that is not UTF-8 is kept as an empty
/// string, which fails the token check rather than being ignored.
fn env_token() -> Option<String> {
    match std::env::var("STIGMER_TOKEN") {
        Ok(token) if token.is_empty() => None,
        Ok(token) => Some(token),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => Some(String::new()),
    }
}

/// clap quotes the offending argument, which could be a token typed where it does not belong
/// (tokens are never taken as arguments): every argument shaped like a credential is masked.
fn redact_credentials(message: &str) -> String {
    let mut message = message.to_owned();
    for arg in std::env::args_os() {
        let arg = arg.to_string_lossy();
        let secret = arg.trim();
        if [TOKEN_PREFIX, INVITE_PREFIX]
            .iter()
            .any(|p| secret.starts_with(p))
        {
            message = message.replace(secret, "<redacted credential>");
        }
    }
    message
}

/// Help and version go to stdout with exit 0; anything else clap rejects is exit 2.
fn usage_failure(err: &clap::Error) -> ExitCode {
    if matches!(
        err.kind(),
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
    ) {
        // Nothing useful is left to do if stdout cannot be written.
        let _ = err.print();
        return ExitCode::SUCCESS;
    }
    // clap's message is the paragraph before the usage block, sometimes over several lines.
    let rendered = err.to_string();
    let paragraph: Vec<&str> = rendered
        .lines()
        .take_while(|line| !line.trim().is_empty())
        .map(str::trim)
        .collect();
    let joined = paragraph.join(" ");
    let message = match err.kind() {
        // clap renders the whole help here; its first line is the about text.
        ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand => "a command is required",
        _ => joined.strip_prefix("error: ").unwrap_or(&joined),
    };
    // Parsing failed, so --json is looked for in the raw arguments.
    let json = std::env::args_os().any(|arg| arg == "--json");
    CliError::usage(redact_credentials(message), "run: stigmer --help").print(json);
    Exit::Usage.into()
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn channels_limit_help_quotes_the_core_limits() {
        let command = Cli::command();
        let channels = command.find_subcommand("channels").unwrap();
        let limit = channels
            .get_arguments()
            .find(|arg| arg.get_id() == "limit")
            .unwrap();
        let help = limit.get_help().unwrap().to_string();
        assert_eq!(
            help,
            format!(
                "At most this many channels (the server allows 1 to {CHANNEL_LIST_MAX_LIMIT}; \
                 default {CHANNEL_LIST_DEFAULT_LIMIT})"
            )
        );
        assert!(help.contains("1 to 500; default 200"), "{help}");
    }
}
