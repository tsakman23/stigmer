//! The M2 exit tests: two real stigmerd processes serving TLS from one test CA share one
//! Postgres schema. A wait on replica A wakes on a post through replica B by NOTIFY alone; a
//! member token issued through A is accepted and revoked through B; killing B mid-wait leaves A
//! serving with every acknowledged post present and the hash chain valid; the database password
//! never shows in either replica's output or process listing. The M1 exit tests (e2e_m1.rs) keep
//! running unchanged on SQLite.
//!
//! Every test here needs the test database, so they live in `with_postgres`, which CI's `check`
//! job skips and its `postgres` job runs (see `common::pg`).

mod common;

mod with_postgres {
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use stigmer_core::{parse_secret, BoardId, SecretKind};
    use stigmer_store::Store;

    use super::common::fixtures::{fake_token, saved_token};
    use super::common::pg::{block_on, PgDb, URL_VAR};
    use super::common::tls::TlsFiles;
    use super::common::{
        bin, finish, CliUser, Collected, Guard, Run, RUN_TIMEOUT, STARTUP_TIMEOUT,
    };

    const BOARD: &str = "research";
    /// The replicas' safety poll, at its largest: a wake within `WAKE_BOUND` of the post cannot
    /// have come from the poll, only from Postgres NOTIFY. The server exposes no cheap signal of
    /// its poll interval, so this proof rests on stigmerd's unit test
    /// `backend::tests::the_poll_interval_flag_reaches_the_store_options`, which fails if the flag
    /// is accepted but ignored (the 2 s default would then wake the waits here in time).
    const POLL_INTERVAL_MS: &str = "60000";
    /// How long after a post its wake may take. Well below the poll interval.
    const WAKE_BOUND: Duration = Duration::from_secs(10);
    /// Upper bound for a condition the test waits on (never a sleep to synchronise).
    const CONDITION_BOUND: Duration = Duration::from_secs(10);
    /// The CLI's own wait timeout: longer than any bound above, so a wait that ends early woke.
    const WAIT_TIMEOUT: &str = "120s";
    const UNAUTHORIZED_HINT: &str = "next: run stigmer join <invite> --as <name> or stigmer login";

    /// Where a replica reads its database URL from.
    enum UrlFrom {
        Environment,
        File(PathBuf),
    }

    /// One `stigmerd serve` on the shared schema, serving TLS on an ephemeral loopback port.
    struct Replica {
        guard: Option<Guard>,
        pid: u32,
        url: String,
        stdout: Collected,
        stderr: Collected,
    }

    impl Replica {
        fn start(db: &PgDb, tls: &TlsFiles, from: &UrlFrom) -> Self {
            let mut cmd = Command::new(bin("stigmerd"));
            cmd.env_remove(URL_VAR)
                .args(["serve", "--bind", "127.0.0.1:0", "--tls-cert"])
                .arg(&tls.cert)
                .arg("--tls-key")
                .arg(&tls.key)
                .args(["--db-poll-interval-ms", POLL_INTERVAL_MS])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            match from {
                UrlFrom::Environment => {
                    cmd.env(URL_VAR, db.url());
                }
                UrlFrom::File(path) => {
                    cmd.arg("--database-url-file").arg(path);
                }
            }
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
                .strip_prefix("listening on https://")
                .and_then(|rest| rest.split_whitespace().next())
                .unwrap_or_else(|| panic!("unexpected first line: {line:?}"));
            Self {
                pid: guard.0.id(),
                guard: Some(guard),
                url: format!("https://{addr}"),
                stdout,
                stderr,
            }
        }

        /// SIGKILL (the guard's kill), with no chance to finish anything in flight.
        fn kill(&mut self) {
            drop(self.guard.take());
        }

        /// The replica's command line as `ps` shows it to anyone on the machine.
        fn process_listing(&self) -> String {
            let out = Command::new("ps")
                .args(["-ww", "-o", "args=", "-p", &self.pid.to_string()])
                .output()
                .expect("run ps");
            let listing = String::from_utf8_lossy(&out.stdout).into_owned();
            assert!(listing.contains("serve"), "no such process: {listing:?}");
            listing
        }
    }

    /// One CLI user (its own HOME and config) that talks to either replica, trusting the test CA.
    struct User {
        cli: CliUser,
        ca: PathBuf,
    }

    impl User {
        fn new(ca: &Path) -> Self {
            Self {
                cli: CliUser::new(),
                ca: ca.to_owned(),
            }
        }

        fn args<'a>(&'a self, at: &'a Replica, board: &'a str, args: &[&'a str]) -> Vec<&'a str> {
            let ca = self.ca.to_str().expect("utf-8 temp path");
            let mut all = vec!["--url", at.url.as_str(), "--ca-cert", ca, "--board", board];
            all.extend_from_slice(args);
            all
        }

        fn run(&self, at: &Replica, args: &[&str]) -> Run {
            self.cli.run(&self.args(at, BOARD, args))
        }

        fn run_env(&self, at: &Replica, args: &[&str], env: &[(&str, &str)]) -> Run {
            self.cli.run_env(&self.args(at, BOARD, args), env)
        }

        fn spawn(&self, at: &Replica, args: &[&str]) -> Guard {
            Guard::spawn(&mut self.cli.cmd(&self.args(at, BOARD, args)))
        }

        /// Logs in at `at` with a token read from stdin, for `board` or (with `--instance`) the
        /// instance; login checks the token with whoami first.
        fn login(&self, at: &Replica, board: &str, extra: &[&str], token: &str) -> Run {
            let mut args = vec!["login"];
            args.extend_from_slice(extra);
            self.cli
                .run_stdin(&self.args(at, board, &args), &format!("{token}\n"))
        }

        /// The board token join or login saved.
        fn token(&self) -> String {
            saved_token(&self.cli, &format!("board:{BOARD}"))
        }

        /// Posts in `channel` through `at` and returns the new message id.
        fn post(&self, at: &Replica, channel: &str, text: &str) -> String {
            let posted = self.run(at, &["post", channel, text]);
            assert_eq!(posted.code, 0, "{posted:?}");
            message_id(&posted)
        }

        /// `wait` from the board head on arrival, in its own process.
        fn spawn_wait(&self, at: &Replica, channel: &str) -> Guard {
            self.spawn(
                at,
                &[
                    "wait",
                    "--channel",
                    channel,
                    "--from-now",
                    "--timeout",
                    WAIT_TIMEOUT,
                ],
            )
        }
    }

    /// The message id from post's first line, `posted <id> in <channel> as <name>`.
    fn message_id(posted: &Run) -> String {
        let id = posted.stdout.split_whitespace().nth(1).unwrap_or_default();
        assert!(id.starts_with("msg_"), "{posted:?}");
        id.to_owned()
    }

    /// The value after `prefix` on the first line that starts with it.
    fn value(text: &str, prefix: &str) -> String {
        text.lines()
            .find_map(|line| line.strip_prefix(prefix))
            .unwrap_or_else(|| panic!("no {prefix:?} line in {text:?}"))
            .to_owned()
    }

    /// Returns once `reached` holds, failing the test after `CONDITION_BOUND`.
    fn until(what: &str, mut reached: impl FnMut() -> bool) {
        let deadline = Instant::now() + CONDITION_BOUND;
        while !reached() {
            assert!(Instant::now() < deadline, "never: {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Two replicas on one migrated, network-mode schema, a board `research` created through A,
    /// and the instance admin logged in at both. A reads the database URL from the environment,
    /// B from a private file.
    struct Cluster {
        // Fields drop in order: the replicas stop before the schema and role are dropped.
        a: Replica,
        b: Replica,
        admin: User,
        /// Everything the admin commands printed, for the password check.
        admin_runs: Vec<Run>,
        ca: PathBuf,
        _tls: TlsFiles,
        _files: tempfile::TempDir,
        db: PgDb,
    }

    impl Cluster {
        fn start(test: &str) -> Option<Self> {
            let db = PgDb::create(test)?;
            let files = tempfile::tempdir().expect("temp dir");
            let tls = TlsFiles::generate(files.path());
            let migrate = admin(&db, &["migrate"]);
            assert_eq!(migrate.code, 0, "{migrate:?}");
            let enabled = admin(&db, &["enable-auth"]);
            assert_eq!(enabled.code, 0, "{enabled:?}");
            let instance_token = value(&enabled.stdout, "instance token: ");

            let url_file = files.path().join("database-url");
            std::fs::write(&url_file, format!("{}\n", db.url())).expect("write URL file");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&url_file, std::fs::Permissions::from_mode(0o600))
                    .expect("chmod URL file");
            }
            let a = Replica::start(&db, &tls, &UrlFrom::Environment);
            let b = Replica::start(&db, &tls, &UrlFrom::File(url_file));

            let admin = User::new(&tls.ca);
            for at in [&a, &b] {
                let login = admin.login(at, "main", &["--instance"], &instance_token);
                assert_eq!(login.code, 0, "{login:?}");
            }
            let created = admin
                .cli
                .run(&admin.args(&a, "main", &["boards", "create", BOARD]));
            assert_eq!(created.code, 0, "{created:?}");
            Some(Self {
                a,
                b,
                admin,
                admin_runs: vec![migrate, enabled],
                ca: tls.ca.clone(),
                _tls: tls,
                _files: files,
                db,
            })
        }

        /// A member of `research` named `name`: the invite is minted through A and redeemed
        /// through `join_at`.
        fn member(&self, name: &str, join_at: &Replica) -> User {
            let minted = self.admin.run(
                &self.a,
                &["invite", "create", "--kind", "agent", "--role", "member"],
            );
            assert_eq!(minted.code, 0, "{minted:?}");
            let invite = value(&minted.stdout, "invite: ");
            let user = User::new(&self.ca);
            let joined = user.run(join_at, &["join", &invite, "--as", name]);
            assert_eq!(joined.code, 0, "{joined:?}");
            user
        }

        /// Returns once `n` replicas have a wait asleep on their listener: the listener connection
        /// opens only when a wait has to sleep (after it subscribed and read the head), and its
        /// last statement is the head re-read that follows LISTEN. From then on, only a
        /// notification (or the hourly-scale poll) can wake that wait.
        fn until_waits_sleep(&self, n: i64) {
            let sql = format!(
                "SELECT count(*) FROM pg_stat_activity
                  WHERE usename = '{}' AND application_name = 'stigmer-listener'
                    AND state = 'idle' AND query LIKE '%FROM boards WHERE id = ANY%'",
                self.db.role()
            );
            until(
                &format!("{n} replica(s) listening with a wait asleep"),
                || self.db.query_i64(&sql) >= n,
            );
        }
    }

    /// `stigmerd admin <args>` on the shared schema, the URL from the environment.
    fn admin(db: &PgDb, args: &[&str]) -> Run {
        let mut cmd = Command::new(bin("stigmerd"));
        cmd.arg("admin")
            .args(args)
            .env(URL_VAR, db.url())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        finish(Guard::spawn(&mut cmd), RUN_TIMEOUT)
    }

    #[test]
    fn wait_on_replica_a_wakes_on_a_post_through_replica_b() {
        let Some(c) = Cluster::start("wait_on_replica_a_wakes_on_a_post_through_replica_b") else {
            return;
        };
        let reader = c.member("agent-r", &c.a);
        // The writer's invite, minted through A, is redeemed through B.
        let writer = c.member("agent-w", &c.b);

        let waiter = reader.spawn_wait(&c.a, "research/");
        c.until_waits_sleep(1);
        let posted = writer.post(&c.b, "research/wake", "Posted through B.");
        let woke = finish(waiter, WAKE_BOUND);
        assert_eq!(woke.code, 0, "{woke:?}");
        assert!(
            woke.stdout
                .contains(&format!("<<<message {posted} from agent-w ")),
            "{woke:?}"
        );
        assert!(woke.stdout.contains("Posted through B."), "{woke:?}");
    }

    #[test]
    fn member_token_issued_through_a_is_accepted_and_revocable_through_b() {
        let Some(c) =
            Cluster::start("member_token_issued_through_a_is_accepted_and_revocable_through_b")
        else {
            return;
        };
        let member = c.member("agent-m", &c.a);
        let token = member.token();
        let login = member.login(&c.b, BOARD, &[], &token);
        assert_eq!(login.code, 0, "B accepts A's token: {login:?}");
        for at in [&c.a, &c.b] {
            let read = member.run(at, &["read", "research/"]);
            assert_eq!(read.code, 0, "{read:?}");
        }

        let (id, _) = parse_secret(SecretKind::Token, &token).expect("token shape");
        let id = id.to_string();
        let listed = c.admin.run(&c.b, &["token", "list"]);
        assert_eq!(listed.code, 0, "{listed:?}");
        assert!(
            listed
                .stdout
                .lines()
                .any(|line| line.starts_with(&id) && line.contains("agent-m")),
            "{listed:?}"
        );
        let revoked = c.admin.run(&c.b, &["token", "revoke", &id]);
        assert_eq!(revoked.code, 0, "{revoked:?}");

        // A's next request is refused exactly as B refuses it, and as a token nobody issued.
        // This compares what the CLI prints (exit code, stdout, stderr), which it derives from the
        // 401 response; the test helpers here have no raw TLS client. The identical 401 body for
        // every refused token is pinned at the HTTP level by stigmer-api's auth tests.
        let on_a = member.run(&c.a, &["read", "research/"]);
        let on_b = member.run(&c.b, &["read", "research/"]);
        let unknown = member.run_env(
            &c.a,
            &["read", "research/"],
            &[("STIGMER_TOKEN", &fake_token())],
        );
        for refused in [&on_a, &on_b, &unknown] {
            assert_eq!(refused.code, 6, "{refused:?}");
            assert!(refused.stdout.is_empty(), "{refused:?}");
            assert!(refused.stderr.contains(UNAUTHORIZED_HINT), "{refused:?}");
        }
        let neutral = |run: &Run| {
            run.stderr
                .replace(&c.a.url, "<replica>")
                .replace(&c.b.url, "<replica>")
        };
        assert_eq!(neutral(&on_a), neutral(&on_b));
        assert_eq!(neutral(&on_a), neutral(&unknown));
    }

    #[test]
    fn killing_replica_b_mid_wait_leaves_a_serving_and_data_intact() {
        let Some(mut c) =
            Cluster::start("killing_replica_b_mid_wait_leaves_a_serving_and_data_intact")
        else {
            return;
        };
        let member = c.member("agent-k", &c.a);
        let login = member.login(&c.b, BOARD, &[], &member.token());
        assert_eq!(login.code, 0, "{login:?}");
        let mut acknowledged = Vec::new();
        for n in 0..2 {
            acknowledged.push(member.post(&c.a, "research/before", &format!("A{n}")));
            acknowledged.push(member.post(&c.b, "research/before", &format!("B{n}")));
        }

        // A wait open on each replica, both asleep, on channels nothing else posts to.
        let b_wait = member.spawn_wait(&c.b, "quiet/");
        c.until_waits_sleep(1);
        let a_wait = member.spawn_wait(&c.a, "after/");
        c.until_waits_sleep(2);

        // Posts stream through B; B is SIGKILLed after its third acknowledgement, with more in
        // flight. Every post B acknowledged must survive; one cut off may or may not have landed.
        let (acks, results) = mpsc::channel();
        // B's process, held apart so the main thread can kill it while the poster uses B's URL.
        let mut b_process = c.b.guard.take();
        let replica_b = &c.b;
        let poster = &member;
        let streamed = std::thread::scope(|scope| {
            scope.spawn(move || {
                for n in 0..500 {
                    let run = poster.run(replica_b, &["post", "research/stream", &format!("S{n}")]);
                    let ok = run.code == 0;
                    if acks.send(run).is_err() || !ok {
                        break;
                    }
                }
            });
            let mut streamed = Vec::new();
            let mut failure = None;
            for run in results {
                if run.code != 0 {
                    failure = Some(run);
                    break;
                }
                streamed.push(message_id(&run));
                if streamed.len() == 3 {
                    drop(b_process.take());
                }
            }
            (streamed, failure)
        });
        let (streamed, failure) = streamed;
        assert!(streamed.len() >= 3, "{streamed:?}");
        let failure = failure.expect("a post through B fails once it is killed");
        assert_ne!(failure.code, 0, "{failure:?}");
        acknowledged.extend(streamed);

        let cut = finish(b_wait, WAKE_BOUND);
        assert_ne!(cut.code, 0, "the wait through B ends with B: {cut:?}");
        assert_ne!(cut.code, 3, "not a timeout: {cut:?}");

        // A serves on: its sleeping wait wakes on a post through A, and every read works.
        let after = member.post(&c.a, "after/x", "A still serves.");
        let woke = finish(a_wait, WAKE_BOUND);
        assert_eq!(woke.code, 0, "{woke:?}");
        assert!(
            woke.stdout.contains(&format!("<<<message {after} ")),
            "{woke:?}"
        );
        let read = member.run(&c.a, &["read", "research/"]);
        assert_eq!(read.code, 0, "{read:?}");
        acknowledged.push(after);

        let ids = acknowledged
            .iter()
            .map(|id| format!("'{id}'"))
            .collect::<Vec<_>>()
            .join(",");
        assert_eq!(
            c.db.query_i64(&format!(
                "SELECT count(*) FROM messages WHERE board_id = '{BOARD}' AND id IN ({ids})"
            )),
            i64::try_from(acknowledged.len()).unwrap(),
            "every acknowledged post is stored"
        );
        let head =
            c.db.query_i64(&format!("SELECT head_seq FROM boards WHERE id = '{BOARD}'"));
        let report = block_on(async {
            let store = c.db.store().await;
            store
                .verify_chain(&BoardId::new(BOARD).unwrap())
                .await
                .expect("verify chain")
        });
        assert!(report.valid, "{report:?}");
        assert_eq!(report.checked, u64::try_from(head).unwrap(), "{report:?}");
        assert!(report.checked >= u64::try_from(acknowledged.len()).unwrap());
    }

    #[test]
    fn password_never_appears_in_replica_output_or_argv() {
        let Some(mut c) = Cluster::start("password_never_appears_in_replica_output_or_argv") else {
            return;
        };
        let password = c.db.password.clone();
        // Traffic that touches every connection a replica opens: the pool, and the listener
        // (opened by a wait that sleeps), on both replicas; then failures a server may report.
        let member = c.member("agent-p", &c.b);
        let login = member.login(&c.a, BOARD, &[], &member.token());
        assert_eq!(login.code, 0, "{login:?}");
        let mut cli_runs = vec![login];
        let waiter = member.spawn_wait(&c.a, "research/");
        c.until_waits_sleep(1);
        member.post(&c.b, "research/pw", "hello");
        cli_runs.push(finish(waiter, WAKE_BOUND));
        let waiter = member.spawn_wait(&c.b, "research/");
        c.until_waits_sleep(2);
        member.post(&c.a, "research/pw", "hello again");
        cli_runs.push(finish(waiter, WAKE_BOUND));
        cli_runs.push(member.run_env(
            &c.a,
            &["read", "research/"],
            &[("STIGMER_TOKEN", &fake_token())],
        ));
        cli_runs.push(c.admin.run(&c.b, &["token", "list"]));

        let listings = [c.a.process_listing(), c.b.process_listing()];
        assert!(
            listings[1].contains("--database-url-file"),
            "B reads its URL from a file"
        );
        c.a.kill();
        c.b.kill();
        let mut shown = vec![
            ("replica A argv", listings[0].clone()),
            ("replica B argv", listings[1].clone()),
            ("replica A stdout", c.a.stdout.text()),
            ("replica A stderr", c.a.stderr.text()),
            ("replica B stdout", c.b.stdout.text()),
            ("replica B stderr", c.b.stderr.text()),
        ];
        for run in c.admin_runs.iter().chain(&cli_runs) {
            shown.push(("an admin or CLI run", run.all()));
        }
        // A failure names where, never the password itself (or the captured text).
        for (what, text) in &shown {
            assert!(!text.contains(&password), "the password shows in {what}");
        }
    }
}
