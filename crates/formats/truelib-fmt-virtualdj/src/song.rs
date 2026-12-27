//! `<Song>` elements: reading a track from one and applying a track onto one.

use std::path::Path;

use serde::{Deserialize, Serialize};
use truelib_core::{CuePolicy, Loss, LossKind};
use truelib_model::{
    BeatGrid, Codec, Cue, GridMarker, Key, Ms, Rgb, Track, TrackColor, TrackLocation,
};
use truelib_paths::virtualdj as vdj_path;
use truelib_timing::ProbeCache;

use crate::conv::{fmt_color, fmt_f64, from_unix, parse_color, pf, pu, TimeMap};
use crate::poi::{
    cue_elements, cues_match, grid_elements, grids_match, parse_pois, storable_sorted,
};
use crate::xml::{Element, XNode};

/// Key of the native-attribute bag in `Track::extras`.
pub const NATIVE_KEY: &str = "virtualdj.native";

const TAGS_MAPPED: &[&str] = &[
    "Author",
    "Title",
    "Genre",
    "Album",
    "Composer",
    "Label",
    "Year",
    "TrackNumber",
    "Remix",
    "Remixer",
    "Grouping",
    "Stars",
    "Key",
];
const INFOS_MAPPED: &[&str] = &[
    "SongLength",
    "Bitrate",
    "FirstSeen",
    "LastPlay",
    "PlayCount",
    "UserColor",
    "Color",
];
const SCAN_MAPPED: &[&str] = &["Bpm", "Key"];
const SONG_MAPPED: &[&str] = &["FilePath", "FileSize"];
/// Child elements in the order VirtualDJ writes them.
const CHILD_ORDER: &[&str] = &["Tags", "Infos", "Comment", "Scan", "Poi"];

/// Everything in a `<Song>` that the model has no field for.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
struct Native {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    song: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tags: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    infos: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    scan: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    other: Vec<Element>,
}

impl Native {
    fn is_empty(&self) -> bool {
        self.song.is_empty()
            && self.tags.is_empty()
            && self.infos.is_empty()
            && self.scan.is_empty()
            && self.other.is_empty()
    }
}

fn unmapped(el: &Element, mapped: &[&str]) -> Vec<(String, String)> {
    el.attrs
        .iter()
        .filter(|(k, _)| !mapped.contains(&k.as_str()))
        .cloned()
        .collect()
}

fn text_attr(el: Option<&Element>, key: &str) -> Option<String> {
    el.and_then(|e| e.attr(key))
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Leading unsigned integer of `3`, `3/12`, `03`.
fn lead_num(s: &str) -> Option<u32> {
    let d: String = s.trim().chars().take_while(char::is_ascii_digit).collect();
    d.parse().ok()
}

/// `Scan/@Bpm` (seconds per beat) as BPM.
pub fn scan_bpm(song: &Element) -> Option<f64> {
    song.child("Scan")
        .and_then(|s| s.attr("Bpm"))
        .and_then(pf)
        .filter(|spb| *spb > 0.0)
        .map(|spb| 60.0 / spb)
}

fn song_key(song: &Element) -> Option<Key> {
    song.child("Scan")
        .and_then(|s| s.attr("Key"))
        .and_then(|k| Key::parse(k).ok())
        .or_else(|| {
            song.child("Tags")
                .and_then(|t| t.attr("Key"))
                .and_then(|k| Key::parse(k).ok())
        })
}

fn song_rating(song: &Element) -> Option<u8> {
    song.child("Tags")
        .and_then(|t| t.attr("Stars"))
        .and_then(pu)
        .map(|n| n.min(5) as u8)
}

fn song_color(song: &Element) -> Option<Rgb> {
    let infos = song.child("Infos")?;
    infos
        .attr("UserColor")
        .and_then(parse_color)
        .or_else(|| infos.attr("Color").and_then(parse_color))
}

/// Builds a track from a `<Song>`; `None` (with a warning) if its path cannot be used.
pub fn read_song(
    song: &Element,
    cache: &ProbeCache,
    warnings: &mut Vec<String>,
    missing_audio: &mut usize,
) -> Option<Track> {
    let fp = song.attr("FilePath")?;
    let cp = match vdj_path::decode(fp) {
        Ok(cp) => cp,
        Err(e) => {
            warnings.push(format!("skipped song {fp:?}: {e}"));
            return None;
        }
    };
    let path = cp.to_disk_path();
    let tm = TimeMap::new(cache, &path);
    if tm.warning.is_some() {
        // Normal for a library read on another machine: positions are kept as stored.
        *missing_audio += 1;
    }
    let tags_el = song.child("Tags");
    let infos_el = song.child("Infos");
    let mut t = Track {
        location: TrackLocation {
            path,
            original: fp.to_string(),
            volume: None,
        },
        ..Track::default()
    };
    t.file.size = song.attr("FileSize").and_then(pu);
    t.file.codec = cp.extension().map(Codec::from_extension);
    t.file.bitrate = infos_el
        .and_then(|e| e.attr("Bitrate"))
        .and_then(pu)
        .and_then(|b| u32::try_from(b).ok());
    t.file.duration_ms = infos_el
        .and_then(|e| e.attr("SongLength"))
        .and_then(pf)
        .filter(|s| *s >= 0.0)
        .map(Ms::from_secs);

    t.tags.artist = text_attr(tags_el, "Author");
    t.tags.title = text_attr(tags_el, "Title");
    t.tags.genre = text_attr(tags_el, "Genre");
    t.tags.album = text_attr(tags_el, "Album");
    t.tags.composer = text_attr(tags_el, "Composer");
    t.tags.label = text_attr(tags_el, "Label");
    t.tags.mix_name = text_attr(tags_el, "Remix");
    t.tags.remixer = text_attr(tags_el, "Remixer");
    t.tags.grouping = text_attr(tags_el, "Grouping");
    t.tags.year = tags_el
        .and_then(|e| e.attr("Year"))
        .and_then(|y| y.trim().parse::<i32>().ok());
    t.tags.track_no = tags_el
        .and_then(|e| e.attr("TrackNumber"))
        .and_then(lead_num);
    t.tags.comment =
        Some(song.child("Comment").map(|c| c.text()).unwrap_or_default()).filter(|c| !c.is_empty());

    t.rating = song_rating(song);
    t.key = song_key(song);
    t.bpm = scan_bpm(song);
    t.play_count = infos_el
        .and_then(|e| e.attr("PlayCount"))
        .and_then(pu)
        .and_then(|n| u32::try_from(n).ok());
    t.date_added = infos_el
        .and_then(|e| e.attr("FirstSeen"))
        .and_then(pu)
        .and_then(from_unix);
    t.last_played = infos_el
        .and_then(|e| e.attr("LastPlay"))
        .and_then(pu)
        .and_then(from_unix);
    t.color = song_color(song).map(|rgb| TrackColor { rgb, name: None });

    let pois = parse_pois(song, &tm, t.bpm);
    for w in &pois.warnings {
        warnings.push(format!("{fp}: {w}"));
    }
    t.grid = pois.grid.clone();
    t.cues = pois.cues.clone();

    let mut native = Native {
        song: unmapped(song, SONG_MAPPED),
        tags: tags_el
            .map(|e| unmapped(e, TAGS_MAPPED))
            .unwrap_or_default(),
        infos: infos_el
            .map(|e| unmapped(e, INFOS_MAPPED))
            .unwrap_or_default(),
        scan: song
            .child("Scan")
            .map(|e| unmapped(e, SCAN_MAPPED))
            .unwrap_or_default(),
        other: Vec::new(),
    };
    for (i, c) in song.children.iter().enumerate() {
        if let XNode::Element(e) = c {
            let handled = matches!(e.name.as_str(), "Tags" | "Infos" | "Comment" | "Scan")
                || pois.cue_idx.contains(&i)
                || pois.grid_idx.contains(&i);
            if !handled {
                native.other.push(e.clone());
            }
        }
    }
    if !native.is_empty() {
        if let Ok(v) = serde_json::to_value(&native) {
            t.extras.insert(NATIVE_KEY.to_string(), v);
        }
    }
    Some(t)
}

/// Index at which a new child called `name` belongs.
fn insert_index(song: &Element, name: &str) -> usize {
    let rank = |n: &str| {
        CHILD_ORDER
            .iter()
            .position(|o| *o == n)
            .unwrap_or(usize::MAX)
    };
    let mine = rank(name);
    song.children
        .iter()
        .position(|c| match c {
            XNode::Element(e) => rank(&e.name) > mine,
            _ => false,
        })
        .unwrap_or(song.children.len())
}

fn ensure<'a>(song: &'a mut Element, name: &str) -> &'a mut Element {
    let idx = match song
        .children
        .iter()
        .position(|c| matches!(c, XNode::Element(e) if e.name == name))
    {
        Some(i) => i,
        None => {
            let at = insert_index(song, name);
            song.children.insert(at, XNode::Element(Element::new(name)));
            at
        }
    };
    match &mut song.children[idx] {
        XNode::Element(e) => e,
        _ => unreachable!("index points at the element just found or inserted"),
    }
}

fn set_str(song: &mut Element, child: &str, key: &str, new: &Option<String>) {
    if let Some(v) = new {
        if song.child(child).and_then(|c| c.attr(key)) != Some(v.as_str()) {
            ensure(song, child).set_attr(key, v.clone());
        }
    }
}

fn set_num<T: PartialEq + ToString>(
    song: &mut Element,
    child: &str,
    key: &str,
    new: Option<T>,
    parse: fn(&str) -> Option<T>,
) {
    if let Some(v) = new {
        let have = song.child(child).and_then(|c| c.attr(key)).and_then(parse);
        if have.as_ref() != Some(&v) {
            ensure(song, child).set_attr(key, v.to_string());
        }
    }
}

fn insert_group(song: &mut Element, removed_idx: &[usize], new: Vec<Element>) {
    if new.is_empty() && removed_idx.is_empty() {
        return;
    }
    let first = removed_idx.iter().min().copied();
    let mut sorted = removed_idx.to_vec();
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    for i in sorted {
        song.children.remove(i);
    }
    let at = first.unwrap_or_else(|| {
        song.children
            .iter()
            .rposition(|c| matches!(c, XNode::Element(e) if CHILD_ORDER.contains(&e.name.as_str())))
            .map_or(0, |i| i + 1)
    });
    for (n, e) in new.into_iter().enumerate() {
        song.children.insert(at + n, XNode::Element(e));
    }
}

/// A new `<Song>` for `path`, seeded with the native attributes kept from a previous read.
pub fn new_song(file_path: &str, track: &Track) -> Element {
    let mut song = Element::new("Song").with_attr("FilePath", file_path);
    let native: Native = track
        .extras
        .get(NATIVE_KEY)
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    for (k, v) in &native.song {
        song.set_attr(k, v.clone());
    }
    for (name, attrs) in [
        ("Tags", &native.tags),
        ("Infos", &native.infos),
        ("Scan", &native.scan),
    ] {
        if !attrs.is_empty() {
            let e = ensure(&mut song, name);
            for (k, v) in attrs {
                e.set_attr(k, v.clone());
            }
        }
    }
    for o in native.other {
        song.children.push(XNode::Element(o));
    }
    if track.bpm.is_some() || track.key.is_some() {
        let scan = ensure(&mut song, "Scan");
        if scan.attr("Version").is_none() {
            scan.attrs
                .insert(0, ("Version".to_string(), "801".to_string()));
        }
    }
    song
}

/// Writes `track` onto `song`. Fields the track does not have are left alone. `existing` is
/// true for a song that was already in the database (cue policy applies).
pub fn apply_track(
    song: &mut Element,
    track: &Track,
    tm: &TimeMap,
    existing: bool,
    policy: CuePolicy,
    losses: &mut Vec<Loss>,
) {
    let tags = &track.tags;
    if let Some(sz) = track.file.size {
        if song.attr("FileSize").and_then(pu) != Some(sz) {
            song.set_attr("FileSize", sz.to_string());
        }
    }

    set_str(song, "Tags", "Author", &tags.artist);
    set_str(song, "Tags", "Title", &tags.title);
    set_str(song, "Tags", "Genre", &tags.genre);
    set_str(song, "Tags", "Album", &tags.album);
    set_str(song, "Tags", "Composer", &tags.composer);
    set_str(song, "Tags", "Label", &tags.label);
    set_str(song, "Tags", "Remix", &tags.mix_name);
    set_str(song, "Tags", "Remixer", &tags.remixer);
    set_str(song, "Tags", "Grouping", &tags.grouping);
    set_num(song, "Tags", "Year", tags.year, |s| s.trim().parse().ok());
    set_num(song, "Tags", "TrackNumber", tags.track_no, lead_num);
    if let Some(r) = track.rating {
        let r = r.min(5);
        if r != song_rating(song).unwrap_or(0) {
            ensure(song, "Tags").set_attr("Stars", r.to_string());
        }
    }
    if let Some(c) = tags.comment.as_deref().filter(|c| !c.is_empty()) {
        if song.child("Comment").map(|e| e.text()).as_deref() != Some(c) {
            ensure(song, "Comment").set_text(c);
        }
    }

    // Infos.
    if let Some(d) = track.file.duration_ms {
        let have = song
            .child("Infos")
            .and_then(|i| i.attr("SongLength"))
            .and_then(pf);
        if have.is_none_or(|h| (h - d.as_secs()).abs() > 0.001) {
            ensure(song, "Infos").set_attr("SongLength", crate::conv::fmt_secs(d.as_secs()));
        }
    }
    set_num(song, "Infos", "Bitrate", track.file.bitrate, |s| {
        pu(s).and_then(|n| u32::try_from(n).ok())
    });
    set_num(song, "Infos", "PlayCount", track.play_count, |s| {
        pu(s).and_then(|n| u32::try_from(n).ok())
    });
    if let Some(ts) = track.date_added.map(|d| d.timestamp()).filter(|t| *t >= 0) {
        set_num(song, "Infos", "FirstSeen", Some(ts as u64), pu);
    }
    if let Some(ts) = track.last_played.map(|d| d.timestamp()).filter(|t| *t >= 0) {
        set_num(song, "Infos", "LastPlay", Some(ts as u64), pu);
    }
    if let Some(c) = &track.color {
        if song_color(song) != Some(c.rgb) {
            ensure(song, "Infos").set_attr("UserColor", fmt_color(c.rgb));
        }
    }

    // Scan.
    if let Some(bpm) = track.bpm.filter(|b| b.is_finite() && *b > 0.0) {
        if scan_bpm(song).is_none_or(|h| (h - bpm).abs() > 1e-4) {
            ensure(song, "Scan").set_attr("Bpm", fmt_f64(60.0 / bpm));
        }
    }
    if let Some(k) = track.key {
        if song_key(song) != Some(k) {
            let text = k.to_musical_sharp();
            ensure(song, "Scan").set_attr("Key", text.clone());
            if song.child("Tags").is_some_and(|t| t.attr("Key").is_some()) {
                ensure(song, "Tags").set_attr("Key", text);
            }
        }
    }

    // Grid and cues.
    let scan = scan_bpm(song);
    let pois = parse_pois(song, tm, scan);
    if let Some(grid) = track.grid.as_ref().filter(|g| !g.markers.is_empty()) {
        let same = pois.grid.as_ref().is_some_and(|g| grids_match(g, grid));
        if !same {
            if let Some(marker) = constant_marker(grid, track, losses) {
                let existing_same = pois.grid.as_ref().is_some_and(|g| {
                    g.markers.len() == 1
                        && grids_match(
                            g,
                            &BeatGrid {
                                markers: vec![marker],
                            },
                        )
                });
                if !existing_same {
                    insert_group(song, &pois.grid_idx, grid_elements(&marker, tm, scan));
                }
            }
        }
    }
    let wanted = storable_sorted(&track.cues);
    if !wanted.is_empty() {
        let pois = parse_pois(song, tm, scan);
        match (existing, policy) {
            (true, CuePolicy::Skip) => {}
            (true, CuePolicy::FillEmpty) => {
                if pois.cues.is_empty() {
                    insert_group(song, &[], cue_elements(&wanted, tm));
                } else {
                    let free: Vec<&Cue> = wanted
                        .iter()
                        .copied()
                        .filter(|c| {
                            c.slot
                                .is_some_and(|s| pois.cues.iter().all(|p| p.slot != Some(s)))
                        })
                        .collect();
                    insert_group(song, &[], cue_elements(&free, tm));
                }
            }
            _ => {
                let mine: Vec<Cue> = wanted.iter().map(|c| (*c).clone()).collect();
                if !cues_match(&mine, &pois.cues) {
                    insert_group(song, &pois.cue_idx, cue_elements(&wanted, tm));
                }
            }
        }
    }
}

/// The single anchor VirtualDJ stores: the first downbeat. Reports a loss when a variable
/// grid is flattened.
fn constant_marker(grid: &BeatGrid, track: &Track, losses: &mut Vec<Loss>) -> Option<GridMarker> {
    let first = grid.markers.first()?;
    if grid.markers.len() == 1 && first.beat_in_bar == 1 {
        return Some(*first);
    }
    let (anchor, bpm, lossy) = grid.anchor_bpm()?;
    if lossy {
        losses.push(Loss {
            track: Some(track.id),
            playlist: None,
            kind: LossKind::GridSimplified,
            detail: format!(
                "variable beat grid ({} markers) written as one anchor at {:.0} ms, {bpm:.3} BPM",
                grid.markers.len(),
                anchor.0
            ),
        });
    }
    Some(GridMarker::new(anchor, bpm, 1))
}

/// Canonical path of a track for matching (`None` if it has no usable absolute path).
pub fn match_key(path: &Path) -> Option<String> {
    truelib_paths::CanonicalPath::from_path(path)
        .ok()
        .map(|c| c.match_key())
}
