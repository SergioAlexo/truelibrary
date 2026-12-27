//! Writing `mixxxdb.sqlite` (fresh database or upsert into an existing one).

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::types::Value;
use rusqlite::{params_from_iter, Connection, OpenFlags, OptionalExtension, Transaction};
use serde_json::Value as Json;
use truelib_core::io::with_sqlite_tx_conn;
use truelib_core::{CuePolicy, LossKind, TruelibError, WriteMode, WriteOptions, WriteReport};
use truelib_model::{BeatGrid, Cue, CueKind, FormatId, Library, Ms, Node, Track};
use truelib_paths::{mixxx as path_enc, CanonicalPath, PathStyle};
use truelib_timing::ProbeCache;

use crate::common::{
    cue_type, format_datetime, format_datetime_added, key_id, key_text, leading_number,
    ms_to_samples, parse_datetime, Timing, DEFAULT_CUE_COLOR, HOT_CUES,
};
use crate::proto;
use crate::reader::{row_grid, row_key};
use crate::schema::{
    self, blob, columns, int, query_rows, real, table_exists, txt, Row, CREATE_SETTINGS, DDL,
    SUPPORTED_DB_VERSIONS,
};

const FALLBACK_SAMPLE_RATE: f64 = 44_100.0;
/// How long to wait for a database another process has locked.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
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
        conn.pragma_update(None, "foreign_keys", false)?;
        conn.execute_batch(DDL)?;
        let report = with_sqlite_tx_conn(&mut conn, |tx| {
            for (name, value) in CREATE_SETTINGS {
                tx.execute(
                    "INSERT INTO settings (name, value) VALUES (?1, ?2)",
                    rusqlite::params![name, value.to_string()],
                )?;
            }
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

/// Opens an existing database for writing.
///
/// Foreign keys are off: real databases declare references to a table that no longer exists
/// (`library_old`) and from `library.location` (an id) to `track_locations.location` (a path),
/// so with enforcement on, which is the default of our SQLite build, every insert fails.
fn open_rw(db: &Path) -> Result<Connection, TruelibError> {
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    conn.pragma_update(None, "foreign_keys", false)?;
    Ok(conn)
}

fn upsert(lib: &Library, target: &Path, opts: &WriteOptions) -> Result<WriteReport, TruelibError> {
    if !target.is_file() {
        return Err(TruelibError::NotFound(format!(
            "Mixxx database {} (use mode Create for a new one)",
            target.display()
        )));
    }
    let run = |db: &Path| -> Result<WriteReport, TruelibError> {
        let mut conn = open_rw(db)?;
        with_sqlite_tx_conn(&mut conn, |tx| {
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

/// True if a column holding `old` already says `new`. Numbers compare by value: durations and
/// tempos go through a unit conversion, so the last bits may differ.
fn same_value(old: Option<&Value>, new: &Value) -> bool {
    let num = |v: &Value| match v {
        Value::Integer(i) => Some(*i as f64),
        Value::Real(f) => Some(*f),
        _ => None,
    };
    match (old, new) {
        (Some(Value::Integer(a)), Value::Integer(b)) => a == b,
        (Some(a), b) => match (num(a), num(b)) {
            (Some(a), Some(b)) => (a - b).abs() < 1e-6,
            _ => a == b,
        },
        (None, _) => false,
    }
}

/// Updates the columns of row `id` that differ from `old`; writes nothing if none do.
fn update(
    tx: &Transaction<'_>,
    table: &str,
    id: i64,
    old: &Row,
    vals: &mut Vals<'_>,
) -> Result<(), TruelibError> {
    vals.v.retain(|(k, v)| !same_value(old.get(*k), v));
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
    let mut hidden: HashSet<i64> = HashSet::new();
    if tables.library.contains("mixxx_deleted") {
        let rows = query_rows(tx, "SELECT id FROM library WHERE mixxx_deleted = 1", [])?;
        hidden.extend(rows.iter().filter_map(|r| int(r, "id")));
    }
    let mut index = Index::load(tx)?;
    let mut db_ids: Vec<Option<i64>> = vec![None; lib.tracks.len()];
    let mut seen_ids: HashSet<i64> = HashSet::new();

    for (idx, track) in lib.tracks.iter().enumerate() {
        if let Some(id) = write_track(
            tx,
            &tables,
            track,
            opts,
            create,
            &cache,
            &mut index,
            &mut report,
        )? {
            db_ids[idx] = Some(id);
            seen_ids.insert(id);
            report.tracks_written += 1;
        }
    }

    if opts.mode == WriteMode::Replace && tables.library.contains("mixxx_deleted") {
        let visible = query_rows(
            tx,
            "SELECT id FROM library WHERE COALESCE(mixxx_deleted, 0) = 0",
            [],
        )?;
        let visible = visible.iter().filter_map(|r| int(r, "id"));
        for id in visible.filter(|i| !seen_ids.contains(i)) {
            tx.execute("UPDATE library SET mixxx_deleted = 1 WHERE id = ?1", [id])?;
        }
    }

    hidden.retain(|id| !seen_ids.contains(id));
    write_playlists(tx, &tables, lib, &db_ids, &hidden, opts, &mut report)?;
    Ok(report)
}

/// Finds existing tracks by path. Real databases index neither the case-insensitive path nor
/// `library.location`, so a query per track would scan both tables every time.
#[derive(Default)]
struct Index {
    exact: HashMap<String, i64>,
    /// By `CanonicalPath::match_key`, which also equates composed and decomposed Unicode:
    /// real libraries hold both, while model paths are always composed. The first row wins.
    canonical: HashMap<String, i64>,
    /// `track_locations.id` -> `library.id`.
    library: HashMap<i64, i64>,
}

impl Index {
    fn load(tx: &Transaction<'_>) -> Result<Self, TruelibError> {
        let mut index = Index::default();
        for r in query_rows(
            tx,
            "SELECT id, location FROM track_locations ORDER BY id",
            [],
        )? {
            if let (Some(id), Some(l)) = (int(&r, "id"), txt(&r, "location")) {
                index.add_location(id, &l);
            }
        }
        for r in query_rows(tx, "SELECT id, location FROM library ORDER BY id", [])? {
            if let (Some(id), Some(l)) = (int(&r, "id"), int(&r, "location")) {
                index.library.entry(l).or_insert(id);
            }
        }
        Ok(index)
    }

    fn add_location(&mut self, id: i64, location: &str) {
        self.exact.entry(location.to_string()).or_insert(id);
        if let Ok(p) = path_enc::decode(location) {
            self.canonical.entry(p.match_key()).or_insert(id);
        }
    }

    fn location(&self, location: &str, path: &CanonicalPath) -> Option<i64> {
        self.exact
            .get(location)
            .or_else(|| self.canonical.get(&path.match_key()))
            .copied()
    }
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
    index: &mut Index,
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
    let loc_id = index.location(&loc_str, &cp);
    let existing = match loc_id.and_then(|l| index.library.get(&l)) {
        Some(id) => query_rows(tx, "SELECT * FROM library WHERE id = ?1", [id])?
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
            // A track that was missing and is back.
            if track.location.path.is_file() {
                lv.put("fs_deleted", 0i64);
            }
            let old = query_rows(tx, "SELECT * FROM track_locations WHERE id = ?1", [l])?;
            update(
                tx,
                "track_locations",
                l,
                old.first().unwrap_or(&Row::new()),
                &mut lv,
            )?;
            l
        }
        None => {
            // Mixxx opens the file by this string, so spell the names as the disk does.
            let disk = cp.to_disk_path();
            if disk == cp.to_path_buf() {
                lv.put("location", loc_str.clone());
                lv.put("filename", cp.file_name().unwrap_or_default().to_string());
                if let Some(dir) = cp.parent() {
                    lv.put("directory", path_enc::encode(&dir));
                }
            } else {
                let slashes = |p: &Path| {
                    let s = p.to_string_lossy();
                    if cp.style() == PathStyle::Windows {
                        s.replace('\\', "/")
                    } else {
                        s.into_owned()
                    }
                };
                lv.put("location", slashes(&disk));
                if let Some(name) = disk.file_name() {
                    lv.put("filename", name.to_string_lossy().into_owned());
                }
                if let Some(dir) = disk.parent() {
                    lv.put("directory", slashes(dir));
                }
            }
            lv.put("fs_deleted", 0i64);
            lv.put("needs_verification", 0i64);
            let l = insert(tx, "track_locations", &lv)?;
            index.add_location(l, &loc_str);
            l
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
    // Columns holding more than the model does (`2015-02-24`, `3/12`, milliseconds) are only
    // written when the part we know changed.
    let old_text = |k: &str| existing.as_ref().and_then(|r| txt(r, k));
    let old_number = |k: &str, len| old_text(k).and_then(|s| leading_number(&s, len));
    let old_date = |k: &str| {
        old_text(k)
            .and_then(|s| parse_datetime(&s))
            .map(|d| d.timestamp())
    };
    let year = tg
        .year
        .filter(|y| old_number("year", 4) != Some(i64::from(*y)));
    v.put_opt("year", year.map(|y| y.to_string()));
    let track_no = tg
        .track_no
        .filter(|n| old_number("tracknumber", 9) != Some(i64::from(*n)));
    v.put_opt("tracknumber", track_no.map(|n| n.to_string()));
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
        v.put("played", 0i64);
    }
    v.put_opt("bpm", track.bpm);
    if let Some(k) = track.key {
        // The key is stored three times: text, id and the `keys` blob. They must agree.
        let (id, text) = (key_id(k), key_text(k));
        let blob_id = existing
            .as_ref()
            .and_then(|r| blob(r, "keys"))
            .and_then(|b| proto::decode_keymap_id(&b));
        let same = existing.as_ref().and_then(row_key) == Some(k);
        if !same || blob_id.is_some_and(|b| b != id) {
            v.put("keys_version", "KeyMap-1.0".to_string());
            v.put("keys_sub_version", Value::Null);
            v.put("keys", Value::Blob(proto::encode_keymap(id, &text)));
            v.put("key", text);
            v.put("key_id", id);
        }
    }
    v.put_opt("rating", track.rating.map(i64::from));
    v.put_opt("timesplayed", track.play_count.map(i64::from));
    v.put_opt(
        "color",
        track.color.as_ref().map(|c| i64::from(c.rgb.to_u32())),
    );
    let added = track
        .date_added
        .filter(|d| old_date("datetime_added") != Some(d.timestamp()));
    v.put_opt("datetime_added", added.map(format_datetime_added));
    let played = track
        .last_played
        .filter(|d| old_date("last_played_at") != Some(d.timestamp()));
    v.put_opt("last_played_at", played.map(format_datetime));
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
    let old_grid = existing.as_ref().and_then(|r| row_grid(r, &timing, sr));
    match &track.grid {
        Some(g) if old_grid.is_some_and(|old| same_grid(&old, g, track.file.duration_ms, sr)) => {}
        Some(g) if beat_map(g, track.file.duration_ms, &timing, sr).is_some() => {
            let frames = beat_map(g, track.file.duration_ms, &timing, sr).unwrap_or_default();
            v.put("beats_version", "BeatMap-1.0".to_string());
            v.put("beats_sub_version", String::new());
            v.put("beats", Value::Blob(proto::encode_beatmap(&frames)));
        }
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
            // An anchor before the start of the file moves on by whole bars.
            let bar = 4.0 * m.beat_len();
            let mut native = timing.to_native(m.pos);
            if native < 0.0 && bar.is_finite() && bar > 0.0 {
                native += (-native / bar).ceil() * bar;
            }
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
            update(tx, "library", id, r, &mut v)?;
            (id, false)
        }
        None => {
            let id = insert(tx, "library", &v)?;
            index.library.insert(loc_id, id);
            (id, true)
        }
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

/// Every beat (frames) of a grid whose tempo changes; `None` if one anchor and BPM say it all or
/// the beats cannot be listed. Beats before the start of the file are left out.
fn beat_map(g: &BeatGrid, duration: Option<Ms>, timing: &Timing, sr: f64) -> Option<Vec<u32>> {
    if g.is_constant(truelib_model::BPM_TOLERANCE) {
        return None;
    }
    let mut frames: Vec<u32> = g
        .beat_positions(duration.filter(|d| d.0.is_finite())?)
        .into_iter()
        .map(|p| (timing.to_native(p) * sr / 1000.0).round())
        .filter(|f| (0.0..=f64::from(i32::MAX)).contains(f))
        .map(|f| f as u32)
        .collect();
    frames.dedup();
    (frames.len() > 1).then_some(frames)
}

/// True if the stored grid already says `new`, to within one frame, or beat by beat to within
/// the timing tolerance if either has several markers.
fn same_grid(old: &BeatGrid, new: &BeatGrid, duration: Option<Ms>, sr: f64) -> bool {
    let frame_ms = 1000.0 / sr;
    if new.markers.len() > 1 || old.markers.len() > 1 {
        return duration.is_some_and(|d| {
            d.0.is_finite() && new.same_beats(old, d, truelib_model::TIMING_TOLERANCE_MS)
        });
    }
    new.markers.len() == old.markers.len()
        && !new.markers.is_empty()
        && old
            .markers
            .iter()
            .zip(&new.markers)
            .all(|(a, b)| (a.bpm - b.bpm).abs() < 1e-6 && (a.pos.0 - b.pos.0).abs() <= frame_ms)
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
    // Negative positions mean "not set" in Mixxx, so a cue in the first milliseconds of a file
    // that the timing correction moves before the start goes to the start.
    let pos = |ms: f64| ms_to_samples(timing.to_native(truelib_model::Ms(ms)).max(0.0), sr);
    for c in cues {
        if c.start.0 >= 0.0 && timing.to_native(c.start) < -truelib_model::TIMING_TOLERANCE_MS {
            report.push_loss(
                tid,
                None,
                LossKind::PositionClamped,
                format!("cue at {:.0} ms moved to the start of the file", c.start.0),
            );
        }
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

/// A cue row already in the database.
struct OldCue {
    id: i64,
    ty: i64,
    pos: f64,
    len: f64,
    hot: i64,
    label: String,
    color: Option<i64>,
}

impl OldCue {
    /// True if `new` says the same. Mixxx stores fractional positions; ours are whole frames,
    /// so anything within one frame (two samples) is the same place.
    fn matches(&self, new: &CueRow, fallback_color: Option<i64>) -> bool {
        const FRAME: f64 = 2.0;
        let mask = |c: i64| c & 0xFF_FFFF;
        self.ty == new.ty
            && self.hot == new.hot
            && (self.pos - new.pos as f64).abs() <= FRAME
            && (self.len - new.len as f64).abs() <= FRAME
            && self.label == new.label
            && self.color.map(mask) == new.color.or(fallback_color).map(mask)
    }
}

/// The cue rows an overwrite may replace. Mixxx stores its automatic intro as a start without
/// a length and the outro as an end without a start; the model cannot express either, so
/// those rows are only replaced when the source brings its own intro or outro.
fn replaceable_cues(
    tx: &Transaction<'_>,
    lib_id: i64,
    rows: &[CueRow],
) -> Result<Vec<OldCue>, TruelibError> {
    let existing = query_rows(
        tx,
        "SELECT * FROM cues WHERE track_id = ?1 ORDER BY id",
        [lib_id],
    )?;
    Ok(existing
        .iter()
        .filter_map(|r| {
            Some(OldCue {
                id: int(r, "id")?,
                ty: int(r, "type").unwrap_or(0),
                pos: real(r, "position").unwrap_or(-1.0),
                len: real(r, "length").unwrap_or(0.0),
                hot: int(r, "hotcue").unwrap_or(-1),
                label: txt(r, "label").unwrap_or_default(),
                color: int(r, "color"),
            })
        })
        .filter(|c| match c.ty {
            cue_type::INTRO | cue_type::OUTRO => {
                (c.pos >= 0.0 && c.len > 0.0) || rows.iter().any(|r| r.ty == c.ty)
            }
            ty => cue_type::MANAGED.contains(&ty),
        })
        .collect())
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
                // Rows that already say the same stay as they are.
                let fallback = tables
                    .cues_notnull
                    .contains("color")
                    .then_some(i64::from(DEFAULT_CUE_COLOR.to_u32()));
                for old in replaceable_cues(tx, lib_id, &rows)? {
                    match rows.iter().position(|r| old.matches(r, fallback)) {
                        Some(i) => {
                            rows.remove(i);
                        }
                        None => {
                            tx.execute("DELETE FROM cues WHERE id = ?1", [old.id])?;
                        }
                    }
                }
            }
            CuePolicy::FillEmpty => {
                let have = query_rows(
                    tx,
                    "SELECT type, hotcue FROM cues WHERE track_id = ?1",
                    [lib_id],
                )?;
                // Hot cues and hot loops share the slots.
                rows.retain(|new| {
                    !have.iter().any(|old| {
                        let hot = int(old, "hotcue").unwrap_or(-1);
                        if new.hot >= 0 {
                            hot == new.hot
                        } else {
                            hot < 0 && int(old, "type") == Some(new.ty)
                        }
                    })
                });
            }
        }
    }
    let mut raw: Vec<(i64, Value, Value, i64, String, Option<i64>)> = Vec::new();
    if create {
        if let Some(Json::Array(a)) = track.extras.get("mixxx.raw_cues") {
            for j in a {
                let g = |k: &str| j.get(k).and_then(Json::as_i64);
                let samples = |k: &str, default: f64| {
                    let f = j.get(k).and_then(Json::as_f64).unwrap_or(default);
                    if f.fract() == 0.0 {
                        Value::Integer(f as i64)
                    } else {
                        Value::Real(f)
                    }
                };
                raw.push((
                    g("type").unwrap_or(0),
                    samples("position", -1.0),
                    samples("length", 0.0),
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
        .map(|r| {
            let (pos, len) = (Value::Integer(r.pos), Value::Integer(r.len));
            (r.ty, pos, len, r.hot, r.label, r.color)
        })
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
            None if tables.cues_notnull.contains("color") => {
                v.put("color", i64::from(DEFAULT_CUE_COLOR.to_u32()));
            }
            None => v.put("color", Value::Null),
        }
        v.put("source", 2i64);
        insert(tx, "cues", &v)?;
    }
    if tables.library.contains("cuepoint") {
        // Mixxx stores the main cue here as well; in real databases the two always agree.
        tx.execute(
            "UPDATE library SET cuepoint = m.position FROM \
             (SELECT position FROM cues WHERE track_id = ?1 AND type = ?2 AND position >= 0 \
              ORDER BY id LIMIT 1) AS m \
             WHERE library.id = ?1 AND cuepoint IS NOT m.position",
            [lib_id, cue_type::MAIN_CUE],
        )?;
    }
    Ok(())
}

/// Makes playlist `id` hold `ids` in order; returns whether anything had to change. Entries of
/// tracks hidden in Mixxx, which the reader does not report, are kept at the end; entries that
/// stay keep the date they were added.
fn write_entries(
    tx: &Transaction<'_>,
    tables: &Tables,
    id: i64,
    ids: &[i64],
    hidden: &HashSet<i64>,
    now: &str,
) -> Result<bool, TruelibError> {
    let rows = query_rows(
        tx,
        "SELECT * FROM PlaylistTracks WHERE playlist_id = ?1 ORDER BY position, id",
        [id],
    )?;
    let old: Vec<i64> = rows.iter().filter_map(|r| int(r, "track_id")).collect();
    let (old_hidden, old_visible): (Vec<i64>, Vec<i64>) =
        old.into_iter().partition(|t| hidden.contains(t));
    if old_visible == ids {
        return Ok(false);
    }
    let mut dates: HashMap<i64, VecDeque<Value>> = HashMap::new();
    for r in &rows {
        if let (Some(t), Some(d)) = (int(r, "track_id"), r.get("pl_datetime_added")) {
            dates.entry(t).or_default().push_back(d.clone());
        }
    }
    tx.execute("DELETE FROM PlaylistTracks WHERE playlist_id = ?1", [id])?;
    for (i, t) in ids.iter().chain(&old_hidden).enumerate() {
        let added = dates.get_mut(t).and_then(VecDeque::pop_front);
        let mut v = Vals::new(&tables.playlist_tracks);
        v.put("playlist_id", id);
        v.put("track_id", *t);
        v.put("position", i as i64 + 1);
        v.put(
            "pl_datetime_added",
            added.unwrap_or_else(|| Value::Text(now.into())),
        );
        insert(tx, "PlaylistTracks", &v)?;
    }
    Ok(true)
}

fn write_playlists(
    tx: &Transaction<'_>,
    tables: &Tables,
    lib: &Library,
    db_ids: &[Option<i64>],
    hidden: &HashSet<i64>,
    opts: &WriteOptions,
    report: &mut WriteReport,
) -> Result<(), TruelibError> {
    let mut claimed_pl: HashSet<i64> = HashSet::new();
    let mut claimed_cr: HashSet<i64> = HashSet::new();
    let mut crate_names: HashSet<String> = HashSet::new();
    let mut warned_folders = false;
    let now = format_datetime(chrono::Utc::now());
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
            let old: HashSet<i64> = query_rows(
                tx,
                "SELECT track_id FROM crate_tracks WHERE crate_id = ?1",
                [id],
            )?
            .iter()
            .filter_map(|r| int(r, "track_id"))
            .collect();
            let mut seen = HashSet::new();
            let mut changed = false;
            for t in ids {
                if seen.insert(t) {
                    if !old.contains(&t) {
                        changed = true;
                        tx.execute(
                            "INSERT INTO crate_tracks (crate_id, track_id) VALUES (?1, ?2)",
                            [id, t],
                        )?;
                    }
                } else {
                    report.push_loss(
                        None,
                        Some(name.clone()),
                        LossKind::FieldUnsupported("duplicate crate entry".into()),
                        "a track can be in a crate once",
                    );
                }
            }
            for t in old
                .iter()
                .filter(|t| !seen.contains(t) && !hidden.contains(t))
            {
                changed = true;
                tx.execute(
                    "DELETE FROM crate_tracks WHERE crate_id = ?1 AND track_id = ?2",
                    [id, *t],
                )?;
            }
            if changed && tables.crates.contains("count") {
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
                    v.put("date_created", now.clone());
                    v.put("date_modified", now.clone());
                    insert(tx, "Playlists", &v)?
                }
            };
            claimed_pl.insert(id);
            if write_entries(tx, tables, id, &ids, hidden, &now)? && found.is_some() {
                let mut v = Vals::new(&tables.playlists);
                v.put("date_modified", now.clone());
                update(tx, "Playlists", id, &Row::new(), &mut v)?;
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

    // Crates always read back after the playlists, whatever order the source had.
    if has_cr {
        let crates: i64 = tx.query_row("SELECT COUNT(*) FROM crates", [], |r| r.get(0))?;
        report.unordered_playlists = crates > 0;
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
