//! rekordbox XML reader: XML tree to [`Library`].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use chrono::{NaiveDate, NaiveDateTime, Utc};
use serde_json::{json, Value};
use truelib_core::model::{
    BeatGrid, Codec, Cue, CueKind, DateTimeUtc, FormatId, GridMarker, Library, Ms, Node, Rgb,
    Track, TrackColor, TrackId,
};
use truelib_core::{ReadOptions, TimingFrame, TruelibError};
use truelib_paths::{file_url, rekordbox, CanonicalPath};
use truelib_timing::{to_canonical, AudioProbe, ProbeCache};

use super::dom::{self, Elem};
use crate::common::{codec_for_kind, rating_to_stars, tonality_to_key, track_color_name};

pub(crate) const ID: FormatId = FormatId::REKORDBOX_XML;

/// Extras keys (all `rekordbox-xml.` namespaced).
pub(crate) mod keys {
    pub const ATTRS: &str = "rekordbox-xml.attrs";
    pub const CHILDREN: &str = "rekordbox-xml.children";
    pub const KIND: &str = "rekordbox-xml.kind";
    pub const TONALITY: &str = "rekordbox-xml.tonality";
    pub const METRO: &str = "rekordbox-xml.metro";
    pub const MARKS: &str = "rekordbox-xml.marks";
    pub const ROOT_CHILDREN: &str = "rekordbox-xml.root_children";
    pub const STREAMING: &str = "rekordbox-xml.streaming_tracks";
    pub const VERSION: &str = "rekordbox-xml.version";
    pub const WARNINGS: &str = "rekordbox-xml.read_warnings";
}

/// Attributes of `TRACK` the reader maps to model fields.
pub(crate) const TRACK_ATTRS: &[&str] = &[
    "TrackID",
    "Name",
    "Artist",
    "Composer",
    "Album",
    "Grouping",
    "Genre",
    "Kind",
    "Size",
    "TotalTime",
    "DiscNumber",
    "TrackNumber",
    "Year",
    "AverageBpm",
    "DateAdded",
    "BitRate",
    "SampleRate",
    "Comments",
    "PlayCount",
    "Rating",
    "Location",
    "Remixer",
    "Tonality",
    "Label",
    "Mix",
    "Colour",
];

/// Attributes of playlist `NODE`s the reader maps.
pub(crate) const NODE_ATTRS: &[&str] = &["Name", "Type", "KeyType", "Count", "Entries"];

/// Per-read state: probe cache and warnings.
struct Ctx {
    cache: ProbeCache,
    warnings: Vec<String>,
}

/// Converts between stored seconds and canonical milliseconds for one track.
pub(crate) struct Timing {
    pub frame: TimingFrame,
    pub probe: Arc<AudioProbe>,
}

impl Timing {
    /// Frame and probe for the audio file at `path`; missing or unreadable files are
    /// gapless. The second value is a warning for the report.
    pub fn resolve(cache: &ProbeCache, path: &Path) -> (Timing, Option<String>) {
        if !path.is_file() {
            let probe = Arc::new(AudioProbe::from_extension(path));
            let t = Timing {
                frame: TimingFrame::Gapless,
                probe,
            };
            return (
                t,
                Some("audio file not found, positions kept as stored".into()),
            );
        }
        let r = cache.resolve(&ID, path);
        let warning = r.warning.as_ref().map(ToString::to_string);
        (
            Timing {
                frame: r.frame,
                probe: r.probe,
            },
            warning,
        )
    }

    pub fn to_canonical(&self, secs: f64) -> Ms {
        to_canonical(secs * 1000.0, &self.frame, &self.probe)
    }
}

/// Reads a library from the text of a rekordbox XML file.
pub(crate) fn read_text(
    text: &str,
    path: &Path,
    opts: &ReadOptions,
) -> Result<Library, TruelibError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let root = dom::parse(text).map_err(|msg| TruelibError::Parse {
        format: ID,
        file: Some(path.to_path_buf()),
        line: None,
        msg,
    })?;
    if root.name != "DJ_PLAYLISTS" {
        return Err(TruelibError::Parse {
            format: ID,
            file: Some(path.to_path_buf()),
            line: None,
            msg: format!("root element is <{}>, expected <DJ_PLAYLISTS>", root.name),
        });
    }
    let mut ctx = Ctx {
        cache: ProbeCache::new(),
        warnings: Vec::new(),
    };
    let mut lib = Library::default();
    lib.source.format = Some(ID);
    lib.source.path = Some(path.to_path_buf());
    lib.source.read_at = Some(Utc::now());
    lib.source.app_version = root
        .first("PRODUCT")
        .and_then(|p| p.attr("Version"))
        .map(str::to_string);
    if let Some(v) = root.attr("Version").filter(|v| *v != "1.0.0") {
        lib.extras.insert(keys::VERSION.into(), json!(v));
    }

    // Collection.
    let mut by_id: HashMap<String, TrackId> = HashMap::new();
    let mut streaming = Vec::new();
    if let Some(col) = root.first("COLLECTION") {
        for e in col.elems().filter(|e| e.name == "TRACK") {
            match read_track(e, &mut ctx) {
                Ok(t) => {
                    let native = t.source_ids.get(&ID).cloned();
                    let id = lib.add_track(t);
                    if let Some(n) = native {
                        by_id.entry(n).or_insert(id);
                    }
                }
                Err(reason) => {
                    let id = e.attr("TrackID").unwrap_or("?");
                    ctx.warnings.push(format!("track {id} skipped: {reason}"));
                    streaming.push(to_value(e));
                }
            }
        }
    }
    if !streaming.is_empty() {
        lib.extras
            .insert(keys::STREAMING.into(), Value::Array(streaming));
    }

    // Playlists.
    let mut by_loc: HashMap<String, TrackId> = HashMap::new();
    for t in &lib.tracks {
        if let Ok(cp) = CanonicalPath::from_path(&t.location.path) {
            by_loc.entry(cp.match_key()).or_insert(t.id);
        }
    }
    if let Some(pl) = root.first("PLAYLISTS") {
        for n in pl.elems().filter(|e| e.name == "NODE") {
            let is_root = n.attr("Type").unwrap_or("0") == "0" && n.attr("Name") == Some("ROOT");
            if is_root {
                for c in n.elems().filter(|e| e.name == "NODE") {
                    lib.playlists
                        .extend(read_node(c, &by_id, &by_loc, &mut ctx.warnings));
                }
            } else {
                lib.playlists
                    .extend(read_node(n, &by_id, &by_loc, &mut ctx.warnings));
            }
        }
    }

    // Unknown root children.
    let unknown: Vec<Value> = root
        .elems()
        .filter(|e| !matches!(e.name.as_str(), "PRODUCT" | "COLLECTION" | "PLAYLISTS"))
        .map(to_value)
        .collect();
    if !unknown.is_empty() {
        lib.extras
            .insert(keys::ROOT_CHILDREN.into(), Value::Array(unknown));
    }

    if !opts.playlists_filter.is_empty() {
        lib.playlists = filter_nodes(
            std::mem::take(&mut lib.playlists),
            "",
            &opts.playlists_filter,
        );
    }
    if !opts.include_unreferenced_tracks {
        drop_unreferenced(&mut lib);
    }
    if !ctx.warnings.is_empty() {
        lib.extras.insert(
            keys::WARNINGS.into(),
            Value::Array(ctx.warnings.into_iter().map(Value::from).collect()),
        );
    }
    Ok(lib)
}

pub(crate) fn to_value(e: &Elem) -> Value {
    // Elem only holds strings, so serialisation cannot fail.
    serde_json::to_value(e).unwrap_or(Value::Null)
}

pub(crate) fn from_value(v: &Value) -> Option<Elem> {
    serde_json::from_value(v.clone()).ok()
}

fn opt(s: Option<&str>) -> Option<String> {
    s.filter(|s| !s.is_empty()).map(str::to_string)
}

fn num<T: std::str::FromStr>(s: Option<&str>) -> Option<T> {
    s.and_then(|s| s.trim().parse().ok())
}

fn parse_date(s: &str) -> Option<DateTimeUtc> {
    let s = s.trim();
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Some(d.and_hms_opt(0, 0, 0)?.and_utc());
    }
    NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S"))
        .ok()
        .map(|d| d.and_utc())
}

/// Reads one `TRACK`. `Err` carries the reason it has to be skipped (streaming or
/// undecodable `Location`).
fn read_track(e: &Elem, ctx: &mut Ctx) -> Result<Track, String> {
    let loc = e.attr("Location").unwrap_or("");
    if loc.is_empty() {
        return Err("no Location".into());
    }
    if !file_url::is_file_url(loc) {
        return Err(format!("not a local file (streaming?): {loc}"));
    }
    let cp = rekordbox::decode(loc).map_err(|err| format!("bad Location {loc}: {err}"))?;

    let mut t = Track::default();
    t.location.path = cp.to_disk_path();
    t.location.original = loc.to_string();
    let native_id = e.attr("TrackID").unwrap_or("").to_string();
    if !native_id.is_empty() {
        t.source_ids.insert(ID, native_id.clone());
    }

    let tags = &mut t.tags;
    tags.title = opt(e.attr("Name"));
    tags.artist = opt(e.attr("Artist"));
    tags.composer = opt(e.attr("Composer"));
    tags.album = opt(e.attr("Album"));
    tags.grouping = opt(e.attr("Grouping"));
    tags.genre = opt(e.attr("Genre"));
    tags.comment = opt(e.attr("Comments"));
    tags.remixer = opt(e.attr("Remixer"));
    tags.label = opt(e.attr("Label"));
    tags.mix_name = opt(e.attr("Mix"));
    tags.year = num::<i32>(e.attr("Year")).filter(|y| *y != 0);
    tags.track_no = num::<u32>(e.attr("TrackNumber")).filter(|n| *n != 0);
    tags.disc_no = num::<u32>(e.attr("DiscNumber")).filter(|n| *n != 0);

    // File info.
    let kind = e.attr("Kind").unwrap_or("");
    t.file.codec = codec_for_kind(kind).or_else(|| {
        cp.extension()
            .filter(|x| !x.is_empty())
            .map(Codec::from_extension)
    });
    if !kind.is_empty() && codec_for_kind(kind).is_none() {
        t.extras.insert(keys::KIND.into(), json!(kind));
    }
    t.file.size = num::<u64>(e.attr("Size")).filter(|n| *n != 0);
    t.file.bitrate = num::<u32>(e.attr("BitRate")).filter(|n| *n != 0);
    t.file.sample_rate = num::<u32>(e.attr("SampleRate")).filter(|n| *n != 0);
    t.file.duration_ms = num::<f64>(e.attr("TotalTime"))
        .filter(|s| *s > 0.0 && s.is_finite())
        .map(|s| Ms(s * 1000.0));

    t.bpm = num::<f64>(e.attr("AverageBpm")).filter(|b| *b > 0.0 && b.is_finite());
    t.rating = num::<u32>(e.attr("Rating")).map(rating_to_stars);
    t.play_count = num::<u32>(e.attr("PlayCount"));
    t.date_added = e.attr("DateAdded").and_then(parse_date);
    if let Some(s) = opt(e.attr("Tonality")) {
        match tonality_to_key(&s) {
            Some(k) => t.key = Some(k),
            None => {
                t.extras.insert(keys::TONALITY.into(), json!(s));
            }
        }
    }
    if let Some(c) = e.attr("Colour").filter(|c| !c.is_empty()) {
        match Rgb::from_hex(c) {
            Ok(rgb) => {
                t.color = Some(TrackColor {
                    rgb,
                    name: track_color_name(rgb).map(str::to_string),
                })
            }
            Err(_) => ctx
                .warnings
                .push(format!("track {native_id}: unparsable Colour {c:?}")),
        }
    }

    // Timing, grid and cues.
    let (timing, warning) = Timing::resolve(&ctx.cache, &t.location.path);
    if let Some(w) = warning {
        ctx.warnings.push(format!("track {native_id}: {w}"));
    }
    read_grid(e, &timing, &mut t, ctx, &native_id);
    read_marks(e, &timing, &mut t, ctx, &native_id);

    // Everything else, for lossless same-format writes.
    let extra_attrs: Vec<Value> = e
        .attrs
        .iter()
        .filter(|(k, _)| !TRACK_ATTRS.contains(&k.as_str()))
        .map(|(k, v)| json!([k, v]))
        .collect();
    if !extra_attrs.is_empty() {
        t.extras
            .insert(keys::ATTRS.into(), Value::Array(extra_attrs));
    }
    let extra_children: Vec<Value> = e
        .elems()
        .filter(|c| !matches!(c.name.as_str(), "TEMPO" | "POSITION_MARK"))
        .map(to_value)
        .collect();
    if !extra_children.is_empty() {
        t.extras
            .insert(keys::CHILDREN.into(), Value::Array(extra_children));
    }
    Ok(t)
}

fn read_grid(e: &Elem, timing: &Timing, t: &mut Track, ctx: &mut Ctx, id: &str) {
    let mut markers: Vec<GridMarker> = Vec::new();
    let mut metro: Option<String> = None;
    for m in e.elems().filter(|c| c.name == "TEMPO") {
        let pos = num::<f64>(m.attr("Inizio"));
        let bpm = num::<f64>(m.attr("Bpm"));
        let (Some(pos), Some(bpm)) = (pos, bpm) else {
            ctx.warnings.push(format!("track {id}: bad TEMPO skipped"));
            continue;
        };
        if !(bpm.is_finite() && bpm > 0.0 && pos.is_finite()) {
            ctx.warnings.push(format!("track {id}: bad TEMPO skipped"));
            continue;
        }
        let bib = num::<u8>(m.attr("Battito"))
            .filter(|b| (1..=4).contains(b))
            .unwrap_or(1);
        if let Some(mt) = m.attr("Metro").filter(|mt| *mt != "4/4") {
            metro.get_or_insert_with(|| mt.to_string());
        }
        markers.push(GridMarker::new(timing.to_canonical(pos), bpm, bib));
    }
    if let Some(mt) = metro {
        t.extras.insert(keys::METRO.into(), json!(mt));
    }
    markers.sort_by(|a, b| a.pos.0.total_cmp(&b.pos.0));
    markers.dedup_by(|b, a| b.pos.0 <= a.pos.0);
    if markers.is_empty() {
        return;
    }
    t.grid = Some(BeatGrid {
        markers: collapse(markers),
    });
}

/// Collapses "one TEMPO per beat" exports into tempo-change markers.
fn collapse(markers: Vec<GridMarker>) -> Vec<GridMarker> {
    if markers.len() < 3 {
        return markers;
    }
    let one_per_beat = markers
        .windows(2)
        .all(|w| (w[1].pos.0 - w[0].pos.0 - w[0].beat_len()).abs() <= 1.0);
    if one_per_beat {
        let beats: Vec<Ms> = markers.iter().map(|m| m.pos).collect();
        if let Some(g) = BeatGrid::from_beats_with_phase(&beats, markers[0].beat_in_bar) {
            return g.markers;
        }
    }
    // Drop markers that merely restate the tempo of the previous kept one.
    let mut out: Vec<GridMarker> = Vec::with_capacity(markers.len());
    for m in markers {
        if let Some(prev) = out.last() {
            let len = prev.beat_len();
            let d = m.pos.0 - prev.pos.0;
            let k = (d / len).round();
            // `k` is a small non-negative beat count; the cast cannot truncate.
            let expected_bib = (i64::from(prev.beat_in_bar) - 1 + k as i64).rem_euclid(4) + 1;
            if k >= 1.0
                && (m.bpm - prev.bpm).abs() <= 0.005
                && (d - k * len).abs() <= 1.0
                && i64::from(m.beat_in_bar) == expected_bib
            {
                continue;
            }
        }
        out.push(m);
    }
    out
}

fn read_marks(e: &Elem, timing: &Timing, t: &mut Track, ctx: &mut Ctx, id: &str) {
    let mut unknown: Vec<Value> = Vec::new();
    for m in e.elems().filter(|c| c.name == "POSITION_MARK") {
        let ty = num::<i32>(m.attr("Type"));
        let start = num::<f64>(m.attr("Start")).filter(|s| s.is_finite());
        let (Some(ty), Some(start)) = (ty, start) else {
            ctx.warnings
                .push(format!("track {id}: bad POSITION_MARK skipped"));
            continue;
        };
        let kind = match ty {
            0 => CueKind::Cue,
            1 => CueKind::FadeIn,
            2 => CueKind::FadeOut,
            3 => CueKind::Load,
            4 => CueKind::Loop,
            _ => {
                unknown.push(to_value(m));
                continue;
            }
        };
        let mut cue = Cue::new(kind, timing.to_canonical(start));
        if matches!(cue.kind, CueKind::Loop) {
            let end = num::<f64>(m.attr("End")).filter(|s| s.is_finite());
            match end {
                Some(end) if end > start => cue.end = Some(timing.to_canonical(end)),
                _ => {
                    ctx.warnings
                        .push(format!("track {id}: loop without valid End skipped"));
                    continue;
                }
            }
        }
        cue.slot = num::<i32>(m.attr("Num"))
            .filter(|n| (0..=255).contains(n))
            .map(|n| n as u8);
        cue.name = opt(m.attr("Name"));
        if let (Some(r), Some(g), Some(b)) = (
            num::<u8>(m.attr("Red")),
            num::<u8>(m.attr("Green")),
            num::<u8>(m.attr("Blue")),
        ) {
            cue.color = Some(Rgb(r, g, b));
        }
        t.cues.push(cue);
    }
    if !unknown.is_empty() {
        t.extras.insert(keys::MARKS.into(), Value::Array(unknown));
    }
}

fn read_node(
    e: &Elem,
    by_id: &HashMap<String, TrackId>,
    by_loc: &HashMap<String, TrackId>,
    warnings: &mut Vec<String>,
) -> Option<Node> {
    let name = e.attr("Name").unwrap_or("").to_string();
    let mut extras = BTreeMap::new();
    let attrs: Vec<Value> = e
        .attrs
        .iter()
        .filter(|(k, _)| !NODE_ATTRS.contains(&k.as_str()))
        .map(|(k, v)| json!([k, v]))
        .collect();
    if !attrs.is_empty() {
        extras.insert(keys::ATTRS.to_string(), Value::Array(attrs));
    }
    let other: Vec<Value> = e
        .elems()
        .filter(|c| c.name != "NODE" && c.name != "TRACK")
        .map(to_value)
        .collect();
    if !other.is_empty() {
        extras.insert(keys::CHILDREN.to_string(), Value::Array(other));
    }
    let folder = e.attr("Type").unwrap_or("1") == "0";
    if folder {
        let children = e
            .elems()
            .filter(|c| c.name == "NODE")
            .filter_map(|c| read_node(c, by_id, by_loc, warnings))
            .collect();
        return Some(Node::Folder {
            name,
            children,
            source_ids: BTreeMap::new(),
            extras,
        });
    }
    let by_location = e.attr("KeyType") == Some("1");
    let mut entries = Vec::new();
    for t in e.elems().filter(|c| c.name == "TRACK") {
        let key = t.attr("Key").unwrap_or("");
        let found = if by_location {
            rekordbox::decode(key)
                .ok()
                .and_then(|cp| by_loc.get(&cp.match_key()).copied())
        } else {
            by_id.get(key).copied()
        };
        match found {
            Some(id) => entries.push(id),
            None => warnings.push(format!(
                "playlist {name:?}: entry {key:?} does not match a local track, skipped"
            )),
        }
    }
    Some(Node::Playlist {
        name,
        entries,
        source_ids: BTreeMap::new(),
        extras,
    })
}

fn filter_nodes(nodes: Vec<Node>, prefix: &str, filters: &[String]) -> Vec<Node> {
    let mut out = Vec::new();
    for n in nodes {
        let full = if prefix.is_empty() {
            n.name().to_string()
        } else {
            format!("{prefix}/{}", n.name())
        };
        let selected = filters.iter().any(|f| f == n.name() || *f == full);
        if selected {
            out.push(n);
            continue;
        }
        if let Node::Folder {
            name,
            children,
            source_ids,
            extras,
        } = n
        {
            let kept = filter_nodes(children, &full, filters);
            if !kept.is_empty() {
                out.push(Node::Folder {
                    name,
                    children: kept,
                    source_ids,
                    extras,
                });
            }
        }
    }
    out
}

/// Removes tracks no playlist references and renumbers ids.
fn drop_unreferenced(lib: &mut Library) {
    fn collect(nodes: &[Node], set: &mut HashSet<TrackId>) {
        for n in nodes {
            match n {
                Node::Folder { children, .. } => collect(children, set),
                _ => set.extend(n.track_ids().iter().copied()),
            }
        }
    }
    fn remap(nodes: &mut [Node], map: &HashMap<TrackId, TrackId>) {
        for n in nodes {
            match n {
                Node::Folder { children, .. } => remap(children, map),
                Node::Playlist { entries, .. } => {
                    *entries = entries.iter().filter_map(|i| map.get(i).copied()).collect()
                }
                Node::Smart { materialized, .. } => {
                    *materialized = materialized
                        .iter()
                        .filter_map(|i| map.get(i).copied())
                        .collect()
                }
            }
        }
    }
    let mut used = HashSet::new();
    collect(&lib.playlists, &mut used);
    let mut map = HashMap::new();
    let mut kept = Vec::new();
    for (i, mut t) in std::mem::take(&mut lib.tracks).into_iter().enumerate() {
        let old = TrackId(i as u32);
        if used.contains(&old) {
            let new = TrackId(kept.len() as u32);
            t.id = new;
            map.insert(old, new);
            kept.push(t);
        }
    }
    lib.tracks = kept;
    remap(&mut lib.playlists, &map);
}
