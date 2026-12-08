//! Where a library lives.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// The location of a library: a file (`collection.nml`, `rekordbox.xml`), a directory
/// (`_Serato_`, an Engine `Database2` folder) or a drive (USB export root).
///
/// truelib-cli parses the CLI syntax `fmt=path` into a format ID and a `Location`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Location {
    /// Path to the file, directory or drive root.
    pub path: PathBuf,
    /// What `path` points at.
    pub kind: LocationKind,
    /// Optional human-readable label (`"rekordbox 7 (default)"`, a drive name, ...).
    pub label: Option<String>,
}

/// What a [`Location`] path points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LocationKind {
    /// A single file.
    File,
    /// A directory.
    Directory,
    /// A drive or volume root (USB stick).
    Drive,
}

impl Location {
    /// A file location without a label.
    pub fn file(path: impl Into<PathBuf>) -> Location {
        Location {
            path: path.into(),
            kind: LocationKind::File,
            label: None,
        }
    }

    /// A directory location without a label.
    pub fn directory(path: impl Into<PathBuf>) -> Location {
        Location {
            path: path.into(),
            kind: LocationKind::Directory,
            label: None,
        }
    }

    /// A drive location without a label.
    pub fn drive(path: impl Into<PathBuf>) -> Location {
        Location {
            path: path.into(),
            kind: LocationKind::Drive,
            label: None,
        }
    }

    /// The same location with a label.
    pub fn with_label(mut self, label: impl Into<String>) -> Location {
        self.label = Some(label.into());
        self
    }
}
