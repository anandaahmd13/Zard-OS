use serde::Serialize;
use serde_json::{json, Value};
use std::{fmt, io};

/// Stable error codes intended for matching in the frontend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ErrorCode {
    InvalidArgument,
    InvalidPath,
    InvalidGitRef,
    NotFound,
    AlreadyExists,
    Conflict,
    Database,
    Git,
    Terminal,
    Io,
    Serialization,
    Unsupported,
    Internal,
}

/// Serializable error returned by commands. Keep this shape stable; put
/// implementation-specific data in `details` rather than adding ad-hoc fields.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ZardError {
    pub code: ErrorCode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
    pub retryable: bool,
}

pub type ZardResult<T> = Result<T, ZardError>;

impl ZardError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            details: None,
            retryable: false,
        }
    }

    pub fn invalid_argument(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidArgument, message)
    }

    pub fn invalid_path(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidPath, message)
    }

    pub fn not_found(entity: &str, id: impl fmt::Display) -> Self {
        Self::new(
            ErrorCode::NotFound,
            format!("{entity} '{id}' was not found"),
        )
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::Conflict, message)
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    pub fn retryable(mut self, retryable: bool) -> Self {
        self.retryable = retryable;
        self
    }

    pub fn command_failure(
        program: &str,
        args: &[String],
        status: Option<i32>,
        stderr: &str,
    ) -> Self {
        // Arguments may contain credentials (for example in a remote URL), so do
        // not serialize their values. The count still helps diagnostics.
        Self::new(ErrorCode::Git, format!("{program} command failed")).with_details(json!({
            "argumentCount": args.len(),
            "exitCode": status,
            "stderr": stderr.trim(),
        }))
    }
}

impl fmt::Display for ZardError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for ZardError {}

impl From<io::Error> for ZardError {
    fn from(value: io::Error) -> Self {
        let retryable = matches!(
            value.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
        );
        Self::new(ErrorCode::Io, value.to_string()).retryable(retryable)
    }
}

impl From<rusqlite::Error> for ZardError {
    fn from(value: rusqlite::Error) -> Self {
        Self::new(ErrorCode::Database, value.to_string())
    }
}

impl From<serde_json::Error> for ZardError {
    fn from(value: serde_json::Error) -> Self {
        Self::new(ErrorCode::Serialization, value.to_string())
    }
}
