//! Deciding which target-library track is the same file as a source-library track
//! ([`TrackMatcher`]).
//!
//! Steps, per source track, first hit wins:
//! 1. [`MatchKind::ExactPath`]: same canonical path ([`CanonicalPath::match_key`], so
//!    case-insensitive on Windows, NFC everywhere).
//! 2. [`MatchKind::MappedPath`]: same path after the [`PathMap`].
//! 3. [`MatchKind::NameAndSize`]: same file name (case-insensitive) and same size in bytes.
//! 4. [`MatchKind::TagsAndDuration`]: same artist and title (trimmed, case- and
//!    whitespace-insensitive) and duration within ±1 s.
//!
//! Steps 3–4 only consider target tracks not already claimed by steps 1–2. When a step
//! finds several candidates, step 3's candidates are narrowed with step 4's rule; anything
//! still not unique is reported in [`MatchReport::ambiguous`] and **never** matched. If two
//! source tracks fuzzily (steps 3–4) pick the same target, both become ambiguous.
//!
//! Sizes come from [`truelib_model::FileInfo::size`]; with
//! [`TrackMatcher::with_fs_cache`] missing sizes are read from disk.

use std::collections::{BTreeMap, HashMap, HashSet};

use truelib_model::{Library, Track, TrackId};

use crate::{CanonicalPath, FsCache, PathMap};

/// How a match was found, strongest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MatchKind {
    /// Same canonical path.
    ExactPath,
    /// Same path after `--map-path` rewriting.
    MappedPath,
    /// Same file name and size.
    NameAndSize,
    /// Same artist + title and duration within tolerance.
    TagsAndDuration,
}

impl MatchKind {
    /// Confidence in `0.0..=1.0`: 1.0, 0.95, 0.8, 0.6.
    pub fn confidence(self) -> f32 {
        match self {
            MatchKind::ExactPath => 1.0,
            MatchKind::MappedPath => 0.95,
            MatchKind::NameAndSize => 0.8,
            MatchKind::TagsAndDuration => 0.6,
        }
    }
}

/// One accepted match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackMatch {
    /// Source track.
    pub source: TrackId,
    /// Target track.
    pub target: TrackId,
    /// How it was found.
    pub kind: MatchKind,
}

impl TrackMatch {
    /// Shortcut for `self.kind.confidence()`.
    pub fn confidence(&self) -> f32 {
        self.kind.confidence()
    }
}

/// A source track with several possible targets. Not matched; the caller should treat it
/// as new (or ask the user).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ambiguity {
    /// Source track.
    pub source: TrackId,
    /// Possible targets, ascending.
    pub candidates: Vec<TrackId>,
    /// Step at which the ambiguity was found.
    pub kind: MatchKind,
}

/// Result of [`TrackMatcher::match_libraries`]. Every source track appears in exactly one
/// of the three lists, each sorted by source id.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MatchReport {
    /// Accepted matches.
    pub matches: Vec<TrackMatch>,
    /// Ambiguous source tracks (not matched).
    pub ambiguous: Vec<Ambiguity>,
    /// Source tracks with no candidate.
    pub unmatched: Vec<TrackId>,
}

impl MatchReport {
    /// The matched target for `source`, if any.
    pub fn target_of(&self, source: TrackId) -> Option<TrackId> {
        self.matches
            .iter()
            .find(|m| m.source == source)
            .map(|m| m.target)
    }

    /// `source → target` for all matches.
    pub fn as_map(&self) -> BTreeMap<TrackId, TrackId> {
        self.matches.iter().map(|m| (m.source, m.target)).collect()
    }
}

/// Matches source tracks to target tracks; see the module docs for the rules.
#[derive(Debug, Clone, Copy)]
pub struct TrackMatcher<'a> {
    path_map: Option<&'a PathMap>,
    fs: Option<&'a FsCache>,
    duration_tolerance_ms: f64,
}

impl Default for TrackMatcher<'_> {
    fn default() -> Self {
        Self::new()
    }
}

enum Outcome {
    Match(TrackId, MatchKind),
    Ambiguous(Vec<TrackId>, MatchKind),
    None,
}

impl<'a> TrackMatcher<'a> {
    /// No path map, no disk access, ±1000 ms duration tolerance.
    pub fn new() -> Self {
        TrackMatcher {
            path_map: None,
            fs: None,
            duration_tolerance_ms: 1000.0,
        }
    }

    /// Enables step 2 with this map.
    pub fn with_path_map(mut self, map: &'a PathMap) -> Self {
        self.path_map = Some(map);
        self
    }

    /// Reads missing file sizes from disk (through the cache) for step 3.
    pub fn with_fs_cache(mut self, fs: &'a FsCache) -> Self {
        self.fs = Some(fs);
        self
    }

    /// Changes the step-4 duration tolerance (milliseconds, inclusive).
    pub fn with_duration_tolerance_ms(mut self, ms: f64) -> Self {
        self.duration_tolerance_ms = ms;
        self
    }

    fn size_of(&self, t: &Track, p: Option<&CanonicalPath>) -> Option<u64> {
        t.file
            .size
            .or_else(|| self.fs?.file_size(&p?.to_path_buf()))
    }

    /// Maps every source track to at most one target track.
    pub fn match_libraries(&self, source: &Library, target: &Library) -> MatchReport {
        // Target indexes.
        let tpaths: Vec<Option<CanonicalPath>> = target
            .tracks
            .iter()
            .map(|t| CanonicalPath::from_path(&t.location.path).ok())
            .collect();
        let mut by_path: HashMap<String, Vec<TrackId>> = HashMap::new();
        let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
        let mut by_tags: HashMap<(String, String), Vec<usize>> = HashMap::new();
        for (i, (t, p)) in target.tracks.iter().zip(&tpaths).enumerate() {
            if let Some(p) = p {
                by_path.entry(p.match_key()).or_default().push(t.id);
                if let Some(n) = p.file_name() {
                    by_name.entry(n.to_lowercase()).or_default().push(i);
                }
            }
            if let Some(k) = tag_key(t) {
                by_tags.entry(k).or_default().push(i);
            }
        }

        let mut outcomes: Vec<(TrackId, Outcome)> = Vec::with_capacity(source.tracks.len());
        let mut claimed: HashSet<TrackId> = HashSet::new();
        let mut pending: Vec<usize> = Vec::new();

        // Steps 1–2.
        for (si, s) in source.tracks.iter().enumerate() {
            let sp = CanonicalPath::from_path(&s.location.path).ok();
            let mut out = Outcome::None;
            if let Some(sp) = &sp {
                out = path_lookup(&by_path, sp, MatchKind::ExactPath);
                if matches!(out, Outcome::None) {
                    if let Some(mapped) = self.path_map.and_then(|m| m.apply(sp)) {
                        out = path_lookup(&by_path, &mapped, MatchKind::MappedPath);
                    }
                }
            }
            match out {
                Outcome::Match(t, _) => {
                    claimed.insert(t);
                }
                Outcome::None => pending.push(si),
                Outcome::Ambiguous(..) => {}
            }
            outcomes.push((s.id, out));
        }

        // Steps 3–4 on the rest.
        for &si in &pending {
            let s = &source.tracks[si];
            let sp = CanonicalPath::from_path(&s.location.path).ok();
            let unclaimed = |v: &Vec<usize>| -> Vec<usize> {
                v.iter()
                    .copied()
                    .filter(|&i| !claimed.contains(&target.tracks[i].id))
                    .collect()
            };

            // Step 3.
            let mut step3: Vec<usize> = Vec::new();
            let mapped = sp
                .as_ref()
                .and_then(|p| self.path_map.and_then(|m| m.apply(p)));
            let size_path = mapped.as_ref().or(sp.as_ref());
            if let (Some(name), Some(size)) = (
                sp.as_ref().and_then(|p| p.file_name()),
                self.size_of(s, size_path),
            ) {
                if let Some(c) = by_name.get(&name.to_lowercase()) {
                    step3 = unclaimed(c)
                        .into_iter()
                        .filter(|&i| {
                            self.size_of(&target.tracks[i], tpaths[i].as_ref()) == Some(size)
                        })
                        .collect();
                }
            }

            let ids = |v: &[usize]| -> Vec<TrackId> {
                let mut ids: Vec<TrackId> = v.iter().map(|&i| target.tracks[i].id).collect();
                ids.sort();
                ids
            };
            let out = match step3.len() {
                1 => Outcome::Match(target.tracks[step3[0]].id, MatchKind::NameAndSize),
                0 => {
                    // Step 4 over all unclaimed targets.
                    let c4 = self.step4(s, &by_tags, target, &unclaimed);
                    match c4.len() {
                        0 => Outcome::None,
                        1 => Outcome::Match(target.tracks[c4[0]].id, MatchKind::TagsAndDuration),
                        _ => Outcome::Ambiguous(ids(&c4), MatchKind::TagsAndDuration),
                    }
                }
                _ => {
                    // Narrow step 3's candidates with step 4's rule.
                    let c4 = self.step4(s, &by_tags, target, &unclaimed);
                    let narrowed: Vec<usize> =
                        step3.iter().copied().filter(|i| c4.contains(i)).collect();
                    if narrowed.len() == 1 {
                        Outcome::Match(target.tracks[narrowed[0]].id, MatchKind::NameAndSize)
                    } else {
                        Outcome::Ambiguous(ids(&step3), MatchKind::NameAndSize)
                    }
                }
            };
            outcomes[si].1 = out;
        }

        // Two sources fuzzily claiming one target: neither is matched.
        let mut fuzzy_uses: HashMap<TrackId, usize> = HashMap::new();
        for (_, o) in &outcomes {
            if let Outcome::Match(t, k) = o {
                if *k >= MatchKind::NameAndSize {
                    *fuzzy_uses.entry(*t).or_default() += 1;
                }
            }
        }

        let mut report = MatchReport::default();
        for (sid, o) in outcomes {
            match o {
                Outcome::Match(t, k) if k >= MatchKind::NameAndSize && fuzzy_uses[&t] > 1 => {
                    report.ambiguous.push(Ambiguity {
                        source: sid,
                        candidates: vec![t],
                        kind: k,
                    });
                }
                Outcome::Match(t, k) => report.matches.push(TrackMatch {
                    source: sid,
                    target: t,
                    kind: k,
                }),
                Outcome::Ambiguous(c, k) => report.ambiguous.push(Ambiguity {
                    source: sid,
                    candidates: c,
                    kind: k,
                }),
                Outcome::None => report.unmatched.push(sid),
            }
        }
        report.matches.sort_by_key(|m| m.source);
        report.ambiguous.sort_by_key(|a| a.source);
        report.unmatched.sort();
        report
    }

    /// Indexes of unclaimed targets with the same tag key and duration within tolerance.
    fn step4(
        &self,
        s: &Track,
        by_tags: &HashMap<(String, String), Vec<usize>>,
        target: &Library,
        unclaimed: &dyn Fn(&Vec<usize>) -> Vec<usize>,
    ) -> Vec<usize> {
        let (Some(key), Some(d)) = (tag_key(s), s.file.duration_ms) else {
            return Vec::new();
        };
        let Some(c) = by_tags.get(&key) else {
            return Vec::new();
        };
        unclaimed(c)
            .into_iter()
            .filter(|&i| {
                target.tracks[i]
                    .file
                    .duration_ms
                    .is_some_and(|td| (td.0 - d.0).abs() <= self.duration_tolerance_ms)
            })
            .collect()
    }
}

fn path_lookup(
    by_path: &HashMap<String, Vec<TrackId>>,
    p: &CanonicalPath,
    kind: MatchKind,
) -> Outcome {
    match by_path.get(&p.match_key()).map(Vec::as_slice) {
        None | Some([]) => Outcome::None,
        Some([t]) => Outcome::Match(*t, kind),
        Some(many) => {
            let mut c = many.to_vec();
            c.sort();
            Outcome::Ambiguous(c, kind)
        }
    }
}

/// Lower-case, trimmed, whitespace-collapsed string; `None` if empty.
fn norm(s: Option<&str>) -> Option<String> {
    let n = s?
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    (!n.is_empty()).then_some(n)
}

fn tag_key(t: &Track) -> Option<(String, String)> {
    Some((
        norm(t.tags.artist.as_deref())?,
        norm(t.tags.title.as_deref())?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use truelib_model::{Ms, TrackLocation};

    fn track(path: &str, size: Option<u64>, artist: &str, title: &str, dur: Option<f64>) -> Track {
        let mut t = Track {
            location: TrackLocation {
                path: path.into(),
                ..Default::default()
            },
            ..Default::default()
        };
        t.file.size = size;
        t.file.duration_ms = dur.map(Ms);
        t.tags.artist = (!artist.is_empty()).then(|| artist.to_string());
        t.tags.title = (!title.is_empty()).then(|| title.to_string());
        t
    }

    fn lib(tracks: Vec<Track>) -> Library {
        let mut l = Library::default();
        for t in tracks {
            l.add_track(t);
        }
        l
    }

    fn id(n: u32) -> TrackId {
        TrackId(n)
    }

    #[test]
    fn exact_and_case_insensitive_windows() {
        let s = lib(vec![
            track(r"C:\Music\A.mp3", None, "", "", None),
            track("/Users/x/B.mp3", None, "", "", None),
            track("/Users/x/c.mp3", None, "", "", None),
        ]);
        let t = lib(vec![
            track("/Users/x/C.mp3", None, "", "", None),
            track("c:/music/a.MP3", None, "", "", None),
            track("/Users/x/B.mp3", None, "", "", None),
        ]);
        let r = TrackMatcher::new().match_libraries(&s, &t);
        assert_eq!(r.target_of(id(0)), Some(id(1)));
        assert_eq!(r.target_of(id(1)), Some(id(2)));
        // POSIX is case-sensitive.
        assert_eq!(r.unmatched, vec![id(2)]);
        assert!(r.matches.iter().all(|m| m.kind == MatchKind::ExactPath));
    }

    #[test]
    fn nfc_vs_nfd() {
        let s = lib(vec![track("/Music/Cafe\u{301}.mp3", None, "", "", None)]);
        let t = lib(vec![track("/Music/Caf\u{e9}.mp3", None, "", "", None)]);
        let r = TrackMatcher::new().match_libraries(&s, &t);
        assert_eq!(r.matches[0].kind, MatchKind::ExactPath);
    }

    #[test]
    fn mapped_path() {
        let map = PathMap::from_args([r"C:\Music=/Volumes/USB/Music"]).unwrap();
        let s = lib(vec![track(r"C:\Music\House\a.mp3", None, "", "", None)]);
        let t = lib(vec![track(
            "/Volumes/USB/Music/House/a.mp3",
            None,
            "",
            "",
            None,
        )]);
        assert!(TrackMatcher::new()
            .match_libraries(&s, &t)
            .matches
            .is_empty());
        let r = TrackMatcher::new()
            .with_path_map(&map)
            .match_libraries(&s, &t);
        assert_eq!(
            r.matches,
            vec![TrackMatch {
                source: id(0),
                target: id(0),
                kind: MatchKind::MappedPath
            }]
        );
        assert_eq!(r.matches[0].confidence(), 0.95);
    }

    #[test]
    fn renamed_folder_name_and_size() {
        let s = lib(vec![
            track(r"C:\Old\a.mp3", Some(100), "", "", None),
            // Same name, different size: no match.
            track(r"C:\Old\b.mp3", Some(200), "", "", None),
        ]);
        let t = lib(vec![
            track("/New/Place/A.MP3", Some(100), "", "", None),
            track("/New/b.mp3", Some(201), "", "", None),
        ]);
        let r = TrackMatcher::new().match_libraries(&s, &t);
        assert_eq!(r.matches.len(), 1);
        assert_eq!(r.matches[0].target, id(0));
        assert_eq!(r.matches[0].kind, MatchKind::NameAndSize);
        assert_eq!(r.unmatched, vec![id(1)]);
    }

    #[test]
    fn renamed_file_tags_and_duration() {
        let s = lib(vec![
            track(
                "/a/01 - Song.mp3",
                None,
                "  Daft  Punk ",
                "Around the World",
                Some(429_000.0),
            ),
            track("/a/x.mp3", None, "Artist", "Title", Some(200_000.0)),
        ]);
        let t = lib(vec![
            track(
                "/b/daft punk - around the world.mp3",
                None,
                "daft punk",
                "AROUND THE WORLD",
                Some(429_900.0),
            ),
            // Duration off by more than 1 s.
            track("/b/y.mp3", None, "Artist", "Title", Some(201_001.0)),
        ]);
        let r = TrackMatcher::new().match_libraries(&s, &t);
        assert_eq!(r.target_of(id(0)), Some(id(0)));
        assert_eq!(r.matches[0].kind, MatchKind::TagsAndDuration);
        assert_eq!(r.unmatched, vec![id(1)]);
        let r = TrackMatcher::new()
            .with_duration_tolerance_ms(2000.0)
            .match_libraries(&s, &t);
        assert_eq!(r.target_of(id(1)), Some(id(1)));
    }

    #[test]
    fn duplicates_are_ambiguous() {
        let s = lib(vec![
            // Two targets with same name + size.
            track("/s/dup.mp3", Some(10), "", "", None),
            // Two targets with same tags + duration.
            track("/s/x.mp3", None, "A", "T", Some(1000.0)),
        ]);
        let t = lib(vec![
            track("/t1/dup.mp3", Some(10), "", "", None),
            track("/t2/dup.mp3", Some(10), "", "", None),
            track("/t/y1.mp3", None, "A", "T", Some(1200.0)),
            track("/t/y2.mp3", None, "a", "t", Some(800.0)),
        ]);
        let r = TrackMatcher::new().match_libraries(&s, &t);
        assert!(r.matches.is_empty());
        assert_eq!(
            r.ambiguous,
            vec![
                Ambiguity {
                    source: id(0),
                    candidates: vec![id(0), id(1)],
                    kind: MatchKind::NameAndSize
                },
                Ambiguity {
                    source: id(1),
                    candidates: vec![id(2), id(3)],
                    kind: MatchKind::TagsAndDuration
                },
            ]
        );
    }

    #[test]
    fn name_size_tie_broken_by_tags() {
        let s = lib(vec![track(
            "/s/dup.mp3",
            Some(10),
            "A",
            "One",
            Some(5000.0),
        )]);
        let t = lib(vec![
            track("/t1/dup.mp3", Some(10), "A", "Two", Some(5000.0)),
            track("/t2/dup.mp3", Some(10), "A", "One", Some(5000.0)),
        ]);
        let r = TrackMatcher::new().match_libraries(&s, &t);
        assert_eq!(r.target_of(id(0)), Some(id(1)));
        assert_eq!(r.matches[0].kind, MatchKind::NameAndSize);
    }

    #[test]
    fn exact_claims_beat_fuzzy_and_fuzzy_conflicts_are_ambiguous() {
        let s = lib(vec![
            track("/t/a.mp3", Some(10), "", "", None),
            // Would fuzzy-match /t/a.mp3 by name+size, but it is claimed exactly.
            track("/s/a.mp3", Some(10), "", "", None),
            // Two different sources fuzzily pick the same single target.
            track("/s1/b.mp3", Some(5), "", "", None),
            track("/s2/b.mp3", Some(5), "", "", None),
        ]);
        let t = lib(vec![
            track("/t/a.mp3", Some(10), "", "", None),
            track("/t/b.mp3", Some(5), "", "", None),
        ]);
        let r = TrackMatcher::new().match_libraries(&s, &t);
        assert_eq!(r.target_of(id(0)), Some(id(0)));
        assert_eq!(r.unmatched, vec![id(1)]);
        assert_eq!(
            r.ambiguous.iter().map(|a| a.source).collect::<Vec<_>>(),
            vec![id(2), id(3)]
        );
    }

    #[test]
    fn duplicate_target_paths_are_ambiguous() {
        let s = lib(vec![track(r"C:\a.mp3", None, "", "", None)]);
        let t = lib(vec![
            track(r"C:\A.mp3", None, "", "", None),
            track(r"c:\a.mp3", None, "", "", None),
        ]);
        let r = TrackMatcher::new().match_libraries(&s, &t);
        assert_eq!(r.ambiguous[0].kind, MatchKind::ExactPath);
        assert_eq!(r.ambiguous[0].candidates, vec![id(0), id(1)]);
        assert!(r.as_map().is_empty());
    }

    #[test]
    fn sizes_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("n.mp3");
        std::fs::write(&f, b"abc").unwrap();
        let s = lib(vec![track(&f.to_string_lossy(), None, "", "", None)]);
        let t = lib(vec![track("/elsewhere/n.mp3", Some(3), "", "", None)]);
        assert!(TrackMatcher::new()
            .match_libraries(&s, &t)
            .matches
            .is_empty());
        let fs = FsCache::new();
        let r = TrackMatcher::new()
            .with_fs_cache(&fs)
            .match_libraries(&s, &t);
        assert_eq!(r.matches[0].kind, MatchKind::NameAndSize);
    }
}
