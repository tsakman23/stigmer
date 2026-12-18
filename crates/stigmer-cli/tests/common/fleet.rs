//! A fleet for the M3 exit tests: one SQLite stigmerd, or two stigmerd processes on one Postgres
//! schema, each sweeping task leases every second, plus the CLI as every person and agent.
//! Local mode names callers with `--as`; network mode uses tokens from invites.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use stigmer_core::BoardId;
use stigmer_store::Store;
use stigmer_store_sqlite::SqliteStore;

use super::pg::{block_on, PgDb, URL_VAR};
use super::{bin, finish, CliUser, Collected, Guard, Run, RUN_TIMEOUT, STARTUP_TIMEOUT};

/// Every server sweeps overdue leases this often, so an expiry shows within a second of its due.
const SWEEP_SECONDS: &str = "1";

/// One `stigmerd serve` on a loopback port.
pub struct Server {
    guard: Option<Guard>,
    pub url: String,
    pub stderr: Collected,
}

/// Starts `stigmerd serve` with what `configure` adds (where the data is) and waits for its
/// listening line.
fn serve(configure: impl FnOnce(&mut Command)) -> Server {
    let mut cmd = Command::new(bin("stigmerd"));
    cmd.env_remove(URL_VAR).args([
        "serve",
        "--bind",
        "127.0.0.1:0",
        "--task-sweep-seconds",
        SWEEP_SECONDS,
    ]);
    configure(&mut cmd);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut guard = Guard::spawn(&mut cmd);
    let (stdout, stderr) = (Collected::default(), Collected::default());
    stdout.drain(guard.0.stdout.take().expect("piped stdout"));
    stderr.drain(guard.0.stderr.take().expect("piped stderr"));
    let deadline = Instant::now() + STARTUP_TIMEOUT;
    let line = loop {
        if let Some((line, _)) = stdout.text().split_once('\n') {
            break line.to_owned();
        }
        assert!(
            Instant::now() < deadline,
            "no listening line within {STARTUP_TIMEOUT:?}; stderr: {}",
            stderr.text()
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let addr = line
        .strip_prefix("listening on http://")
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("unexpected first line: {line:?}"));
    Server {
        guard: Some(guard),
        url: format!("http://{addr}"),
        stderr,
    }
}

/// Network mode's secrets, printed once by `stigmerd admin enable-auth`.
pub struct Secrets {
    pub main_invite: String,
}

pub struct Fleet {
    // Fields drop in order: the servers stop before the schema and role are dropped.
    pub servers: Vec<Server>,
    /// The one CLI home of local mode (callers are named with `--as`).
    pub user: CliUser,
    pub secrets: Option<Secrets>,
    dir: tempfile::TempDir,
    db: Option<PgDb>,
}

/// The value after `prefix` on the first line that starts with it.
fn value(text: &str, prefix: &str) -> String {
    text.lines()
        .find_map(|line| line.strip_prefix(prefix))
        .unwrap_or_else(|| panic!("no {prefix:?} line"))
        .to_owned()
}

impl Fleet {
    /// One server on a fresh SQLite data directory.
    pub fn sqlite(network: bool) -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let data = dir.path().join("data");
        let mut secrets = None;
        if network {
            let mut cmd = Command::new(bin("stigmerd"));
            cmd.args(["admin", "enable-auth", "--data-dir"]).arg(&data);
            secrets = Some(enable_auth(cmd));
        }
        let server = serve(|cmd| {
            cmd.arg("--data-dir").arg(&data);
        });
        Self {
            servers: vec![server],
            user: CliUser::new(),
            secrets,
            dir,
            db: None,
        }
    }

    /// Two servers on one fresh Postgres schema, or `None` (after a loud skip) without one.
    pub fn postgres(test: &str, network: bool) -> Option<Self> {
        let db = PgDb::create(test)?;
        let migrate = finish(Guard::spawn(&mut admin(&db, &["migrate"])), RUN_TIMEOUT);
        assert_eq!(migrate.code, 0, "{migrate:?}");
        let secrets = network.then(|| enable_auth(admin(&db, &["enable-auth"])));
        let servers = (0..2)
            .map(|_| {
                serve(|cmd| {
                    cmd.env(URL_VAR, db.url());
                })
            })
            .collect();
        Some(Self {
            servers,
            user: CliUser::new(),
            secrets,
            dir: tempfile::tempdir().expect("temp dir"),
            db: Some(db),
        })
    }

    /// The server a caller numbered `n` talks to: callers are spread over the servers.
    pub fn url(&self, n: usize) -> &str {
        &self.servers[n % self.servers.len()].url
    }

    /// A scratch file path (plan files, logs, pid files).
    pub fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// `stigmer --url <server n> --as <who> <args>`, in local mode.
    pub fn args<'a>(&'a self, n: usize, who: &'a str, args: &[&'a str]) -> Vec<&'a str> {
        let mut all = vec!["--url", self.url(n), "--as", who];
        all.extend_from_slice(args);
        all
    }

    pub fn cli(&self, n: usize, who: &str, args: &[&str]) -> Run {
        self.user.run(&self.args(n, who, args))
    }

    /// Like `cli`, started and not awaited.
    pub fn spawn(&self, n: usize, who: &str, args: &[&str]) -> Guard {
        Guard::spawn(&mut self.user.cmd(&self.args(n, who, args)))
    }

    /// Like `spawn`, behind a gate: the process appends a line to `ready`, waits until `gate`
    /// exists, then becomes the CLI with the same arguments and environment.
    pub fn spawn_gated(
        &self,
        n: usize,
        who: &str,
        args: &[&str],
        ready: &Path,
        gate: &Path,
    ) -> Guard {
        const GATE: &str =
            r#"echo up >> "$1"; while [ ! -e "$2" ]; do sleep 0.01; done; shift 2; exec "$@""#;
        let cli = self.user.cmd(&self.args(n, who, args));
        let mut cmd = Command::new("sh");
        cmd.args(["-c", GATE, "sh"])
            .arg(ready)
            .arg(gate)
            .arg(cli.get_program())
            .args(cli.get_args())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (key, value) in cli.get_envs() {
            match value {
                Some(value) => cmd.env(key, value),
                None => cmd.env_remove(key),
            };
        }
        Guard::spawn(&mut cmd)
    }

    /// Every event of board main, in log order, as `tail --json` prints them.
    pub fn events(&self) -> Vec<serde_json::Value> {
        let run = self.cli(0, "auditor", &["--json", "tail", "--timeout", "1s"]);
        assert_eq!(run.code, 0, "{run:?}");
        run.stdout
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("an event line"))
            .map(|item| item["event"].clone())
            .collect()
    }

    /// Stops every server and checks board `board`'s hash chain with the store's own
    /// `verify_chain`, on the database itself. Returns how many events it checked.
    pub fn verify_chain(&mut self, board: &str) -> u64 {
        for server in &mut self.servers {
            drop(server.guard.take());
        }
        let board = BoardId::new(board).expect("board id");
        let report = block_on(async {
            match &self.db {
                Some(db) => db.store().await.verify_chain(&board).await,
                None => {
                    let path = self.dir.path().join("data").join("stigmer.db");
                    SqliteStore::open(&path)
                        .await
                        .expect("open the database")
                        .verify_chain(&board)
                        .await
                }
            }
        })
        .expect("verify chain");
        assert!(report.valid, "{report:?}");
        report.checked
    }
}

/// `stigmerd admin <args>` on `db`, the URL from the environment.
fn admin(db: &PgDb, args: &[&str]) -> Command {
    let mut cmd = Command::new(bin("stigmerd"));
    cmd.arg("admin")
        .args(args)
        .env(URL_VAR, db.url())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn enable_auth(mut cmd: Command) -> Secrets {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let run = finish(Guard::spawn(&mut cmd), RUN_TIMEOUT);
    assert_eq!(run.code, 0, "enable-auth failed: {}", run.stderr);
    Secrets {
        main_invite: value(&run.stdout, "main admin invite: "),
    }
}

/// Polls `check` until it returns a value, failing the test after `within`.
pub fn until<T>(what: &str, within: Duration, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + within;
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(Instant::now() < deadline, "never: {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}
