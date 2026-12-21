//! The error type every handler returns, rendered as the shared `ErrorBody` JSON.

use axum::http::header::{RETRY_AFTER, WWW_AUTHENTICATE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::error::Category;
use stigmer_core::task::TaskError;
use stigmer_core::{
    CoreError, ErrorBody, ErrorCode, ErrorDetail, LabelPart, MAX_BOARD_ID_CHARS, MAX_CHANNEL_BYTES,
    MAX_CHANNEL_SEGMENTS, MAX_IDEMPOTENCY_KEY_CHARS, MAX_LABEL_KEY_CHARS, MAX_LABEL_VALUE_CHARS,
    MAX_PRINCIPAL_CHARS,
};
use stigmer_store::{ConflictKind, Entity, StoreError};

use crate::authz::Denied;

#[derive(Debug)]
pub(crate) struct ApiError {
    code: ErrorCode,
    message: String,
    /// Seconds for the `Retry-After` header of a 429.
    retry_after: Option<u64>,
}

impl ApiError {
    pub(crate) fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            retry_after: None,
        }
    }

    pub(crate) fn invalid_input(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidInput, message)
    }

    pub(crate) fn not_found(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::NotFound, message)
    }

    /// A cursor that is not one the server gave out, or is past the board's head.
    pub(crate) fn invalid_cursor() -> Self {
        Self::new(ErrorCode::InvalidCursor, INVALID_CURSOR)
    }

    /// A JSON body that did not parse: where it went wrong, never what was sent (serde's own
    /// messages quote the offending value or field name).
    pub(crate) fn bad_json(e: &serde_json::Error) -> Self {
        let what = match e.classify() {
            Category::Data => "a field is missing, unknown or of the wrong type",
            Category::Syntax | Category::Eof | Category::Io => "not valid JSON",
        };
        Self::invalid_input(format!(
            "invalid body: {what} (line {}, column {})",
            e.line(),
            e.column()
        ))
    }

    /// A failure of ours that the client cannot act on.
    pub(crate) fn internal() -> Self {
        Self::new(ErrorCode::Internal, "internal error")
    }

    /// The one answer to every failed authentication, whatever the reason.
    pub(crate) fn unauthorized() -> Self {
        Self::new(ErrorCode::Unauthorized, "invalid or expired credentials")
    }

    /// The request body stalled past the body read timeout.
    pub(crate) fn request_timeout() -> Self {
        Self::new(
            ErrorCode::RequestTimeout,
            "request body not received in time",
        )
    }

    /// Too many requests from this client; it may retry after `retry_after` seconds.
    pub(crate) fn rate_limited(retry_after: u64) -> Self {
        Self {
            retry_after: Some(retry_after),
            ..Self::new(ErrorCode::RateLimited, "too many requests; retry later")
        }
    }

    /// The caller's credential already holds its share of the open-wait slots. Shaped like the
    /// global cap's refusal; says nothing about how many slots others hold.
    pub(crate) fn too_many_waits() -> Self {
        Self {
            retry_after: Some(1),
            ..Self::new(
                ErrorCode::RateLimited,
                "too many open waits for this credential; retry later",
            )
        }
    }

    fn status(&self) -> StatusCode {
        match self.code {
            ErrorCode::InvalidInput | ErrorCode::InvalidCursor => StatusCode::BAD_REQUEST,
            ErrorCode::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            ErrorCode::NotFound => StatusCode::NOT_FOUND,
            ErrorCode::MethodNotAllowed => StatusCode::METHOD_NOT_ALLOWED,
            ErrorCode::Conflict => StatusCode::CONFLICT,
            ErrorCode::Forbidden => StatusCode::FORBIDDEN,
            ErrorCode::Unauthorized => StatusCode::UNAUTHORIZED,
            ErrorCode::RateLimited => StatusCode::TOO_MANY_REQUESTS,
            ErrorCode::BoardArchived => StatusCode::CONFLICT,
            ErrorCode::RequestTimeout => StatusCode::REQUEST_TIMEOUT,
            ErrorCode::TaskClaimed | ErrorCode::StaleClaim | ErrorCode::WrongState => {
                StatusCode::CONFLICT
            }
            ErrorCode::NeedsHuman => StatusCode::FORBIDDEN,
            // Servers never send Unknown; if one ever reaches here it is a bug.
            ErrorCode::Internal | ErrorCode::Unknown => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

/// Every `CoreError` reaches the client through `plain`: never with the value it refused.
impl From<CoreError> for ApiError {
    fn from(err: CoreError) -> Self {
        plain_core(&err)
    }
}

impl From<StoreError> for ApiError {
    fn from(err: StoreError) -> Self {
        match err {
            // A task id comes from the client; the answer does not repeat it.
            StoreError::NotFound {
                entity: Entity::Task,
                ..
            } => Self::not_found(NO_SUCH_TASK),
            // The id came from the client: name only the kind of thing that is missing.
            StoreError::NotFound { entity, .. } => Self::not_found(format!("no such {entity}")),
            StoreError::InvalidCursor => Self::invalid_cursor(),
            StoreError::Conflict(ConflictKind::BoardArchived) => {
                Self::new(ErrorCode::BoardArchived, err.to_string())
            }
            StoreError::Conflict(kind @ ConflictKind::BoardProtected) => {
                Self::new(ErrorCode::Conflict, kind.to_string())
            }
            StoreError::Conflict(_) => Self::new(ErrorCode::Conflict, err.to_string()),
            StoreError::Task(refusal) => refusal.into(),
            // Backend text may carry SQL or file paths; never send it to a client.
            StoreError::Backend(_) => Self::new(ErrorCode::Internal, "internal error"),
        }
    }
}

const INVALID_CURSOR: &str = "invalid cursor: pass a cursor the server returned";

/// The answer to an unknown task, whatever the reason (no such id, or not one of this board).
pub(crate) const NO_SUCH_TASK: &str = "no such task";

/// A refusal by the task rules (ADR 0023), with its stable code. The messages never repeat task
/// text, keys, labels or names (`TaskError` promises that; `plain` keeps it for the wrapped
/// `CoreError`).
impl From<TaskError> for ApiError {
    fn from(err: TaskError) -> Self {
        let code = match err {
            TaskError::AlreadyClaimed => ErrorCode::TaskClaimed,
            TaskError::StaleClaim => ErrorCode::StaleClaim,
            TaskError::WrongState { .. } => ErrorCode::WrongState,
            TaskError::NeedsHuman => ErrorCode::NeedsHuman,
            TaskError::NotAllowed | TaskError::BridgeCannotClaim => ErrorCode::Forbidden,
            TaskError::Invalid { index, ref source } => {
                return Self::invalid_input(format!("task {index} of the batch: {}", plain(source)))
            }
            TaskError::BadLease
            | TaskError::BadBlockReason
            | TaskError::EmptyBatch
            | TaskError::TooMany { .. }
            | TaskError::BadKey { .. }
            | TaskError::DuplicateKey { .. }
            | TaskError::UnknownKey { .. }
            | TaskError::SelfDependency { .. }
            | TaskError::DuplicateDependency { .. }
            | TaskError::Cycle
            | TaskError::BadDependency { .. }
            | TaskError::BadAssignee => ErrorCode::InvalidInput,
        };
        Self::new(code, err.to_string())
    }
}

/// A `CoreError`'s message without the rejected value: some variants quote what the client sent
/// (a label key, a channel path), and no answer repeats client input (AGENTS.md: untrusted text
/// must not come back in a message a client may show). It names the field and its rule.
pub(crate) fn plain(err: &CoreError) -> String {
    match err {
        CoreError::BadLabel(LabelPart::Key, _) => format!(
            "invalid label key: use 1 to {MAX_LABEL_KEY_CHARS} characters of a-z, 0-9, '.', '_' \
             or '-'"
        ),
        CoreError::BadLabel(LabelPart::Value, _) => {
            format!("invalid label value: use 1 to {MAX_LABEL_VALUE_CHARS} characters")
        }
        CoreError::BadLabel(LabelPart::Form, _) => {
            "invalid label: write it as key=value".to_owned()
        }
        CoreError::BadChannel(_) => format!(
            "invalid channel path: 1 to {MAX_CHANNEL_SEGMENTS} segments of a-z, 0-9, '.', '_' or \
             '-' joined by '/', at most {MAX_CHANNEL_BYTES} characters"
        ),
        CoreError::BadPrincipal(_) => format!(
            "invalid principal name: use 1 to {MAX_PRINCIPAL_CHARS} characters of a-z, 0-9, '.', \
             '_' or '-'"
        ),
        CoreError::BadId(_) | CoreError::DotsOnlyBoard(_) => "invalid id".to_owned(),
        CoreError::BadIdempotencyKey(_) => format!(
            "invalid Idempotency-Key: use 1 to {MAX_IDEMPOTENCY_KEY_CHARS} characters of A-Z, \
             a-z, 0-9, '.', '_', ':' or '-'"
        ),
        CoreError::BadCursor(_) => INVALID_CURSOR.to_owned(),
        CoreError::EmptyText
        | CoreError::TooLong { .. }
        | CoreError::TooManyLabels { .. }
        | CoreError::NulCharacter(_)
        | CoreError::BadToken
        | CoreError::Entropy(_) => err.to_string(),
    }
}

/// The rule for a board name, for a refused one.
pub(crate) fn board_name_rule() -> String {
    format!(
        "invalid board name: use 1 to {MAX_BOARD_ID_CHARS} characters of a-z, 0-9, '.', '_' or \
         '-', not only dots"
    )
}

/// A `CoreError` as `From<CoreError>` maps it, with the message from `plain`.
pub(crate) fn plain_core(err: &CoreError) -> ApiError {
    let code = match err {
        CoreError::TooLong { .. } => ErrorCode::TooLarge,
        _ => ErrorCode::InvalidInput,
    };
    ApiError::new(code, plain(err))
}

impl From<Denied> for ApiError {
    fn from(_: Denied) -> Self {
        Self::new(ErrorCode::Forbidden, "forbidden")
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = self.status();
        let body = ErrorBody {
            error: ErrorDetail {
                raw_code: None,
                code: self.code,
                message: self.message,
            },
        };
        let mut response = (status, Json(body)).into_response();
        let headers = response.headers_mut();
        if let Some(secs) = self.retry_after {
            headers.insert(RETRY_AFTER, HeaderValue::from(secs));
        }
        if status == StatusCode::UNAUTHORIZED {
            headers.insert(WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stigmer_core::task::{TaskError, TaskState};

    #[test]
    fn task_refusals_map_to_their_own_codes_and_statuses() {
        let answer = |e: TaskError| {
            let err = ApiError::from(StoreError::Task(e));
            (err.code, err.status())
        };
        let done = TaskState::Done;
        let cases = [
            (TaskError::AlreadyClaimed, ErrorCode::TaskClaimed, 409),
            (TaskError::StaleClaim, ErrorCode::StaleClaim, 409),
            (
                TaskError::WrongState { state: done },
                ErrorCode::WrongState,
                409,
            ),
            (TaskError::NeedsHuman, ErrorCode::NeedsHuman, 403),
            (TaskError::NotAllowed, ErrorCode::Forbidden, 403),
            (TaskError::BridgeCannotClaim, ErrorCode::Forbidden, 403),
            (TaskError::Cycle, ErrorCode::InvalidInput, 400),
            (TaskError::BadAssignee, ErrorCode::InvalidInput, 400),
            (TaskError::BadLease, ErrorCode::InvalidInput, 400),
            (
                TaskError::BadDependency { index: 0 },
                ErrorCode::InvalidInput,
                400,
            ),
        ];
        for (refusal, code, status) in cases {
            let what = format!("{refusal:?}");
            assert_eq!(
                answer(refusal),
                (code, StatusCode::from_u16(status).unwrap()),
                "{what}"
            );
        }
    }

    #[test]
    fn each_label_refusal_names_its_part() {
        use stigmer_core::{parse_labels, Label};
        let message = |err: CoreError| plain_core(&err).message;
        let key = message(Label::new("Bad", "v").unwrap_err());
        let value = message(Label::new("k", "").unwrap_err());
        let shape = message(parse_labels(&["no-equals".to_owned()]).unwrap_err());
        assert!(key.starts_with("invalid label key"), "{key}");
        assert!(value.starts_with("invalid label value"), "{value}");
        assert!(shape.contains("key=value"), "{shape}");
    }

    /// Changing a rule in `stigmer-core` changes the message: each limit is the constant's value.
    #[test]
    fn rule_messages_quote_the_core_limits() {
        let n = |v: usize| v.to_string();
        let cases = [
            (
                CoreError::BadLabel(LabelPart::Key, String::new()),
                vec![n(MAX_LABEL_KEY_CHARS)],
            ),
            (
                CoreError::BadLabel(LabelPart::Value, String::new()),
                vec![n(MAX_LABEL_VALUE_CHARS)],
            ),
            (
                CoreError::BadChannel(String::new()),
                vec![n(MAX_CHANNEL_SEGMENTS), n(MAX_CHANNEL_BYTES)],
            ),
            (
                CoreError::BadPrincipal(String::new()),
                vec![n(MAX_PRINCIPAL_CHARS)],
            ),
            (
                CoreError::BadIdempotencyKey(String::new()),
                vec![n(MAX_IDEMPOTENCY_KEY_CHARS)],
            ),
        ];
        for (err, limits) in cases {
            let message = plain(&err);
            for limit in limits {
                assert!(
                    message.contains(&format!(" {limit} ")),
                    "{limit}: {message}"
                );
            }
        }
        assert!(board_name_rule().contains(&format!(" {MAX_BOARD_ID_CHARS} ")));
    }

    #[test]
    fn refusals_never_repeat_what_the_client_sent() {
        let sneaky = "<b>\u{202e}evil";
        for err in [
            CoreError::BadLabel(LabelPart::Key, format!("invalid key {sneaky:?}")),
            CoreError::BadChannel(sneaky.to_owned()),
            CoreError::BadPrincipal(sneaky.to_owned()),
            CoreError::BadId(sneaky.to_owned()),
        ] {
            let batch = ApiError::from(TaskError::Invalid {
                index: 2,
                source: err.clone(),
            });
            assert!(batch.message.starts_with("task 2 of the batch: "));
            for message in [batch.message, plain_core(&err).message] {
                assert!(!message.contains("evil"), "{message}");
            }
        }
        let unknown = ApiError::from(StoreError::NotFound {
            entity: Entity::Task,
            id: sneaky.to_owned(),
        });
        assert_eq!(
            (unknown.code, unknown.message.as_str()),
            (ErrorCode::NotFound, NO_SUCH_TASK)
        );
    }
}
