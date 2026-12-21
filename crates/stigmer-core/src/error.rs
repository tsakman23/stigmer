//! Typed errors for domain validation.

use thiserror::Error;

/// Which part of a label broke the rules, so a caller can say so without quoting it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LabelPart {
    /// The key is empty, too long or has a character outside `[a-z0-9._-]`.
    Key,
    /// The value is empty or too long.
    Value,
    /// A `key=value` string has no `=`.
    Form,
}

/// A domain rule was violated while constructing a value.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CoreError {
    #[error("message text must not be empty")]
    EmptyText,
    #[error("message text exceeds {max} characters")]
    TooLong { max: usize },
    #[error("too many labels (max {max})")]
    TooManyLabels { max: usize },
    /// The part of the label that broke the rules, and a description that may quote it.
    #[error("invalid label: {1}")]
    BadLabel(LabelPart, String),
    #[error("invalid channel path: {0}")]
    BadChannel(String),
    #[error("invalid principal: {0}")]
    BadPrincipal(String),
    #[error("invalid id: {0}")]
    BadId(String),
    #[error("invalid board name {0}: a name made only of dots is not allowed")]
    DotsOnlyBoard(String),
    /// Postgres cannot store U+0000 in text, so no backend accepts it (both must agree).
    #[error("{0} must not contain a NUL character")]
    NulCharacter(&'static str),
    #[error("invalid idempotency key: {0}")]
    BadIdempotencyKey(String),
    #[error("invalid cursor: {0}")]
    BadCursor(String),
    #[error("invalid credential")]
    BadToken,
    #[error("could not gather randomness: {0}")]
    Entropy(String),
}
