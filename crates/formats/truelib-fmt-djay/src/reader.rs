//! Experimental, read-only `MediaLibrary.db` reader (feature `djay-experimental`).
//!
//! Safety: the live database is never opened. `MediaLibrary.db` and its `-wal`/`-shm`
//! sidecars are copied into a temporary directory and the copy is opened, so a running
//! djay (WAL mode) is not disturbed and nothing is ever written back.
//!
//! What is read (see `docs/formats/djay.md` for evidence and confidence):
//! - `mediaItemTitleIDs`: title, artist, album, duration (seconds)
//! - `localMediaItemLocations` / `globalMediaItemLocations`: `sourceURIs`
//! - `mediaItemAnalyzedData`: `bpm`; `keySignatureIndex` kept raw in extras (mapping unknown)
//! - `mediaItemUserData`: `cuePoints`, `playCount`, `rating`, `colorIndex`,
//!   `beatGridEdits.firstDownbeatPosition` (constant grid with the analysed BPM)
//! - `mediaItemPlaylists`: names and membership, structure inferred heuristically
//!
//! Records that do not parse are skipped and listed in `library.extras["djay.read_warnings"]`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{json, Value as Json};
use truelib_core::model::{
    BeatGrid, Cue, CueKind, FormatId, Library, Ms, Node, SourceInfo, Tags, Track, TrackId,
    TrackLocation,
};
use truelib_core::{Location, LocationKind, ReadOptions, TimingFrame, TruelibError};
use truelib_timing::{to_canonical, AudioProbe, ProbeCache};

use crate::tsaf::{self, Object, Value};

pub use crate::DB_FILE;

/// Collections the reader looks at.
const COLLECTIONS: &[&str] = &[
    "mediaItemTitleIDs",
    "mediaItemAnalyzedData",
    "mediaItemUserData",
    "localMediaItemLocations",
    "globalMediaItemLocations",
    "mediaItemPlaylists",
    "mediaItems",
];

/// The root playlist key (`name = "Playlists"`).
const PLAYLIST_ROOT: &str = "mediaItemPlaylist-root";

/// Seconds between the Unix epoch and the CFAbsoluteTime epoch (2001-01-01 UTC).
const CF_EPOCH_OFFSET: f64 = 978_307_200.0;

/// Decodes a djay `file://` URI to a native path.
///
/// Besides the usual forms, djay on Windows writes `file:///D:%5CMusic%5Ca.mp3` (backslashes
/// percent-encoded); those are turned into `/` first so `truelib_paths` sees a drive path.
/// Returns `None` for other schemes (streaming URIs) and undecodable URLs.
pub fn file_uri_to_path(uri: &str) -> Option<PathBuf> {
    if !truelib_paths::file_url::is_file_url(uri) {
        return None;
    }
    let fixed;
    let uri = if uri.contains("%5C") || uri.contains("%5c") {
        fixed = uri.replace("%5C", "/").replace("%5c", "/");
        fixed.as_str()
    } else {
        uri
    };
    truelib_paths::file_url::decode(uri)
        .ok()
        .map(|p| p.to_disk_path())
}

/// Frame and probe used to convert one track's stored seconds to the canonical timeline.
struct Timing {
    frame: TimingFrame,
    probe: std::sync::Arc<AudioProbe>,
}

impl Timing {
    /// Missing or unreadable files keep positions as stored (Gapless) and are reported.
    fn resolve(
        cache: &ProbeCache,
        path: &Path,
        warnings: &mut Vec<String>,
        missing: &mut usize,
    ) -> Timing {
        if !path.is_file() {
            if !path.as_os_str().is_empty() {
                *missing += 1;
            }
            return Timing {
                frame: TimingFrame::Gapless,
                probe: std::sync::Arc::new(AudioProbe::from_extension(path)),
            };
        }
        let r = cache.resolve(&FormatId::DJAY, path);
        if let Some(w) = &r.warning {
            warnings.push(w.to_string());
        }
        Timing {
            frame: r.frame,
            probe: r.probe,
        }
    }

    fn ms(&self, secs: f64) -> Ms {
        to_canonical(secs * 1000.0, &self.frame, &self.probe)
    }
}

/// Resolves a location (the `.db` file, or a library directory) to the database file.
pub fn db_path(loc: &Location) -> PathBuf {
    match loc.kind {
        LocationKind::File => loc.path.clone(),
        _ => loc.path.join(DB_FILE),
    }
}

fn sqlite_err(e: rusqlite::Error) -> TruelibError {
    TruelibError::Sqlite(e.into())
}

/// Raw records: collection -> key -> decoded root object.
type Records = BTreeMap<String, BTreeMap<String, Object>>;

fn load_records(db: &Path, warnings: &mut Vec<String>) -> Result<Records, TruelibError> {
    if !db.is_file() {
        return Err(TruelibError::NotFound(format!(
            "djay library database {}",
            db.display()
        )));
    }
    let tmp = tempfile::tempdir()?;
    let copy = tmp.path().join(DB_FILE);
    std::fs::copy(db, &copy)?;
    for suffix in ["-wal", "-shm"] {
        let mut side = db.as_os_str().to_owned();
        side.push(suffix);
        let side = PathBuf::from(side);
        if side.is_file() {
            let mut dst = copy.as_os_str().to_owned();
            dst.push(suffix);
            std::fs::copy(&side, PathBuf::from(dst))?;
        }
    }
    let conn = rusqlite::Connection::open(&copy).map_err(sqlite_err)?;
    let mut stmt = conn
        .prepare("SELECT collection, key, data FROM database2 ORDER BY rowid")
        .map_err(sqlite_err)?;
    let rows = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<Vec<u8>>>(2)?,
            ))
        })
        .map_err(sqlite_err)?;
    let mut out = Records::new();
    for row in rows {
        let (collection, key, data) = row.map_err(sqlite_err)?;
        if !COLLECTIONS.contains(&collection.as_str()) {
            continue;
        }
        let Some(data) = data else { continue };
        if !tsaf::is_tsaf(&data) {
            warnings.push(format!(
                "{collection}/{key}: not a TSAF blob (keyed archive or unknown), skipped"
            ));
            continue;
        }
        match tsaf::parse(&data) {
            Ok(doc) => match doc.root {
                Value::Object(o) => {
                    out.entry(collection).or_default().insert(key, o);
                }
                _ => warnings.push(format!("{collection}/{key}: root is not an object")),
            },
            Err(e) => warnings.push(format!("{collection}/{key}: {e}")),
        }
    }
    Ok(out)
}

fn str_field(o: &Object, name: &str) -> Option<String> {
    o.get(name)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn num_field(o: &Object, name: &str) -> Option<f64> {
    o.get(name)
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
}

/// Every URI string of a `sourceURIs` value (array/set of URL or string items, or one item).
fn source_uris(o: &Object) -> Vec<String> {
    match o.get("sourceURIs") {
        Some(Value::Array { items, .. }) => items
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect(),
        Some(v) => v.as_str().map(|s| vec![s.to_owned()]).unwrap_or_default(),
        None => Vec::new(),
    }
}

/// djay `number`: 1..=8 = pads A..H. Anything else (0 is the track start point, which djay
/// itself drops from `cuePoints` on load) is not a cue: `None`.
fn cue_from(o: &Object, timing: &Timing) -> Option<Cue> {
    let time = num_field(o, "time")?;
    let number = o.get("number").and_then(Value::as_int)?;
    let slot = match number {
        1..=8 => Some(u8::try_from(number - 1).ok()?),
        _ => return None,
    };
    let end = num_field(o, "endTime").filter(|e| *e >= 0.0 && *e > time);
    let mut cue = Cue::new(
        if end.is_some() {
            CueKind::Loop
        } else {
            CueKind::Cue
        },
        timing.ms(time),
    );
    cue.end = end.map(|e| timing.ms(e));
    cue.slot = slot;
    cue.name = str_field(o, "comment");
    Some(cue)
}

fn cf_time_to_utc(secs: f64) -> Option<truelib_core::model::DateTimeUtc> {
    let unix = secs + CF_EPOCH_OFFSET;
    if !unix.is_finite() {
        return None;
    }
    let whole = unix.floor();
    // The fractional part is in [0, 1), so the nanosecond value fits in u32.
    let nanos = ((unix - whole) * 1e9) as u32;
    chrono::DateTime::from_timestamp(whole as i64, nanos)
}

/// Reads a djay `MediaLibrary.db` (copy-on-read, never modified).
pub fn read_library(loc: &Location, opts: &ReadOptions) -> Result<Library, TruelibError> {
    let db = db_path(loc);
    let mut warnings = Vec::new();
    let recs = load_records(&db, &mut warnings)?;
    let empty = BTreeMap::new();
    let coll = |name: &str| recs.get(name).unwrap_or(&empty);

    let titles = coll("mediaItemTitleIDs");
    let analyzed = coll("mediaItemAnalyzedData");
    let user = coll("mediaItemUserData");
    let local = coll("localMediaItemLocations");
    let global = coll("globalMediaItemLocations");
    let items = coll("mediaItems");

    // A track exists if it has a title record or a location record.
    let mut keys: BTreeSet<&String> = titles.keys().collect();
    keys.extend(local.keys());
    keys.extend(global.keys());

    let mut lib = Library {
        source: SourceInfo {
            format: Some(FormatId::DJAY),
            app_version: None,
            path: Some(db.clone()),
            read_at: Some(chrono::Utc::now()),
        },
        ..Library::default()
    };
    let mut by_key: BTreeMap<String, TrackId> = BTreeMap::new();
    let cache = ProbeCache::new();
    let mut missing_files = 0usize;

    for key in keys {
        let mut t = Track::default();
        t.source_ids.insert(FormatId::DJAY, key.clone());

        // Title/artist/album/duration: title record, then any record that denormalizes them.
        let sources = [
            titles.get(key),
            local.get(key),
            global.get(key),
            analyzed.get(key),
        ];
        let pick = |f: &str| sources.iter().flatten().find_map(|o| str_field(o, f));
        t.tags = Tags {
            title: pick("title"),
            artist: pick("artist"),
            album: pick("album"),
            isrc: pick("isrc"),
            ..Tags::default()
        };
        if let Some(d) = sources
            .iter()
            .flatten()
            .find_map(|o| num_field(o, "duration"))
        {
            t.file.duration_ms = Some(Ms::from_secs(d));
        }

        // Location: first file:// URI; streaming URIs go to extras.
        let mut uris: Vec<String> = local.get(key).map(source_uris).unwrap_or_default();
        uris.extend(global.get(key).map(source_uris).unwrap_or_default());
        let file_idx = uris.iter().position(|u| file_uri_to_path(u).is_some());
        match file_idx {
            Some(i) => {
                t.location = TrackLocation {
                    path: file_uri_to_path(&uris[i]).unwrap_or_default(),
                    original: uris[i].clone(),
                    volume: None,
                }
            }
            None => {
                if let Some(u) = uris.first() {
                    t.location.original = u.clone();
                }
            }
        }
        let others: Vec<&String> = uris
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != file_idx)
            .map(|(_, u)| u)
            .collect();
        if !others.is_empty() {
            t.extras.insert("djay.source_uris".into(), json!(others));
        }
        if let Some(c) = t.location.path.extension().and_then(|e| e.to_str()) {
            t.file.codec = Some(truelib_core::model::Codec::from_extension(c));
        }

        let timing = Timing::resolve(&cache, &t.location.path, &mut warnings, &mut missing_files);
        if let Some(a) = analyzed.get(key) {
            t.bpm = num_field(a, "bpm").filter(|b| *b > 0.0);
            if let Some(k) = num_field(a, "keySignatureIndex") {
                t.extras.insert("djay.key_signature_index".into(), json!(k));
            }
            if let Some(s) = num_field(a, "isStraightGrid") {
                t.extras
                    .insert("djay.is_straight_grid".into(), json!(s != 0.0));
            }
        }

        if let Some(u) = user.get(key) {
            if let Some(cps) = u.get("cuePoints").and_then(Value::as_items) {
                let mut skipped = Vec::new();
                for cp in cps.iter().filter_map(Value::as_object) {
                    match cue_from(cp, &timing) {
                        Some(c) => t.cues.push(c),
                        None => skipped.push(json!({
                            "number": cp.get("number").and_then(Value::as_int),
                            "time_s": num_field(cp, "time"),
                        })),
                    }
                }
                if !skipped.is_empty() {
                    t.extras
                        .insert("djay.non_pad_cue_points".into(), Json::from(skipped));
                }
            }
            t.play_count = num_field(u, "playCount")
                .filter(|v| *v >= 0.0)
                .map(|v| v as u32);
            if let Some(r) = num_field(u, "rating") {
                t.extras.insert("djay.rating".into(), json!(r));
                if (0.0..=5.0).contains(&r) {
                    t.rating = Some(r as u8);
                }
            }
            if let Some(c) = num_field(u, "colorIndex") {
                t.extras.insert("djay.color_index".into(), json!(c));
            }
            for (name, ext) in [
                ("automixStartPoint", "djay.automix_start_s"),
                ("automixEndPoint", "djay.automix_end_s"),
                ("manualGain", "djay.manual_gain"),
            ] {
                let v = u.get(name).and_then(|v| match v {
                    Value::Object(o) => num_field(o, "time"),
                    other => other.as_f64(),
                });
                if let Some(v) = v {
                    t.extras.insert(ext.into(), json!(v));
                }
            }
            let anchor = u
                .get("beatGridEdits")
                .and_then(Value::as_object)
                .and_then(|g| num_field(g, "firstDownbeatPosition"));
            if let (Some(anchor), Some(bpm)) = (anchor, t.bpm) {
                t.grid = Some(BeatGrid::constant(timing.ms(anchor), bpm, 1));
            }
        }

        if let Some(m) = items.get(key) {
            t.date_added = num_field(m, "addedDate").and_then(cf_time_to_utc);
        }

        let id = lib.add_track(t);
        by_key.insert(key.clone(), id);
    }

    if missing_files > 0 {
        warnings.push(format!(
            "{missing_files} audio file(s) not found; their cue and grid positions are kept \
             as stored (no encoder-delay correction)"
        ));
    }
    lib.playlists = read_playlists(coll("mediaItemPlaylists"), &by_key);
    if !opts.playlists_filter.is_empty() || !opts.include_unreferenced_tracks {
        warnings.push(
            "playlist filtering is not implemented in the experimental reader; returned everything"
                .into(),
        );
    }
    if !warnings.is_empty() {
        lib.extras
            .insert("djay.read_warnings".into(), Json::from(warnings));
    }
    Ok(lib)
}

/// String references inside a value: plain strings, or objects carrying a `uuid`.
fn refs_in(v: &Value) -> Vec<String> {
    v.as_items()
        .map(|items| {
            items
                .iter()
                .filter_map(|it| match it {
                    Value::Object(o) => str_field(o, "uuid"),
                    other => other.as_str().map(str::to_owned),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Builds the playlist tree. Field names for membership are not publicly documented, so this
/// is a heuristic: in each playlist object, an array whose items name known tracks gives the
/// entries, an array whose items name other playlists gives the children. Playlists that are
/// nobody's child (or the root's children, if a root record exists) are top level.
fn read_playlists(pls: &BTreeMap<String, Object>, tracks: &BTreeMap<String, TrackId>) -> Vec<Node> {
    struct Raw {
        name: String,
        entries: Vec<TrackId>,
        children: Vec<String>,
        entries_field: Option<String>,
    }
    let mut raw: BTreeMap<&String, Raw> = BTreeMap::new();
    for (key, o) in pls {
        let mut r = Raw {
            name: str_field(o, "name").unwrap_or_else(|| key.clone()),
            entries: Vec::new(),
            children: Vec::new(),
            entries_field: None,
        };
        for (fname, v) in &o.fields {
            let refs = refs_in(v);
            if refs.is_empty() {
                continue;
            }
            if r.entries.is_empty() && refs.iter().all(|k| tracks.contains_key(k)) {
                r.entries = refs.iter().map(|k| tracks[k]).collect();
                r.entries_field = fname.clone();
            } else if r.children.is_empty() && refs.iter().all(|k| pls.contains_key(k)) {
                r.children = refs;
            }
        }
        raw.insert(key, r);
    }

    fn build(
        key: &str,
        raw: &BTreeMap<&String, Raw>,
        pls: &BTreeMap<String, Object>,
        seen: &mut BTreeSet<String>,
    ) -> Option<Node> {
        if !seen.insert(key.to_owned()) {
            return None; // cycle guard
        }
        let r = raw.get(&key.to_owned())?;
        let mut node = if r.children.is_empty() {
            Node::playlist(r.name.clone(), r.entries.clone())
        } else {
            let kids = r
                .children
                .iter()
                .filter_map(|c| build(c, raw, pls, seen))
                .collect();
            Node::folder(r.name.clone(), kids)
        };
        node.source_ids_mut().insert(FormatId::DJAY, key.to_owned());
        if let Some(f) = &r.entries_field {
            node.extras_mut()
                .insert("djay.entries_field".into(), json!(f));
        }
        if let Some(t) = pls.get(key).and_then(|o| num_field(o, "type")) {
            node.extras_mut().insert("djay.type".into(), json!(t));
        }
        Some(node)
    }

    let mut seen = BTreeSet::new();
    let root_key = PLAYLIST_ROOT.to_owned();
    let top: Vec<String> = match raw.get(&root_key) {
        Some(root) if !root.children.is_empty() => {
            seen.insert(root_key.clone());
            root.children.clone()
        }
        _ => {
            let children: BTreeSet<&String> = raw.values().flat_map(|r| &r.children).collect();
            let mut top: Vec<(&String, &Raw)> = raw
                .iter()
                .filter(|(k, _)| ***k != root_key && !children.contains(**k))
                .map(|(k, r)| (*k, r))
                .collect();
            top.sort_by(|a, b| a.1.name.cmp(&b.1.name).then(a.0.cmp(b.0)));
            seen.insert(root_key.clone());
            top.into_iter().map(|(k, _)| k.clone()).collect()
        }
    };
    top.iter()
        .filter_map(|k| build(k, &raw, pls, &mut seen))
        .collect()
}
