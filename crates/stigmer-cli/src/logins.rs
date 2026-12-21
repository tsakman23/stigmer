//! The login file: tokens saved by `join` and `login`, keyed by server URL and scope.
//!
//! `$XDG_CONFIG_HOME/stigmer/logins.json`, else `$HOME/.config/stigmer/logins.json`. On unix
//! the directory is made 0700 and the file is written 0600 before any secret goes in; updates go
//! through a temp file in the same directory, fsynced and renamed over the old one, while an
//! exclusive lock on `logins.lock` beside it is held for the whole read-modify-write. A file that
//! does not parse is an error and is never rewritten. Nothing here prints a token or the file's
//! contents.

use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use stigmer_core::BoardId;

use crate::ctx::server_url;
use crate::exit::{CliError, Exit};

/// The only file format this version reads and writes.
const VERSION: u64 = 1;

/// What a saved token is good for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Scope {
    /// One board's routes.
    Board(BoardId),
    /// The instance-admin credential.
    Instance,
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Scope::Board(board) => write!(f, "board:{board}"),
            Scope::Instance => f.write_str("instance"),
        }
    }
}

/// True when a saved key holds a user name or password (saved before the CLI dropped them).
fn has_userinfo(url: &str) -> bool {
    url.split_once("://").is_some_and(|(_, rest)| {
        rest.split(['/', '?', '#'])
            .next()
            .is_some_and(|authority| authority.contains('@'))
    })
}

/// The server URL a saved key stands for (as `server_url` keeps it), or `None` for a key that
/// no longer parses or holds a user name or password: those are never used again, and `save`
/// drops them.
fn key_of(saved: &str) -> Option<String> {
    server_url(saved).ok().filter(|_| !has_userinfo(saved))
}

/// A saved key as Debug shows it: without a user name or password.
fn shown_key(saved: &str) -> String {
    server_url(saved).unwrap_or_else(|_| "<invalid url>".into())
}

/// One saved credential. Debug output redacts the token.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Login {
    url: String,
    scope: String,
    principal: String,
    token: String,
    saved_at_ms: i64,
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Login")
            .field("url", &shown_key(&self.url))
            .field("scope", &self.scope)
            .field("principal", &self.principal)
            .field("token", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LoginFile {
    version: u64,
    logins: Vec<Login>,
}

/// The login file as read from disk.
#[derive(Debug)]
pub(crate) struct Logins {
    path: PathBuf,
    logins: Vec<Login>,
}

/// Where the login file lives, from the environment: `None` when neither an absolute
/// `XDG_CONFIG_HOME` nor `HOME` is set.
pub(crate) fn default_path() -> Option<PathBuf> {
    let absolute = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let config = absolute("XDG_CONFIG_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".config")))?;
    Some(config.join("stigmer").join("logins.json"))
}

fn corrupt(path: &Path, why: &str) -> CliError {
    CliError::new(
        Exit::Failure,
        "login_file",
        format!(
            "the login file {} is not valid ({why}); it was left unchanged",
            path.display()
        ),
        "move the file away, then run stigmer join or stigmer login again",
    )
}

fn io_failure(path: &Path, what: &str, err: &std::io::Error) -> CliError {
    CliError::new(
        Exit::Failure,
        "login_file",
        format!("cannot {what} the login file {}: {err}", path.display()),
        "check the permissions of the stigmer config directory",
    )
}

impl Logins {
    /// Reads the file at `path`; a missing file is an empty list.
    pub(crate) fn load(path: &Path) -> Result<Self, CliError> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    path: path.to_owned(),
                    logins: Vec::new(),
                })
            }
            Err(e) => return Err(io_failure(path, "read", &e)),
        };
        // serde's messages can quote the offending value, which may be a token, so only the
        // position is reported.
        let at = |e: &serde_json::Error| format!("line {} column {}", e.line(), e.column());
        let value: serde_json::Value = serde_json::from_str(&text)
            .map_err(|e| corrupt(path, &format!("not JSON at {}", at(&e))))?;
        if value.get("version").and_then(serde_json::Value::as_u64) != Some(VERSION) {
            return Err(corrupt(path, &format!("not version {VERSION}")));
        }
        let file: LoginFile = serde_json::from_str(&text)
            .map_err(|e| corrupt(path, &format!("unexpected structure at {}", at(&e))))?;
        Ok(Self {
            path: path.to_owned(),
            logins: file.logins,
        })
    }

    /// The token saved for `url` (a `server_url` result) and `scope`, if any.
    pub(crate) fn token(&self, url: &str, scope: &Scope) -> Option<&str> {
        let (url, scope) = (url.trim_end_matches('/'), scope.to_string());
        self.logins
            .iter()
            .find(|login| key_of(&login.url).as_deref() == Some(url) && login.scope == scope)
            .map(|login| login.token.as_str())
    }

    /// Saves `token` for `url` (a `server_url` result) and `scope`, replacing any login with the
    /// same key, and drops every login saved for this server under a key with a user name or
    /// password, so no password stays in the file.
    pub(crate) fn save(
        &mut self,
        url: &str,
        scope: &Scope,
        principal: &str,
        token: &str,
        saved_at_ms: i64,
    ) -> Result<(), CliError> {
        // Held until the end of this function: the whole read-modify-write is exclusive, so
        // concurrent joins and logins never lose each other's entries.
        let _lock = lock_for_update(&self.path).map_err(|e| io_failure(&self.path, "lock", &e))?;
        // Re-read under the lock; a file that went bad meanwhile is still never overwritten.
        self.logins = Logins::load(&self.path)?.logins;
        let (url, scope) = (url.trim_end_matches('/').to_owned(), scope.to_string());
        self.logins.retain(|login| {
            let same_key = key_of(&login.url).as_ref() == Some(&url) && login.scope == scope;
            let stale =
                has_userinfo(&login.url) && server_url(&login.url).ok() == Some(url.clone());
            !(same_key || stale)
        });
        self.logins.push(Login {
            url,
            scope,
            principal: principal.to_owned(),
            token: token.to_owned(),
            saved_at_ms,
        });
        let file = LoginFile {
            version: VERSION,
            logins: self.logins.clone(),
        };
        let mut body = serde_json::to_vec_pretty(&file).map_err(|e| {
            CliError::new(
                Exit::Failure,
                "internal",
                format!("cannot encode the login file: {e}"),
                "report this as a bug",
            )
        })?;
        body.push(b'\n');
        write_private(&self.path, &body).map_err(|e| io_failure(&self.path, "write", &e))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

/// Takes an exclusive lock on `logins.lock` (created 0600) beside the login file, creating the
/// directory owner-only first. The lock is released when the returned file is dropped.
fn lock_for_update(path: &Path) -> std::io::Result<std::fs::File> {
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("the login file path has no directory"))?;
    private_dir(dir)?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(dir.join("logins.lock"))?;
    file.lock()?;
    Ok(file)
}

/// Creates `dir` (and missing parents) owner-only, and makes `dir` itself 0700 if it existed.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        builder.mode(0o700);
        builder.create(dir)?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    builder.create(dir)
}

/// Replaces `path` with `bytes` atomically: a new 0600 temp file in the same directory,
/// written and fsynced, then renamed over `path`.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| std::io::Error::other("the login file path has no directory"))?;
    private_dir(dir)?;
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let temp = dir.join(format!(".logins.json.{}.{nanos}.tmp", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = options.open(&temp).and_then(|mut file| {
        file.write_all(bytes)?;
        file.sync_all()
    });
    let renamed = written.and_then(|()| std::fs::rename(&temp, path));
    if renamed.is_err() {
        // Best effort: the temp file holds a secret and must not be left behind.
        let _ = std::fs::remove_file(&temp);
    }
    renamed?;
    // Persist the rename itself; some platforms cannot open a directory, which is harmless.
    if let Ok(dir) = std::fs::File::open(dir) {
        let _ = dir.sync_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn main_scope() -> Scope {
        Scope::Board(BoardId::main())
    }

    #[test]
    fn scopes_render_as_in_the_file() {
        assert_eq!(main_scope().to_string(), "board:main");
        assert_eq!(Scope::Instance.to_string(), "instance");
    }

    #[test]
    fn save_creates_an_owner_only_file_and_reloads_it() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("cfg").join("stigmer").join("logins.json");
        let mut logins = Logins::load(&path).unwrap();
        assert_eq!(logins.token("http://h", &main_scope()), None);
        logins
            .save("http://h/", &main_scope(), "ann", "stg1_a", 5)
            .unwrap();
        logins
            .save("http://h", &Scope::Instance, "root", "stg1_b", 6)
            .unwrap();
        logins
            .save("http://h", &main_scope(), "ann", "stg1_c", 7)
            .unwrap();
        let back = Logins::load(&path).unwrap();
        assert_eq!(back.token("http://h//", &main_scope()), Some("stg1_c"));
        assert_eq!(back.token("http://h", &Scope::Instance), Some("stg1_b"));
        assert_eq!(back.logins.len(), 2, "same key replaced: {:?}", back.logins);
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(value["version"], 1);
        assert_eq!(value["logins"][0]["url"], "http://h");
        assert_eq!(value["logins"][0]["scope"], "instance");
        assert_eq!(value["logins"][0]["saved_at_ms"], 6);
        let mut names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec!["logins.json", "logins.lock"],
            "no temp file is left behind"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&path), 0o600);
            assert_eq!(mode(path.parent().unwrap()), 0o700);
        }
    }

    #[cfg(unix)]
    #[test]
    fn save_tightens_an_existing_config_directory() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("stigmer");
        std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut logins = Logins::load(&dir.join("logins.json")).unwrap();
        logins
            .save("http://h", &main_scope(), "a", "stg1_x", 1)
            .unwrap();
        let mode = std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
    }

    #[test]
    fn concurrent_updates_keep_every_entry() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("stigmer").join("logins.json");
        let writers: Vec<_> = (0..16)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || {
                    // Every writer read the file before any of them saved, as join and login do.
                    let mut logins = Logins::load(&path).unwrap();
                    let scope = Scope::Board(BoardId::new(&format!("b{i}")).unwrap());
                    logins
                        .save("http://h", &scope, "p", &format!("stg1_{i}"), i)
                        .unwrap();
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        let back = Logins::load(&path).unwrap();
        for i in 0..16 {
            let scope = Scope::Board(BoardId::new(&format!("b{i}")).unwrap());
            assert_eq!(
                back.token("http://h", &scope),
                Some(format!("stg1_{i}").as_str()),
                "entry {i} lost"
            );
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let lock = path.with_file_name("logins.lock");
            let mode = std::fs::metadata(&lock).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn a_save_drops_old_logins_whose_key_holds_a_password() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("stigmer").join("logins.json");
        let old = |url: &str, scope: &str| {
            format!(
                r#"{{"url":"{url}","scope":"{scope}","principal":"p","token":"stg1_old","saved_at_ms":1}}"#
            )
        };
        let file = format!(
            r#"{{"version":1,"logins":[{},{},{},{}]}}"#,
            old("https://u:hunter2@h.test/", "board:main"),
            old("https://u:hunter2@h.test", "instance"),
            old("https://u:hunter2@other.test", "board:main"),
            old("HTTPS://H.test:443", "board:lab"),
        );
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, file).unwrap();
        let mut logins = Logins::load(&path).unwrap();
        // A key with a password is never used; an upper-case or default-port key still is.
        assert_eq!(logins.token("https://h.test", &main_scope()), None);
        let lab = Scope::Board(BoardId::new("lab").unwrap());
        assert_eq!(logins.token("https://h.test", &lab), Some("stg1_old"));
        logins
            .save("https://h.test", &main_scope(), "p", "stg1_new", 2)
            .unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            saved.matches("hunter2").count(),
            1,
            "only other.test's entry is left"
        );
        let back = Logins::load(&path).unwrap();
        assert_eq!(
            back.token("https://h.test", &main_scope()),
            Some("stg1_new")
        );
        assert_eq!(back.token("https://h.test", &lab), Some("stg1_old"));
        assert_eq!(back.logins.len(), 3, "{:?}", back.logins);
        assert!(!format!("{back:?}").contains("hunter2"));
    }

    #[test]
    fn debug_output_redacts_tokens() {
        let login = Login {
            url: "u".into(),
            scope: "instance".into(),
            principal: "p".into(),
            token: "stg1_SECRETVALUE".into(),
            saved_at_ms: 0,
        };
        let shown = format!("{login:?}");
        assert!(!shown.contains("SECRETVALUE"), "{shown}");
    }
}
