//! The global options every command sees, and the clients built from them.

use std::path::PathBuf;

use stigmer_core::{BoardId, Principal};
use ureq::tls::TlsConfig;

use crate::client::{Auth, Client, Token};
use crate::commands::{mark_untrusted, principal, print_out};
use crate::exit::{CliError, Exit};
use crate::logins::{Logins, Scope};
use crate::tls::check_credential_transport;
use ureq::http::Uri;

/// The placeholder author a write is validated with when a token names the real one.
const TOKEN_AUTHOR: &str = "token-holder";

const AS_HINT: &str = "export STIGMER_AS=<name> or pass --as <name>";

const URL_HINT: &str = "pass a URL such as https://board.example.com to --url (or STIGMER_URL)";

/// The server URL as the CLI keeps it: lower-case scheme and host, the port unless it is the
/// scheme's default, and the path without trailing slashes. A user name and password, a query
/// and a fragment are dropped, like the TypeScript SDK drops them, so they are never sent, saved
/// or shown; tests/data/server-url-vectors.json pins the URLs both give the same base for.
/// Known gaps against the SDK's WHATWG parsing: the CLI refuses a percent-encoded host (`%61`)
/// and keeps as given dot segments in the path (`/a/./b`, `%2e%2e`), IDN hosts, IPv4 shorthand
/// (`127.1`) and path characters WHATWG would percent-encode.
/// Errors never quote `raw`: it may hold a password.
pub(crate) fn server_url(raw: &str) -> Result<String, CliError> {
    let invalid = || CliError::usage("--url is not a valid absolute URL", URL_HINT);
    let uri: Uri = raw.parse().map_err(|_| invalid())?;
    let scheme = uri.scheme_str().map(str::to_ascii_lowercase);
    let (Some(scheme @ ("http" | "https")), Some(authority)) = (scheme.as_deref(), uri.authority())
    else {
        return Err(CliError::usage(
            "--url must be an http or https URL",
            URL_HINT,
        ));
    };
    // The host and port follow the last '@'; anything before it is the user info.
    let host_port = authority.as_str().rsplit('@').next().unwrap_or_default();
    let host = authority.host().to_ascii_lowercase();
    let port = host_port.get(host.len()..).ok_or_else(invalid)?;
    let port = match port.strip_prefix(':') {
        None if port.is_empty() => None,
        None => return Err(invalid()),
        Some("") => None,
        Some(digits) => Some(digits.parse::<u16>().map_err(|_| invalid())?),
    };
    if host.is_empty() {
        return Err(invalid());
    }
    let port = match (scheme, port) {
        ("http", Some(80)) | ("https", Some(443)) | (_, None) => String::new(),
        (_, Some(port)) => format!(":{port}"),
    };
    Ok(format!(
        "{scheme}://{host}{port}{}",
        uri.path().trim_end_matches('/')
    ))
}

/// Global options every command sees.
pub(crate) struct Ctx {
    /// The server URL as `server_url` keeps it.
    pub(crate) url: String,
    pub(crate) who: Option<String>,
    pub(crate) json: bool,
    pub(crate) board: BoardId,
    /// Allow a credential over plain HTTP to a host that is not loopback.
    pub(crate) insecure: bool,
    /// `STIGMER_TOKEN`, which overrides the login file.
    pub(crate) env_token: Option<String>,
    /// The login file, when HOME or XDG_CONFIG_HOME says where it is.
    pub(crate) logins_path: Option<PathBuf>,
    /// The roots https is verified against.
    pub(crate) tls: TlsConfig,
}

impl Ctx {
    /// The token to send to a route that accepts the credentials of `scopes` (first match
    /// wins): `STIGMER_TOKEN`, else the login saved for this URL and scope, else none.
    /// A token is checked for shape and for a safe transport before it is used.
    pub(crate) fn token(&self, scopes: &[Scope]) -> Result<Option<Token>, CliError> {
        let token = if let Some(raw) = &self.env_token {
            Token::new(raw, "STIGMER_TOKEN")?
        } else {
            let Some(path) = &self.logins_path else {
                return Ok(None);
            };
            let logins = Logins::load(path)?;
            match scopes
                .iter()
                .find_map(|scope| logins.token(&self.url, scope))
            {
                Some(raw) => Token::new(raw, "the saved login")?,
                None => return Ok(None),
            }
        };
        check_credential_transport(&self.url, self.insecure)?;
        Ok(Some(token))
    }

    /// The scope of this board's own credentials.
    pub(crate) fn board_scope(&self) -> Scope {
        Scope::Board(self.board.clone())
    }

    /// A client for routes that accept the credentials of `scopes`: the resolved token, else
    /// local mode with the optional `--as` name.
    pub(crate) fn client_for(&self, scopes: &[Scope]) -> Result<Client, CliError> {
        let auth = match self.token(scopes)? {
            Some(token) => Auth::Token(token),
            None => Auth::Local(self.who.as_deref().map(principal).transpose()?),
        };
        Ok(self.client_with(auth))
    }

    pub(crate) fn client_with(&self, auth: Auth) -> Client {
        Client::new(&self.url, self.board.clone(), auth, self.tls.clone())
    }

    /// A client for this board's content routes.
    pub(crate) fn client(&self) -> Result<Client, CliError> {
        self.client_for(&[self.board_scope()])
    }

    /// A client for a write and the author to validate it with. With a token the server takes
    /// the author from the credential; without one `--as` is required, as in local mode.
    pub(crate) fn writer(&self, verb: &str) -> Result<(Client, Principal), CliError> {
        if let Some(token) = self.token(&[self.board_scope()])? {
            // Only used to validate the message locally; never sent with a token.
            let author = principal(self.who.as_deref().unwrap_or(TOKEN_AUTHOR))?;
            return Ok((self.client_with(Auth::Token(token)), author));
        }
        let raw = self
            .who
            .as_deref()
            .ok_or_else(|| CliError::usage(format!("--as is required to {verb}"), AS_HINT))?;
        let author = principal(raw)?;
        Ok((self.client_with(Auth::Local(Some(author.clone()))), author))
    }

    /// Prints `value` as one JSON object with every message marked untrusted, or
    /// `text` otherwise.
    pub(crate) fn emit<T: serde::Serialize>(&self, value: &T, text: &str) -> Result<(), CliError> {
        if self.json {
            let encode_failed = |e: serde_json::Error| {
                CliError::new(
                    Exit::Failure,
                    "internal",
                    format!("cannot encode output: {e}"),
                    "report this as a bug",
                )
            };
            let mut value = serde_json::to_value(value).map_err(encode_failed)?;
            mark_untrusted(&mut value);
            let json = serde_json::to_string(&value).map_err(encode_failed)?;
            print_out(&format!("{json}\n"))
        } else {
            print_out(text)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_url_keeps_what_the_sdk_keeps() {
        let raw = include_str!("../tests/data/server-url-vectors.json");
        let file: serde_json::Value = serde_json::from_str(raw).unwrap();
        let vectors = file["vectors"].as_array().unwrap();
        assert!(vectors.len() > 15);
        for vector in vectors {
            let input = vector["input"].as_str().unwrap();
            let kept = server_url(input).ok();
            assert_eq!(kept.as_deref(), vector["base"].as_str(), "{input}");
        }
    }

    #[test]
    fn known_gaps_against_the_sdk_are_pinned() {
        // The SDK (WHATWG) would give https://a.test, https://h.test/a/b and https://h.test/b.
        assert_eq!(
            server_url("https://%61.test").unwrap_err().exit,
            Exit::Usage
        );
        for (raw, kept) in [
            ("https://h.test/a/./b", "https://h.test/a/./b"),
            ("https://h.test/a/%2e%2e/b", "https://h.test/a/%2e%2e/b"),
        ] {
            assert_eq!(server_url(raw).as_deref(), Ok(kept), "{raw}");
        }
    }

    #[test]
    fn a_bad_server_url_is_a_usage_error_that_never_quotes_it() {
        for raw in [
            "not a url",
            "http://u:hunter2@exa mple.invalid",
            "ftp://u:hunter2@h",
            "u:hunter2@h",
            "//u:hunter2@h",
            "/v1",
            "http://u:hunter2@/x",
            "http://u:hunter2@h:99999",
            "http://u:hunter2@h:port",
        ] {
            let err = server_url(raw).unwrap_err();
            assert_eq!(err.exit, Exit::Usage, "{raw}");
            assert!(!format!("{err:?}").contains("hunter2"), "{raw}");
        }
    }
}
