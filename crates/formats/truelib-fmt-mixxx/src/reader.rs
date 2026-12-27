//! Reading `mixxxdb.sqlite`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::{json, Value as Json};
use truelib_core::{Location, ReadOptions, TruelibError};
use truelib_model::{
    BeatGrid, Codec, Cue, CueKind, FormatId, GridMarker, Key, Library, Ms, Node, Rgb, SourceInfo,
    Track, TrackColor, TrackId,
};
use truelib_paths::mixxx as path_enc;
use truelib_timing::ProbeCache;

use crate::common::{cue_type, leading_number, parse_datetime, samples_to_ms, Timing, HOT_CUES};
use crate::proto;
use crate::schema::{self, blob, columns, int, query_rows, real, table_exists, txt, Row};

const FALLBACK_SAMPLE_RATE: f64 = 44_100.0;

/// Copies the database (and its WAL/SHM files) to a temp dir and opens the copy, so the
/// original is never modified and a running Mixxx cannot lock us out.
pub(crate) fn open_copy(src: &Path) -> Result<(tempfile::TempDir, Connection), TruelibError> {
    if !src.is_file() {
        return Err(TruelibError::NotFound(format!(
            "Mixxx database {}",
            src.display()
        )));
    }
    let tmp = tempfile::tempdir()?;
    let dst = tmp.path().join("mixxxdb.sqlite");
    std::fs::copy(src, &dst)?;
    for suffix in ["-wal", "-shm"] {
        let mut s = src.as_os_str().to_owned();
        s.push(suffix);
        let s = PathBuf::from(s);
        if s.is_file() {
            let mut d = dst.as_os_str().to_owned();
            d.push(suffix);
            std::fs::copy(&s, PathBuf::from(d))?;
        }
    }
    let conn = Connection::open(&dst)?;
    Ok((tmp, conn))
}

pub(crate) fn read(loc: &Location, opts: &ReadOptions) -> Result<Library, TruelibError> {
    let (_tmp, conn) = open_copy(&loc.path)?;
    let mut warnings: Vec<String> = Vec::new();
    for t in ["library", "track_locations"] {
        if !table_exists(&conn, t)? {
            return Err(TruelibError::parse(
                FormatId::MIXXX,
                format!("not a Mixxx database: table `{t}` is missing"),
            ));
        }
    }
    let version = schema::db_version(&conn)?;
    if version.is_none() {
        warnings.push("settings table has no mixxx.schema.version".into());
    }

    let locations: HashMap<i64, Row> = query_rows(&conn, "SELECT * FROM track_locations", [])?
        .into_iter()
        .filter_map(|r| int(&r, "id").map(|id| (id, r)))
        .collect();
    let lib_cols = columns(&conn, "library")?;
    let sql = if lib_cols.contains("mixxx_deleted") {
        "SELECT * FROM library WHERE COALESCE(mixxx_deleted, 0) = 0 ORDER BY id"
    } else {
        "SELECT * FROM library ORDER BY id"
    };
    let lib_rows = query_rows(&conn, sql, [])?;

    let mut cues_by_track: HashMap<i64, Vec<Row>> = HashMap::new();
    if table_exists(&conn, "cues")? {
        for r in query_rows(&conn, "SELECT * FROM cues ORDER BY track_id, id", [])? {
            if let Some(t) = int(&r, "track_id") {
                cues_by_track.entry(t).or_default().push(r);
            }
        }
    }

    let cache = ProbeCache::new();
    let mut lib = Library::default();
    let mut db_to_track: HashMap<i64, TrackId> = HashMap::new();
    for row in &lib_rows {
        let Some(db_id) = int(row, "id") else {
            continue;
        };
        let loc_row = int(row, "location").and_then(|l| locations.get(&l));
        let Some(loc_str) = loc_row.and_then(|r| txt(r, "location")) else {
            warnings.push(format!("track {db_id}: no file location; skipped"));
            continue;
        };
        let cp = match path_enc::decode(&loc_str) {
            Ok(cp) => cp,
            Err(e) => {
                warnings.push(format!(
                    "track {db_id}: bad location {loc_str:?}: {e}; skipped"
                ));
                continue;
            }
        };
        let mut t = build_track(row, loc_row, &loc_str, &cp.to_disk_path());
        let timing = Timing::resolve(&cache, &t.location.path);
        if let Some(w) = &timing.warning {
            warnings.push(w.to_loss(None).detail);
        }
        let sr = int(row, "samplerate")
            .filter(|s| *s > 0)
            .map(|s| s as f64)
            .or_else(|| timing.probe.sample_rate.map(f64::from))
            .unwrap_or_else(|| {
                warnings.push(format!(
                    "track {db_id}: unknown sample rate, assuming 44100 Hz"
                ));
                FALLBACK_SAMPLE_RATE
            });
        apply_grid(&mut t, row, &timing, sr);
        apply_cues(
            &mut t,
            cues_by_track.get(&db_id).map_or(&[][..], Vec::as_slice),
            &timing,
            sr,
            &mut warnings,
        );
        if t.bpm.is_none() && int(row, "bpm") == Some(0) {
            t.bpm = t
                .grid
                .as_ref()
                .and_then(|g| g.markers.first())
                .map(|m| m.bpm);
        }
        t.source_ids.insert(FormatId::MIXXX, db_id.to_string());
        let id = lib.add_track(t);
        db_to_track.insert(db_id, id);
    }

    lib.playlists = read_playlists(&conn, &db_to_track, &mut warnings)?;
    filter_playlists(&mut lib, opts);

    lib.source = SourceInfo {
        format: Some(FormatId::MIXXX),
        app_version: version.map(|v| format!("db {v}")),
        path: Some(loc.path.clone()),
        read_at: None,
    };
    if let Some(v) = version {
        lib.extras.insert("mixxx.db_version".into(), json!(v));
    }
    if !warnings.is_empty() {
        lib.extras
            .insert("mixxx.read_warnings".into(), json!(warnings));
    }
    Ok(lib)
}

fn build_track(row: &Row, loc_row: Option<&Row>, loc_str: &str, path: &Path) -> Track {
    let mut t = Track::default();
    t.location.path = path.to_path_buf();
    t.location.original = loc_str.to_string();
    let tags = &mut t.tags;
    tags.title = txt(row, "title");
    tags.artist = txt(row, "artist");
    tags.album = txt(row, "album");
    tags.album_artist = txt(row, "album_artist");
    tags.composer = txt(row, "composer");
    tags.genre = txt(row, "genre");
    tags.grouping = txt(row, "grouping");
    tags.comment = txt(row, "comment");
    tags.year = txt(row, "year")
        .and_then(|s| leading_number(&s, 4))
        .and_then(|y| i32::try_from(y).ok())
        .filter(|y| *y > 0);
    tags.track_no = txt(row, "tracknumber")
        .and_then(|s| leading_number(&s, 9))
        .and_then(|n| u32::try_from(n).ok());

    t.bpm = real(row, "bpm").filter(|b| *b > 0.0);
    t.key = row_key(row);
    t.rating = int(row, "rating").map(|r| r.clamp(0, 5) as u8);
    t.play_count = int(row, "timesplayed").and_then(|n| u32::try_from(n.max(0)).ok());
    t.date_added = txt(row, "datetime_added").and_then(|s| parse_datetime(&s));
    t.last_played = txt(row, "last_played_at").and_then(|s| parse_datetime(&s));
    t.color = int(row, "color").map(|c| TrackColor {
        rgb: Rgb::from_u32((c & 0xFF_FFFF) as u32),
        name: None,
    });

    let f = &mut t.file;
    f.size = loc_row
        .and_then(|r| int(r, "filesize"))
        .and_then(|s| u64::try_from(s).ok());
    f.sample_rate = int(row, "samplerate")
        .filter(|s| *s > 0)
        .and_then(|s| u32::try_from(s).ok());
    f.bitrate = int(row, "bitrate")
        .filter(|s| *s > 0)
        .and_then(|s| u32::try_from(s).ok());
    f.channels = int(row, "channels")
        .filter(|s| *s > 0)
        .and_then(|s| u8::try_from(s).ok());
    f.duration_ms = real(row, "duration")
        .filter(|d| *d > 0.0)
        .map(|d| Ms(d * 1000.0));
    f.codec = txt(row, "filetype")
        .filter(|s| s != "?")
        .map(|s| Codec::from_extension(&s))
        .or_else(|| {
            path.extension()
                .and_then(|e| e.to_str())
                .map(Codec::from_extension)
        });

    for k in ["replaygain", "bpm_lock", "url"] {
        if let Some(v) = row.get(k) {
            let j = match v {
                rusqlite::types::Value::Integer(i) => json!(i),
                rusqlite::types::Value::Real(r) => json!(r),
                rusqlite::types::Value::Text(s) if !s.is_empty() => json!(s),
                _ => continue,
            };
            t.extras.insert(format!("mixxx.{k}"), j);
        }
    }
    t
}

/// The key of a `library` row: the text if it parses, else `key_id`.
pub(crate) fn row_key(row: &Row) -> Option<Key> {
    txt(row, "key")
        .and_then(|s| Key::parse(&s).ok())
        .or_else(|| {
            let id = int(row, "key_id")?;
            let i = u8::try_from(id.checked_sub(1)?).ok().filter(|i| *i < 24)?;
            Key::new(i % 12, i >= 12)
        })
}

/// Decodes the beat blob of a `library` row; `None` if there is none or it is not understood.
pub(crate) fn row_grid(row: &Row, timing: &Timing, sr: f64) -> Option<BeatGrid> {
    let data = blob(row, "beats").filter(|b| !b.is_empty())?;
    let frame_ms = |frames: f64| timing.to_canonical(samples_to_ms(frames * 2.0, sr));
    match txt(row, "beats_version")?.as_str() {
        "BeatGrid-2.0" => proto::decode_beatgrid(&data).map(|g| BeatGrid {
            markers: vec![GridMarker::new(frame_ms(g.first_beat_frame), g.bpm, 1)],
        }),
        "BeatMap-1.0" => {
            let beats: Vec<Ms> = proto::decode_beatmap(&data)?
                .into_iter()
                .map(frame_ms)
                .collect();
            BeatGrid::from_beats(&beats)
        }
        _ => None,
    }
}

fn apply_grid(t: &mut Track, row: &Row, timing: &Timing, sr: f64) {
    let version = txt(row, "beats_version");
    let data = blob(row, "beats").filter(|b| !b.is_empty());
    let (Some(version), Some(data)) = (version, data) else {
        return;
    };
    if let Some(g) = row_grid(row, timing, sr) {
        t.grid = Some(g);
        return;
    }
    // Unknown or undecodable: keep it for a same-format write.
    t.extras
        .insert("mixxx.beats_version".into(), json!(version));
    t.extras.insert("mixxx.beats_hex".into(), json!(hex(&data)));
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn apply_cues(t: &mut Track, rows: &[Row], timing: &Timing, sr: f64, warnings: &mut Vec<String>) {
    let ms = |samples: f64| timing.to_canonical(samples_to_ms(samples, sr));
    let mut raw: Vec<Json> = Vec::new();
    for r in rows {
        let ty = int(r, "type").unwrap_or(0);
        let pos = real(r, "position").unwrap_or(-1.0);
        let len = real(r, "length").unwrap_or(0.0);
        let hot = int(r, "hotcue").unwrap_or(-1);
        let name = txt(r, "label");
        let color = int(r, "color").map(|c| Rgb::from_u32((c & 0xFF_FFFF) as u32));
        let mut cue = Cue {
            name,
            color,
            ..Cue::default()
        };
        let mapped = match ty {
            cue_type::HOT_CUE if pos >= 0.0 => match u8::try_from(hot) {
                Ok(s) if s < HOT_CUES => {
                    cue.slot = Some(s);
                    cue.start = ms(pos);
                    true
                }
                _ => false,
            },
            cue_type::MAIN_CUE if pos >= 0.0 => {
                cue.start = ms(pos);
                true
            }
            cue_type::LOOP | cue_type::INTRO | cue_type::OUTRO if pos >= 0.0 && len > 0.0 => {
                cue.kind = match ty {
                    cue_type::LOOP => CueKind::Loop,
                    cue_type::INTRO => CueKind::Intro,
                    _ => CueKind::Outro,
                };
                cue.start = ms(pos);
                cue.end = Some(ms(pos + len));
                if ty == cue_type::LOOP {
                    cue.slot = u8::try_from(hot).ok().filter(|s| *s < HOT_CUES);
                }
                cue.end.is_some_and(|e| e.0 > cue.start.0)
            }
            // Unset markers (position -1, no length) carry no information. An outro with
            // position -1 and a length is an end-only marker: kept in the extras below.
            cue_type::HOT_CUE | cue_type::MAIN_CUE | cue_type::INTRO | cue_type::OUTRO
                if pos < 0.0 && len <= 0.0 =>
            {
                continue;
            }
            _ => false,
        };
        if mapped {
            t.cues.push(cue);
        } else {
            raw.push(json!({
                "type": ty, "position": pos, "length": len, "hotcue": hot,
                "label": txt(r, "label"), "color": int(r, "color"),
            }));
        }
    }
    if !raw.is_empty() {
        warnings.push(format!(
            "track {}: {} cue row(s) of unmapped type kept in extras",
            t.location.original,
            raw.len()
        ));
        t.extras.insert("mixxx.raw_cues".into(), Json::Array(raw));
    }
}

fn read_playlists(
    conn: &Connection,
    ids: &HashMap<i64, TrackId>,
    warnings: &mut Vec<String>,
) -> Result<Vec<Node>, TruelibError> {
    let mut nodes = Vec::new();
    if table_exists(conn, "Playlists")? && table_exists(conn, "PlaylistTracks")? {
        let has_hidden = columns(conn, "Playlists")?.contains("hidden");
        let sql = if has_hidden {
            "SELECT * FROM Playlists WHERE COALESCE(hidden, 0) = 0 ORDER BY position, id"
        } else {
            "SELECT * FROM Playlists ORDER BY position, id"
        };
        let mut by_pl: HashMap<i64, Vec<TrackId>> = HashMap::new();
        for r in query_rows(
            conn,
            "SELECT * FROM PlaylistTracks ORDER BY playlist_id, position, id",
            [],
        )? {
            let (Some(p), Some(t)) = (int(&r, "playlist_id"), int(&r, "track_id")) else {
                continue;
            };
            if let Some(id) = ids.get(&t) {
                by_pl.entry(p).or_default().push(*id);
            }
        }
        for r in query_rows(conn, sql, [])? {
            let (Some(id), Some(name)) = (int(&r, "id"), txt(&r, "name")) else {
                warnings.push("playlist without id or name skipped".into());
                continue;
            };
            let mut n = Node::playlist(name, by_pl.remove(&id).unwrap_or_default());
            n.source_ids_mut().insert(FormatId::MIXXX, id.to_string());
            nodes.push(n);
        }
    }
    if table_exists(conn, "crates")? && table_exists(conn, "crate_tracks")? {
        let mut by_crate: BTreeMap<i64, Vec<TrackId>> = BTreeMap::new();
        for r in query_rows(
            conn,
            "SELECT * FROM crate_tracks ORDER BY crate_id, track_id",
            [],
        )? {
            let (Some(c), Some(t)) = (int(&r, "crate_id"), int(&r, "track_id")) else {
                continue;
            };
            if let Some(id) = ids.get(&t) {
                by_crate.entry(c).or_default().push(*id);
            }
        }
        for r in query_rows(conn, "SELECT * FROM crates ORDER BY id", [])? {
            let (Some(id), Some(name)) = (int(&r, "id"), txt(&r, "name")) else {
                continue;
            };
            let mut n = Node::playlist(name, by_crate.remove(&id).unwrap_or_default());
            n.source_ids_mut()
                .insert(FormatId::MIXXX, format!("crate:{id}"));
            n.extras_mut().insert("mixxx.kind".into(), json!("crate"));
            nodes.push(n);
        }
    }
    Ok(nodes)
}

fn filter_playlists(lib: &mut Library, opts: &ReadOptions) {
    if !opts.playlists_filter.is_empty() {
        lib.playlists
            .retain(|n| opts.playlists_filter.iter().any(|f| f == n.name()));
    }
    if opts.include_unreferenced_tracks {
        return;
    }
    let mut used = vec![false; lib.tracks.len()];
    for n in &lib.playlists {
        for id in n.track_ids() {
            if let Some(u) = used.get_mut(id.index()) {
                *u = true;
            }
        }
    }
    let mut map: HashMap<TrackId, TrackId> = HashMap::new();
    let old = std::mem::take(&mut lib.tracks);
    for (i, mut t) in old.into_iter().enumerate() {
        if used[i] {
            let new = TrackId(u32::try_from(lib.tracks.len()).unwrap_or(u32::MAX));
            map.insert(t.id, new);
            t.id = new;
            lib.tracks.push(t);
        }
    }
    for n in &mut lib.playlists {
        if let Node::Playlist { entries, .. } = n {
            entries.retain_mut(|e| match map.get(e) {
                Some(n) => {
                    *e = *n;
                    true
                }
                None => false,
            });
        }
    }
}
