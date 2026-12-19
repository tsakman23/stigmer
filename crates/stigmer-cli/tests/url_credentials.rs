//! A user name or password in --url (or STIGMER_URL) is never shown, saved or sent: the CLI
//! keeps only the scheme, host, port and path, as the TypeScript SDK does.

mod common;

use std::time::Duration;

use common::fixtures::{dead_url, fake_token};
use common::{Capture, CliUser, Guard, Run};

const USER: &str = "urluser7q";
const PASSWORD: &str = "pw-9f3kx2-marker";
const WHOAMI: &str = r#"{"principal":"alice","kind":"agent","board":"main","role":"admin","instance_admin":false,"mode":"network"}"#;

/// `url` with this file's user name and password in it.
fn with_userinfo(url: &str) -> String {
    url.replacen("://", &format!("://{USER}:{PASSWORD}@"), 1)
}

/// What a run printed, with the marker password masked so a failure message never shows it.
fn masked(text: &str) -> String {
    text.replace(PASSWORD, "<password>")
}

fn assert_hidden(run: &Run) {
    let all = run.all();
    assert!(
        !all.contains(PASSWORD) && !all.contains(USER),
        "{}",
        masked(&all)
    );
}

#[test]
fn a_connection_error_never_shows_the_credentials() {
    let user = CliUser::new();
    let dead = dead_url();
    let url = with_userinfo(&dead);
    for run in both_ways(&user, &url, &["--as", "a", "post", "eng", "hi"]) {
        assert_eq!(run.code, 1, "{}", masked(&run.all()));
        assert_hidden(&run);
        assert!(
            run.stderr.contains(&format!("cannot connect to {dead}")),
            "{}",
            masked(&run.stderr)
        );
    }
}

/// Runs `args` with `url` given once as --url and once as STIGMER_URL.
fn both_ways(user: &CliUser, url: &str, args: &[&str]) -> [Run; 2] {
    let flag = [&["--url", url][..], args].concat();
    [user.run(&flag), user.run_env(args, &[("STIGMER_URL", url)])]
}

#[test]
fn tail_retry_lines_never_show_the_credentials() {
    let user = CliUser::new();
    let url = with_userinfo(&dead_url());
    let args = ["tail", "--timeout", "2s"];
    let flag = user.cmd(&[&["--url", url.as_str()][..], &args[..]].concat());
    let mut env = user.cmd(&args);
    env.env("STIGMER_URL", &url);
    for mut cmd in [flag, env] {
        let run = common::finish(Guard::spawn(&mut cmd), Duration::from_secs(20));
        assert_eq!(run.code, 0, "{}", masked(&run.all()));
        assert!(
            run.stderr.contains("retrying in 1s"),
            "{}",
            masked(&run.stderr)
        );
        assert_hidden(&run);
    }
}

#[test]
fn whoami_never_sends_or_shows_the_credentials() {
    let server = Capture::start(200, WHOAMI);
    let user = CliUser::new();
    for run in both_ways(&user, &with_userinfo(&server.url), &["--json", "whoami"]) {
        assert_eq!(run.code, 0, "{}", masked(&run.all()));
        assert_hidden(&run);
        // Every byte of the request head: the request line, Host and every other header.
        let head = server.request();
        assert!(
            !head.contains(PASSWORD) && !head.contains(USER),
            "the request carried the credentials"
        );
        assert!(
            !head.to_ascii_lowercase().contains("authorization"),
            "the credentials in the URL were sent"
        );
        assert!(head.starts_with("GET /v1/whoami "), "{}", masked(&head));
    }

    // An answer that is not the server's: the error names the server without credentials.
    let odd = Capture::start(200, "not json");
    for run in both_ways(&user, &with_userinfo(&odd.url), &["whoami"]) {
        assert_eq!(run.code, 1, "{}", masked(&run.all()));
        assert!(
            run.stderr
                .contains(&format!("unexpected response from {}", odd.url)),
            "{}",
            masked(&run.stderr)
        );
        assert_hidden(&run);
    }
}

#[test]
fn a_login_is_saved_under_the_url_without_credentials() {
    let server = Capture::start(200, WHOAMI);
    let user = CliUser::new();
    let url = with_userinfo(&format!("{}/?q=1#f", server.url));
    let token = fake_token();
    let run = user.run_stdin(&["--url", &url, "login"], &format!("{token}\n"));
    assert_eq!(run.code, 0, "{}", masked(&run.all()));
    assert_hidden(&run);
    let saved = std::fs::read_to_string(user.logins_path()).unwrap();
    assert!(
        !saved.contains(PASSWORD) && !saved.contains(USER),
        "{}",
        masked(&saved)
    );
    let _login = server.request();
    // The plain URL finds the saved login.
    assert_eq!(user.run(&["--url", &server.url, "whoami"]).code, 0);
    assert!(
        server.request().contains(&format!("Bearer {token}")),
        "the saved login was not used"
    );
}

#[test]
fn a_malformed_url_is_a_usage_error_that_does_not_echo_it() {
    let user = CliUser::new();
    for url in [
        format!("http://{USER}:{PASSWORD}@exa mple.invalid"),
        format!("ftp://{USER}:{PASSWORD}@example.invalid"),
        format!("{USER}:{PASSWORD}@example.invalid"),
    ] {
        let run = user.run(&["--url", &url, "whoami"]);
        assert_eq!(run.code, 2, "{}", masked(&run.all()));
        assert_hidden(&run);
    }
}
