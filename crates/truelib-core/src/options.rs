//! Read and write options.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::WriteMode;

/// Options for [`Format::read`](crate::Format::read).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadOptions {
    /// Only read these playlists (names or `/`-separated folder paths). Empty = all.
    pub playlists_filter: Vec<String>,
    /// Also return tracks that are in the collection but in no selected playlist.
    /// Default `true`.
    pub include_unreferenced_tracks: bool,
    /// Read tags from the audio files to fill fields the library lacks. Default `false`.
    pub read_audio_tags: bool,
    /// Also read databases on external drives, for formats that keep one per drive
    /// (e.g. VirtualDJ merges the drive databases). Default `false`.
    #[serde(default)]
    pub include_drive_databases: bool,
}

impl Default for ReadOptions {
    fn default() -> Self {
        ReadOptions {
            playlists_filter: Vec::new(),
            include_unreferenced_tracks: true,
            read_audio_tags: false,
            include_drive_databases: false,
        }
    }
}

/// What to do with cues on a target track that already has cues (upsert).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CuePolicy {
    /// Replace the target's cues with the source's.
    #[default]
    Overwrite,
    /// Only write cues if the target track has none (per slot for hot cues).
    FillEmpty,
    /// Never touch the target's cues.
    Skip,
}

/// Options for [`Format::write`](crate::Format::write).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriteOptions {
    /// Create a fresh library or upsert into an existing one. Default
    /// [`WriteMode::Create`].
    pub mode: WriteMode,
    /// Cue handling for existing target tracks.
    pub cue_policy: CuePolicy,
    /// Plan and report only; write nothing.
    pub dry_run: bool,
    /// Path prefix rewrites `(from, to)`, applied in order (`--map-path from=to`).
    pub path_map: Vec<(String, String)>,
    /// Allow experimental writers (e.g. rekordbox master.db).
    pub experimental: bool,
    /// Generic key/value channel for format-specific write settings, e.g.
    /// `absolute_paths=true` for the playlist formats. Unknown keys are ignored by
    /// formats that do not use them. Empty by default.
    #[serde(default)]
    pub format_options: BTreeMap<String, String>,
}

impl Default for WriteOptions {
    fn default() -> Self {
        WriteOptions {
            mode: WriteMode::Create,
            cue_policy: CuePolicy::default(),
            dry_run: false,
            path_map: Vec::new(),
            experimental: false,
            format_options: BTreeMap::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_options_serde_round_trip_with_replace() {
        let opts = WriteOptions {
            mode: WriteMode::Replace,
            cue_policy: CuePolicy::FillEmpty,
            path_map: vec![("D:/Music".into(), "/Volumes/USB/Music".into())],
            ..WriteOptions::default()
        };
        let json = serde_json::to_string(&opts).expect("serialize");
        assert!(json.contains("\"Replace\""), "{json}");
        let back: WriteOptions = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back, opts);
        assert_eq!(WriteOptions::default().mode, WriteMode::Create);
        assert!(ReadOptions::default().include_unreferenced_tracks);
    }

    #[test]
    fn new_option_fields_default_when_missing_in_serde() {
        let mut v = serde_json::to_value(WriteOptions::default()).expect("ser");
        v.as_object_mut().expect("obj").remove("format_options");
        let w: WriteOptions = serde_json::from_value(v).expect("de");
        assert!(w.format_options.is_empty());
        let mut v = serde_json::to_value(ReadOptions::default()).expect("ser");
        v.as_object_mut()
            .expect("obj")
            .remove("include_drive_databases");
        let r: ReadOptions = serde_json::from_value(v).expect("de");
        assert!(!r.include_drive_databases);
    }
}
