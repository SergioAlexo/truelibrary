//! What to convert, from where to where.

use serde::{Deserialize, Serialize};
use truelib_core::{Location, ReadOptions, WriteOptions};
use truelib_model::FormatId;

use crate::FitPolicy;

/// One conversion: a source, one or more targets and the options for all of them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConvertRequest {
    /// Source format and location.
    pub from: (FormatId, Location),
    /// Targets, written in order. Several targets share the same source read (`sync`).
    pub to: Vec<(FormatId, Location)>,
    /// Only convert these playlists (`--playlist`), plus the tracks they reference. Each
    /// entry is either a bare name, matching a playlist or folder of that name at any depth,
    /// or a `/`-separated path from the root (`"Gigs/2026/Friday"`). Selecting a folder
    /// selects everything inside it. Empty = the whole library.
    pub playlists: Vec<String>,
    /// Options for reading the source (for example `include_drive_databases`). The
    /// pipeline sets `playlists_filter` and `include_unreferenced_tracks` itself from
    /// [`playlists`](Self::playlists). `include_drive_databases` also applies when an
    /// existing target is read (upsert) and when a write is verified.
    #[serde(default)]
    pub read: ReadOptions,
    /// Write mode, cue policy, path map, dry run (shared by every target).
    pub write: WriteOptions,
    /// How to fit the library to each target's capabilities.
    pub fit: FitPolicy,
    /// Write even if the target app is running (`--force`).
    pub force: bool,
    /// Confirmed up front (`--yes`): required for formats that modify audio files.
    pub yes: bool,
}

impl ConvertRequest {
    /// A request with default options (create mode, whole library, no force, no yes).
    pub fn new(from: (FormatId, Location), to: Vec<(FormatId, Location)>) -> ConvertRequest {
        ConvertRequest {
            from,
            to,
            playlists: Vec::new(),
            read: ReadOptions::default(),
            write: WriteOptions::default(),
            fit: FitPolicy::default(),
            force: false,
            yes: false,
        }
    }
}
