//! [`Library`] to NML: `Create` writes a fresh collection, `Upsert`/`Replace` edit an existing
//! one in place.
//!
//! Create and upsert share one code path: a track becomes an `<ENTRY>` by patching a base
//! element, which is the existing entry (upsert) or a skeleton rebuilt from the track's
//! `traktor.*` extras (create). A field is only written when it differs from what the base
//! already says, so unchanged entries stay byte-for-byte what Traktor wrote.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::Value;
use truelib_core::model::{
    nearest, BeatGrid, Cue, CueKind, FormatId, GridMarker, Library, Node, Track, TrackId,
    BPM_TOLERANCE, TIMING_TOLERANCE_MS,
};
use truelib_core::{
    io::atomic_write, CuePolicy, LossKind, TruelibError, WriteMode, WriteOptions, WriteReport,
};
use truelib_paths::traktor::{encode, MAC_SYSTEM_VOLUME};
use truelib_paths::CanonicalPath;

use crate::map::{
    cue_type, format_date, from_canon, ranking_from_stars, type_for_kind, GRID_CUE_NAME,
    TRACK_COLORS, UNNAMED_CUE,
};
use crate::read::{
    classify_cue, location_of, parse_entry, timing_for, CueClass, ReadCtx, SUPPORTED_VERSIONS,
};
use crate::xml::{self, Document, Element, XNode};

const ID: FormatId = FormatId::TRAKTOR;

/// Version written by `Create` when the library did not come from an NML file.
const DEFAULT_VERSION: &str = "19";

/// Position of a child of `<ENTRY>` in Traktor's own order.
fn rank(name: &str) -> u8 {
    match name {
        "LOCATION" => 0,
        "ALBUM" => 1,
        "MODIFICATION_INFO" => 2,
        "INFO" => 3,
        "TEMPO" => 4,
        "LOUDNESS" => 5,
        "MUSICAL_KEY" => 6,
        "CUE_V2" => 8,
        _ => 7,
    }
}

/// The first child called `name`; inserted at Traktor's position if missing.
fn ensure_child<'a>(el: &'a mut Element, name: &str) -> &'a mut Element {
    let existing = el
        .children
        .iter()
        .position(|c| matches!(c, XNode::Element(e) if e.name == name));
    let idx = match existing {
        Some(i) => i,
        None => insert_by_rank(el, Element::new(name)),
    };
    match &mut el.children[idx] {
        XNode::Element(e) => e,
        // `idx` points at an element in both branches above.
        _ => unreachable!("index is an element"),
    }
}

/// Traktor's attribute order, so a new entry looks like one Traktor wrote.
fn attr_order(element: &str) -> &'static [&'static str] {
    match element {
        "ENTRY" => &[
            "MODIFIED_DATE",
            "MODIFIED_TIME",
            "LOCK",
            "LOCK_MODIFICATION_TIME",
            "AUDIO_ID",
            "TITLE",
            "ARTIST",
        ],
        "LOCATION" => &["DIR", "FILE", "VOLUME", "VOLUMEID"],
        "ALBUM" => &["OF_TRACKS", "TRACK", "TITLE"],
        "INFO" => &[
            "BITRATE",
            "GENRE",
            "LABEL",
            "COMMENT",
            "COVERARTID",
            "KEY",
            "PLAYCOUNT",
            "PLAYTIME",
            "PLAYTIME_FLOAT",
            "RANKING",
            "IMPORT_DATE",
            "LAST_PLAYED",
            "RELEASE_DATE",
            "FLAGS",
            "FILESIZE",
            "COLOR",
            "REMIXER",
            "PRODUCER",
        ],
        "TEMPO" => &["BPM", "BPM_QUALITY"],
        _ => &[],
    }
}

fn sort_attrs(e: &mut Element) {
    let order = attr_order(&e.name);
    e.attrs
        .sort_by_key(|(k, _)| order.iter().position(|o| o == k).unwrap_or(order.len()));
    for c in &mut e.children {
        if let XNode::Element(child) = c {
            sort_attrs(child);
        }
    }
}

/// Inserts after the last child whose rank is not greater; returns the index.
fn insert_by_rank(el: &mut Element, new: Element) -> usize {
    let r = rank(&new.name);
    let at = el
        .children
        .iter()
        .rposition(|c| matches!(c, XNode::Element(e) if rank(&e.name) <= r))
        .map_or(0, |i| i + 1);
    el.children.insert(at, XNode::Element(new));
    at
}

fn pairs(v: Option<&Value>) -> Vec<(String, String)> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    let p = p.as_array()?;
                    Some((
                        p.first()?.as_str()?.to_string(),
                        p.get(1)?.as_str()?.to_string(),
                    ))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn fragments(v: Option<&Value>) -> Vec<Element> {
    v.and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .filter_map(|s| xml::parse_element(s).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// A new `<ENTRY>` from a track's `traktor.*` extras (no mapped fields yet).
fn skeleton(t: &Track) -> Element {
    let mut e = Element::new("ENTRY");
    let attrs = t.extras.get("traktor.attrs");
    for (k, v) in pairs(attrs.and_then(|a| a.get("ENTRY"))) {
        e.set_attr(&k, v);
    }
    for sect in ["LOCATION", "ALBUM", "INFO", "TEMPO"] {
        let p = pairs(attrs.and_then(|a| a.get(sect)));
        if sect == "LOCATION" || !p.is_empty() {
            let c = ensure_child(&mut e, sect);
            for (k, v) in p {
                c.set_attr(&k, v);
            }
        }
    }
    for frag in fragments(t.extras.get("traktor.elements")) {
        insert_by_rank(&mut e, frag);
    }
    e
}

fn set_in(e: &mut Element, child: &str, key: &str, value: impl Into<String>) {
    ensure_child(e, child).set_attr(key, value);
}

/// Sets a text attribute when the model has a value and the base differs.
fn upd_text(
    e: &mut Element,
    child: Option<&str>,
    key: &str,
    new: &Option<String>,
    old: &Option<String>,
) {
    if let Some(n) = new {
        if Some(n) != old.as_ref() {
            match child {
                Some(c) => set_in(e, c, key, n.clone()),
                None => e.set_attr(key, n.clone()),
            }
        }
    }
}

fn cue_start_attr(c: &Element) -> f64 {
    c.attr("START")
        .and_then(|v| v.parse().ok())
        .unwrap_or(f64::NAN)
}

fn same_cue(a: &Cue, b: &Cue) -> bool {
    std::mem::discriminant(&a.kind) == std::mem::discriminant(&b.kind)
        && a.start.approx_eq(b.start, TIMING_TOLERANCE_MS)
        && match (a.end, b.end) {
            (Some(x), Some(y)) => x.approx_eq(y, TIMING_TOLERANCE_MS),
            (None, None) => true,
            _ => false,
        }
        && a.slot == b.slot
        && a.name == b.name
}

fn sorted(cues: &[Cue]) -> Vec<&Cue> {
    let mut v: Vec<&Cue> = cues.iter().collect();
    v.sort_by(|x, y| {
        (x.slot.is_none(), x.slot)
            .cmp(&(y.slot.is_none(), y.slot))
            .then(x.start.0.total_cmp(&y.start.0))
    });
    v
}

fn cues_equal(a: &[Cue], b: &[Cue]) -> bool {
    let (a, b) = (sorted(a), sorted(b));
    a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| same_cue(x, y))
}

fn grids_equal(a: &BeatGrid, b: &BeatGrid) -> bool {
    a.markers.len() == b.markers.len()
        && a.markers.iter().zip(&b.markers).all(|(x, y)| {
            x.pos.approx_eq(y.pos, TIMING_TOLERANCE_MS) && (x.bpm - y.bpm).abs() <= BPM_TOLERANCE
        })
}

fn f6(v: f64) -> String {
    format!("{v:.6}")
}

struct Out<'a> {
    report: &'a mut WriteReport,
    opts: &'a WriteOptions,
    cache: ReadCtx,
}

impl Out<'_> {
    fn loss(&mut self, track: Option<TrackId>, kind: LossKind, detail: impl Into<String>) {
        self.report.push_loss(track, None, kind, detail);
    }
}

/// The grid to store: one `TYPE=4` marker per model marker, with the bar phase folded into the
/// anchor (Traktor's grid marker is a downbeat).
fn grid_to_store(t: &Track, out: &mut Out<'_>) -> Option<BeatGrid> {
    let g = t.grid.as_ref().filter(|g| !g.markers.is_empty())?;
    let first = g.markers[0];
    if !first.bpm.is_finite() || first.bpm <= 0.0 {
        out.loss(
            Some(t.id),
            LossKind::GridSimplified,
            "grid has no usable BPM; dropped",
        );
        return None;
    }
    let mut markers: Vec<GridMarker> = Vec::new();
    for m in &g.markers {
        if (m.bpm - first.bpm).abs() > BPM_TOLERANCE {
            out.loss(
                Some(t.id),
                LossKind::GridSimplified,
                "Traktor stores one BPM per track; later grid markers with another tempo dropped",
            );
            break;
        }
        markers.push(GridMarker::new(m.pos, m.bpm, 1));
    }
    if first.beat_in_bar != 1 {
        if markers.len() == 1 {
            if let Some((anchor, bpm, _)) = (BeatGrid {
                markers: vec![first],
            })
            .anchor_bpm()
            {
                markers[0] = GridMarker::new(anchor, bpm, 1);
            }
        } else {
            out.loss(
                Some(t.id),
                LossKind::GridSimplified,
                "bar phase is not stored; markers written as beat 1",
            );
        }
    }
    Some(BeatGrid { markers })
}

/// The cues to store, with hot slots checked.
fn cues_to_store(src: &[Cue], t: &Track, out: &mut Out<'_>) -> Vec<Cue> {
    let mut used: HashSet<u8> = HashSet::new();
    let mut v = Vec::new();
    for c in src {
        if type_for_kind(&c.kind).is_none() {
            out.loss(
                Some(t.id),
                LossKind::CueKindConverted(format!("{:?}", c.kind)),
                "cue kind has no Traktor equivalent; dropped",
            );
            continue;
        }
        let mut c = c.clone();
        if let Some(s) = c.slot {
            if s > 7 || !used.insert(s) {
                out.loss(
                    Some(t.id),
                    LossKind::HotCueDemotedToMemory,
                    format!(
                        "hot slot {} unavailable (8 slots); written as a memory cue",
                        s + 1
                    ),
                );
                c.slot = None;
            }
        }
        v.push(c);
    }
    v
}

fn cue_attrs(c: &Cue, timing: Option<&crate::map::Timing>) -> Option<Vec<(&'static str, String)>> {
    let ty = type_for_kind(&c.kind)?;
    let start = from_canon(timing, c.start);
    let len = match (&c.kind, c.end) {
        (CueKind::Loop, Some(e)) => (from_canon(timing, e) - start).max(0.0),
        _ => 0.0,
    };
    Some(vec![
        (
            "NAME",
            c.name.clone().unwrap_or_else(|| UNNAMED_CUE.to_string()),
        ),
        ("DISPL_ORDER", "0".to_string()),
        ("TYPE", ty.to_string()),
        ("START", f6(start)),
        ("LEN", f6(len)),
        ("REPEATS", "-1".to_string()),
        ("HOTCUE", c.slot.map_or(-1, i32::from).to_string()),
    ])
}

/// Replaces the understood non-grid `CUE_V2` elements of `entry` with `cues`, reusing (and so
/// keeping the unknown attributes of) old elements that describe the same cue.
fn rewrite_cues(entry: &mut Element, cues: &[Cue], timing: Option<&crate::map::Timing>) {
    let mut old: Vec<Element> = Vec::new();
    let mut rest = Vec::new();
    for c in std::mem::take(&mut entry.children) {
        match c {
            XNode::Element(e)
                if e.name == "CUE_V2" && matches!(classify_cue(&e, None), CueClass::Cue(_)) =>
            {
                old.push(e);
            }
            other => rest.push(other),
        }
    }
    entry.children = rest;
    for c in sorted(cues) {
        let Some(attrs) = cue_attrs(c, timing) else {
            continue;
        };
        let want = |k: &str| attrs.iter().find(|(a, _)| *a == k).map(|(_, v)| v.as_str());
        let start: f64 = want("START").and_then(|v| v.parse().ok()).unwrap_or(0.0);
        let found = old.iter().position(|o| {
            o.attr("TYPE") == want("TYPE")
                && o.attr("HOTCUE") == want("HOTCUE")
                && (cue_start_attr(o) - start).abs() < 0.01
        });
        let mut el = match found {
            Some(i) => old.remove(i),
            None => Element::new("CUE_V2"),
        };
        for (k, v) in attrs {
            if el.attr(k) != Some(v.as_str()) {
                el.set_attr(k, v);
            }
        }
        insert_by_rank(entry, el);
    }
}

/// Patches `el` so it says what `t` says. `ex` is `el` as currently read.
fn patch_entry(
    el: &mut Element,
    t: &Track,
    ex: &Track,
    timing: Option<&crate::map::Timing>,
    fresh: bool,
    out: &mut Out<'_>,
) {
    upd_text(el, None, "TITLE", &t.tags.title, &ex.tags.title);
    upd_text(el, None, "ARTIST", &t.tags.artist, &ex.tags.artist);
    upd_text(el, Some("ALBUM"), "TITLE", &t.tags.album, &ex.tags.album);
    if let Some(n) = t.tags.track_no {
        if Some(n) != ex.tags.track_no {
            set_in(el, "ALBUM", "TRACK", n.to_string());
        }
    }
    upd_text(el, Some("INFO"), "GENRE", &t.tags.genre, &ex.tags.genre);
    upd_text(el, Some("INFO"), "LABEL", &t.tags.label, &ex.tags.label);
    upd_text(
        el,
        Some("INFO"),
        "COMMENT",
        &t.tags.comment,
        &ex.tags.comment,
    );
    upd_text(
        el,
        Some("INFO"),
        "REMIXER",
        &t.tags.remixer,
        &ex.tags.remixer,
    );
    if let Some(y) = t.tags.year {
        if Some(y) != ex.tags.year {
            set_in(el, "INFO", "RELEASE_DATE", format!("{y}/1/1"));
        }
    }
    if let Some(r) = t.rating {
        if r.min(5) != ex.rating.unwrap_or(0) {
            set_in(el, "INFO", "RANKING", ranking_from_stars(r).to_string());
        }
    }
    if let Some(n) = t.play_count {
        if n != ex.play_count.unwrap_or(0) {
            set_in(el, "INFO", "PLAYCOUNT", n.to_string());
        }
    }
    if let Some(d) = &t.date_added {
        if ex.date_added.as_ref().map(format_date) != Some(format_date(d)) {
            set_in(el, "INFO", "IMPORT_DATE", format_date(d));
        }
    }
    if let Some(d) = &t.last_played {
        if ex.last_played.as_ref().map(format_date) != Some(format_date(d)) {
            set_in(el, "INFO", "LAST_PLAYED", format_date(d));
        }
    }
    if let Some(c) = &t.color {
        let i = nearest(c.rgb, &TRACK_COLORS);
        if ex.color.as_ref().map(|x| x.rgb) != Some(TRACK_COLORS[i]) {
            if TRACK_COLORS[i] != c.rgb {
                out.loss(
                    Some(t.id),
                    LossKind::ColorApproximated,
                    format!("track colour {} mapped to Traktor colour {}", c.rgb, i + 1),
                );
            }
            set_in(el, "INFO", "COLOR", (i + 1).to_string());
        }
    }
    if let Some(k) = t.file.bitrate {
        if Some(k) != ex.file.bitrate {
            set_in(el, "INFO", "BITRATE", (u64::from(k) * 1000).to_string());
        }
    }
    if let Some(s) = t.file.size {
        if Some(s / 1024) != ex.file.size.map(|x| x / 1024) {
            set_in(el, "INFO", "FILESIZE", (s / 1024).to_string());
        }
    }
    if let Some(d) = t.file.duration_ms {
        let differs = ex
            .file
            .duration_ms
            .is_none_or(|e| !e.approx_eq(d, TIMING_TOLERANCE_MS));
        if differs && d.0.is_finite() && d.0 > 0.0 {
            set_in(el, "INFO", "PLAYTIME", (d.0 / 1000.0).round().to_string());
            set_in(el, "INFO", "PLAYTIME_FLOAT", f6(d.0 / 1000.0));
        }
    }
    if let Some(k) = t.key {
        let stored = el
            .child("MUSICAL_KEY")
            .and_then(|m| m.attr("VALUE"))
            .and_then(|v| v.trim().parse::<u8>().ok());
        if stored != Some(k.to_traktor_index()) {
            set_in(el, "MUSICAL_KEY", "VALUE", k.to_traktor_index().to_string());
            let display_ok = el
                .child("INFO")
                .and_then(|i| i.attr("KEY"))
                .and_then(|s| truelib_core::model::Key::parse(s).ok())
                == Some(k);
            if !display_ok {
                set_in(el, "INFO", "KEY", k.to_open_key());
            }
        }
    }

    // Grid, tempo and cues. A policy of Skip leaves the target's cues (and so its grid) alone.
    let policy = if fresh {
        CuePolicy::Overwrite
    } else {
        out.opts.cue_policy
    };
    let replace = out.opts.mode == WriteMode::Replace;
    let grid = grid_to_store(t, out);
    if policy != CuePolicy::Skip {
        if let Some(g) = &grid {
            if ex.grid.as_ref().is_none_or(|e| !grids_equal(e, g)) {
                el.remove_elements("CUE_V2", |c| {
                    matches!(classify_cue(c, None), CueClass::Grid(_))
                });
                for m in &g.markers {
                    let c = Element::new("CUE_V2")
                        .with_attr("NAME", GRID_CUE_NAME)
                        .with_attr("DISPL_ORDER", "0")
                        .with_attr("TYPE", cue_type::GRID.to_string())
                        .with_attr("START", f6(from_canon(timing, m.pos)))
                        .with_attr("LEN", f6(0.0))
                        .with_attr("REPEATS", "-1")
                        .with_attr("HOTCUE", "-1");
                    insert_by_rank(el, c);
                }
            }
        }
    }
    let bpm = grid.as_ref().map(|g| g.markers[0].bpm).or(t.bpm);
    if let Some(b) = bpm.filter(|b| b.is_finite() && *b > 0.0) {
        let skip = policy == CuePolicy::Skip && ex.bpm.is_some();
        if !skip && ex.bpm.is_none_or(|e| (e - b).abs() > BPM_TOLERANCE) {
            set_in(el, "TEMPO", "BPM", f6(b));
            if el
                .child("TEMPO")
                .is_some_and(|x| x.attr("BPM_QUALITY").is_none())
            {
                set_in(el, "TEMPO", "BPM_QUALITY", f6(100.0));
            }
        }
    }

    if policy != CuePolicy::Skip {
        let src = cues_to_store(&t.cues, t, out);
        let wanted: Option<Vec<Cue>> = match policy {
            _ if fresh => Some(src),
            CuePolicy::Overwrite if !src.is_empty() || replace => Some(src),
            CuePolicy::FillEmpty => {
                if ex.cues.is_empty() {
                    Some(src)
                } else {
                    let taken: HashSet<u8> = ex.cues.iter().filter_map(|c| c.slot).collect();
                    let has_memory = ex.cues.iter().any(|c| c.slot.is_none());
                    let mut merged = ex.cues.clone();
                    merged.extend(src.into_iter().filter(|c| match c.slot {
                        Some(s) => !taken.contains(&s),
                        None => !has_memory,
                    }));
                    Some(merged)
                }
            }
            _ => None,
        };
        if let Some(w) = wanted {
            if !cues_equal(&w, &ex.cues) {
                rewrite_cues(el, &w, timing);
            }
        }
    }
}

/// `VOLUME`/`DIR`/`FILE` for a track.
fn encode_location(
    t: &Track,
) -> Result<(CanonicalPath, truelib_paths::traktor::TraktorLocation), String> {
    let cp = CanonicalPath::from_path(&t.location.path).map_err(|e| e.to_string())?;
    let loc = encode(&cp, MAC_SYSTEM_VOLUME).map_err(|e| e.to_string())?;
    Ok((cp, loc))
}

fn hash128(s: &str) -> String {
    let h = |seed: u64| {
        let mut x = seed;
        for b in s.bytes() {
            x ^= u64::from(b);
            x = x.wrapping_mul(0x0000_0100_0000_01b3);
        }
        x
    };
    format!(
        "{:016x}{:016x}",
        h(0xcbf2_9ce4_8422_2325),
        h(0x8422_2325_cbf2_9ce4)
    )
}

fn primary_key(e: &Element) -> String {
    let loc = e.child("LOCATION");
    let a = |k: &str| loc.and_then(|l| l.attr(k)).unwrap_or("");
    format!("{}{}{}", a("VOLUME"), a("DIR"), a("FILE"))
}

fn playlist_element(
    name: &str,
    ids: &[TrackId],
    keys: &HashMap<TrackId, String>,
    node: Option<&Node>,
    path: &[String],
) -> Element {
    let mut pl = Element::new("PLAYLIST");
    let mut count = 0;
    pl.set_attr("ENTRIES", "0");
    pl.set_attr("TYPE", "LIST");
    if let Some(n) = node {
        for (k, v) in pairs(n.extras().get("traktor.attrs")) {
            pl.set_attr(&k, v);
        }
    }
    let uuid = node
        .and_then(|n| n.source_ids().get(&ID).cloned())
        .unwrap_or_else(|| hash128(&format!("{}/{name}", path.join("/"))));
    pl.set_attr("UUID", uuid);
    for id in ids {
        if let Some(k) = keys.get(id) {
            let pk = Element::new("PRIMARYKEY")
                .with_attr("TYPE", "TRACK")
                .with_attr("KEY", k.clone());
            let mut e = Element::new("ENTRY");
            e.push(pk);
            pl.push(e);
            count += 1;
        }
    }
    pl.set_attr("ENTRIES", count.to_string());
    pl
}

fn new_node(
    n: &Node,
    keys: &HashMap<TrackId, String>,
    path: &mut Vec<String>,
    out: &mut Out<'_>,
) -> Element {
    let name = n.name().to_string();
    match n {
        Node::Folder { children, .. } => {
            path.push(name.clone());
            let mut sub = Element::new("SUBNODES");
            for c in children {
                sub.push(new_node(c, keys, path, out));
            }
            path.pop();
            sub.set_attr("COUNT", sub.elements().count().to_string());
            let mut e = Element::new("NODE")
                .with_attr("TYPE", "FOLDER")
                .with_attr("NAME", name);
            e.push(sub);
            e
        }
        Node::Smart {
            rules,
            materialized,
            ..
        } => {
            let native = rules
                .native
                .as_ref()
                .filter(|(f, _)| *f == ID)
                .and_then(|(_, x)| xml::parse_element(x).ok())
                .filter(|e| e.name == "SMARTLIST");
            if let Some(sl) = native {
                let mut e = Element::new("NODE")
                    .with_attr("TYPE", "SMARTLIST")
                    .with_attr("NAME", name);
                e.push(sl);
                return e;
            }
            out.report.push_loss(
                None,
                Some(name.clone()),
                LossKind::SmartPlaylistMaterialized,
                "smart playlist rules are not Traktor's; written as a plain playlist",
            );
            plain_node(&name, materialized, keys, Some(n), path)
        }
        Node::Playlist { entries, .. } => plain_node(&name, entries, keys, Some(n), path),
    }
}

fn plain_node(
    name: &str,
    ids: &[TrackId],
    keys: &HashMap<TrackId, String>,
    node: Option<&Node>,
    path: &[String],
) -> Element {
    let mut e = Element::new("NODE")
        .with_attr("TYPE", "PLAYLIST")
        .with_attr("NAME", name);
    e.push(playlist_element(name, ids, keys, node, path));
    e
}

fn kind_matches(existing: &Element, n: &Node) -> bool {
    matches!(
        (existing.attr("TYPE"), n),
        (Some("FOLDER"), Node::Folder { .. })
            | (Some("PLAYLIST"), Node::Playlist { .. } | Node::Smart { .. })
            | (Some("SMARTLIST"), Node::Smart { .. })
    )
}

fn set_count(sub: &mut Element) {
    let n = sub.elements().count();
    sub.set_attr("COUNT", n.to_string());
}

/// Merges `nodes` into the `SUBNODES` element `sub`.
fn merge_nodes(
    sub: &mut Element,
    nodes: &[Node],
    keys: &HashMap<TrackId, String>,
    path: &mut Vec<String>,
    out: &mut Out<'_>,
) {
    let mut used: HashSet<usize> = HashSet::new();
    for n in nodes {
        let idx = sub.children.iter().enumerate().position(|(i, c)| {
            matches!(c, XNode::Element(e) if e.name == "NODE"
                && e.attr("NAME") == Some(n.name())
                && kind_matches(e, n))
                && !used.contains(&i)
        });
        let Some(i) = idx else {
            let e = new_node(n, keys, path, out);
            sub.push(e);
            used.insert(sub.children.len() - 1);
            continue;
        };
        used.insert(i);
        let XNode::Element(existing) = &mut sub.children[i] else {
            continue;
        };
        match n {
            Node::Folder { children, .. } => {
                path.push(n.name().to_string());
                let s = ensure_subnodes(existing);
                merge_nodes(s, children, keys, path, out);
                path.pop();
            }
            Node::Playlist { entries, .. } => {
                let old_uuid = existing
                    .child("PLAYLIST")
                    .and_then(|p| p.attr("UUID"))
                    .map(str::to_string);
                let mut fresh = playlist_element(n.name(), entries, keys, Some(n), path);
                if let Some(u) = old_uuid {
                    fresh.set_attr("UUID", u);
                }
                if let Some(old) = existing.child_mut("PLAYLIST") {
                    // Keep unknown attributes of the existing playlist, replace the entries.
                    let count = fresh.attr("ENTRIES").unwrap_or("0").to_string();
                    old.children = fresh.children;
                    old.set_attr("ENTRIES", count);
                } else {
                    existing.push(fresh);
                }
            }
            Node::Smart { .. } => {
                let replaced = new_node(n, keys, path, out);
                *existing = replaced;
            }
        }
    }
    if out.opts.mode == WriteMode::Replace {
        let mut i = 0;
        sub.children.retain(|c| {
            let idx = i;
            i += 1;
            match c {
                XNode::Element(e) if e.name == "NODE" => {
                    // Traktor's own `_LOOPS`/`_RECORDINGS` nodes are never removed.
                    let name = e.attr("NAME").unwrap_or("");
                    name.starts_with('_') || used.contains(&idx)
                }
                _ => true,
            }
        });
    }
    set_count(sub);
}

fn ensure_subnodes(node: &mut Element) -> &mut Element {
    if node.child("SUBNODES").is_none() {
        node.push(Element::new("SUBNODES").with_attr("COUNT", "0"));
    }
    node.child_mut("SUBNODES").unwrap_or_else(|| unreachable!())
}

/// Drops playlist entries that point at removed tracks.
fn prune_keys(sub: &mut Element, removed: &HashSet<String>) {
    for c in &mut sub.children {
        let XNode::Element(n) = c else { continue };
        if let Some(s) = n.child_mut("SUBNODES") {
            prune_keys(s, removed);
        }
        if let Some(pl) = n.child_mut("PLAYLIST") {
            pl.children.retain(|c| match c {
                XNode::Element(e) if e.name == "ENTRY" => !e
                    .child("PRIMARYKEY")
                    .and_then(|p| p.attr("KEY"))
                    .is_some_and(|k| removed.contains(k)),
                _ => true,
            });
            let n = pl.elements().filter(|e| e.name == "ENTRY").count();
            pl.set_attr("ENTRIES", n.to_string());
        }
    }
}

fn base_document(lib: &Library) -> Document {
    let attrs = pairs(lib.extras.get("traktor.nml_attrs"));
    let mut root = Element::new("NML");
    let version = attrs
        .iter()
        .find(|(k, _)| k == "VERSION")
        .map(|(_, v)| v.as_str())
        .filter(|v| SUPPORTED_VERSIONS.contains(v))
        .unwrap_or(DEFAULT_VERSION)
        .to_string();
    root.set_attr("VERSION", version);
    for (k, v) in attrs {
        if k != "VERSION" {
            root.set_attr(&k, v);
        }
    }
    let mut extra = fragments(lib.extras.get("traktor.elements"));
    if !extra.iter().any(|e| e.name == "HEAD") {
        extra.push(
            Element::new("HEAD")
                .with_attr("COMPANY", "www.native-instruments.com")
                .with_attr("PROGRAM", "Traktor"),
        );
    }
    if !extra.iter().any(|e| e.name == "MUSICFOLDERS") {
        extra.push(Element::new("MUSICFOLDERS"));
    }
    if !extra.iter().any(|e| e.name == "SETS") {
        extra.push(Element::new("SETS").with_attr("ENTRIES", "0"));
    }
    if !extra.iter().any(|e| e.name == "INDEXING") {
        extra.push(Element::new("INDEXING"));
    }
    let top_rank = |n: &str| match n {
        "HEAD" => 0,
        "MUSICFOLDERS" => 1,
        "COLLECTION" => 2,
        "SETS" => 3,
        "PLAYLISTS" => 4,
        "INDEXING" => 5,
        _ => 6,
    };
    extra.push(Element::new("COLLECTION").with_attr("ENTRIES", "0"));
    extra.push(Element::new("PLAYLISTS"));
    extra.sort_by_key(|e| top_rank(&e.name));
    for e in extra {
        root.push(e);
    }
    Document {
        prolog_comments: Vec::new(),
        root,
        truncated: false,
    }
}

fn parse_err(path: &Path, msg: impl Into<String>) -> TruelibError {
    TruelibError::Parse {
        format: ID,
        file: Some(path.to_path_buf()),
        line: None,
        msg: msg.into(),
    }
}

/// The file a location points at (a directory means its `collection.nml`).
pub(crate) fn target_file(loc: &truelib_core::Location) -> PathBuf {
    if loc.kind == truelib_core::LocationKind::Directory || loc.path.is_dir() {
        loc.path.join("collection.nml")
    } else {
        loc.path.clone()
    }
}

/// Writes `lib` to `loc`.
pub(crate) fn write_nml(
    lib: &Library,
    path: &Path,
    opts: &WriteOptions,
) -> Result<WriteReport, TruelibError> {
    let mut report = WriteReport::default();
    let mut doc = if opts.mode == WriteMode::Create {
        base_document(lib)
    } else if path.is_file() {
        let text = String::from_utf8_lossy(&std::fs::read(path)?).into_owned();
        let d = xml::parse(&text).map_err(|m| parse_err(path, m))?;
        if d.root.name != "NML" {
            return Err(parse_err(
                path,
                format!("root element is <{}>, expected <NML>", d.root.name),
            ));
        }
        if d.truncated {
            return Err(parse_err(
                path,
                "the existing file is truncated; refusing to edit it",
            ));
        }
        let v = d.root.attr("VERSION").unwrap_or("").to_string();
        if !SUPPORTED_VERSIONS.contains(&v.as_str()) {
            return Err(TruelibError::UnsupportedVersion {
                format: ID,
                found: v,
                supported: SUPPORTED_VERSIONS.join(", "),
            });
        }
        d
    } else {
        report.notes.push(format!(
            "{} does not exist; wrote a new collection instead of upserting",
            path.display()
        ));
        base_document(lib)
    };

    let mut out = Out {
        report: &mut report,
        opts,
        cache: ReadCtx::new(),
    };
    let root = &mut doc.root;
    let mut keys: HashMap<TrackId, String> = HashMap::new();
    let mut removed: HashSet<String> = HashSet::new();

    // Collection.
    {
        let col = ensure_top(root, "COLLECTION");
        let mut by_key: HashMap<String, usize> = HashMap::new();
        for (i, c) in col.children.iter().enumerate() {
            if let XNode::Element(e) = c {
                if e.name != "ENTRY" {
                    continue;
                }
                let k = location_of(e).map_or_else(|_| primary_key(e), |cp| cp.match_key());
                by_key.entry(k).or_insert(i);
            }
        }
        let mut matched: HashSet<usize> = HashSet::new();
        for t in &lib.tracks {
            let (cp, loc) = match encode_location(t) {
                Ok(x) => x,
                Err(msg) => {
                    out.loss(Some(t.id), LossKind::TrackSkipped(msg.clone()), msg);
                    continue;
                }
            };
            let mk = cp.match_key();
            let (timing, warning) = timing_for(&out.cache.cache, &t.location.path);
            if let Some(w) = warning {
                out.report.losses.push(w.to_loss(Some(t.id)));
            }
            match by_key.get(&mk).copied() {
                Some(i) => {
                    if !matched.insert(i) {
                        out.loss(
                            Some(t.id),
                            LossKind::TrackSkipped("duplicate path".into()),
                            "two tracks share one path; the second was not written",
                        );
                        if let XNode::Element(e) = &col.children[i] {
                            keys.insert(t.id, primary_key(e));
                        }
                        continue;
                    }
                    let XNode::Element(el) = &mut col.children[i] else {
                        continue;
                    };
                    let ex = parse_entry(el, &mut out.cache).unwrap_or_default();
                    patch_entry(el, t, &ex, timing.as_ref(), false, &mut out);
                    keys.insert(t.id, primary_key(el));
                }
                None => {
                    let mut el = skeleton(t);
                    let l = ensure_child(&mut el, "LOCATION");
                    l.set_attr("DIR", loc.dir.clone());
                    l.set_attr("FILE", loc.file.clone());
                    l.set_attr("VOLUME", loc.volume.clone());
                    if l.attr("VOLUMEID").is_none() {
                        l.set_attr("VOLUMEID", loc.volume.clone());
                    }
                    let ex = parse_entry(&el, &mut out.cache).unwrap_or_default();
                    patch_entry(&mut el, t, &ex, timing.as_ref(), true, &mut out);
                    sort_attrs(&mut el);
                    keys.insert(t.id, primary_key(&el));
                    col.push(el);
                    by_key.insert(mk, col.children.len() - 1);
                    matched.insert(col.children.len() - 1);
                }
            }
        }
        if opts.mode == WriteMode::Replace {
            let mut i = 0;
            col.children.retain(|c| {
                let idx = i;
                i += 1;
                match c {
                    XNode::Element(e) if e.name == "ENTRY" && !matched.contains(&idx) => {
                        removed.insert(primary_key(e));
                        false
                    }
                    _ => true,
                }
            });
        }
        let n = col.elements().filter(|e| e.name == "ENTRY").count();
        col.set_attr("ENTRIES", n.to_string());
    }
    report.tracks_written = keys.len();

    // Playlists.
    {
        let pls = ensure_top(root, "PLAYLISTS");
        let has_root = pls
            .elements()
            .any(|e| e.name == "NODE" && e.attr("NAME") == Some("$ROOT"));
        if !has_root {
            let mut r = Element::new("NODE")
                .with_attr("TYPE", "FOLDER")
                .with_attr("NAME", "$ROOT");
            r.push(Element::new("SUBNODES").with_attr("COUNT", "0"));
            pls.push(r);
        }
        let Some(rootnode) = pls.children.iter_mut().find_map(|c| match c {
            XNode::Element(e) if e.name == "NODE" && e.attr("NAME") == Some("$ROOT") => Some(e),
            _ => None,
        }) else {
            return Err(TruelibError::Other("PLAYLISTS has no $ROOT node".into()));
        };
        let sub = ensure_subnodes(rootnode);
        if !removed.is_empty() {
            prune_keys(sub, &removed);
        }
        let mut out = Out {
            report: &mut report,
            opts,
            cache: ReadCtx::new(),
        };
        merge_nodes(sub, &lib.playlists, &keys, &mut Vec::new(), &mut out);
    }
    report.playlists_written = lib.all_playlists_flat().len();

    if !opts.dry_run {
        atomic_write(path, xml::write_document(&doc))?;
        report.files_written.push(path.to_path_buf());
    }
    Ok(report)
}

fn ensure_top<'a>(root: &'a mut Element, name: &str) -> &'a mut Element {
    if root.child(name).is_none() {
        root.push(Element::new(name));
    }
    root.child_mut(name).unwrap_or_else(|| unreachable!())
}
