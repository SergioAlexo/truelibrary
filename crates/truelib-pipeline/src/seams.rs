//! Integration seam to truelib-paths (T05) and truelib-transform (T06).
//!
//! Those crates were written in parallel with this one. Everything the pipeline needs from
//! them goes through this module, with a small local implementation, so integrating them is
//! a swap confined to this file:
//!
//! - [`PathMap`] → `truelib_paths::PathMap` (prefix rewrites, `exists_cached`).
//! - [`match_tracks`] → `truelib_paths::TrackMatcher` (path, mapped path, name + size,
//!   artist + title + duration; ambiguous matches are never merged).
//! - [`fit`], [`FitPolicy`], [`LossSummary`] → `truelib_transform::{fit, FitPolicy,
//!   LossSummary}`.
//!
//! The local versions are deliberately minimal: exact-path matching only, and a fit that
//! enforces only the basic capability limits.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use truelib_core::{Capabilities, ColorSupport, CueKindTag, GridSupport, Limit, Loss, LossKind};
use truelib_model::{Library, Node, TrackId};

// ---------------------------------------------------------------------------------------
// Path map (T05: truelib_paths::PathMap)
// ---------------------------------------------------------------------------------------

/// Ordered `--map-path FROM=TO` prefix rewrites; the first matching rule wins.
/// Case-insensitive and separator-agnostic on Windows.
#[derive(Debug, Clone, Default)]
pub(crate) struct PathMap {
    rules: Vec<(String, String)>,
}

impl PathMap {
    pub(crate) fn new(rules: &[(String, String)]) -> PathMap {
        PathMap {
            rules: rules.to_vec(),
        }
    }

    /// The rewritten path, or `None` if no rule applies.
    pub(crate) fn apply(&self, path: &Path) -> Option<PathBuf> {
        let s = path.to_string_lossy();
        for (from, to) in &self.rules {
            if from.is_empty() {
                continue;
            }
            if let Some(rest) = strip_prefix(&s, from) {
                let boundary =
                    rest.is_empty() || rest.starts_with(['/', '\\']) || from.ends_with(['/', '\\']);
                if boundary {
                    return Some(PathBuf::from(format!("{to}{rest}")));
                }
            }
        }
        None
    }
}

fn strip_prefix<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if cfg!(windows) {
        let norm = |c: char| {
            if c == '\\' {
                '/'
            } else {
                c.to_ascii_lowercase()
            }
        };
        let mut it = s.char_indices();
        for pc in prefix.chars() {
            let (_, sc) = it.next()?;
            if norm(sc) != norm(pc) {
                return None;
            }
        }
        let idx = it.next().map(|(i, _)| i).unwrap_or(s.len());
        Some(&s[idx..])
    } else {
        s.strip_prefix(prefix)
    }
}

// ---------------------------------------------------------------------------------------
// Track matching (T05: truelib_paths::TrackMatcher)
// ---------------------------------------------------------------------------------------

/// Source → target track matches.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Matches {
    /// Per source track (index = source `TrackId`): the matched target track.
    pub(crate) by_source: Vec<Option<TrackId>>,
    /// Source tracks with several equally good target candidates. They are neither merged
    /// nor appended.
    pub(crate) ambiguous: Vec<(TrackId, Vec<TrackId>)>,
}

/// Matches source tracks to target tracks by exact canonical path (paths are already
/// mapped). Several target tracks with the same path make the match ambiguous.
pub(crate) fn match_tracks(source: &Library, target: &Library) -> Matches {
    let mut by_path: HashMap<&Path, Vec<TrackId>> = HashMap::new();
    for t in &target.tracks {
        by_path
            .entry(t.location.path.as_path())
            .or_default()
            .push(t.id);
    }
    let mut m = Matches::default();
    for s in &source.tracks {
        match by_path.get(s.location.path.as_path()).map(Vec::as_slice) {
            Some([one]) => m.by_source.push(Some(*one)),
            Some(many) if many.len() > 1 => {
                m.ambiguous.push((s.id, many.to_vec()));
                m.by_source.push(None);
            }
            _ => m.by_source.push(None),
        }
    }
    m
}

// ---------------------------------------------------------------------------------------
// Fitting (T06: truelib_transform::{fit, FitPolicy, LossSummary})
// ---------------------------------------------------------------------------------------

/// How to fit a library to a target's capabilities. Placeholder for
/// `truelib_transform::FitPolicy` (T06), which will replace this type.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FitPolicy {
    /// Renumber hot cues that do not fit into free low slots instead of demoting them.
    /// Not used by the placeholder fit.
    pub compact_slots: bool,
}

/// Aggregated losses for reports: counts per kind plus the first examples. Placeholder for
/// `truelib_transform::LossSummary` (T06).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LossSummary {
    /// Total number of losses.
    pub total: usize,
    /// Count per kind, in order of first appearance.
    pub by_kind: Vec<(LossKind, usize)>,
    /// The first [`LossSummary::MAX_EXAMPLES`] losses.
    pub examples: Vec<Loss>,
}

impl LossSummary {
    /// How many example losses are kept.
    pub const MAX_EXAMPLES: usize = 20;

    /// Aggregates losses.
    pub fn from_losses(losses: &[Loss]) -> LossSummary {
        let mut by_kind: Vec<(LossKind, usize)> = Vec::new();
        for l in losses {
            match by_kind.iter_mut().find(|(k, _)| *k == l.kind) {
                Some((_, n)) => *n += 1,
                None => by_kind.push((l.kind.clone(), 1)),
            }
        }
        LossSummary {
            total: losses.len(),
            by_kind,
            examples: losses.iter().take(Self::MAX_EXAMPLES).cloned().collect(),
        }
    }

    /// True if nothing was lost.
    pub fn is_empty(&self) -> bool {
        self.total == 0
    }
}

/// Minimal capability fit: drops cue kinds, hot slots, memory cues, grids, colours, cue
/// names, ratings and play counts the target cannot store, flattens folders and
/// materializes smart playlists. Field-level losses are reported once per library.
pub(crate) fn fit(lib: &Library, caps: &Capabilities, _policy: &FitPolicy) -> (Library, Vec<Loss>) {
    let mut out = lib.clone();
    let mut losses = Vec::new();
    let mut fields: BTreeSet<&'static str> = BTreeSet::new();

    for t in &mut out.tracks {
        let id = t.id;
        if caps.grid == GridSupport::None && t.grid.take().is_some() {
            fields.insert("grid");
        }
        if !caps.rating && t.rating.take().is_some() {
            fields.insert("rating");
        }
        if !caps.play_count && t.play_count.take().is_some() {
            fields.insert("play_count");
        }
        if caps.track_colors == ColorSupport::None && t.color.take().is_some() {
            fields.insert("track_color");
        }

        let mut kept = Vec::with_capacity(t.cues.len());
        for mut c in std::mem::take(&mut t.cues) {
            if !caps.supports_cue_kind(CueKindTag::of(&c.kind)) {
                losses.push(loss(id, LossKind::FieldUnsupported("cue kind".into()), &c));
                continue;
            }
            if let Some(slot) = c.slot {
                if slot >= caps.hot_cues {
                    if caps.memory_cues != Limit::None {
                        c.slot = None;
                        losses.push(loss(id, LossKind::HotCueDemotedToMemory, &c));
                    } else {
                        losses.push(loss(id, LossKind::HotCueDropped, &c));
                        continue;
                    }
                }
            }
            if !caps.cue_names && c.name.take().is_some() {
                fields.insert("cue_name");
            }
            if let (Some(max), Some(name)) = (caps.max_cue_name_len, c.name.as_mut()) {
                if name.chars().count() > max {
                    *name = name.chars().take(max).collect();
                    losses.push(loss(id, LossKind::NameTruncated, &c));
                }
            }
            if caps.cue_colors == ColorSupport::None && c.color.take().is_some() {
                fields.insert("cue_color");
            }
            kept.push(c);
        }
        // Memory cue limit: keep the earliest.
        let mut memory: Vec<usize> = (0..kept.len())
            .filter(|&i| kept[i].slot.is_none())
            .collect();
        memory.sort_by(|&a, &b| kept[a].start.0.total_cmp(&kept[b].start.0));
        let allowed = match caps.memory_cues {
            Limit::None => 0,
            Limit::Max(n) => n as usize,
            Limit::Unlimited => usize::MAX,
        };
        let drop: BTreeSet<usize> = memory.into_iter().skip(allowed).collect();
        for (i, c) in kept.into_iter().enumerate() {
            if drop.contains(&i) {
                losses.push(loss(
                    id,
                    LossKind::FieldUnsupported("memory cue".into()),
                    &c,
                ));
            } else {
                t.cues.push(c);
            }
        }
    }

    if !caps.smart_playlists {
        materialize(&mut out.playlists, &mut losses);
    }
    if !caps.folders && out.playlists.iter().any(Node::is_folder) {
        let mut flat = Vec::new();
        flatten(std::mem::take(&mut out.playlists), "", &mut flat);
        out.playlists = flat;
        fields.insert("folders");
    }

    for f in fields {
        losses.push(Loss {
            track: None,
            playlist: None,
            kind: LossKind::FieldUnsupported(f.to_string()),
            detail: format!("{f} is not supported by the target"),
        });
    }
    (out, losses)
}

fn loss(track: TrackId, kind: LossKind, cue: &truelib_model::Cue) -> Loss {
    Loss {
        track: Some(track),
        playlist: None,
        detail: format!("{:?} at {:.0} ms: {kind:?}", cue.kind, cue.start.0),
        kind,
    }
}

fn materialize(nodes: &mut [Node], losses: &mut Vec<Loss>) {
    for n in nodes {
        match n {
            Node::Folder { children, .. } => materialize(children, losses),
            Node::Smart {
                name,
                materialized,
                source_ids,
                extras,
                ..
            } => {
                losses.push(Loss {
                    track: None,
                    playlist: Some(name.clone()),
                    kind: LossKind::SmartPlaylistMaterialized,
                    detail: format!("smart playlist {name} written as a plain playlist"),
                });
                *n = Node::Playlist {
                    name: std::mem::take(name),
                    entries: std::mem::take(materialized),
                    source_ids: std::mem::take(source_ids),
                    extras: std::mem::take(extras),
                };
            }
            Node::Playlist { .. } => {}
        }
    }
}

fn flatten(nodes: Vec<Node>, prefix: &str, out: &mut Vec<Node>) {
    for n in nodes {
        match n {
            Node::Folder { name, children, .. } => {
                flatten(children, &format!("{prefix}{name} / "), out);
            }
            mut leaf => {
                let name = leaf.name_mut();
                *name = format!("{prefix}{name}");
                out.push(leaf);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use truelib_model::{Cue, CueKind, Ms, SmartRules, Track};

    #[test]
    fn path_map_first_rule_wins_and_respects_boundaries() {
        let m = PathMap::new(&[
            ("/Music/Old".into(), "/Volumes/X".into()),
            ("/Music".into(), "/M".into()),
        ]);
        assert_eq!(
            m.apply(Path::new("/Music/Old/a.mp3")),
            Some(PathBuf::from("/Volumes/X/a.mp3"))
        );
        assert_eq!(
            m.apply(Path::new("/Music/b.mp3")),
            Some(PathBuf::from("/M/b.mp3"))
        );
        assert_eq!(m.apply(Path::new("/Musical/c.mp3")), None);
        assert_eq!(m.apply(Path::new("/Other/c.mp3")), None);
    }

    #[cfg(windows)]
    #[test]
    fn path_map_is_case_and_separator_insensitive_on_windows() {
        let m = PathMap::new(&[("d:/music".into(), "E:\\Tunes".into())]);
        assert_eq!(
            m.apply(Path::new("D:\\Music\\a.mp3")),
            Some(PathBuf::from("E:\\Tunes\\a.mp3"))
        );
    }

    fn track(path: &str) -> Track {
        let mut t = Track::default();
        t.location.path = PathBuf::from(path);
        t
    }

    #[test]
    fn matcher_exact_and_ambiguous() {
        let mut src = Library::default();
        src.add_track(track("/a"));
        src.add_track(track("/b"));
        src.add_track(track("/c"));
        let mut dst = Library::default();
        dst.add_track(track("/b"));
        dst.add_track(track("/c"));
        dst.add_track(track("/c"));
        let m = match_tracks(&src, &dst);
        assert_eq!(m.by_source, vec![None, Some(TrackId(0)), None]);
        assert_eq!(
            m.ambiguous,
            vec![(TrackId(2), vec![TrackId(1), TrackId(2)])]
        );
    }

    #[test]
    fn fit_enforces_basic_caps() {
        let caps = Capabilities {
            hot_cues: 2,
            memory_cues: Limit::Max(1),
            cue_kinds: &[CueKindTag::Cue],
            ..Capabilities::NONE
        };
        let mut lib = Library::default();
        let mut t = track("/a");
        t.rating = Some(3);
        let hot = |slot, ms| Cue {
            slot: Some(slot),
            ..Cue::new(CueKind::Cue, Ms(ms))
        };
        t.cues = vec![
            hot(0, 1.0),
            hot(5, 2.0),
            Cue::new(CueKind::Cue, Ms(0.5)),
            Cue::new(CueKind::Loop, Ms(3.0)),
        ];
        let id = lib.add_track(t);
        lib.playlists = vec![Node::folder(
            "F",
            vec![Node::smart("S", SmartRules::default(), vec![id])],
        )];
        let (out, losses) = fit(&lib, &caps, &FitPolicy::default());
        let t = &out.tracks[0];
        assert_eq!(t.rating, None);
        // slot 5 demoted to memory, then the memory limit keeps only the earliest (0.5 ms).
        let starts: Vec<f64> = t.cues.iter().map(|c| c.start.0).collect();
        assert_eq!(starts, vec![1.0, 0.5]);
        assert_eq!(out.playlists, vec![Node::playlist("F / S", vec![id])]);
        let summary = LossSummary::from_losses(&losses);
        assert!(summary
            .by_kind
            .contains(&(LossKind::HotCueDemotedToMemory, 1)));
        assert!(summary
            .by_kind
            .contains(&(LossKind::SmartPlaylistMaterialized, 1)));
        assert!(summary
            .by_kind
            .contains(&(LossKind::FieldUnsupported("rating".into()), 1)));
        assert_eq!(summary.total, losses.len());
        assert!(!summary.is_empty());
    }
}
