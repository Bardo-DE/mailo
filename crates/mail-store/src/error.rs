//! What a store call can fail with. `sqlx::Error` is mapped here and nowhere else.

use std::sync::Arc;

use sqlx::error::ErrorKind;

use crate::DecodeError;

/// Why a store call failed.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum StoreError {
    /// There is no such row.
    #[error("no such {what}")]
    NotFound { what: &'static str },
    /// The schema refused the write: a unique key taken, a check failed, a reference to no row.
    #[error("the store refused the write: {why}")]
    Conflict { why: String },
    /// The database stayed locked past the busy timeout.
    #[error("the database is busy")]
    Busy,
    /// A row this build cannot read back.
    #[error("cannot read a stored {what}: {why}")]
    Unreadable {
        what: &'static str,
        why: DecodeError,
    },
    /// The file could not be read or written.
    #[error("the database file: {0}")]
    Io(Arc<std::io::Error>),
    /// The schema could not be brought to this build's version.
    #[error("migration {version}: {why}")]
    Migration { version: u32, why: String },
    /// SQLite failed for another reason: a full disk, a corrupt file.
    #[error("the database: {0}")]
    Database(String),
}

impl From<sqlx::Error> for StoreError {
    fn from(error: sqlx::Error) -> StoreError {
        match error {
            sqlx::Error::RowNotFound => StoreError::NotFound { what: "row" },
            sqlx::Error::Io(error) => StoreError::Io(Arc::new(error)),
            sqlx::Error::PoolTimedOut => StoreError::Busy,
            sqlx::Error::Database(error) => match error.kind() {
                ErrorKind::UniqueViolation
                | ErrorKind::ForeignKeyViolation
                | ErrorKind::NotNullViolation
                | ErrorKind::CheckViolation => StoreError::Conflict {
                    why: error.message().to_owned(),
                },
                // SQLITE_BUSY and SQLITE_LOCKED, with their extended codes (the low byte).
                // A code that is not a number is not SQLite's busy or locked.
                _ if error.code().is_some_and(|code| {
                    code.parse::<i32>()
                        .is_ok_and(|code| matches!(code & 0xff, 5 | 6))
                }) =>
                {
                    StoreError::Busy
                }
                _ => StoreError::Database(error.message().to_owned()),
            },
            error => StoreError::Database(error.to_string()),
        }
    }
}

impl mail_domain::Retryable for StoreError {
    fn retry(&self) -> mail_domain::Retry {
        match self {
            // A lock held past the busy timeout, or the disk refusing for now: a short wait.
            StoreError::Busy | StoreError::Io(_) | StoreError::Database(_) => {
                mail_domain::Retry::After(std::time::Duration::from_millis(250))
            }
            // The caller's request or the stored data: the same call fails the same way again.
            StoreError::NotFound { .. }
            | StoreError::Conflict { .. }
            | StoreError::Unreadable { .. }
            | StoreError::Migration { .. } => mail_domain::Retry::Fatal,
        }
    }
}
