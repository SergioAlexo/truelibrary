//! The library root: tracks, playlist tree, source info, plus lookup and validation helpers.

use crate::{CueKind, DateTimeUtc, Extras, FormatId, Node, Track, TrackId};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// A whole DJ library in canonical form.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    /// All tracks; `tracks[i].id == TrackId(i)`.
    pub tracks: Vec<Track>,
    /// Top-level playlist nodes, ordered.
    pub playlists: Vec<Node>,
    /// Where this library came from.
    pub source: SourceInfo,
    /// Library-level native data, keys namespaced `"<format>.<field>"`.
    pub extras: Extras,
}

/// Provenance of a [`Library`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SourceInfo {
    /// Format that was read.
    pub format: Option<FormatId>,
    /// Version of the app / file format, as stored by the source.
    pub app_version: Option<String>,
    /// Path of the library file or folder that was read.
    pub path: Option<PathBuf>,
    /// When it was read.
    pub read_at: Option<DateTimeUtc>,
}

/// A problem found by [`Library::validate`]. `track` is the index in [`Library::tracks`];
/// `playlist` is the folder path plus playlist name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ValidationIssue {
    /// `tracks[track].id` is not `TrackId(track)`.
    TrackIdMismatch {
        /// Index in `tracks`.
        track: usize,
        /// The id stored on the track.
        id: TrackId,
    },
    /// A playlist references a track id that does not exist.
    DanglingTrackId {
        /// Folder path plus playlist name.
        playlist: Vec<String>,
        /// The missing id.
        id: TrackId,
    },
    /// A grid with no markers.
    EmptyGrid {
        /// Index in `tracks`.
        track: usize,
    },
    /// Grid markers not sorted by position (or with duplicate positions).
    UnsortedGrid {
        /// Index in `tracks`.
        track: usize,
    },
    /// A grid marker with a non-finite or non-positive BPM, or `beat_in_bar` outside `1..=4`.
    InvalidGridMarker {
        /// Index in `tracks`.
        track: usize,
        /// Index in `grid.markers`.
        marker: usize,
    },
    /// A loop / intro / outro without an `end`.
    MissingCueEnd {
        /// Index in `tracks`.
        track: usize,
        /// Index in `cues`.
        cue: usize,
    },
    /// A cue whose `end` is at or before its `start`.
    LoopEndNotAfterStart {
        /// Index in `tracks`.
        track: usize,
        /// Index in `cues`.
        cue: usize,
    },
    /// Two hot cues (or two hot loops) share a slot. Hot loops and non-loop hot cues are
    /// checked separately because several apps (e.g. Serato) number them independently.
    DuplicateHotCueSlot {
        /// Index in `tracks`.
        track: usize,
        /// The slot.
        slot: u8,
    },
    /// Rating above 5 stars.
    RatingOutOfRange {
        /// Index in `tracks`.
        track: usize,
        /// The rating.
        rating: u8,
    },
}

impl Library {
    /// The track with this id.
    pub fn track(&self, id: TrackId) -> Option<&Track> {
        self.tracks.get(id.index())
    }

    /// Mutable access to the track with this id.
    pub fn track_mut(&mut self, id: TrackId) -> Option<&mut Track> {
        self.tracks.get_mut(id.index())
    }

    /// Appends a track, assigning it the next id (overwrites `t.id`), and returns that id.
    ///
    /// # Panics
    /// If the library already holds `u32::MAX` tracks.
    pub fn add_track(&mut self, mut t: Track) -> TrackId {
        // Invariant: TrackId is u32, so a library cannot hold more tracks (documented panic).
        let id = TrackId(u32::try_from(self.tracks.len()).expect("more than u32::MAX tracks"));
        t.id = id;
        self.tracks.push(t);
        id
    }

    /// First track whose canonical path equals `path` exactly. Fuzzy matching (case,
    /// Unicode normalisation, remapping) is `truelib-paths`' job.
    pub fn find_by_path(&self, path: &Path) -> Option<&Track> {
        self.tracks.iter().find(|t| t.location.path == path)
    }

    /// All playlists and smart playlists in tree order (depth first), each with the names of
    /// the folders containing it (outermost first). Folders themselves are not listed.
    pub fn all_playlists_flat(&self) -> Vec<(Vec<String>, &Node)> {
        fn walk<'a>(
            nodes: &'a [Node],
            path: &mut Vec<String>,
            out: &mut Vec<(Vec<String>, &'a Node)>,
        ) {
            for n in nodes {
                match n {
                    Node::Folder { name, children, .. } => {
                        path.push(name.clone());
                        walk(children, path, out);
                        path.pop();
                    }
                    _ => out.push((path.clone(), n)),
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.playlists, &mut Vec::new(), &mut out);
        out
    }

    /// Checks the model invariants; an empty result means the library is consistent.
    pub fn validate(&self) -> Vec<ValidationIssue> {
        let mut issues = Vec::new();
        for (i, t) in self.tracks.iter().enumerate() {
            if t.id.index() != i {
                issues.push(ValidationIssue::TrackIdMismatch { track: i, id: t.id });
            }
            if let Some(r) = t.rating {
                if r > 5 {
                    issues.push(ValidationIssue::RatingOutOfRange {
                        track: i,
                        rating: r,
                    });
                }
            }
            if let Some(g) = &t.grid {
                if g.markers.is_empty() {
                    issues.push(ValidationIssue::EmptyGrid { track: i });
                }
                // NaN positions count as unsorted.
                if g.markers
                    .windows(2)
                    .any(|w| w[0].pos.0.partial_cmp(&w[1].pos.0) != Some(Ordering::Less))
                {
                    issues.push(ValidationIssue::UnsortedGrid { track: i });
                }
                for (m, gm) in g.markers.iter().enumerate() {
                    let valid =
                        gm.bpm.is_finite() && gm.bpm > 0.0 && (1..=4).contains(&gm.beat_in_bar);
                    if !valid {
                        issues.push(ValidationIssue::InvalidGridMarker {
                            track: i,
                            marker: m,
                        });
                    }
                }
            }
            let mut hot_cues = BTreeSet::new();
            let mut hot_loops = BTreeSet::new();
            for (c, cue) in t.cues.iter().enumerate() {
                match cue.end {
                    Some(end) if end.0.partial_cmp(&cue.start.0) != Some(Ordering::Greater) => {
                        issues.push(ValidationIssue::LoopEndNotAfterStart { track: i, cue: c });
                    }
                    None if cue.kind_has_end() => {
                        issues.push(ValidationIssue::MissingCueEnd { track: i, cue: c });
                    }
                    _ => {}
                }
                if let Some(slot) = cue.slot {
                    let set = if matches!(cue.kind, CueKind::Loop) {
                        &mut hot_loops
                    } else {
                        &mut hot_cues
                    };
                    if !set.insert(slot) {
                        issues.push(ValidationIssue::DuplicateHotCueSlot { track: i, slot });
                    }
                }
            }
        }
        for (folders, node) in self.all_playlists_flat() {
            for &id in node.track_ids() {
                if self.track(id).is_none() {
                    let mut playlist = folders.clone();
                    playlist.push(node.name().to_string());
                    issues.push(ValidationIssue::DanglingTrackId { playlist, id });
                }
            }
        }
        issues
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BeatGrid, Cue, GridMarker, Ms, SmartRules};
    use std::collections::BTreeMap;

    fn track_at(path: &str) -> Track {
        let mut t = Track::default();
        t.location.path = PathBuf::from(path);
        t.location.original = path.to_string();
        t
    }

    fn sample() -> Library {
        let mut lib = Library::default();
        let a = lib.add_track(track_at("/m/a.mp3"));
        let b = lib.add_track(track_at("/m/b.flac"));
        lib.playlists = vec![
            Node::Playlist {
                name: "Top".into(),
                entries: vec![a],
                source_ids: BTreeMap::from([(FormatId::REKORDBOX_DB, "17".into())]),
                extras: Extras::new(),
            },
            Node::Folder {
                name: "F1".into(),
                children: vec![
                    Node::Folder {
                        name: "F2".into(),
                        children: vec![Node::Smart {
                            name: "S".into(),
                            rules: SmartRules::default(),
                            materialized: vec![b],
                            source_ids: BTreeMap::new(),
                            extras: Extras::new(),
                        }],
                        source_ids: BTreeMap::new(),
                        extras: Extras::new(),
                    },
                    Node::Playlist {
                        name: "P".into(),
                        entries: vec![b, a, b],
                        source_ids: BTreeMap::new(),
                        extras: Extras::new(),
                    },
                ],
                source_ids: BTreeMap::new(),
                extras: Extras::new(),
            },
        ];
        lib
    }

    #[test]
    fn lookup_helpers() {
        let mut lib = sample();
        assert_eq!(
            lib.track(TrackId(1)).unwrap().location.original,
            "/m/b.flac"
        );
        assert!(lib.track(TrackId(2)).is_none());
        let mut t = track_at("/m/c.wav");
        t.id = TrackId(99);
        assert_eq!(lib.add_track(t), TrackId(2));
        assert_eq!(lib.tracks[2].id, TrackId(2));
        lib.track_mut(TrackId(2)).unwrap().bpm = Some(124.0);
        assert_eq!(
            lib.find_by_path(Path::new("/m/c.wav")).unwrap().bpm,
            Some(124.0)
        );
        assert!(lib.find_by_path(Path::new("/m/zzz.wav")).is_none());
    }

    #[test]
    fn playlists_flat() {
        let lib = sample();
        let flat = lib.all_playlists_flat();
        let got: Vec<(Vec<String>, &str)> =
            flat.iter().map(|(p, n)| (p.clone(), n.name())).collect();
        assert_eq!(
            got,
            vec![
                (vec![], "Top"),
                (vec!["F1".to_string(), "F2".to_string()], "S"),
                (vec!["F1".to_string()], "P"),
            ]
        );
    }

    #[test]
    fn valid_library_has_no_issues() {
        assert!(sample().validate().is_empty());
    }

    #[test]
    fn validate_finds_every_issue() {
        let mut lib = sample();
        lib.tracks[0].rating = Some(6);
        lib.tracks[1].id = TrackId(5);
        lib.tracks[0].grid = Some(BeatGrid {
            markers: vec![
                GridMarker::new(Ms(100.0), 120.0, 1),
                GridMarker::new(Ms(50.0), 0.0, 5),
            ],
        });
        lib.tracks[1].grid = Some(BeatGrid::default());
        let mut lp = Cue::new(CueKind::Loop, Ms(1000.0));
        lp.end = Some(Ms(1000.0));
        lp.slot = Some(0);
        let mut hot = Cue::new(CueKind::Cue, Ms(10.0));
        hot.slot = Some(0); // same slot as the loop: allowed (separate namespaces)
        let mut hot2 = hot.clone();
        hot2.start = Ms(20.0); // duplicate hot cue slot 0
        let outro = Cue::new(CueKind::Outro, Ms(5.0)); // missing end
        lib.tracks[0].cues = vec![lp, hot, hot2, outro];
        if let Node::Playlist { entries, .. } = &mut lib.playlists[0] {
            entries.push(TrackId(42));
        }
        let issues = lib.validate();
        let expected = vec![
            ValidationIssue::RatingOutOfRange {
                track: 0,
                rating: 6,
            },
            ValidationIssue::UnsortedGrid { track: 0 },
            ValidationIssue::InvalidGridMarker {
                track: 0,
                marker: 1,
            },
            ValidationIssue::LoopEndNotAfterStart { track: 0, cue: 0 },
            ValidationIssue::DuplicateHotCueSlot { track: 0, slot: 0 },
            ValidationIssue::MissingCueEnd { track: 0, cue: 3 },
            ValidationIssue::TrackIdMismatch {
                track: 1,
                id: TrackId(5),
            },
            ValidationIssue::EmptyGrid { track: 1 },
            ValidationIssue::DanglingTrackId {
                playlist: vec!["Top".into()],
                id: TrackId(42),
            },
        ];
        assert_eq!(issues, expected);
    }
}
