//! NML to [`Library`].

use std::collections::HashMap;
use std::path::Path;

use serde_json::{json, Value};
use truelib_core::model::{
    BeatGrid, Codec, Cue, CueKind, FormatId, GridMarker, Key, Library, Ms, Node, SmartRules,
    SourceInfo, Tags, Track, TrackColor, TrackId,
};
use truelib_core::{ReadOptions, TruelibError};
use truelib_paths::traktor::{decode, MAC_SYSTEM_VOLUME};
use truelib_timing::{ProbeCache, TimingWarning};

use crate::map::{
    cue_type, kind_for_type, parse_date, parse_year, stars_from_ranking, to_canon, Timing,
    TRACK_COLORS, TRACK_COLOR_NAMES, UNNAMED_CUE,
};
use crate::xml::{self, Element};

const ID: FormatId = FormatId::TRAKTOR;

/// Versions of the NML `VERSION` attribute this crate writes.
pub(crate) const SUPPORTED_VERSIONS: &[&str] = &["19", "20"];

/// Attributes of `<ENTRY>` that are mapped to the model.
pub(crate) const ENTRY_ATTRS: &[&str] = &["TITLE", "ARTIST"];
/// Attributes of `<LOCATION>` that are mapped.
pub(crate) const LOCATION_ATTRS: &[&str] = &["DIR", "FILE", "VOLUME"];
/// Attributes of `<ALBUM>` that are mapped.
pub(crate) const ALBUM_ATTRS: &[&str] = &["TITLE", "TRACK"];
/// Attributes of `<INFO>` that are mapped.
pub(crate) const INFO_ATTRS: &[&str] = &[
    "BITRATE",
    "GENRE",
    "LABEL",
    "COMMENT",
    "REMIXER",
    "RELEASE_DATE",
    "RANKING",
    "PLAYCOUNT",
    "IMPORT_DATE",
    "LAST_PLAYED",
    "COLOR",
    "FILESIZE",
    "PLAYTIME",
    "PLAYTIME_FLOAT",
];
/// Attributes of `<TEMPO>` that are mapped.
pub(crate) const TEMPO_ATTRS: &[&str] = &["BPM"];

/// Child elements of `<ENTRY>` the reader turns into model fields.
pub(crate) const MAPPED_CHILDREN: &[&str] = &["LOCATION", "ALBUM", "INFO", "TEMPO", "MUSICAL_KEY"];

/// Per-run state of the reader.
pub(crate) struct ReadCtx {
    pub cache: ProbeCache,
    pub warnings: Vec<String>,
}

impl ReadCtx {
    pub fn new() -> ReadCtx {
        ReadCtx {
            cache: ProbeCache::new(),
            warnings: Vec::new(),
        }
    }
}

/// Timing for a track whose audio file exists; `None` if it does not (positions are then used
/// as stored). The probe warning, if any, is returned for the caller to report.
pub(crate) fn timing_for(
    cache: &ProbeCache,
    path: &Path,
) -> (Option<Timing>, Option<TimingWarning>) {
    if !path.is_file() {
        return (None, None);
    }
    let r = cache.resolve(&ID, path);
    (
        Some(Timing {
            frame: r.frame,
            probe: r.probe,
        }),
        r.warning,
    )
}

fn non_empty(el: &Element, key: &str) -> Option<String> {
    el.attr(key).filter(|v| !v.is_empty()).map(str::to_string)
}

fn num<T: std::str::FromStr>(el: &Element, key: &str) -> Option<T> {
    el.attr(key).and_then(|v| v.trim().parse().ok())
}

/// The `(key, value)` pairs of `el` whose names are not in `mapped`, as JSON pairs.
fn unmapped(el: &Element, mapped: &[&str], bad: &[&str]) -> Vec<Value> {
    el.attrs
        .iter()
        .filter(|(k, _)| !mapped.contains(&k.as_str()) || bad.contains(&k.as_str()))
        .map(|(k, v)| json!([k, v]))
        .collect()
}

/// Whether a `CUE_V2` is understood (and is not a grid marker).
#[derive(Debug)]
pub(crate) enum CueClass {
    Grid(f64),
    Cue(Cue),
    Unknown,
}

/// Classifies a `CUE_V2` element. Positions are converted with `timing`.
pub(crate) fn classify_cue(c: &Element, timing: Option<&Timing>) -> CueClass {
    let Some(start) = num::<f64>(c, "START").filter(|s| s.is_finite()) else {
        return CueClass::Unknown;
    };
    let Some(ty) = num::<i32>(c, "TYPE") else {
        return CueClass::Unknown;
    };
    if ty == cue_type::GRID {
        return CueClass::Grid(to_canon(timing, start));
    }
    let Some(kind) = kind_for_type(ty) else {
        return CueClass::Unknown;
    };
    let len = num::<f64>(c, "LEN")
        .filter(|l| l.is_finite())
        .unwrap_or(0.0);
    let mut cue = Cue::new(kind, Ms(to_canon(timing, start)));
    if matches!(kind, CueKind::Loop) {
        if len <= 0.0 {
            return CueClass::Unknown;
        }
        cue.end = Some(Ms(to_canon(timing, start + len)));
    }
    cue.slot = num::<i32>(c, "HOTCUE")
        .filter(|h| (0..=255).contains(h))
        .map(|h| h as u8);
    cue.name = c
        .attr("NAME")
        .filter(|n| !n.is_empty() && *n != UNNAMED_CUE)
        .map(str::to_string);
    CueClass::Cue(cue)
}

/// The track's audio path from `LOCATION`.
pub(crate) fn location_of(entry: &Element) -> Result<truelib_paths::CanonicalPath, String> {
    let loc = entry.child("LOCATION").ok_or("ENTRY without LOCATION")?;
    let file = loc.attr("FILE").unwrap_or("");
    if file.is_empty() {
        return Err("LOCATION without FILE".into());
    }
    decode(
        loc.attr("VOLUME").unwrap_or(""),
        loc.attr("DIR").unwrap_or(""),
        file,
        MAC_SYSTEM_VOLUME,
    )
    .map_err(|e| e.to_string())
}

/// Reads one `<ENTRY>`. The error text is the reason the entry is skipped.
pub(crate) fn parse_entry(entry: &Element, ctx: &mut ReadCtx) -> Result<Track, String> {
    let cp = location_of(entry)?;
    let loc = entry.child("LOCATION").ok_or("ENTRY without LOCATION")?;
    let mut t = Track::default();
    t.location.path = cp.to_disk_path();
    t.location.original = format!(
        "{}{}{}",
        loc.attr("VOLUME").unwrap_or(""),
        loc.attr("DIR").unwrap_or(""),
        loc.attr("FILE").unwrap_or("")
    );
    t.location.volume = non_empty(loc, "VOLUME");
    t.source_ids.insert(ID, t.location.original.clone());

    let (timing, warning) = timing_for(&ctx.cache, &t.location.path);
    if let Some(w) = warning {
        ctx.warnings.push(format!("{}: {w}", t.location.original));
    }
    let timing = timing.as_ref();

    let mut attrs = serde_json::Map::new();
    let mut bad_info: Vec<&str> = Vec::new();
    let mut bad_tempo: Vec<&str> = Vec::new();
    let mut bad_album: Vec<&str> = Vec::new();
    let mut elements: Vec<Value> = Vec::new();

    t.tags = Tags {
        title: non_empty(entry, "TITLE"),
        artist: non_empty(entry, "ARTIST"),
        ..Tags::default()
    };
    attrs.insert("ENTRY".into(), unmapped(entry, ENTRY_ATTRS, &[]).into());
    attrs.insert("LOCATION".into(), unmapped(loc, LOCATION_ATTRS, &[]).into());

    if let Some(album) = entry.child("ALBUM") {
        t.tags.album = non_empty(album, "TITLE");
        if let Some(v) = album.attr("TRACK").filter(|v| !v.is_empty()) {
            match v.trim().parse::<u32>() {
                Ok(n) => t.tags.track_no = Some(n),
                Err(_) => bad_album.push("TRACK"),
            }
        }
        attrs.insert(
            "ALBUM".into(),
            unmapped(album, ALBUM_ATTRS, &bad_album).into(),
        );
    }

    if let Some(info) = entry.child("INFO") {
        t.tags.genre = non_empty(info, "GENRE");
        t.tags.label = non_empty(info, "LABEL");
        t.tags.comment = non_empty(info, "COMMENT");
        t.tags.remixer = non_empty(info, "REMIXER");
        if let Some(v) = info.attr("RELEASE_DATE").filter(|v| !v.is_empty()) {
            match parse_year(v) {
                Some(y) => t.tags.year = Some(y),
                None => bad_info.push("RELEASE_DATE"),
            }
        }
        if let Some(v) = info.attr("RANKING").filter(|v| !v.is_empty()) {
            match v.trim().parse::<u32>() {
                Ok(r) => t.rating = stars_from_ranking(r),
                Err(_) => bad_info.push("RANKING"),
            }
        }
        if let Some(v) = info.attr("PLAYCOUNT").filter(|v| !v.is_empty()) {
            match v.trim().parse::<u32>() {
                Ok(n) => t.play_count = Some(n),
                Err(_) => bad_info.push("PLAYCOUNT"),
            }
        }
        if let Some(v) = info.attr("IMPORT_DATE").filter(|v| !v.is_empty()) {
            match parse_date(v) {
                Some(d) => t.date_added = Some(d),
                None => bad_info.push("IMPORT_DATE"),
            }
        }
        if let Some(v) = info.attr("LAST_PLAYED").filter(|v| !v.is_empty()) {
            match parse_date(v) {
                Some(d) => t.last_played = Some(d),
                None => bad_info.push("LAST_PLAYED"),
            }
        }
        if let Some(v) = info.attr("COLOR").filter(|v| !v.is_empty()) {
            match v.trim().parse::<usize>() {
                Ok(c @ 1..=7) => {
                    t.color = Some(TrackColor {
                        rgb: TRACK_COLORS[c - 1],
                        name: Some(TRACK_COLOR_NAMES[c - 1].to_string()),
                    });
                }
                _ => bad_info.push("COLOR"),
            }
        }
        if let Some(v) = info.attr("BITRATE").filter(|v| !v.is_empty()) {
            match v.trim().parse::<u32>() {
                Ok(bps) => t.file.bitrate = Some((bps + 500) / 1000),
                Err(_) => bad_info.push("BITRATE"),
            }
        }
        if let Some(v) = info.attr("FILESIZE").filter(|v| !v.is_empty()) {
            match v.trim().parse::<u64>() {
                Ok(kb) => t.file.size = Some(kb.saturating_mul(1024)),
                Err(_) => bad_info.push("FILESIZE"),
            }
        }
        let secs = num::<f64>(info, "PLAYTIME_FLOAT")
            .filter(|s| s.is_finite() && *s > 0.0)
            .or_else(|| num::<f64>(info, "PLAYTIME").filter(|s| s.is_finite() && *s > 0.0));
        t.file.duration_ms = secs.map(|s| Ms(s * 1000.0));
        attrs.insert("INFO".into(), unmapped(info, INFO_ATTRS, &bad_info).into());
        if t.key.is_none() {
            t.key = info.attr("KEY").and_then(|k| Key::parse(k).ok());
        }
    }
    t.file.codec = Some(Codec::from_extension(
        t.location
            .path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or(""),
    ));

    let mut bpm = None;
    if let Some(tempo) = entry.child("TEMPO") {
        match tempo.attr("BPM").map(|v| v.trim().parse::<f64>()) {
            Some(Ok(b)) if b.is_finite() && b > 0.0 => bpm = Some(b),
            Some(_) => bad_tempo.push("BPM"),
            None => {}
        }
        attrs.insert(
            "TEMPO".into(),
            unmapped(tempo, TEMPO_ATTRS, &bad_tempo).into(),
        );
    }
    t.bpm = bpm;

    if let Some(mk) = entry.child("MUSICAL_KEY") {
        if let Some(k) = num::<u8>(mk, "VALUE").and_then(Key::from_traktor_index) {
            t.key = Some(k);
        } else {
            elements.push(Value::String(xml::write_element(mk)));
        }
    }

    // Cues and grid.
    let mut markers: Vec<f64> = Vec::new();
    let mut grid_elements: Vec<Value> = Vec::new();
    for c in entry.elements().filter(|c| c.name == "CUE_V2") {
        match classify_cue(c, timing) {
            CueClass::Grid(p) => {
                markers.push(p);
                grid_elements.push(Value::String(xml::write_element(c)));
            }
            CueClass::Cue(cue) => t.cues.push(cue),
            CueClass::Unknown => elements.push(Value::String(xml::write_element(c))),
        }
    }
    match bpm {
        Some(b) if !markers.is_empty() => {
            markers.sort_by(f64::total_cmp);
            markers.dedup_by(|a, b| (*a - *b).abs() < 0.001);
            t.grid = Some(BeatGrid {
                markers: markers
                    .into_iter()
                    .map(|p| GridMarker::new(Ms(p), b, 1))
                    .collect(),
            });
        }
        _ => elements.extend(grid_elements),
    }

    // Everything else is kept verbatim.
    for c in entry.elements() {
        if !MAPPED_CHILDREN.contains(&c.name.as_str()) && c.name != "CUE_V2" {
            elements.push(Value::String(xml::write_element(c)));
        }
    }
    t.extras
        .insert("traktor.attrs".into(), Value::Object(attrs));
    if !elements.is_empty() {
        t.extras
            .insert("traktor.elements".into(), Value::Array(elements));
    }
    Ok(t)
}

/// One parsed playlist tree plus the keys it could not resolve.
struct PlaylistCtx<'a> {
    by_key: &'a HashMap<String, TrackId>,
    by_path: &'a HashMap<String, TrackId>,
    warnings: &'a mut Vec<String>,
}

impl PlaylistCtx<'_> {
    fn resolve(&self, key: &str) -> Option<TrackId> {
        if let Some(id) = self.by_key.get(key) {
            return Some(*id);
        }
        let cp = truelib_paths::traktor::decode_primary_key(key, MAC_SYSTEM_VOLUME).ok()?;
        self.by_path.get(&cp.match_key()).copied()
    }
}

fn parse_node(node: &Element, cx: &mut PlaylistCtx<'_>) -> Option<Node> {
    let name = node.attr("NAME").unwrap_or("").to_string();
    match node.attr("TYPE").unwrap_or("") {
        "FOLDER" => {
            let children = node
                .child("SUBNODES")
                .map(|s| {
                    s.elements()
                        .filter(|e| e.name == "NODE")
                        .filter_map(|e| parse_node(e, cx))
                        .collect()
                })
                .unwrap_or_default();
            Some(Node::folder(name, children))
        }
        "PLAYLIST" => {
            let pl = node.child("PLAYLIST")?;
            let mut entries = Vec::new();
            for e in pl.elements().filter(|e| e.name == "ENTRY") {
                let Some(pk) = e.child("PRIMARYKEY") else {
                    continue;
                };
                let key = pk.attr("KEY").unwrap_or("");
                if pk.attr("TYPE").is_some_and(|t| t != "TRACK") {
                    continue;
                }
                match cx.resolve(key) {
                    Some(id) => entries.push(id),
                    None => cx.warnings.push(format!(
                        "playlist {name:?}: entry {key:?} is not in the collection"
                    )),
                }
            }
            let mut n = Node::playlist(name, entries);
            if let Some(uuid) = pl.attr("UUID") {
                n.source_ids_mut().insert(ID, uuid.to_string());
            }
            let extra: Vec<Value> = pl
                .attrs
                .iter()
                .filter(|(k, _)| k != "ENTRIES" && k != "UUID")
                .map(|(k, v)| json!([k, v]))
                .collect();
            if !extra.is_empty() {
                n.extras_mut()
                    .insert("traktor.attrs".into(), Value::Array(extra));
            }
            Some(n)
        }
        "SMARTLIST" => {
            let sl = node.child("SMARTLIST")?;
            let mut n = Node::smart(
                name,
                SmartRules {
                    canonical: None,
                    native: Some((ID, xml::write_element(sl))),
                },
                Vec::new(),
            );
            if let Some(uuid) = sl.attr("UUID") {
                n.source_ids_mut().insert(ID, uuid.to_string());
            }
            Some(n)
        }
        other => {
            cx.warnings.push(format!(
                "playlist node {name:?} has unknown TYPE {other:?}; skipped"
            ));
            None
        }
    }
}

fn matches_filter(path: &[String], filters: &[String]) -> bool {
    let joined = path.join("/");
    filters
        .iter()
        .any(|f| *f == joined || path.last().is_some_and(|l| l == f))
}

fn filter_nodes(nodes: Vec<Node>, path: &mut Vec<String>, filters: &[String]) -> Vec<Node> {
    let mut out = Vec::new();
    for n in nodes {
        path.push(n.name().to_string());
        let hit = matches_filter(path, filters);
        match n {
            Node::Folder {
                name,
                children,
                source_ids,
                extras,
            } => {
                let children = if hit {
                    children
                } else {
                    filter_nodes(children, path, filters)
                };
                if hit || !children.is_empty() {
                    out.push(Node::Folder {
                        name,
                        children,
                        source_ids,
                        extras,
                    });
                }
            }
            other => {
                if hit {
                    out.push(other);
                }
            }
        }
        path.pop();
    }
    out
}

fn remap_nodes(nodes: &mut [Node], map: &[Option<TrackId>]) {
    for n in nodes {
        match n {
            Node::Folder { children, .. } => remap_nodes(children, map),
            Node::Playlist { entries, .. } => *entries = remap(entries, map),
            Node::Smart { materialized, .. } => *materialized = remap(materialized, map),
        }
    }
}

fn remap(ids: &[TrackId], map: &[Option<TrackId>]) -> Vec<TrackId> {
    ids.iter()
        .filter_map(|id| map.get(id.index()).copied().flatten())
        .collect()
}

fn collect_ids(nodes: &[Node], used: &mut Vec<bool>) {
    for n in nodes {
        match n {
            Node::Folder { children, .. } => collect_ids(children, used),
            other => {
                for id in other.track_ids() {
                    if let Some(u) = used.get_mut(id.index()) {
                        *u = true;
                    }
                }
            }
        }
    }
}

/// Parses NML text.
pub(crate) fn read_nml(
    text: &str,
    path: &Path,
    opts: &ReadOptions,
) -> Result<Library, TruelibError> {
    let doc = xml::parse(text).map_err(|msg| TruelibError::Parse {
        format: ID,
        file: Some(path.to_path_buf()),
        line: None,
        msg,
    })?;
    let root = &doc.root;
    if root.name != "NML" {
        return Err(TruelibError::Parse {
            format: ID,
            file: Some(path.to_path_buf()),
            line: None,
            msg: format!("root element is <{}>, expected <NML>", root.name),
        });
    }
    let mut ctx = ReadCtx::new();
    if doc.truncated {
        ctx.warnings
            .push("the file is truncated; entries after the cut are lost".into());
    }
    let mut lib = Library {
        source: SourceInfo {
            format: Some(ID),
            app_version: root.attr("VERSION").map(str::to_string),
            path: Some(path.to_path_buf()),
            read_at: Some(chrono::Utc::now()),
        },
        ..Library::default()
    };
    if let Some(v) = root.attr("VERSION") {
        if !SUPPORTED_VERSIONS.contains(&v) {
            ctx.warnings.push(format!(
                "NML VERSION {v} is not known (19 and 20 are); read best-effort, writing is refused"
            ));
        }
    }

    // Collection.
    let mut by_key: HashMap<String, TrackId> = HashMap::new();
    let mut by_path: HashMap<String, TrackId> = HashMap::new();
    if let Some(col) = root.child("COLLECTION") {
        for (i, e) in col.elements().filter(|e| e.name == "ENTRY").enumerate() {
            match parse_entry(e, &mut ctx) {
                Ok(t) => {
                    let key = t.location.original.clone();
                    let mkey = truelib_paths::CanonicalPath::from_path(&t.location.path)
                        .map(|c| c.match_key())
                        .unwrap_or_else(|_| key.clone());
                    let id = lib.add_track(t);
                    by_key.entry(key).or_insert(id);
                    by_path.entry(mkey).or_insert(id);
                }
                Err(msg) => ctx
                    .warnings
                    .push(format!("entry {}: skipped: {msg}", i + 1)),
            }
        }
    }

    // Playlists.
    if let Some(pls) = root.child("PLAYLISTS") {
        let mut cx = PlaylistCtx {
            by_key: &by_key,
            by_path: &by_path,
            warnings: &mut ctx.warnings,
        };
        for n in pls.elements().filter(|e| e.name == "NODE") {
            let parsed = parse_node(n, &mut cx);
            match parsed {
                Some(Node::Folder { name, children, .. }) if name == "$ROOT" => {
                    lib.playlists.extend(children);
                }
                Some(other) => lib.playlists.push(other),
                None => {}
            }
        }
    }

    // Everything outside the collection and the playlists is kept for a lossless re-write.
    lib.extras.insert(
        "traktor.nml_attrs".into(),
        Value::Array(root.attrs.iter().map(|(k, v)| json!([k, v])).collect()),
    );
    let top: Vec<Value> = root
        .elements()
        .filter(|e| e.name != "COLLECTION" && e.name != "PLAYLISTS")
        .map(|e| Value::String(xml::write_element(e)))
        .collect();
    if !top.is_empty() {
        lib.extras
            .insert("traktor.elements".into(), Value::Array(top));
    }

    // Read options.
    if !opts.playlists_filter.is_empty() {
        let nodes = std::mem::take(&mut lib.playlists);
        lib.playlists = filter_nodes(nodes, &mut Vec::new(), &opts.playlists_filter);
    }
    if !opts.include_unreferenced_tracks {
        let mut used = vec![false; lib.tracks.len()];
        collect_ids(&lib.playlists, &mut used);
        let mut map: Vec<Option<TrackId>> = Vec::with_capacity(used.len());
        let mut kept = Vec::new();
        for (t, u) in std::mem::take(&mut lib.tracks).into_iter().zip(&used) {
            if *u {
                // The library cannot hold more than u32::MAX tracks (TrackId is u32).
                let id = TrackId(u32::try_from(kept.len()).unwrap_or(u32::MAX));
                map.push(Some(id));
                kept.push(Track { id, ..t });
            } else {
                map.push(None);
            }
        }
        lib.tracks = kept;
        remap_nodes(&mut lib.playlists, &map);
    }

    if !ctx.warnings.is_empty() {
        lib.extras.insert(
            "traktor.read_warnings".into(),
            Value::Array(ctx.warnings.into_iter().map(Value::String).collect()),
        );
    }
    Ok(lib)
}
