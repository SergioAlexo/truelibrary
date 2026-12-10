//! Library error type shared by every format and the pipeline.

use std::path::PathBuf;
use truelib_model::FormatId;

/// Boxed source error for back-ends whose error type truelib-core does not depend on
/// (rusqlite, quick-xml, ...).
pub type BoxError = Box<dyn std::error::Error + Send + Sync + 'static>;

/// Error returned by format readers/writers and the pipeline.
///
/// Back-end errors (SQLite, XML) are boxed so this crate does not depend on those crates:
/// `TruelibError::Sqlite(e.into())` works for any `std::error::Error + Send + Sync` and for
/// `String`/`&str` messages.
#[derive(Debug, thiserror::Error)]
pub enum TruelibError {
    /// File system or other I/O failure.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// The input is malformed.
    #[error("{format}: parse error{}{}: {msg}", fmt_file(.file), fmt_line(.line))]
    Parse {
        /// Format being parsed.
        format: FormatId,
        /// File being parsed, if known.
        file: Option<PathBuf>,
        /// 1-based line (or record number for binary formats), if known.
        line: Option<usize>,
        /// What went wrong.
        msg: String,
    },

    /// The library was written by a version of the app this format does not support.
    #[error("{format}: unsupported version {found} (supported: {supported})")]
    UnsupportedVersion {
        /// Format being read.
        format: FormatId,
        /// Version found in the file.
        found: String,
        /// Human-readable description of the supported versions.
        supported: String,
    },

    /// The target DJ app is running; writing would corrupt or lose data. The string names
    /// the app or process.
    #[error("{0} is running; close it first (or use --force)")]
    AppRunning(String),

    /// A file, library or item was not found. The string describes what.
    #[error("not found: {0}")]
    NotFound(String),

    /// SQLite back-end error.
    #[error("SQLite error: {0}")]
    Sqlite(#[source] BoxError),

    /// XML back-end error.
    #[error("XML error: {0}")]
    Xml(#[source] BoxError),

    /// The operation was cancelled by the user (Ctrl-C / cancellation token).
    #[error("cancelled")]
    Cancelled,

    /// Anything else.
    #[error("{0}")]
    Other(String),
}

fn fmt_file(file: &Option<PathBuf>) -> String {
    file.as_ref()
        .map(|f| format!(" in {}", f.display()))
        .unwrap_or_default()
}

fn fmt_line(line: &Option<usize>) -> String {
    line.map(|l| format!(" at line {l}")).unwrap_or_default()
}

impl TruelibError {
    /// A [`TruelibError::Parse`] without file or line information.
    pub fn parse(format: FormatId, msg: impl Into<String>) -> TruelibError {
        TruelibError::Parse {
            format,
            file: None,
            line: None,
            msg: msg.into(),
        }
    }
}

/// `Result` with [`TruelibError`].
pub type Result<T> = std::result::Result<T, TruelibError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_messages() {
        let e = TruelibError::Parse {
            format: FormatId::TRAKTOR,
            file: Some(PathBuf::from("collection.nml")),
            line: Some(12),
            msg: "bad attribute".into(),
        };
        assert_eq!(
            e.to_string(),
            "traktor: parse error in collection.nml at line 12: bad attribute"
        );
        assert_eq!(
            TruelibError::parse(FormatId::M3U, "empty").to_string(),
            "m3u: parse error: empty"
        );
        assert_eq!(
            TruelibError::Sqlite("locked".into()).to_string(),
            "SQLite error: locked"
        );
        let io: TruelibError = std::io::Error::other("boom").into();
        assert!(matches!(io, TruelibError::Io(_)));
    }

    #[test]
    fn is_send_sync() {
        fn check<T: Send + Sync + 'static>() {}
        check::<TruelibError>();
    }
}
