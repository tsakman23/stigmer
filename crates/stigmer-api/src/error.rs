//! The error type every handler returns, rendered as the shared `ErrorBody` JSON.

use axum::http::header::{RETRY_AFTER, WWW_AUTHENTICATE};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use stigmer_core::task::TaskError;
use stigmer_core::{CoreError, ErrorBody, ErrorCode, ErrorDetail};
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
            ErrorCode::TaskClaimed
            | ErrorCode::StaleClaim
            | ErrorCode::WrongState
            | ErrorCode::MemberTokenCap => StatusCode::CONFLICT,
            ErrorCode::NeedsHuman => StatusCode::FORBIDDEN,
            // Servers never send Unknown; if one ever reaches here it is a bug.
            ErrorCode::Internal | ErrorCode::Unknown => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl From<CoreError> for ApiError {
    fn from(err: CoreError) -> Self {
        match err {
            CoreError::TooLong { .. } => Self::new(ErrorCode::TooLarge, err.to_string()),
            _ => Self::invalid_input(err.to_string()),
        }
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
            StoreError::NotFound { .. } => Self::not_found(err.to_string()),
            StoreError::InvalidCursor => Self::new(ErrorCode::InvalidCursor, err.to_string()),
            StoreError::Conflict(ConflictKind::BoardArchived) => {
                Self::new(ErrorCode::BoardArchived, err.to_string())
            }
            StoreError::Conflict(kind @ ConflictKind::BoardProtected) => {
                Self::new(ErrorCode::Conflict, kind.to_string())
            }
            StoreError::Conflict(kind @ ConflictKind::TooManyTokens) => {
                Self::new(ErrorCode::MemberTokenCap, kind.to_string())
            }
            StoreError::Conflict(_) => Self::new(ErrorCode::Conflict, err.to_string()),
            StoreError::Task(refusal) => refusal.into(),
            // Backend text may carry SQL or file paths; never send it to a client.
            StoreError::Backend(_) => Self::new(ErrorCode::Internal, "internal error"),
        }
    }
}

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
/// (a label key, a channel path), and task text and labels are never repeated in an answer.
pub(crate) fn plain(err: &CoreError) -> String {
    match err {
        CoreError::BadLabel(_) => {
            "invalid label: a key is a-z, 0-9, '.', '_' or '-', and a value is not empty or too long"
                .to_owned()
        }
        CoreError::BadChannel(_) => "invalid channel path".to_owned(),
        CoreError::BadPrincipal(_) => "invalid principal name".to_owned(),
        CoreError::BadId(_) | CoreError::DotsOnlyBoard(_) => "invalid id".to_owned(),
        CoreError::BadIdempotencyKey(_) => "invalid Idempotency-Key".to_owned(),
        CoreError::BadCursor(_) => "invalid cursor".to_owned(),
        CoreError::EmptyText
        | CoreError::TooLong { .. }
        | CoreError::TooManyLabels { .. }
        | CoreError::NulCharacter(_)
        | CoreError::BadToken
        | CoreError::Entropy(_) => err.to_string(),
    }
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
    fn refusals_never_repeat_what_the_client_sent() {
        let sneaky = "<b>\u{202e}evil";
        for err in [
            CoreError::BadLabel(format!("invalid key {sneaky:?}")),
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
