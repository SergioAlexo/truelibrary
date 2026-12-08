//! Canonical TrueLibrary data model: tracks, cues, beat grids, playlists. Frozen after wave 0.
//!
//! Every format reader produces a [`Library`]; every writer consumes one. All positions are
//! [`Ms`] on the canonical (gapless) timeline, see [`Ms`] for the exact definition.
//!
//! The model may gain fields but never loses or renames them (PLAN section 4.3). Structs use
//! `#[serde(default)]` so JSON written by an older build still deserializes.
//!
//! Feature `proptest` exposes the `arb` module (strategies for round-trip property tests).
//!
//! Owning task: T01 (see `docs/plan/tasks/`).

#![warn(missing_docs)]

mod color;
mod cue;
mod grid;
mod ids;
mod key;
mod library;
mod playlist;
mod time;
mod track;

#[cfg(any(test, feature = "proptest"))]
pub mod arb;

pub use color::{nearest, Rgb, RgbParseError, TrackColor};
pub use cue::{Cue, CueKind};
pub use grid::{BeatGrid, GridMarker, FROM_BEATS_TOLERANCE_MS};
pub use ids::{FormatId, TrackId};
pub use key::{Key, KeyParseError};
pub use library::{Library, SourceInfo, ValidationIssue};
pub use playlist::{Node, Rule, RuleField, RuleOp, RuleSet, RuleValue, SmartRules};
pub use time::{approx_eq, Ms, BPM_TOLERANCE, TIMING_TOLERANCE_MS};
pub use track::{Codec, FileInfo, Tags, Track, TrackLocation};

/// UTC timestamp used throughout the model.
pub type DateTimeUtc = chrono::DateTime<chrono::Utc>;

/// Namespaced bag of native data the model has no field for (`"<format>.<field>"` keys,
/// e.g. `"traktor.audio_id"`). Readers fill it, writers of the same format write it back.
pub type Extras = std::collections::BTreeMap<String, serde_json::Value>;
