//! Write reports and losses.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use truelib_model::{FormatId, TrackId};

/// Result of a successful [`Format::write`](crate::Format::write).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WriteReport {
    /// Files created or modified.
    pub files_written: Vec<PathBuf>,
    /// Number of tracks written.
    pub tracks_written: usize,
    /// Number of playlists written (folders not counted).
    pub playlists_written: usize,
    /// Everything that could not be written exactly.
    pub losses: Vec<Loss>,
    /// User-facing hints (for example how to import the written file into an app).
    #[serde(default)]
    pub notes: Vec<String>,
    /// For formats whose output cannot be read back as themselves (djay and DJUCED write
    /// rekordbox XML): the format the pipeline should re-read the written files with
    /// when verifying. The pipeline then compares under the *intersection* of the target's
    /// and this format's capabilities (see `Capabilities::intersection`), so fields the
    /// verify format cannot hold are not reported as mismatches. `None` (the default)
    /// means: verify with the target format itself.
    #[serde(default)]
    pub verify_format: Option<FormatId>,
    /// For writers that relocate tracks (the rekordbox USB export copies audio onto the
    /// stick): `(path in the written library, path the track has after writing)`. The
    /// pipeline rewrites the track paths of the library it verifies against through this map
    /// before comparing. Tracks not listed keep their path.
    #[serde(default)]
    pub path_map: Vec<(PathBuf, PathBuf)>,
    /// The format lists sibling playlists and folders in an order of its own (alphabetical,
    /// by file name, by database sequence) and cannot store folders without playlists. The
    /// pipeline then compares siblings by name, not by position, and ignores folders that
    /// hold no playlist. `false` (the default): order is compared.
    #[serde(default)]
    pub unordered_playlists: bool,
}

/// One piece of data that was dropped or changed while writing (or fitting) a library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Loss {
    /// The track concerned, if any.
    pub track: Option<TrackId>,
    /// The playlist concerned (name or folder path), if any.
    pub playlist: Option<String>,
    /// What kind of loss.
    pub kind: LossKind,
    /// Human-readable detail (`"hot cue H dropped: format has 8 slots"`).
    pub detail: String,
}

/// Kind of [`Loss`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum LossKind {
    /// A hot cue was dropped.
    HotCueDropped,
    /// A hot cue was written as a memory cue.
    HotCueDemotedToMemory,
    /// A loop was dropped.
    LoopDropped,
    /// A variable grid was reduced (e.g. to a constant grid).
    GridSimplified,
    /// A colour was mapped to the nearest palette colour.
    ColorApproximated,
    /// A name was shortened.
    NameTruncated,
    /// A smart playlist was written as a plain playlist of its current tracks.
    SmartPlaylistMaterialized,
    /// A memory cue was dropped because the format's memory cue limit was exceeded.
    MemoryCueDropped,
    /// A cue of a kind the format cannot store (Fade In, Intro, ...) was converted to a
    /// memory cue or dropped; the string is the kind label and the loss detail says which.
    CueKindConverted(String),
    /// A field the format cannot store (field name).
    FieldUnsupported(String),
    /// A whole track was skipped (reason).
    TrackSkipped(String),
    /// A position was clamped into the valid range.
    PositionClamped,
}

impl WriteReport {
    /// Records a loss.
    pub fn push_loss(
        &mut self,
        track: Option<TrackId>,
        playlist: Option<String>,
        kind: LossKind,
        detail: impl Into<String>,
    ) {
        self.losses.push(Loss {
            track,
            playlist,
            kind,
            detail: detail.into(),
        });
    }
}
