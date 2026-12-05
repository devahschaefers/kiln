use crate::source::SourceError;
use std::fmt;

#[derive(Debug)]
pub enum Error {
    Db(rusqlite::Error),
    /// A source call failed (after retries). `what` names the endpoint.
    Source {
        what: String,
        error: SourceError,
    },
    /// The sync was cancelled. Everything up to the last page is kept, and the next sync resumes.
    Cancelled,
    /// The database was written by a newer Markify
    SchemaTooNew {
        found: i64,
        supported: i64,
    },
    Json(serde_json::Error),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Db(e) => write!(f, "library database: {e}"),
            Error::Source { what, error } => write!(f, "{what}: {error}"),
            Error::Cancelled => write!(f, "sync cancelled"),
            Error::SchemaTooNew { found, supported } => {
                write!(f, "library database has schema version {found}, this build supports up to {supported}")
            }
            Error::Json(e) => write!(f, "json: {e}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Db(e) => Some(e),
            Error::Source { error, .. } => Some(error),
            Error::Json(e) => Some(e),
            _ => None,
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Db(e)
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Json(e)
    }
}
