//! iTunes / Music "Library.xml" (`itunes-xml`): read, create and upsert.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use truelib_core::model::{Codec, DateTimeUtc, FormatId, Library, Ms, Node, Track, TrackId};
use truelib_core::{
    Capabilities, Format, Location, LossKind, ReadOptions, TruelibError, WriteMode, WriteOptions,
    WriteReport,
};
use truelib_paths::{itunes, CanonicalPath};

use crate::common::{absolute, finish_library, parse_err, Builder};
use crate::plist::{self, from_json, get, set, to_json, Value};

const ID: FormatId = FormatId::ITUNES_XML;
const PREFIX: &str = "itunes-xml.";
/// Default file name inside a directory.
const DEFAULT_FILE: &str = "iTunes Music Library.xml";
const NAMES: &[&str] = &[
    "iTunes Music Library.xml",
    "iTunes Library.xml",
    "Library.xml",
    "Music Library.xml",
];

/// Capabilities of the iTunes / Music XML export: ratings, play counts, folders, BPM,
/// comments and grouping; no cues, grids, colours or smart playlists.
pub static CAPABILITIES: Capabilities = Capabilities {
    read: true,
    write: true,
    process_names: &["iTunes.exe", "iTunes", "Music"],
    rating: true,
    play_count: true,
    folders: true,
    write_modes: &[WriteMode::Create, WriteMode::Upsert],
    ..Capabilities::NONE
};

/// The `itunes-xml` format.
#[derive(Debug, Default, Clone, Copy)]
pub struct ItunesXml;

impl ItunesXml {
    fn target(loc: &Location) -> PathBuf {
        let p = absolute(&loc.path);
        if p.is_dir() || !matches!(loc.kind, truelib_core::LocationKind::File) {
            for n in NAMES {
                if p.join(n).is_file() {
                    return p.join(n);
                }
            }
            return p.join(DEFAULT_FILE);
        }
        p
    }
}

impl Format for ItunesXml {
    fn id(&self) -> FormatId {
        ID
    }

    fn display_name(&self) -> &'static str {
        "iTunes / Music library XML"
    }

    fn capabilities(&self) -> &Capabilities {
        &CAPABILITIES
    }

    fn detect(&self) -> Vec<Location> {
        let mut out = Vec::new();
        let home = ["USERPROFILE", "HOME"]
            .iter()
            .find_map(std::env::var_os)
            .map(PathBuf::from);
        if let Some(home) = home {
            for dir in [
                home.join("Music").join("iTunes"),
                home.join("Music").join("Music"),
            ] {
                for n in NAMES {
                    let f = dir.join(n);
                    if f.is_file() {
                        out.push(Location::file(f).with_label("iTunes / Music library XML"));
                    }
                }
            }
        }
        out
    }

    fn read(&self, loc: &Location, opts: &ReadOptions) -> Result<Library, TruelibError> {
        let path = Self::target(loc);
        if !path.is_file() {
            return Err(TruelibError::NotFound(format!(
                "iTunes library XML {}",
                loc.path.display()
            )));
        }
        let bytes = std::fs::read(&path)?;
        let root = plist::parse(&bytes).map_err(|m| parse_err(&ID, &path, m))?;
        let Value::Dict(root) = root else {
            return Err(parse_err(&ID, &path, "the top-level value is not a dict"));
        };
        let mut b = Builder::new(ID, &path);
        for (k, v) in &root {
            if k != "Tracks" && k != "Playlists" {
                b.lib.extras.insert(format!("{PREFIX}{k}"), to_json(v));
            }
        }
        b.lib.source.app_version = get(&root, "Application Version")
            .and_then(Value::as_str)
            .map(str::to_string);
        let mut id_map: HashMap<i64, TrackId> = HashMap::new();
        if let Some(Value::Dict(tracks)) = get(&root, "Tracks") {
            for (key, v) in tracks {
                let Some(d) = v.as_dict() else { continue };
                let tid = get(d, "Track ID")
                    .and_then(Value::as_int)
                    .or_else(|| key.parse().ok());
                match track_from_dict(d) {
                    Ok((track, cp)) => {
                        let id = b.add_full(track, &cp);
                        if let Some(tid) = tid {
                            id_map.insert(tid, id);
                        }
                    }
                    Err(why) => b.warnings.push(format!("track {key}: skipped, {why}")),
                }
            }
        }
        if let Some(Value::Array(pls)) = get(&root, "Playlists") {
            b.lib.playlists = read_playlists(pls, &id_map, &mut b.warnings);
        }
        let warnings = std::mem::take(&mut b.warnings);
        let mut lib = b.lib;
        if !warnings.is_empty() {
            lib.extras.insert(
                format!("{ID}.read_warnings"),
                serde_json::Value::from(warnings),
            );
        }
        Ok(finish_library(lib, opts))
    }

    fn files_touched(&self, _lib: &Library, loc: &Location) -> Vec<PathBuf> {
        let t = Self::target(loc);
        if t.exists() {
            vec![t]
        } else {
            Vec::new()
        }
    }

    fn write(
        &self,
        lib: &Library,
        loc: &Location,
        opts: &WriteOptions,
    ) -> Result<WriteReport, TruelibError> {
        if opts.mode == WriteMode::Replace {
            return Err(TruelibError::Other(
                "itunes-xml: write mode replace is not supported (use create or upsert)".into(),
            ));
        }
        let path = Self::target(loc);
        let mut report = WriteReport::default();
        let existing = if opts.mode == WriteMode::Upsert && path.is_file() {
            let bytes = std::fs::read(&path)?;
            let root = plist::parse(&bytes).map_err(|m| parse_err(&ID, &path, m))?;
            let Value::Dict(root) = root else {
                return Err(parse_err(&ID, &path, "the top-level value is not a dict"));
            };
            match get(&root, "Major Version").and_then(Value::as_int) {
                Some(1) => {}
                Some(v) => {
                    return Err(TruelibError::UnsupportedVersion {
                        format: ID,
                        found: v.to_string(),
                        supported: "Major Version 1".into(),
                    })
                }
                None => {
                    return Err(parse_err(
                        &ID,
                        &path,
                        "no Major Version: not an iTunes library",
                    ))
                }
            }
            Some(root)
        } else {
            None
        };
        let creating = existing.is_none();
        let mut root = existing.unwrap_or_else(|| skeleton(lib));
        merge(&mut root, lib, creating, &mut report);
        let xml = plist::to_xml(&Value::Dict(root));
        if !opts.dry_run {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            truelib_core::io::atomic_write(&path, xml.as_bytes())?;
            report.files_written.push(path);
        }
        Ok(report)
    }
}

// ----------------------------------------------------------------------------- reading

fn nz(d: &[(String, Value)], key: &str) -> Option<String> {
    get(d, key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn num(d: &[(String, Value)], key: &str) -> Option<i64> {
    get(d, key).and_then(Value::as_int)
}

fn date(d: &[(String, Value)], key: &str) -> Option<DateTimeUtc> {
    match get(d, key) {
        Some(Value::Date(s)) => DateTime::parse_from_rfc3339(s)
            .ok()
            .map(|d| d.with_timezone(&Utc)),
        _ => None,
    }
}

/// Keys of a track dict that map to model fields (everything else goes to extras).
const TRACK_MAPPED: &[&str] = &[
    "Name",
    "Artist",
    "Album Artist",
    "Album",
    "Genre",
    "Composer",
    "Grouping",
    "Comments",
    "Year",
    "Track Number",
    "Disc Number",
    "BPM",
    "Rating",
    "Play Count",
    "Play Date UTC",
    "Date Added",
    "Date Modified",
    "Total Time",
    "Size",
    "Bit Rate",
    "Sample Rate",
    "Location",
    "Persistent ID",
];

fn u32_of(n: Option<i64>) -> Option<u32> {
    n.and_then(|n| u32::try_from(n).ok())
}

fn track_from_dict(d: &[(String, Value)]) -> Result<(Track, CanonicalPath), String> {
    let loc = nz(d, "Location").ok_or("no Location (not a local file)")?;
    let cp = itunes::decode(&loc).map_err(|e| format!("{loc:?}: {e}"))?;
    let mut t = Track::default();
    t.location.path = cp.to_disk_path();
    t.location.original = loc;
    let tags = &mut t.tags;
    tags.title = nz(d, "Name");
    tags.artist = nz(d, "Artist");
    tags.album_artist = nz(d, "Album Artist");
    tags.album = nz(d, "Album");
    tags.genre = nz(d, "Genre");
    tags.composer = nz(d, "Composer");
    tags.grouping = nz(d, "Grouping");
    tags.comment = nz(d, "Comments");
    tags.year = num(d, "Year")
        .and_then(|y| i32::try_from(y).ok())
        .filter(|y| *y > 0);
    tags.track_no = u32_of(num(d, "Track Number")).filter(|n| *n > 0);
    tags.disc_no = u32_of(num(d, "Disc Number")).filter(|n| *n > 0);
    t.bpm = match get(d, "BPM") {
        Some(Value::Integer(i)) if *i > 0 => Some(*i as f64),
        Some(Value::Real(r)) if *r > 0.0 => Some(*r),
        _ => None,
    };
    t.rating =
        num(d, "Rating").map(|r| u8::try_from(((r.clamp(0, 100) + 10) / 20).min(5)).unwrap_or(0));
    t.play_count = u32_of(num(d, "Play Count"));
    t.date_added = date(d, "Date Added");
    t.last_played = date(d, "Play Date UTC");
    t.file.mtime = date(d, "Date Modified");
    t.file.duration_ms = num(d, "Total Time")
        .filter(|n| *n > 0)
        .map(|n| Ms(n as f64));
    t.file.size = num(d, "Size").and_then(|n| u64::try_from(n).ok());
    t.file.bitrate = u32_of(num(d, "Bit Rate")).filter(|n| *n > 0);
    t.file.sample_rate = u32_of(num(d, "Sample Rate")).filter(|n| *n > 0);
    if let Some(ext) = cp.extension() {
        t.file.codec = Some(Codec::from_extension(ext));
    }
    if let Some(pid) = nz(d, "Persistent ID") {
        t.source_ids.insert(ID, pid);
    }
    for (k, v) in d {
        if !TRACK_MAPPED.contains(&k.as_str()) {
            t.extras.insert(format!("{PREFIX}{k}"), to_json(v));
        }
    }
    Ok((t, cp))
}

/// Playlist dict keys that map to model fields.
const PLAYLIST_MAPPED: &[&str] = &[
    "Name",
    "Playlist Persistent ID",
    "Parent Persistent ID",
    "Folder",
    "Playlist Items",
    "Smart Info",
    "Smart Criteria",
];

struct RawPlaylist {
    node: Node,
    pid: Option<String>,
    parent: Option<String>,
    folder: bool,
}

fn read_playlists(
    pls: &[Value],
    id_map: &HashMap<i64, TrackId>,
    warnings: &mut Vec<String>,
) -> Vec<Node> {
    let mut raws: Vec<RawPlaylist> = Vec::new();
    for v in pls {
        let Some(d) = v.as_dict() else { continue };
        if get(d, "Master").and_then(Value::as_bool) == Some(true)
            || get(d, "Distinguished Kind").is_some()
        {
            continue;
        }
        let name = nz(d, "Name").unwrap_or_default();
        let pid = nz(d, "Playlist Persistent ID");
        let folder = get(d, "Folder").and_then(Value::as_bool) == Some(true);
        let mut entries = Vec::new();
        if !folder {
            for item in get(d, "Playlist Items")
                .and_then(Value::as_array)
                .unwrap_or_default()
            {
                let tid = item
                    .as_dict()
                    .and_then(|i| get(i, "Track ID"))
                    .and_then(Value::as_int);
                match tid.and_then(|t| id_map.get(&t)) {
                    Some(id) => entries.push(*id),
                    None => warnings.push(format!(
                        "playlist {name:?}: entry {tid:?} refers to a missing or non-file track"
                    )),
                }
            }
        }
        let mut node = if folder {
            Node::folder(name, Vec::new())
        } else if let (Some(Value::Data(info)), Some(Value::Data(crit))) =
            (get(d, "Smart Info"), get(d, "Smart Criteria"))
        {
            let rules = truelib_core::model::SmartRules {
                canonical: None,
                native: Some((ID, format!("{info}|{crit}"))),
            };
            Node::smart(name, rules, entries)
        } else {
            Node::playlist(name, entries)
        };
        if let Some(pid) = &pid {
            node.source_ids_mut().insert(ID, pid.clone());
        }
        for (k, v) in d {
            if !PLAYLIST_MAPPED.contains(&k.as_str()) {
                node.extras_mut().insert(format!("{PREFIX}{k}"), to_json(v));
            }
        }
        raws.push(RawPlaylist {
            node,
            pid,
            parent: nz(d, "Parent Persistent ID"),
            folder,
        });
    }
    let by_pid: HashMap<String, usize> = raws
        .iter()
        .enumerate()
        .filter(|(_, r)| r.folder)
        .filter_map(|(i, r)| r.pid.clone().map(|p| (p, i)))
        .collect();
    // children[i] = indices of raws whose parent is folder i; roots = the rest.
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); raws.len()];
    let mut roots = Vec::new();
    for (i, r) in raws.iter().enumerate() {
        match r.parent.as_ref().and_then(|p| by_pid.get(p)) {
            Some(&p) if p != i => children[p].push(i),
            _ => roots.push(i),
        }
    }
    let mut slots: Vec<Option<RawPlaylist>> = raws.into_iter().map(Some).collect();
    fn build(i: usize, slots: &mut [Option<RawPlaylist>], children: &[Vec<usize>]) -> Option<Node> {
        let mut node = slots.get_mut(i)?.take()?.node;
        if let Node::Folder { children: kids, .. } = &mut node {
            for &c in &children[i] {
                if let Some(k) = build(c, slots, children) {
                    kids.push(k);
                }
            }
        }
        Some(node)
    }
    let mut out: Vec<Node> = roots
        .into_iter()
        .filter_map(|i| build(i, &mut slots, &children))
        .collect();
    // Parent cycles: anything not reached is kept at the top level.
    for i in 0..slots.len() {
        if slots[i].is_some() {
            warnings.push("playlist folders form a cycle; flattened to the top level".into());
            if let Some(n) = build(i, &mut slots, &children) {
                out.push(n);
            }
        }
    }
    out
}

// ----------------------------------------------------------------------------- writing

fn hash16(s: &str) -> String {
    let digest = Sha256::digest(s.as_bytes());
    digest
        .as_slice()
        .iter()
        .take(8)
        .map(|b| format!("{b:02X}"))
        .collect()
}

fn is_pid(s: &str) -> bool {
    s.len() == 16 && s.chars().all(|c| c.is_ascii_hexdigit())
}

fn date_value(d: DateTimeUtc) -> Value {
    Value::Date(d.format("%Y-%m-%dT%H:%M:%SZ").to_string())
}

fn kind_of(t: &Track) -> &'static str {
    match &t.file.codec {
        Some(Codec::Mp3) => "MPEG audio file",
        Some(Codec::Aac) => "AAC audio file",
        Some(Codec::Alac) => "Apple Lossless audio file",
        Some(Codec::Flac) => "FLAC audio file",
        Some(Codec::Wav) => "WAV audio file",
        Some(Codec::Aiff) => "AIFF audio file",
        Some(Codec::Ogg) => "Ogg Vorbis audio file",
        Some(Codec::Opus) => "Opus audio file",
        _ => "Audio file",
    }
}

fn skeleton(lib: &Library) -> Vec<(String, Value)> {
    let mut paths: Vec<String> = lib
        .tracks
        .iter()
        .map(|t| t.location.path.to_string_lossy().into_owned())
        .collect();
    paths.sort();
    let lib_pid = match lib.extras.get(&format!("{PREFIX}Library Persistent ID")) {
        Some(serde_json::Value::String(s)) if is_pid(s) => s.clone(),
        _ => hash16(&format!("truelib-library:{}", paths.join("\n"))),
    };
    let app_version = lib
        .extras
        .get(&format!("{PREFIX}Application Version"))
        .and_then(|v| v.as_str())
        .unwrap_or("12.13.2.3")
        .to_string();
    let date = lib.source.read_at.unwrap_or(DateTime::<Utc>::UNIX_EPOCH);
    vec![
        ("Major Version".into(), Value::Integer(1)),
        ("Minor Version".into(), Value::Integer(1)),
        ("Application Version".into(), Value::String(app_version)),
        ("Date".into(), date_value(date)),
        ("Features".into(), Value::Integer(5)),
        ("Show Content Ratings".into(), Value::Bool(true)),
        ("Library Persistent ID".into(), Value::String(lib_pid)),
        ("Tracks".into(), Value::Dict(Vec::new())),
        ("Playlists".into(), Value::Array(Vec::new())),
    ]
}

/// `file://localhost/<common folder>/` of all tracks.
fn music_folder(lib: &Library) -> Option<String> {
    let mut cur: Option<CanonicalPath> = None;
    for t in &lib.tracks {
        let Ok(p) = CanonicalPath::from_path(&t.location.path) else {
            continue;
        };
        let Some(parent) = p.parent() else { continue };
        cur = match cur {
            None => Some(parent),
            Some(mut c) => {
                while !parent.starts_with(&c) {
                    c = c.parent()?;
                }
                Some(c)
            }
        };
    }
    cur.map(|c| format!("{}/", itunes::encode(&c)))
}

/// The dict entries a model track writes. `new` adds the entries only a new dict needs.
fn track_fields(t: &Track, new: bool) -> Vec<(&'static str, Value)> {
    let mut v: Vec<(&'static str, Value)> = Vec::new();
    fn s(v: &mut Vec<(&'static str, Value)>, k: &'static str, x: &Option<String>) {
        if let Some(x) = x.as_ref().filter(|x| !x.is_empty()) {
            v.push((k, Value::String(x.clone())));
        }
    }
    s(&mut v, "Name", &t.tags.title);
    s(&mut v, "Artist", &t.tags.artist);
    s(&mut v, "Album Artist", &t.tags.album_artist);
    s(&mut v, "Composer", &t.tags.composer);
    s(&mut v, "Album", &t.tags.album);
    s(&mut v, "Grouping", &t.tags.grouping);
    s(&mut v, "Genre", &t.tags.genre);
    if new {
        v.push(("Kind", Value::String(kind_of(t).to_string())));
    }
    if let Some(n) = t.file.size {
        v.push(("Size", Value::Integer(i64::try_from(n).unwrap_or(i64::MAX))));
    }
    if let Some(d) = t.file.duration_ms.filter(|d| d.0.is_finite() && d.0 > 0.0) {
        v.push(("Total Time", Value::Integer(d.0.round() as i64)));
    }
    if let Some(n) = t.tags.disc_no {
        v.push(("Disc Number", Value::Integer(i64::from(n))));
    }
    if let Some(n) = t.tags.track_no {
        v.push(("Track Number", Value::Integer(i64::from(n))));
    }
    if let Some(y) = t.tags.year {
        v.push(("Year", Value::Integer(i64::from(y))));
    }
    if let Some(b) = t.bpm.filter(|b| b.is_finite() && *b > 0.0) {
        v.push(("BPM", Value::Integer(b.round() as i64)));
    }
    if let Some(d) = t.file.mtime {
        v.push(("Date Modified", date_value(d)));
    }
    if let Some(d) = t.date_added {
        v.push(("Date Added", date_value(d)));
    }
    if let Some(n) = t.file.bitrate {
        v.push(("Bit Rate", Value::Integer(i64::from(n))));
    }
    if let Some(n) = t.file.sample_rate {
        v.push(("Sample Rate", Value::Integer(i64::from(n))));
    }
    s(&mut v, "Comments", &t.tags.comment);
    if let Some(n) = t.play_count.filter(|n| *n > 0) {
        v.push(("Play Count", Value::Integer(i64::from(n))));
    }
    if let Some(d) = t.last_played {
        v.push(("Play Date UTC", date_value(d)));
    }
    if let Some(r) = t.rating.filter(|r| *r > 0) {
        v.push(("Rating", Value::Integer(i64::from(r.min(5)) * 20)));
    }
    v
}

fn merge(root: &mut Vec<(String, Value)>, lib: &Library, creating: bool, report: &mut WriteReport) {
    // ---- tracks
    let mut tracks: Vec<(String, Value)> = match root.iter().position(|(k, _)| k == "Tracks") {
        Some(i) => match std::mem::replace(&mut root[i].1, Value::Dict(Vec::new())) {
            Value::Dict(d) => d,
            _ => Vec::new(),
        },
        None => Vec::new(),
    };
    let mut by_loc: HashMap<String, usize> = HashMap::new();
    let mut used_ids: HashSet<i64> = HashSet::new();
    let mut used_pids: HashSet<String> = HashSet::new();
    let mut max_id = 0;
    for (i, (k, v)) in tracks.iter().enumerate() {
        let Some(d) = v.as_dict() else { continue };
        let id = get(d, "Track ID")
            .and_then(Value::as_int)
            .or_else(|| k.parse().ok());
        if let Some(id) = id {
            used_ids.insert(id);
            max_id = max_id.max(id);
        }
        if let Some(p) = nz(d, "Persistent ID") {
            used_pids.insert(p);
        }
        if let Some(cp) = nz(d, "Location").and_then(|l| itunes::decode(&l).ok()) {
            by_loc.entry(cp.match_key()).or_insert(i);
        }
    }
    let mut tid_of: Vec<Option<i64>> = vec![None; lib.tracks.len()];
    let mut new_ids: Vec<i64> = Vec::new();
    let mut rounded = 0usize;
    for t in &lib.tracks {
        let cp = match CanonicalPath::from_path(&t.location.path) {
            Ok(cp) => cp,
            Err(e) => {
                report.push_loss(
                    Some(t.id),
                    None,
                    LossKind::TrackSkipped("path is not absolute".into()),
                    format!("{}: {e}", t.location.path.display()),
                );
                continue;
            }
        };
        if t.bpm.is_some_and(|b| (b - b.round()).abs() > 0.0005) {
            rounded += 1;
        }
        let key = cp.match_key();
        let fields = track_fields(t, false);
        if let Some(&idx) = by_loc.get(&key) {
            if let Value::Dict(d) = &mut tracks[idx].1 {
                for (k, v) in fields {
                    set(d, k, v);
                }
                tid_of[t.id.index()] = get(d, "Track ID")
                    .and_then(Value::as_int)
                    .or_else(|| tracks[idx].0.parse().ok());
                continue;
            }
        }
        let wanted = t
            .extras
            .get(&format!("{PREFIX}Track ID"))
            .and_then(|v| v.as_i64())
            .filter(|i| *i > 0 && !used_ids.contains(i));
        let id = wanted.unwrap_or(max_id + 1);
        max_id = max_id.max(id);
        used_ids.insert(id);
        let mut pid = t
            .source_ids
            .get(&ID)
            .filter(|p| is_pid(p) && !used_pids.contains(*p))
            .cloned()
            .unwrap_or_else(|| hash16(&cp.match_key()));
        let mut n = 1;
        while !used_pids.insert(pid.clone()) {
            pid = hash16(&format!("{}#{n}", cp.match_key()));
            n += 1;
        }
        let mut d: Vec<(String, Value)> = vec![("Track ID".into(), Value::Integer(id))];
        let mut by_key: HashMap<&str, Value> = HashMap::new();
        for (k, v) in track_fields(t, true) {
            by_key.insert(k, v);
        }
        for k in TRACK_ORDER {
            if let Some(v) = by_key.remove(k) {
                d.push(((*k).into(), v));
            }
        }
        d.push(("Persistent ID".into(), Value::String(pid)));
        d.push(("Track Type".into(), Value::String("File".into())));
        d.push(("Location".into(), Value::String(itunes::encode(&cp))));
        for extra in [("File Folder Count", -1), ("Library Folder Count", -1)] {
            d.push((extra.0.into(), Value::Integer(extra.1)));
        }
        for (k, v) in &t.extras {
            if let Some(name) = k.strip_prefix(PREFIX) {
                if name != "Track ID"
                    && !TRACK_MAPPED.contains(&name)
                    && !matches!(name, "Kind" | "Track Type")
                    && get(&d, name).is_none()
                {
                    d.push((name.to_string(), from_json(v)));
                }
            }
        }
        by_loc.insert(key, tracks.len());
        tracks.push((id.to_string(), Value::Dict(d)));
        tid_of[t.id.index()] = Some(id);
        new_ids.push(id);
    }
    if rounded > 0 {
        report.push_loss(
            None,
            None,
            LossKind::FieldUnsupported("bpm decimals".into()),
            format!("{rounded} track(s) have a fractional BPM; iTunes stores whole numbers"),
        );
    }
    report.tracks_written = tid_of.iter().flatten().count();

    // ---- playlists
    let mut pls: Vec<Value> = match root.iter().position(|(k, _)| k == "Playlists") {
        Some(i) => match std::mem::replace(&mut root[i].1, Value::Array(Vec::new())) {
            Value::Array(a) => a,
            _ => Vec::new(),
        },
        None => Vec::new(),
    };
    let mut max_pl = 0;
    let mut index: HashMap<(Option<String>, String, bool), Vec<usize>> = HashMap::new();
    let mut master: Option<usize> = None;
    for (i, v) in pls.iter().enumerate() {
        let Some(d) = v.as_dict() else { continue };
        max_pl = max_pl.max(num(d, "Playlist ID").unwrap_or(0));
        if let Some(p) = nz(d, "Playlist Persistent ID") {
            used_pids.insert(p);
        }
        if get(d, "Master").and_then(Value::as_bool) == Some(true) {
            master = Some(i);
            continue;
        }
        let key = (
            nz(d, "Parent Persistent ID"),
            nz(d, "Name").unwrap_or_default(),
            get(d, "Folder").and_then(Value::as_bool) == Some(true),
        );
        index.entry(key).or_default().push(i);
    }
    if creating && master.is_none() {
        max_pl += 1;
        let pid = hash16("truelib-master");
        used_pids.insert(pid.clone());
        let items: Vec<Value> = tracks.iter().filter_map(|(_, v)| item_ref(v)).collect();
        pls.push(Value::Dict(vec![
            ("Name".into(), Value::String("Library".into())),
            ("Description".into(), Value::String(String::new())),
            ("Master".into(), Value::Bool(true)),
            ("Playlist ID".into(), Value::Integer(max_pl)),
            ("Playlist Persistent ID".into(), Value::String(pid)),
            ("Visible".into(), Value::Bool(false)),
            ("All Items".into(), Value::Bool(true)),
            ("Playlist Items".into(), Value::Array(items)),
        ]));
    } else if let Some(m) = master {
        // Existing master list: add the tracks created now.
        if let Value::Dict(d) = &mut pls[m] {
            let mut items = match get(d, "Playlist Items") {
                Some(Value::Array(a)) => a.clone(),
                _ => Vec::new(),
            };
            for id in &new_ids {
                items.push(Value::Dict(vec![("Track ID".into(), Value::Integer(*id))]));
            }
            if !new_ids.is_empty() {
                set(d, "Playlist Items", Value::Array(items));
            }
        }
    }
    let mut claimed: HashSet<usize> = HashSet::new();
    let mut ctx = PlCtx {
        tid_of: &tid_of,
        pls: &mut pls,
        index: &mut index,
        claimed: &mut claimed,
        max_pl: &mut max_pl,
        used_pids: &mut used_pids,
        report,
        written: 0,
    };
    ctx.walk(&lib.playlists, None, "");
    let written = ctx.written;
    report.playlists_written = written;

    // ---- put back
    set(root, "Tracks", Value::Dict(tracks));
    set(root, "Playlists", Value::Array(pls));
    if creating {
        if let Some(folder) = music_folder(lib) {
            set(root, "Music Folder", Value::String(folder));
        }
        for (k, v) in &lib.extras {
            if let Some(name) = k.strip_prefix(PREFIX) {
                if get(root, name).is_none() {
                    root.push((name.to_string(), from_json(v)));
                }
            }
        }
    }
}

const TRACK_ORDER: &[&str] = &[
    "Name",
    "Artist",
    "Album Artist",
    "Composer",
    "Album",
    "Grouping",
    "Genre",
    "Kind",
    "Size",
    "Total Time",
    "Disc Number",
    "Track Number",
    "Year",
    "BPM",
    "Date Modified",
    "Date Added",
    "Bit Rate",
    "Sample Rate",
    "Comments",
    "Play Count",
    "Play Date UTC",
    "Rating",
];

fn item_ref(track: &Value) -> Option<Value> {
    let id = get(track.as_dict()?, "Track ID")?.as_int()?;
    Some(Value::Dict(vec![("Track ID".into(), Value::Integer(id))]))
}

struct PlCtx<'a> {
    tid_of: &'a [Option<i64>],
    pls: &'a mut Vec<Value>,
    index: &'a mut HashMap<(Option<String>, String, bool), Vec<usize>>,
    claimed: &'a mut HashSet<usize>,
    max_pl: &'a mut i64,
    used_pids: &'a mut HashSet<String>,
    report: &'a mut WriteReport,
    written: usize,
}

impl PlCtx<'_> {
    fn walk(&mut self, nodes: &[Node], parent: Option<&str>, path: &str) {
        for (ordinal, n) in nodes.iter().enumerate() {
            let full = if path.is_empty() {
                n.name().to_string()
            } else {
                format!("{path}/{}", n.name())
            };
            let folder = n.is_folder();
            let key = (parent.map(str::to_string), n.name().to_string(), folder);
            let existing = self
                .index
                .get(&key)
                .and_then(|v| v.iter().copied().find(|i| !self.claimed.contains(i)));
            let items: Vec<Value> = n
                .track_ids()
                .iter()
                .filter_map(|id| self.tid_of.get(id.index()).copied().flatten())
                .map(|id| Value::Dict(vec![("Track ID".into(), Value::Integer(id))]))
                .collect();
            let smart_native = match n {
                Node::Smart { rules, .. } => match &rules.native {
                    Some((f, s)) if *f == ID => s
                        .split_once('|')
                        .map(|(a, b)| (a.to_string(), b.to_string())),
                    _ => None,
                },
                _ => None,
            };
            if matches!(n, Node::Smart { .. }) && smart_native.is_none() {
                self.report.push_loss(
                    None,
                    Some(full.clone()),
                    LossKind::SmartPlaylistMaterialized,
                    "smart playlist written as a plain list of its tracks",
                );
            }
            let idx = match existing {
                Some(i) => {
                    self.claimed.insert(i);
                    if let Value::Dict(d) = &mut self.pls[i] {
                        if !folder {
                            set(d, "Playlist Items", Value::Array(items));
                        }
                    }
                    i
                }
                None => {
                    *self.max_pl += 1;
                    let mut pid = n
                        .source_ids()
                        .get(&ID)
                        .filter(|p| is_pid(p) && !self.used_pids.contains(*p))
                        .cloned()
                        .unwrap_or_else(|| {
                            hash16(&format!("{}/{}#{ordinal}", parent.unwrap_or(""), n.name()))
                        });
                    let mut c = 1;
                    while !self.used_pids.insert(pid.clone()) {
                        pid = hash16(&format!(
                            "{}/{}#{ordinal}.{c}",
                            parent.unwrap_or(""),
                            n.name()
                        ));
                        c += 1;
                    }
                    let mut d: Vec<(String, Value)> = vec![
                        ("Name".into(), Value::String(n.name().to_string())),
                        ("Description".into(), Value::String(String::new())),
                        ("Playlist ID".into(), Value::Integer(*self.max_pl)),
                        ("Playlist Persistent ID".into(), Value::String(pid)),
                    ];
                    if let Some(p) = parent {
                        d.push(("Parent Persistent ID".into(), Value::String(p.to_string())));
                    }
                    if folder {
                        d.push(("Folder".into(), Value::Bool(true)));
                    }
                    if let Some((info, crit)) = &smart_native {
                        d.push(("Smart Info".into(), Value::Data(info.clone())));
                        d.push(("Smart Criteria".into(), Value::Data(crit.clone())));
                    }
                    for (k, v) in n.extras() {
                        if let Some(name) = k.strip_prefix(PREFIX) {
                            if !PLAYLIST_MAPPED.contains(&name)
                                && name != "Playlist ID"
                                && get(&d, name).is_none()
                            {
                                d.push((name.to_string(), from_json(v)));
                            }
                        }
                    }
                    if get(&d, "All Items").is_none() {
                        d.push(("All Items".into(), Value::Bool(true)));
                    }
                    if !folder {
                        d.push(("Playlist Items".into(), Value::Array(items)));
                    }
                    self.pls.push(Value::Dict(d));
                    let i = self.pls.len() - 1;
                    self.claimed.insert(i);
                    i
                }
            };
            if !folder {
                self.written += 1;
            }
            if let Node::Folder { children, .. } = n {
                let pid = match &self.pls[idx] {
                    Value::Dict(d) => nz(d, "Playlist Persistent ID"),
                    _ => None,
                };
                match pid {
                    Some(pid) => self.walk(children, Some(&pid), &full),
                    None => self.walk(children, None, &full),
                }
            }
        }
    }
}
