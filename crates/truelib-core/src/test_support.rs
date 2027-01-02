//! Test helpers for format crates. [`library_diffs_under`] and [`assert_library_eq_under`] are
//! always available (the pipeline uses them to verify writes); `fixture_copy` needs
//! feature `test-support`.
//!
//! Every format's round-trip test compares the library it wrote with the library it read
//! back using [`assert_library_eq_under`], which only checks what the format's
//! [`Capabilities`] claim it can store.
//!
//! Comparison rules (`a` = expected, `b` = actual):
//! - Tracks are matched by canonical `location.path` (track order and `TrackId`s may differ);
//!   the track counts must be equal.
//! - Tags: `title` and `artist` must be equal; every other tag is compared only when both
//!   sides have a value (formats store different tag sets).
//! - `key` is compared when both sides have one. `bpm` must match (0.001) when the format has
//!   a grid; otherwise only when both have one.
//! - `rating` / `play_count` when claimed (`None` equals `Some(0)`); track colour RGB when
//!   `track_colors` is not `None`.
//! - Grid: `Constant` compares the first marker (position 1 ms, BPM 0.001, `beat_in_bar`);
//!   `Variable` compares every marker.
//! - Cues (when the format has any): only cues of kinds in `cue_kinds`, ordered by
//!   (hot slot, kind, start, end); kind, start/end/jump target (1 ms), slot, name (if `cue_names`),
//!   colour (if `cue_colors` is not `None`).
//! - Playlists: with `folders`, the trees must match (names, structure, entries as track
//!   paths); without, the flattened playlists are compared by leaf name and entries. A smart
//!   playlist must stay smart (same rules) only if `smart_playlists`; otherwise it compares
//!   as a plain playlist of its materialized entries.
//! - Not compared: dates, file info, `locked`/`active_loop`, `source_ids`, `extras`,
//!   `source`.

use std::collections::HashMap;
use std::path::Path;

use truelib_model::{
    approx_eq, BeatGrid, Cue, CueKind, Library, Node, SmartRules, Track, TrackId, BPM_TOLERANCE,
    TIMING_TOLERANCE_MS,
};

use crate::{Capabilities, ColorSupport, CueKindTag, GridSupport};

/// Panics with every difference between `a` (expected) and `b` (actual) that `caps` claims
/// the format can store. Positions use a 1 ms tolerance and BPM 0.001. See the module
/// docs for the exact rules.
#[track_caller]
pub fn assert_library_eq_under(caps: &Capabilities, a: &Library, b: &Library) {
    let diffs = library_diffs_under(caps, a, b);
    if !diffs.is_empty() {
        panic!(
            "libraries differ under capabilities ({} difference(s)):\n  {}",
            diffs.len(),
            diffs.join("\n  ")
        );
    }
}

/// The differences [`assert_library_eq_under`] would report, one message each.
pub fn library_diffs_under(caps: &Capabilities, a: &Library, b: &Library) -> Vec<String> {
    let mut out = Vec::new();
    if a.tracks.len() != b.tracks.len() {
        out.push(format!(
            "track count: expected {}, got {}",
            a.tracks.len(),
            b.tracks.len()
        ));
    }
    let mut by_path: HashMap<&Path, &Track> = HashMap::new();
    for t in &b.tracks {
        if by_path.insert(t.location.path.as_path(), t).is_some() {
            out.push(format!(
                "duplicate track path in actual: {}",
                t.location.path.display()
            ));
        }
    }
    for ta in &a.tracks {
        match by_path.get(ta.location.path.as_path()) {
            Some(tb) => compare_track(caps, ta, tb, &mut out),
            None => out.push(format!("track missing: {}", ta.location.path.display())),
        }
    }

    let pa = Paths(a);
    let pb = Paths(b);
    if caps.folders {
        compare_nodes(caps, "", &a.playlists, &pa, &b.playlists, &pb, &mut out);
    } else {
        let fa = a.all_playlists_flat();
        let fb = b.all_playlists_flat();
        if fa.len() != fb.len() {
            out.push(format!(
                "playlist count: expected {}, got {}",
                fa.len(),
                fb.len()
            ));
        }
        for ((_, na), (_, nb)) in fa.iter().zip(&fb) {
            compare_node(caps, "", na, &pa, nb, &pb, &mut out);
        }
    }
    out
}

/// Resolves track IDs to canonical paths within one library.
struct Paths<'a>(&'a Library);

impl Paths<'_> {
    fn of(&self, ids: &[TrackId]) -> Vec<String> {
        ids.iter()
            .map(|id| match self.0.track(*id) {
                Some(t) => t.location.path.display().to_string(),
                None => format!("<dangling {}>", id.0),
            })
            .collect()
    }
}

fn compare_track(caps: &Capabilities, a: &Track, b: &Track, out: &mut Vec<String>) {
    let p = a.location.path.display();
    let mut diff = |field: &str, ea: String, eb: String| {
        out.push(format!("{p}: {field}: expected {ea}, got {eb}"));
    };

    if a.tags.title != b.tags.title {
        diff(
            "title",
            format!("{:?}", a.tags.title),
            format!("{:?}", b.tags.title),
        );
    }
    if a.tags.artist != b.tags.artist {
        diff(
            "artist",
            format!("{:?}", a.tags.artist),
            format!("{:?}", b.tags.artist),
        );
    }
    macro_rules! both_some {
        ($($f:ident),*) => {$(
            if let (Some(x), Some(y)) = (&a.tags.$f, &b.tags.$f) {
                if x != y {
                    diff(stringify!($f), format!("{x:?}"), format!("{y:?}"));
                }
            }
        )*};
    }
    both_some!(
        album,
        album_artist,
        remixer,
        original_artist,
        composer,
        label,
        genre,
        grouping,
        comment,
        year,
        track_no,
        disc_no,
        mix_name,
        isrc
    );

    if let (Some(x), Some(y)) = (&a.key, &b.key) {
        if x != y {
            diff("key", format!("{x:?}"), format!("{y:?}"));
        }
    }
    let bpm_differs = match (a.bpm, b.bpm) {
        (Some(x), Some(y)) => !approx_eq(x, y, BPM_TOLERANCE),
        (None, None) => false,
        _ => caps.grid != GridSupport::None,
    };
    if bpm_differs {
        diff("bpm", format!("{:?}", a.bpm), format!("{:?}", b.bpm));
    }
    if caps.rating && a.rating.unwrap_or(0) != b.rating.unwrap_or(0) {
        diff(
            "rating",
            format!("{:?}", a.rating),
            format!("{:?}", b.rating),
        );
    }
    if caps.play_count && a.play_count.unwrap_or(0) != b.play_count.unwrap_or(0) {
        diff(
            "play_count",
            format!("{:?}", a.play_count),
            format!("{:?}", b.play_count),
        );
    }
    if caps.track_colors != ColorSupport::None {
        let (ca, cb) = (
            a.color.as_ref().map(|c| c.rgb),
            b.color.as_ref().map(|c| c.rgb),
        );
        if ca != cb {
            diff("color", format!("{ca:?}"), format!("{cb:?}"));
        }
    }

    if let Some(msg) = grid_diff(
        caps.grid,
        a.file.duration_ms,
        a.grid.as_ref(),
        b.grid.as_ref(),
    ) {
        out.push(format!("{p}: grid: {msg}"));
    }

    if caps.has_cues() {
        let ca = supported_cues(caps, &a.cues);
        let cb = supported_cues(caps, &b.cues);
        if ca.len() != cb.len() {
            out.push(format!(
                "{p}: cue count: expected {}, got {} ({ca:?} vs {cb:?})",
                ca.len(),
                cb.len()
            ));
        } else {
            for (i, (x, y)) in ca.iter().zip(&cb).enumerate() {
                if let Some(msg) = cue_diff(caps, x, y) {
                    out.push(format!("{p}: cue {i}: {msg}"));
                }
            }
        }
    }
}

fn grid_diff(
    support: GridSupport,
    duration: Option<truelib_model::Ms>,
    a: Option<&BeatGrid>,
    b: Option<&BeatGrid>,
) -> Option<String> {
    let (ga, gb) = match (support, a, b) {
        (GridSupport::None, _, _) | (_, None, None) => return None,
        (_, Some(ga), Some(gb)) => (ga, gb),
        _ => {
            return Some(format!(
                "presence: expected {}, got {}",
                a.is_some(),
                b.is_some()
            ))
        }
    };
    let markers_eq = |x: &truelib_model::GridMarker, y: &truelib_model::GridMarker| {
        x.pos.approx_eq(y.pos, TIMING_TOLERANCE_MS)
            && approx_eq(x.bpm, y.bpm, BPM_TOLERANCE)
            && x.beat_in_bar == y.beat_in_bar
    };
    // A constant grid is the same grid when it is anchored on the bar before or after (a
    // format may not store an anchor before the start of the file).
    let constant_eq = |x: &truelib_model::GridMarker, y: &truelib_model::GridMarker| {
        let bar = 4.0 * x.beat_len();
        [-bar, 0.0, bar].iter().any(|shift| {
            let moved = truelib_model::GridMarker {
                pos: truelib_model::Ms(x.pos.0 + shift),
                ..*x
            };
            markers_eq(&moved, y)
        })
    };
    match support {
        // Beats are what such a format stores; the markers read back may be cut differently.
        GridSupport::VariableNoBars if ga.markers.len() > 1 || gb.markers.len() > 1 => {
            let last = ga.markers.last().map_or(0.0, |m| m.pos.0 + m.beat_len());
            let end = duration.unwrap_or(truelib_model::Ms(last));
            (!ga.same_beats(gb, end, TIMING_TOLERANCE_MS))
                .then(|| format!("beats: expected {:?}, got {:?}", ga.markers, gb.markers))
        }
        GridSupport::Constant | GridSupport::VariableNoBars => {
            match (ga.markers.first(), gb.markers.first()) {
                (Some(x), Some(y)) if constant_eq(x, y) => None,
                (x, y) => Some(format!("first marker: expected {x:?}, got {y:?}")),
            }
        }
        _ => {
            // Formats that store every beat to 1 ms give the tempo back only as exactly as the
            // length of the segment allows.
            let seg_eq = |i: usize| {
                let (x, y) = (&ga.markers[i], &gb.markers[i]);
                let end = ga.markers.get(i + 1).map(|m| m.pos).or(duration);
                let len = end.map_or(0.0, |e| e.0 - x.pos.0);
                let tol = if len > 0.0 {
                    BPM_TOLERANCE.max(x.bpm * TIMING_TOLERANCE_MS / len)
                } else {
                    BPM_TOLERANCE
                };
                x.pos.approx_eq(y.pos, TIMING_TOLERANCE_MS)
                    && approx_eq(x.bpm, y.bpm, tol)
                    && x.beat_in_bar == y.beat_in_bar
            };
            if ga.markers.len() == gb.markers.len() && (0..ga.markers.len()).all(seg_eq) {
                None
            } else {
                Some(format!(
                    "markers: expected {:?}, got {:?}",
                    ga.markers, gb.markers
                ))
            }
        }
    }
}

fn supported_cues<'a>(caps: &Capabilities, cues: &'a [Cue]) -> Vec<&'a Cue> {
    let mut v: Vec<&Cue> = cues
        .iter()
        .filter(|c| caps.supports_cue_kind(CueKindTag::of(&c.kind)))
        .collect();
    // Hot cues first by slot, then memory cues by position. Formats with separate cue and loop
    // slots can have a cue and a loop in one slot, so the kind comes before the position.
    let end = |c: &Cue| c.end.map_or(f64::NEG_INFINITY, |m| m.0);
    v.sort_by(|x, y| {
        (x.slot.is_none(), x.slot, CueKindTag::of(&x.kind))
            .cmp(&(y.slot.is_none(), y.slot, CueKindTag::of(&y.kind)))
            .then(x.start.0.total_cmp(&y.start.0))
            .then(end(x).total_cmp(&end(y)))
    });
    v
}

fn cue_diff(caps: &Capabilities, a: &Cue, b: &Cue) -> Option<String> {
    let close = |x: Option<f64>, y: Option<f64>| match (x, y) {
        (Some(x), Some(y)) => approx_eq(x, y, TIMING_TOLERANCE_MS),
        (None, None) => true,
        _ => false,
    };
    let target = |k: &CueKind| match k {
        CueKind::Jump { target } => Some(target.0),
        _ => None,
    };
    let same = CueKindTag::of(&a.kind) == CueKindTag::of(&b.kind)
        && close(target(&a.kind), target(&b.kind))
        && approx_eq(a.start.0, b.start.0, TIMING_TOLERANCE_MS)
        && close(a.end.map(|m| m.0), b.end.map(|m| m.0))
        && a.slot == b.slot
        && (!caps.cue_names || a.name == b.name)
        && (caps.cue_colors == ColorSupport::None || a.color == b.color);
    (!same).then(|| format!("expected {a:?}, got {b:?}"))
}

fn compare_nodes(
    caps: &Capabilities,
    prefix: &str,
    a: &[Node],
    pa: &Paths<'_>,
    b: &[Node],
    pb: &Paths<'_>,
    out: &mut Vec<String>,
) {
    if a.len() != b.len() {
        out.push(format!(
            "playlist folder '{prefix}': child count: expected {}, got {}",
            a.len(),
            b.len()
        ));
    }
    for (na, nb) in a.iter().zip(b) {
        compare_node(caps, prefix, na, pa, nb, pb, out);
    }
}

fn compare_node(
    caps: &Capabilities,
    prefix: &str,
    a: &Node,
    pa: &Paths<'_>,
    b: &Node,
    pb: &Paths<'_>,
    out: &mut Vec<String>,
) {
    let path = format!("{prefix}/{}", a.name());
    if a.name() != b.name() {
        out.push(format!(
            "playlist '{path}': name: expected {:?}, got {:?}",
            a.name(),
            b.name()
        ));
    }
    match (a, b) {
        (Node::Folder { children: ca, .. }, Node::Folder { children: cb, .. }) => {
            compare_nodes(caps, &path, ca, pa, cb, pb, out);
        }
        (Node::Folder { .. }, _) | (_, Node::Folder { .. }) => {
            out.push(format!("playlist '{path}': folder vs non-folder"));
        }
        _ => {
            let (ea, ra) = leaf(a);
            let (eb, rb) = leaf(b);
            let smart = caps.smart_playlists && (ra.is_some() || rb.is_some());
            if smart && ra != rb {
                out.push(format!(
                    "playlist '{path}': smart rules: expected {ra:?}, got {rb:?}"
                ));
            }
            // A natively stored smart playlist may not be materialized on read.
            let skip_entries = smart && (ea.is_empty() || eb.is_empty());
            let (xa, xb) = (pa.of(ea), pb.of(eb));
            if !skip_entries && xa != xb {
                out.push(format!(
                    "playlist '{path}': entries: expected {xa:?}, got {xb:?}"
                ));
            }
        }
    }
}

fn leaf(n: &Node) -> (&[TrackId], Option<&SmartRules>) {
    match n {
        Node::Smart {
            rules,
            materialized,
            ..
        } => (materialized, Some(rules)),
        _ => (n.track_ids(), None),
    }
}

/// Copies a path under the repository's `tests/fixtures` directory into a fresh temporary
/// directory and returns it, so tests never touch (or modify) the committed fixtures.
///
/// `rel_path` is relative to `tests/fixtures` (`"synthetic"`, `"synthetic/m3u/playlist.m3u"`).
/// A directory's **contents** are copied into the root of the temp dir; a file is copied
/// into the root under its own name. The workspace root is located from this crate's
/// `CARGO_MANIFEST_DIR`. Dropping the returned [`tempfile::TempDir`] deletes the copy.
///
/// # Panics
/// If `rel_path` does not exist or cannot be copied (this is a test helper).
#[cfg(any(test, feature = "test-support"))]
pub fn fixture_copy(rel_path: &str) -> tempfile::TempDir {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let src = root.join(rel_path);
    assert!(src.exists(), "fixture not found: {}", src.display());
    let tmp = tempfile::tempdir().expect("create temp dir");
    if src.is_dir() {
        copy_dir(&src, tmp.path());
    } else {
        let name = src.file_name().expect("fixture file name");
        std::fs::copy(&src, tmp.path().join(name)).expect("copy fixture file");
    }
    tmp
}

#[cfg(any(test, feature = "test-support"))]
fn copy_dir(src: &std::path::Path, dst: &std::path::Path) {
    for entry in std::fs::read_dir(src).expect("read fixture dir") {
        let entry = entry.expect("fixture dir entry");
        let to = dst.join(entry.file_name());
        if entry.path().is_dir() {
            std::fs::create_dir_all(&to).expect("create dir");
            copy_dir(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), &to).expect("copy fixture file");
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn fixture_copy_copies_synthetic_into_a_temp_dir() {
        let tmp = super::fixture_copy("synthetic");
        assert!(tmp.path().join("m3u").join("playlist.m3u").is_file());
        assert!(tmp.path().join("traktor").is_dir());
        // Modifying the copy leaves the committed fixture alone.
        std::fs::write(tmp.path().join("m3u").join("playlist.m3u"), b"x").expect("write");
        let again = super::fixture_copy("synthetic/m3u/playlist.m3u");
        assert_ne!(
            std::fs::read(again.path().join("playlist.m3u")).expect("read"),
            b"x"
        );
    }

    use super::*;
    use crate::{Limit, LoopSupport};
    use truelib_model::{GridMarker, Ms, Rgb};

    static FULL: Capabilities = Capabilities {
        read: true,
        write: true,
        hot_cues: 8,
        memory_cues: Limit::Unlimited,
        loops: LoopSupport::HotAndMemory {
            max_hot: 8,
            shares_slots: true,
        },
        cue_kinds: &[CueKindTag::Cue, CueKindTag::Loop],
        grid: GridSupport::Variable,
        cue_colors: ColorSupport::Rgb,
        default_cue_colors: None,
        track_colors: ColorSupport::Rgb,
        cue_names: true,
        rating: true,
        play_count: true,
        folders: true,
        smart_playlists: true,
        ..Capabilities::NONE
    };

    fn track(path: &str) -> Track {
        let mut t = Track::default();
        t.location.path = path.into();
        t.tags.title = Some(path.to_uppercase());
        t.bpm = Some(128.0);
        t.rating = Some(3);
        t.grid = Some(BeatGrid {
            markers: vec![
                GridMarker::new(Ms(10.0), 128.0, 1),
                GridMarker::new(Ms(60_000.0), 130.0, 1),
            ],
        });
        let mut hot = Cue::new(CueKind::Cue, Ms(1000.0));
        hot.slot = Some(0);
        hot.name = Some("Drop".into());
        hot.color = Some(Rgb(255, 0, 0));
        let mut fade = Cue::new(CueKind::FadeIn, Ms(0.0));
        fade.slot = None;
        t.cues = vec![fade, hot, Cue::new(CueKind::Cue, Ms(500.0))];
        t
    }

    fn library() -> Library {
        let mut lib = Library::default();
        let a = lib.add_track(track("/m/a.mp3"));
        let b = lib.add_track(track("/m/b.mp3"));
        lib.playlists = vec![Node::folder(
            "Gigs",
            vec![
                Node::playlist("Friday", vec![b, a, b]),
                Node::smart("Fast", SmartRules::default(), vec![a]),
            ],
        )];
        lib
    }

    #[test]
    fn identical_libraries_pass() {
        let lib = library();
        assert_library_eq_under(&FULL, &lib, &lib);
        assert_library_eq_under(&Capabilities::NONE, &lib, &lib);
    }

    #[test]
    fn reordered_tracks_and_tolerances_pass() {
        let a = library();
        let mut b = Library::default();
        // Reverse track order: ids change, playlists must still match by path.
        for t in a.tracks.iter().rev() {
            let mut t = t.clone();
            t.cues.reverse();
            t.cues[0].start.0 += 0.9;
            t.bpm = t.bpm.map(|x| x + 0.0009);
            t.extras.insert("x.y".into(), 1.into());
            b.add_track(t);
        }
        let remap =
            |ids: &[TrackId]| -> Vec<TrackId> { ids.iter().map(|id| TrackId(1 - id.0)).collect() };
        b.playlists = vec![Node::folder(
            "Gigs",
            vec![
                Node::playlist("Friday", remap(a.playlists[0].track_ids_of_child(0))),
                Node::smart("Fast", SmartRules::default(), vec![]),
            ],
        )];
        assert_library_eq_under(&FULL, &a, &b);
    }

    #[test]
    fn cue_and_loop_in_one_slot_match_in_any_order() {
        let cue = |kind, start: f64, end: Option<f64>| {
            let mut c = Cue::new(kind, Ms(start));
            c.slot = Some(2);
            c.end = end.map(Ms);
            c
        };
        let with = |cues| {
            let mut lib = library();
            lib.tracks[0].cues = cues;
            lib
        };
        let a = with(vec![
            cue(CueKind::Loop, 1000.0, Some(3000.0)),
            cue(CueKind::Cue, 1000.0, None),
        ]);
        // Another order, and a rounding difference that would flip an order by position.
        for start in [999.6, 1000.0, 1000.4] {
            let b = with(vec![
                cue(CueKind::Cue, start, None),
                cue(CueKind::Loop, 1000.0, Some(3000.0)),
            ]);
            assert_library_eq_under(&FULL, &a, &b);
        }
        // Real differences are still found.
        let moved = with(vec![
            cue(CueKind::Cue, 1000.0, None),
            cue(CueKind::Loop, 1000.0, Some(3500.0)),
        ]);
        assert_eq!(library_diffs_under(&FULL, &a, &moved).len(), 1);
        let two_cues = with(vec![
            cue(CueKind::Cue, 1000.0, None),
            cue(CueKind::Cue, 1000.0, None),
        ]);
        assert!(!library_diffs_under(&FULL, &a, &two_cues).is_empty());
    }

    #[test]
    fn differences_are_reported_only_when_claimed() {
        let a = library();
        let mut b = a.clone();
        b.tracks[0].rating = Some(5);
        b.tracks[0].cues[1].name = None;
        b.tracks[1].cues.retain(|c| c.kind != CueKind::FadeIn); // FadeIn not claimed
        if let Some(g) = b.tracks[1].grid.as_mut() {
            g.markers.pop();
        }
        b.playlists = vec![
            Node::playlist("Friday", vec![TrackId(0), TrackId(1), TrackId(1)]),
            Node::playlist("Fast", vec![TrackId(0)]),
        ];

        let diffs = library_diffs_under(&FULL, &a, &b);
        let joined = diffs.join("\n");
        assert!(joined.contains("rating"), "{joined}");
        // Hot cues sort first, so the renamed hot cue is cue 0.
        assert!(joined.contains("/m/a.mp3: cue 0"), "{joined}");
        assert!(joined.contains("grid: markers"), "{joined}");
        assert!(joined.contains("child count"), "{joined}");
        assert!(!joined.contains("/m/b.mp3: cue"), "{joined}");

        // A format with constant grids, no ratings, no cue names, no folders or smart lists:
        // only the playlist order difference remains.
        let weak = Capabilities {
            grid: GridSupport::Constant,
            rating: false,
            cue_names: false,
            folders: false,
            smart_playlists: false,
            ..FULL.clone()
        };
        let diffs = library_diffs_under(&weak, &a, &b);
        assert_eq!(diffs.len(), 1, "{diffs:?}");
        assert!(diffs[0].contains("/Friday': entries"), "{diffs:?}");
    }

    #[test]
    fn missing_track_is_reported() {
        let a = library();
        let mut b = a.clone();
        b.tracks[1].location.path = "/elsewhere.mp3".into();
        let diffs = library_diffs_under(&Capabilities::NONE, &a, &b);
        assert!(diffs.iter().any(|d| d.contains("track missing: /m/b.mp3")));
    }

    #[test]
    #[should_panic(expected = "libraries differ")]
    fn assert_panics() {
        let a = library();
        let mut b = a.clone();
        b.tracks[0].tags.title = None;
        assert_library_eq_under(&Capabilities::NONE, &a, &b);
    }

    trait ChildIds {
        fn track_ids_of_child(&self, i: usize) -> &[TrackId];
    }
    impl ChildIds for Node {
        fn track_ids_of_child(&self, i: usize) -> &[TrackId] {
            match self {
                Node::Folder { children, .. } => children[i].track_ids(),
                _ => &[],
            }
        }
    }
}
