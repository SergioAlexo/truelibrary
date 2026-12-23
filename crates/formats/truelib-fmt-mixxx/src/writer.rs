//! Writing `mixxxdb.sqlite` (fresh database or upsert into an existing one).

use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::types::Value;
use rusqlite::{params_from_iter, OptionalExtension, Transaction};
use serde_json::Value as Json;
use truelib_core::io::{with_sqlite_tx, with_sqlite_tx_conn};
use truelib_core::{CuePolicy, LossKind, TruelibError, WriteMode, WriteOptions, WriteReport};
use truelib_model::{Cue, CueKind, FormatId, Library, Node, Track};
use truelib_paths::{mixxx as path_enc, CanonicalPath, PathStyle};
use truelib_timing::ProbeCache;

use crate::common::{cue_type, format_datetime, ms_to_samples, Timing, HOT_CUES};
use crate::proto;
use crate::schema::{
    self, columns, int, query_rows, table_exists, CREATE_DB_VERSION, DDL, SUPPORTED_DB_VERSIONS,
    VERSION_KEY,
};

const FALLBACK_SAMPLE_RATE: f64 = 44_100.0;
/// Colour written for a cue without one when the column is `NOT NULL`.
const DEFAULT_CUE_COLOR: i64 = 0xFF_0000;
const FOLDER_SEPARATOR: &str = " / ";

pub(crate) fn write(
    lib: &Library,
    path: &Path,
    opts: &WriteOptions,
) -> Result<WriteReport, TruelibError> {
    match opts.mode {
        WriteMode::Create => create(lib, path, opts),
        WriteMode::Upsert | WriteMode::Replace => upsert(lib, path, opts),
    }
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

fn create(lib: &Library, target: &Path, opts: &WriteOptions) -> Result<WriteReport, TruelibError> {
    // Create must never silently replace an existing library (safety audit T28).
    if target.exists() {
        return Err(TruelibError::Other(format!(
            "{} already exists; Create would overwrite a Mixxx library \
             (use --mode upsert or replace)",
            target.display()
        )));
    }
    let scratch = tempfile::tempdir()?;
    let (work, in_place) = if opts.dry_run {
        (scratch.path().join("mixxxdb.sqlite"), false)
    } else {
        let name = target
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "mixxxdb.sqlite".into());
        (target.with_file_name(format!(".{name}.truelib-tmp")), true)
    };
    let _ = std::fs::remove_file(&work);
    let result = (|| {
        let mut conn = rusqlite::Connection::open(&work)?;
        conn.execute_batch(DDL)?;
        let report = with_sqlite_tx_conn(&mut conn, |tx| {
            tx.execute(
                "INSERT INTO settings (name, value) VALUES (?1, ?2)",
                rusqlite::params![VERSION_KEY, CREATE_DB_VERSION.to_string()],
            )?;
            apply(tx, lib, opts, true)
        })?;
        conn.close().map_err(|(_, e)| TruelibError::from(e))?;
        Ok::<_, TruelibError>(report)
    })();
    let mut report = match result {
        Ok(r) => r,
        Err(e) => {
            let _ = std::fs::remove_file(&work);
            return Err(e);
        }
    };
    if in_place {
        // A stale journal of the file we replace must not be applied to the new database.
        for s in ["-wal", "-shm", "-journal"] {
            let _ = std::fs::remove_file(sidecar(target, s));
        }
        std::fs::rename(&work, target).inspect_err(|_| {
            let _ = std::fs::remove_file(&work);
        })?;
        report.files_written.push(target.to_path_buf());
    }
    Ok(report)
}

fn upsert(lib: &Library, target: &Path, opts: &WriteOptions) -> Result<WriteReport, TruelibError> {
    if !target.is_file() {
        return Err(TruelibError::NotFound(format!(
            "Mixxx database {} (use mode Create for a new one)",
            target.display()
        )));
    }
    let run = |db: &Path| -> Result<WriteReport, TruelibError> {
        with_sqlite_tx(db, |tx| {
            let version = schema::db_version(tx)?;
            match version {
                Some(v) if SUPPORTED_DB_VERSIONS.contains(&v) => {}
                other => {
                    return Err(TruelibError::UnsupportedVersion {
                        format: FormatId::MIXXX,
                        found: other.map_or_else(|| "unknown".into(), |v| v.to_string()),
                        supported: format!(
                            "{}..={}",
                            SUPPORTED_DB_VERSIONS.start(),
                            SUPPORTED_DB_VERSIONS.end()
                        ),
                    })
                }
            }
            apply(tx, lib, opts, false)
        })
    };
    if opts.dry_run {
        let scratch = crate::reader::open_copy(target)?;
        drop(scratch.1);
        let db = scratch.0.path().join("mixxxdb.sqlite");
        return run(&db);
    }
    let mut report = run(target)?;
    report.files_written.push(target.to_path_buf());
    Ok(report)
}

/// Column-aware row builder: values for columns the table lacks are dropped.
struct Vals<'c> {
    cols: &'c BTreeSet<String>,
    v: Vec<(&'static str, Value)>,
}

impl<'c> Vals<'c> {
    fn new(cols: &'c BTreeSet<String>) -> Self {
        Vals {
            cols,
            v: Vec::new(),
        }
    }
    fn put(&mut self, k: &'static str, val: impl Into<Value>) {
        if self.cols.contains(k) {
            self.v.push((k, val.into()));
        }
    }
    fn put_opt<T: Into<Value>>(&mut self, k: &'static str, val: Option<T>) {
        if let Some(x) = val {
            self.put(k, x);
        }
    }
}

fn insert(tx: &Transaction<'_>, table: &str, vals: &Vals<'_>) -> Result<i64, TruelibError> {
    if vals.v.is_empty() {
        tx.execute(&format!("INSERT INTO \"{table}\" DEFAULT VALUES"), [])?;
    } else {
        let names: Vec<String> = vals.v.iter().map(|(k, _)| format!("\"{k}\"")).collect();
        let ph: Vec<String> = (1..=vals.v.len()).map(|i| format!("?{i}")).collect();
        tx.execute(
            &format!(
                "INSERT INTO \"{table}\" ({}) VALUES ({})",
                names.join(", "),
                ph.join(", ")
            ),
            params_from_iter(vals.v.iter().map(|(_, v)| v)),
        )?;
    }
    Ok(tx.last_insert_rowid())
}

fn update(tx: &Transaction<'_>, table: &str, id: i64, vals: &Vals<'_>) -> Result<(), TruelibError> {
    if vals.v.is_empty() {
        return Ok(());
    }
    let sets: Vec<String> = vals
        .v
        .iter()
        .enumerate()
        .map(|(i, (k, _))| format!("\"{k}\" = ?{}", i + 1))
        .collect();
    let n = vals.v.len() + 1;
    let params = vals
        .v
        .iter()
        .map(|(_, v)| v.clone())
        .chain(std::iter::once(Value::Integer(id)));
    tx.execute(
        &format!("UPDATE \"{table}\" SET {} WHERE id = ?{n}", sets.join(", ")),
        params_from_iter(params),
    )?;
    Ok(())
}

struct Tables {
    library: BTreeSet<String>,
    locations: BTreeSet<String>,
    cues: BTreeSet<String>,
    cues_notnull: BTreeSet<String>,
    playlists: BTreeSet<String>,
    playlist_tracks: BTreeSet<String>,
    crates: BTreeSet<String>,
}

fn notnull_columns(tx: &Transaction<'_>, table: &str) -> Result<BTreeSet<String>, TruelibError> {
    let mut stmt = tx.prepare(&format!("PRAGMA table_info(\"{table}\")"))?;
    let v = stmt
        .query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, i64>(3)?)))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(v.into_iter()
        .filter(|(_, nn)| *nn != 0)
        .map(|(n, _)| n.to_lowercase())
        .collect())
}

fn apply(
    tx: &Transaction<'_>,
    lib: &Library,
    opts: &WriteOptions,
    create: bool,
) -> Result<WriteReport, TruelibError> {
    for t in ["library", "track_locations"] {
        if !table_exists(tx, t)? {
            return Err(TruelibError::parse(
                FormatId::MIXXX,
                format!("not a Mixxx database: table `{t}` is missing"),
            ));
        }
    }
    let tables = Tables {
        library: columns(tx, "library")?,
        locations: columns(tx, "track_locations")?,
        cues: columns(tx, "cues")?,
        cues_notnull: notnull_columns(tx, "cues")?,
        playlists: columns(tx, "Playlists")?,
        playlist_tracks: columns(tx, "PlaylistTracks")?,
        crates: columns(tx, "crates")?,
    };
    let mut report = WriteReport::default();
    let cache = ProbeCache::new();
    let mut db_ids: Vec<Option<i64>> = vec![None; lib.tracks.len()];
    let mut seen_ids: HashSet<i64> = HashSet::new();

    for (idx, track) in lib.tracks.iter().enumerate() {
        if let Some(id) = write_track(tx, &tables, track, opts, create, &cache, &mut report)? {
            db_ids[idx] = Some(id);
            seen_ids.insert(id);
            report.tracks_written += 1;
        }
    }

    if opts.mode == WriteMode::Replace && tables.library.contains("mixxx_deleted") {
        let all: Vec<i64> = query_rows(tx, "SELECT id FROM library", [])?
            .iter()
            .filter_map(|r| int(r, "id"))
            .collect();
        for id in all.into_iter().filter(|i| !seen_ids.contains(i)) {
            tx.execute("UPDATE library SET mixxx_deleted = 1 WHERE id = ?1", [id])?;
        }
    }

    write_playlists(tx, &tables, lib, &db_ids, opts, &mut report)?;
    Ok(report)
}

fn codec_ext(path: &Path) -> Option<String> {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
}

#[allow(clippy::too_many_arguments)]
fn write_track(
    tx: &Transaction<'_>,
    tables: &Tables,
    track: &Track,
    opts: &WriteOptions,
    create: bool,
    cache: &ProbeCache,
    report: &mut WriteReport,
) -> Result<Option<i64>, TruelibError> {
    let tid = Some(track.id);
    let cp = match CanonicalPath::parse(&track.location.path.to_string_lossy()) {
        Ok(cp) => cp,
        Err(e) => {
            report.push_loss(
                tid,
                None,
                LossKind::TrackSkipped(format!("path is not absolute: {e}")),
                format!("{} skipped", track.location.path.display()),
            );
            return Ok(None);
        }
    };
    let loc_str = path_enc::encode(&cp);
    let timing = Timing::resolve(cache, &track.location.path);
    if let Some(w) = &timing.warning {
        report.losses.push(w.to_loss(tid));
    }

    // Existing rows.
    let nocase = if cp.style() == PathStyle::Windows {
        " COLLATE NOCASE"
    } else {
        ""
    };
    let loc_id: Option<i64> = tx
        .query_row(
            &format!("SELECT id FROM track_locations WHERE location = ?1{nocase}"),
            [&loc_str],
            |r| r.get(0),
        )
        .optional()?;
    let existing = match loc_id {
        Some(l) => query_rows(tx, "SELECT * FROM library WHERE location = ?1 LIMIT 1", [l])?
            .into_iter()
            .next(),
        None => None,
    };

    // Sample rate: model, then database, then the file, then a guess.
    let db_sr = existing
        .as_ref()
        .and_then(|r| int(r, "samplerate"))
        .filter(|s| *s > 0);
    let sr_known = track.file.sample_rate.map(f64::from);
    let sr = sr_known
        .or(db_sr.map(|s| s as f64))
        .or(timing.probe.sample_rate.map(f64::from))
        .unwrap_or_else(|| {
            report.push_loss(
                tid,
                None,
                LossKind::FieldUnsupported("sample rate".into()),
                format!(
                    "sample rate of {} unknown: cue positions assume 44100 Hz",
                    track.location.path.display()
                ),
            );
            FALLBACK_SAMPLE_RATE
        });

    // track_locations
    let mut lv = Vals::new(&tables.locations);
    lv.put_opt(
        "filesize",
        track.file.size.and_then(|s| i64::try_from(s).ok()),
    );
    let loc_id = match loc_id {
        Some(l) => {
            update(tx, "track_locations", l, &lv)?;
            l
        }
        None => {
            lv.put("location", loc_str.clone());
            lv.put("filename", cp.file_name().unwrap_or_default().to_string());
            if let Some(dir) = cp.parent() {
                lv.put("directory", path_enc::encode(&dir));
            }
            lv.put("fs_deleted", 0i64);
            lv.put("needs_verification", 0i64);
            insert(tx, "track_locations", &lv)?
        }
    };

    // library
    let mut v = Vals::new(&tables.library);
    let tg = &track.tags;
    v.put_opt("artist", tg.artist.clone());
    v.put_opt("title", tg.title.clone());
    v.put_opt("album", tg.album.clone());
    v.put_opt("album_artist", tg.album_artist.clone());
    v.put_opt("composer", tg.composer.clone());
    v.put_opt("genre", tg.genre.clone());
    v.put_opt("grouping", tg.grouping.clone());
    v.put_opt("comment", tg.comment.clone());
    v.put_opt("year", tg.year.map(|y| y.to_string()));
    v.put_opt("tracknumber", tg.track_no.map(|n| n.to_string()));
    v.put_opt("duration", track.file.duration_ms.map(|d| d.0 / 1000.0));
    v.put_opt("bitrate", track.file.bitrate.map(i64::from));
    v.put_opt("channels", track.file.channels.map(i64::from));
    if sr_known.is_some() || existing.is_none() {
        v.put("samplerate", sr.round() as i64);
    }
    if existing.is_none() {
        v.put_opt("filetype", codec_ext(&track.location.path));
        let parsed = track.file.sample_rate.is_some() && track.file.duration_ms.is_some();
        v.put("header_parsed", i64::from(parsed));
    }
    v.put_opt("bpm", track.bpm);
    if let Some(k) = track.key {
        v.put("key", k.to_musical_sharp());
        v.put(
            "key_id",
            i64::from(k.tonic) + 1 + if k.minor { 12 } else { 0 },
        );
    }
    v.put_opt("rating", track.rating.map(i64::from));
    v.put_opt("timesplayed", track.play_count.map(i64::from));
    v.put_opt(
        "color",
        track.color.as_ref().map(|c| i64::from(c.rgb.to_u32())),
    );
    v.put_opt("datetime_added", track.date_added.map(format_datetime));
    v.put_opt("last_played_at", track.last_played.map(format_datetime));
    v.put("mixxx_deleted", 0i64);
    v.put("location", loc_id);
    if create {
        for k in ["replaygain", "bpm_lock", "url"] {
            if let Some(j) = track.extras.get(&format!("mixxx.{k}")) {
                let val = match j {
                    Json::Number(n) if n.is_i64() => Value::Integer(n.as_i64().unwrap_or(0)),
                    Json::Number(n) => Value::Real(n.as_f64().unwrap_or(0.0)),
                    Json::String(s) => Value::Text(s.clone()),
                    _ => continue,
                };
                match k {
                    "replaygain" => v.put("replaygain", val),
                    "bpm_lock" => v.put("bpm_lock", val),
                    _ => v.put("url", val),
                }
            }
        }
    }

    // Beat grid.
    match &track.grid {
        Some(g) if !g.markers.is_empty() => {
            let m = g.markers[0];
            if g.markers.len() > 1 {
                report.push_loss(
                    tid,
                    None,
                    LossKind::GridSimplified,
                    "variable grid reduced to its first marker (BeatGrid-2.0)",
                );
            }
            if m.beat_in_bar != 1 {
                report.push_loss(
                    tid,
                    None,
                    LossKind::FieldUnsupported("beat position in bar".into()),
                    "Mixxx beat grids have no bar phase; first beat is stored as is",
                );
            }
            let native = timing.to_native(m.pos);
            let frame = (native * sr / 1000.0).round() as i64;
            v.put("beats_version", "BeatGrid-2.0".to_string());
            v.put("beats_sub_version", String::new());
            v.put("beats", Value::Blob(proto::encode_beatgrid(m.bpm, frame)));
        }
        _ => {
            if create {
                if let (Some(Json::String(ver)), Some(Json::String(h))) = (
                    track.extras.get("mixxx.beats_version"),
                    track.extras.get("mixxx.beats_hex"),
                ) {
                    if let Some(b) = unhex(h) {
                        v.put("beats_version", ver.clone());
                        v.put("beats", Value::Blob(b));
                    }
                }
            }
        }
    }

    let (lib_id, is_new) = match &existing {
        Some(r) => {
            let id = int(r, "id").unwrap_or_default();
            update(tx, "library", id, &v)?;
            (id, false)
        }
        None => (insert(tx, "library", &v)?, true),
    };

    write_cues(
        tx,
        tables,
        track,
        lib_id,
        is_new,
        create,
        opts.cue_policy,
        &timing,
        sr,
        report,
    )?;
    Ok(Some(lib_id))
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() & 1 == 1 || !s.is_ascii() {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

struct CueRow {
    ty: i64,
    pos: i64,
    len: i64,
    hot: i64,
    label: String,
    color: Option<i64>,
}

fn cue_rows(track: &Track, timing: &Timing, sr: f64, report: &mut WriteReport) -> Vec<CueRow> {
    let tid = Some(track.id);
    let mut cues: Vec<&Cue> = track.cues.iter().collect();
    cues.sort_by(|a, b| {
        (a.slot.is_none(), a.slot)
            .cmp(&(b.slot.is_none(), b.slot))
            .then(a.start.0.total_cmp(&b.start.0))
    });
    let mut out = Vec::new();
    let mut slots = BTreeSet::new();
    let (mut main, mut intro, mut outro) = (false, false, false);
    let pos = |ms: f64| ms_to_samples(timing.to_native(truelib_model::Ms(ms)), sr);
    for c in cues {
        let mut row = CueRow {
            ty: 0,
            pos: pos(c.start.0),
            len: 0,
            hot: -1,
            label: c.name.clone().unwrap_or_default(),
            color: c.color.map(|c| i64::from(c.to_u32())),
        };
        let drop_loss = |report: &mut WriteReport, kind: LossKind, what: &str| {
            report.push_loss(
                tid,
                None,
                kind,
                format!("{what} at {:.0} ms dropped", c.start.0),
            );
        };
        if let Some(s) = c.slot {
            let is_loop = c.is_loop();
            if s >= HOT_CUES || !matches!(c.kind, CueKind::Cue | CueKind::Loop) {
                let kind = if is_loop {
                    LossKind::LoopDropped
                } else {
                    LossKind::HotCueDropped
                };
                drop_loss(report, kind, "hot cue with unusable slot");
                continue;
            }
            if !slots.insert(s) {
                let kind = if is_loop {
                    LossKind::LoopDropped
                } else {
                    LossKind::HotCueDropped
                };
                drop_loss(report, kind, "hot cue with duplicate slot");
                continue;
            }
            row.hot = i64::from(s);
        }
        match c.kind {
            CueKind::Cue if c.slot.is_some() => row.ty = cue_type::HOT_CUE,
            CueKind::Cue => {
                if main {
                    drop_loss(report, LossKind::MemoryCueDropped, "extra memory cue");
                    continue;
                }
                main = true;
                row.ty = cue_type::MAIN_CUE;
            }
            CueKind::Loop | CueKind::Intro | CueKind::Outro => {
                let Some(end) = c.end else {
                    drop_loss(report, LossKind::LoopDropped, "section without end");
                    continue;
                };
                let end = pos(end.0);
                if end <= row.pos {
                    drop_loss(report, LossKind::LoopDropped, "empty loop or section");
                    continue;
                }
                row.len = end - row.pos;
                row.ty = match c.kind {
                    CueKind::Loop => cue_type::LOOP,
                    CueKind::Intro if !intro && c.slot.is_none() => {
                        intro = true;
                        cue_type::INTRO
                    }
                    CueKind::Outro if !outro && c.slot.is_none() => {
                        outro = true;
                        cue_type::OUTRO
                    }
                    _ => {
                        drop_loss(
                            report,
                            LossKind::CueKindConverted("section".into()),
                            "extra intro/outro",
                        );
                        continue;
                    }
                };
            }
            ref other => {
                drop_loss(
                    report,
                    LossKind::CueKindConverted(format!("{other:?}")),
                    "cue of a kind Mixxx cannot store",
                );
                continue;
            }
        }
        out.push(row);
    }
    out
}

type CueKey = (i64, i64, i64, i64, String, Option<i64>);

/// True if the track's managed cue rows already equal `rows` (so nothing needs rewriting).
fn same_cues(
    tx: &Transaction<'_>,
    tables: &Tables,
    lib_id: i64,
    rows: &[CueRow],
) -> Result<bool, TruelibError> {
    let list = cue_type::MANAGED
        .iter()
        .map(i64::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let existing = query_rows(
        tx,
        &format!("SELECT * FROM cues WHERE track_id = ?1 AND type IN ({list})"),
        [lib_id],
    )?;
    let mask = |c: i64| c & 0xFF_FFFF;
    let mut old: Vec<CueKey> = existing
        .iter()
        .map(|r| {
            (
                int(r, "type").unwrap_or(0),
                int(r, "position").unwrap_or(-1),
                int(r, "length").unwrap_or(0),
                int(r, "hotcue").unwrap_or(-1),
                schema::txt(r, "label").unwrap_or_default(),
                int(r, "color").map(mask),
            )
        })
        .collect();
    let fallback = tables
        .cues_notnull
        .contains("color")
        .then_some(DEFAULT_CUE_COLOR);
    let mut new: Vec<CueKey> = rows
        .iter()
        .map(|r| {
            (
                r.ty,
                r.pos,
                r.len,
                r.hot,
                r.label.clone(),
                r.color.or(fallback).map(mask),
            )
        })
        .collect();
    old.sort();
    new.sort();
    Ok(old == new)
}

#[allow(clippy::too_many_arguments)]
fn write_cues(
    tx: &Transaction<'_>,
    tables: &Tables,
    track: &Track,
    lib_id: i64,
    is_new: bool,
    create: bool,
    policy: CuePolicy,
    timing: &Timing,
    sr: f64,
    report: &mut WriteReport,
) -> Result<(), TruelibError> {
    if tables.cues.is_empty() {
        if !track.cues.is_empty() {
            report.push_loss(
                Some(track.id),
                None,
                LossKind::FieldUnsupported("cues".into()),
                "database has no cues table",
            );
        }
        return Ok(());
    }
    let mut rows = cue_rows(track, timing, sr, report);
    if !is_new {
        match policy {
            CuePolicy::Skip => return Ok(()),
            CuePolicy::Overwrite => {
                if same_cues(tx, tables, lib_id, &rows)? {
                    return Ok(());
                }
                let list = cue_type::MANAGED
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                tx.execute(
                    &format!("DELETE FROM cues WHERE track_id = ?1 AND type IN ({list})"),
                    [lib_id],
                )?;
            }
            CuePolicy::FillEmpty => {
                let have = query_rows(
                    tx,
                    "SELECT type, hotcue FROM cues WHERE track_id = ?1",
                    [lib_id],
                )?;
                let has = |ty: i64, hot: Option<i64>| {
                    have.iter().any(|r| {
                        int(r, "type") == Some(ty)
                            && hot.is_none_or(|h| int(r, "hotcue") == Some(h))
                    })
                };
                rows.retain(|r| match r.ty {
                    cue_type::HOT_CUE => !has(r.ty, Some(r.hot)),
                    cue_type::LOOP if r.hot >= 0 => !has(r.ty, Some(r.hot)),
                    cue_type::LOOP => !has(r.ty, Some(-1)),
                    ty => !has(ty, None),
                });
            }
        }
    }
    let mut raw: Vec<(i64, i64, i64, i64, String, Option<i64>)> = Vec::new();
    if create {
        if let Some(Json::Array(a)) = track.extras.get("mixxx.raw_cues") {
            for j in a {
                let g = |k: &str| j.get(k).and_then(Json::as_i64);
                raw.push((
                    g("type").unwrap_or(0),
                    j.get("position").and_then(Json::as_f64).unwrap_or(-1.0) as i64,
                    j.get("length").and_then(Json::as_f64).unwrap_or(0.0) as i64,
                    g("hotcue").unwrap_or(-1),
                    j.get("label")
                        .and_then(Json::as_str)
                        .unwrap_or("")
                        .to_string(),
                    g("color"),
                ));
            }
        }
    }
    for r in rows
        .into_iter()
        .map(|r| (r.ty, r.pos, r.len, r.hot, r.label, r.color))
        .chain(raw)
    {
        let mut v = Vals::new(&tables.cues);
        v.put("track_id", lib_id);
        v.put("type", r.0);
        v.put("position", r.1);
        v.put("length", r.2);
        v.put("hotcue", r.3);
        v.put("label", r.4);
        match r.5 {
            Some(c) => v.put("color", c),
            None if tables.cues_notnull.contains("color") => v.put("color", DEFAULT_CUE_COLOR),
            None => v.put("color", Value::Null),
        }
        v.put("source", 2i64);
        insert(tx, "cues", &v)?;
    }
    Ok(())
}

fn write_playlists(
    tx: &Transaction<'_>,
    tables: &Tables,
    lib: &Library,
    db_ids: &[Option<i64>],
    opts: &WriteOptions,
    report: &mut WriteReport,
) -> Result<(), TruelibError> {
    let mut claimed_pl: HashSet<i64> = HashSet::new();
    let mut claimed_cr: HashSet<i64> = HashSet::new();
    let mut crate_names: HashSet<String> = HashSet::new();
    let mut warned_folders = false;
    let has_pl = !tables.playlists.is_empty() && !tables.playlist_tracks.is_empty();
    let has_cr = !tables.crates.is_empty() && table_exists(tx, "crate_tracks")?;

    for (path, node) in lib.all_playlists_flat() {
        let leaf = node.name();
        let name = if path.is_empty() {
            leaf.to_string()
        } else {
            if !warned_folders {
                warned_folders = true;
                report.push_loss(
                    None,
                    None,
                    LossKind::FieldUnsupported("playlist folders".into()),
                    "Mixxx has no folders: written as `Folder / Playlist` names",
                );
            }
            format!("{}{FOLDER_SEPARATOR}{leaf}", path.join(FOLDER_SEPARATOR))
        };
        let entries: &[truelib_model::TrackId] = match node {
            Node::Smart { materialized, .. } => {
                report.push_loss(
                    None,
                    Some(name.clone()),
                    LossKind::SmartPlaylistMaterialized,
                    "smart playlist written as a plain playlist",
                );
                materialized
            }
            other => other.track_ids(),
        };
        let ids: Vec<i64> = entries
            .iter()
            .filter_map(|e| db_ids.get(e.index()).copied().flatten())
            .collect();
        let is_crate = node
            .extras()
            .get("mixxx.kind")
            .and_then(Json::as_str)
            .is_some_and(|k| k == "crate");

        if is_crate && has_cr {
            if !crate_names.insert(name.clone()) {
                report.push_loss(
                    None,
                    Some(name),
                    LossKind::FieldUnsupported("duplicate crate name".into()),
                    "crate names are unique in Mixxx; duplicate skipped",
                );
                continue;
            }
            let found: Option<i64> = tx
                .query_row("SELECT id FROM crates WHERE name = ?1", [&name], |r| {
                    r.get(0)
                })
                .optional()?;
            let id = match found {
                Some(i) => i,
                None => {
                    let mut v = Vals::new(&tables.crates);
                    v.put("name", name.clone());
                    insert(tx, "crates", &v)?
                }
            };
            claimed_cr.insert(id);
            tx.execute("DELETE FROM crate_tracks WHERE crate_id = ?1", [id])?;
            let mut seen = HashSet::new();
            for t in ids {
                if seen.insert(t) {
                    tx.execute(
                        "INSERT INTO crate_tracks (crate_id, track_id) VALUES (?1, ?2)",
                        [id, t],
                    )?;
                } else {
                    report.push_loss(
                        None,
                        Some(name.clone()),
                        LossKind::FieldUnsupported("duplicate crate entry".into()),
                        "a track can be in a crate once",
                    );
                }
            }
            if tables.crates.contains("count") {
                tx.execute(
                    "UPDATE crates SET count = (SELECT COUNT(*) FROM crate_tracks WHERE crate_id = ?1) WHERE id = ?1",
                    [id],
                )?;
            }
            report.playlists_written += 1;
        } else if has_pl {
            let hidden_clause = if tables.playlists.contains("hidden") {
                " AND COALESCE(hidden, 0) = 0"
            } else {
                ""
            };
            let candidates = query_rows(
                tx,
                &format!("SELECT id FROM Playlists WHERE name = ?1{hidden_clause} ORDER BY id"),
                [&name],
            )?;
            let found = candidates
                .iter()
                .filter_map(|r| int(r, "id"))
                .find(|i| !claimed_pl.contains(i));
            let id = match found {
                Some(i) => i,
                None => {
                    let mut v = Vals::new(&tables.playlists);
                    v.put("name", name.clone());
                    let next: i64 = tx.query_row(
                        "SELECT COALESCE(MAX(position), 0) + 1 FROM Playlists",
                        [],
                        |r| r.get(0),
                    )?;
                    v.put("position", next);
                    v.put("hidden", 0i64);
                    v.put("locked", 0i64);
                    insert(tx, "Playlists", &v)?
                }
            };
            claimed_pl.insert(id);
            tx.execute("DELETE FROM PlaylistTracks WHERE playlist_id = ?1", [id])?;
            for (i, t) in ids.iter().enumerate() {
                let mut v = Vals::new(&tables.playlist_tracks);
                v.put("playlist_id", id);
                v.put("track_id", *t);
                v.put("position", i as i64 + 1);
                insert(tx, "PlaylistTracks", &v)?;
            }
            report.playlists_written += 1;
        } else {
            report.push_loss(
                None,
                Some(name),
                LossKind::FieldUnsupported("playlists".into()),
                "database has no playlist tables",
            );
        }
    }

    if opts.mode == WriteMode::Replace {
        if has_pl {
            let hidden_clause = if tables.playlists.contains("hidden") {
                " WHERE COALESCE(hidden, 0) = 0"
            } else {
                ""
            };
            let all = query_rows(tx, &format!("SELECT id FROM Playlists{hidden_clause}"), [])?;
            for id in all.iter().filter_map(|r| int(r, "id")) {
                if !claimed_pl.contains(&id) {
                    tx.execute("DELETE FROM PlaylistTracks WHERE playlist_id = ?1", [id])?;
                    tx.execute("DELETE FROM Playlists WHERE id = ?1", [id])?;
                }
            }
        }
        if has_cr {
            let all = query_rows(tx, "SELECT id FROM crates", [])?;
            for id in all.iter().filter_map(|r| int(r, "id")) {
                if !claimed_cr.contains(&id) {
                    tx.execute("DELETE FROM crate_tracks WHERE crate_id = ?1", [id])?;
                    tx.execute("DELETE FROM crates WHERE id = ?1", [id])?;
                }
            }
        }
    }
    Ok(())
}
