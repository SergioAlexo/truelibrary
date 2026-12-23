//! Writing a canonical library into an Engine Library (`Database2/m.db`).
//!
//! `Create` builds a fresh database from the built-in template next to the target and renames
//! it into place; `Upsert` / `Replace` modify the existing database inside one
//! `BEGIN IMMEDIATE` transaction. Unknown columns, rows and tables are never touched, except
//! that `Replace` deletes tracks and playlists that are not in the library.

use crate::blob::{self, BeatData, QuickCues, RawCue, RawLoop, TrackData};
use crate::conv::{color_to_argb, grid_from_raw, grid_to_raw, key_to_engine};
use crate::db::{
    insert, int, order_chain, q, rows, sql_err, text, update, PerfLoc, Schema, TEMPLATE_DDL,
    TEMPLATE_VERSION,
};
use crate::reader::{
    existing_quick_cues, Perf, DEFAULT_SAMPLE_RATE, LOCAL_COLUMNS, MODELLED_COLUMNS,
};
use crate::{resolve_dirs, Timing};
use base64::Engine as _;
use rusqlite::types::Value;
use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use truelib_core::io::{with_sqlite_tx, with_sqlite_tx_conn};
use truelib_core::{
    CuePolicy, Location, LossKind, TruelibError, WriteMode, WriteOptions, WriteReport,
};
use truelib_model::{BeatGrid, Cue, CueKind, FormatId, Library, Ms, Node, Track, TrackId};
use truelib_paths::{engine as engine_path, CanonicalPath};
use truelib_timing::ProbeCache;

/// Maximum cue label length in characters (a label has a one byte length prefix).
const MAX_LABEL_CHARS: usize = 63;

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// Deterministic library UUID derived from the library folder.
fn uuid_for(dir: &Path) -> String {
    let h = Sha256::digest(dir.to_string_lossy().as_bytes());
    let x: String = h.iter().take(16).map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &x[0..8],
        &x[8..12],
        &x[12..16],
        &x[16..20],
        &x[20..32]
    )
}

pub(crate) fn write(
    lib: &Library,
    loc: &Location,
    opts: &WriteOptions,
) -> Result<WriteReport, TruelibError> {
    let dirs = resolve_dirs(loc);
    let db_dir = dirs.db.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut report = WriteReport::default();
    let ctx = Ctx::new(&dirs.lib_dir)?;
    match opts.mode {
        WriteMode::Create => {
            // Create must never silently replace an existing library (safety audit T28).
            if dirs.db.exists() {
                return Err(TruelibError::Other(format!(
                    "{} already exists; Create would overwrite an Engine library \
                     (use --mode upsert or replace)",
                    dirs.db.display()
                )));
            }
            let scratch = if opts.dry_run {
                std::env::temp_dir().join(format!("truelib-engine-dry-{}.db", std::process::id()))
            } else {
                std::fs::create_dir_all(&db_dir)?;
                db_dir.join(format!("m.db.{}.truelib-tmp", std::process::id()))
            };
            let _ = std::fs::remove_file(&scratch);
            let result = build_new(&scratch, &dirs.lib_dir, lib, opts, &ctx, &mut report);
            if let Err(e) = result {
                let _ = std::fs::remove_file(&scratch);
                return Err(e);
            }
            if opts.dry_run {
                let _ = std::fs::remove_file(&scratch);
            } else {
                for ext in ["m.db-wal", "m.db-shm", "m.db-journal"] {
                    let _ = std::fs::remove_file(db_dir.join(ext));
                }
                std::fs::rename(&scratch, &dirs.db).inspect_err(|_| {
                    let _ = std::fs::remove_file(&scratch);
                })?;
                report.files_written.push(dirs.db.clone());
            }
        }
        WriteMode::Upsert | WriteMode::Replace => {
            if !dirs.db.is_file() {
                return Err(TruelibError::NotFound(format!(
                    "Engine database {} (use mode create to start a new library)",
                    dirs.db.display()
                )));
            }
            if opts.dry_run {
                let scratch = std::env::temp_dir()
                    .join(format!("truelib-engine-dry-{}.db", std::process::id()));
                std::fs::copy(&dirs.db, &scratch)?;
                let r = with_sqlite_tx(&scratch, |tx| apply(tx, lib, opts, &ctx, &mut report));
                let _ = std::fs::remove_file(&scratch);
                r?;
            } else {
                with_sqlite_tx(&dirs.db, |tx| apply(tx, lib, opts, &ctx, &mut report))?;
                report.files_written.push(dirs.db.clone());
            }
        }
    }
    Ok(report)
}

/// Creates a new database at `path` from the template and fills it.
fn build_new(
    path: &Path,
    lib_dir: &Path,
    lib: &Library,
    opts: &WriteOptions,
    ctx: &Ctx,
    report: &mut WriteReport,
) -> Result<(), TruelibError> {
    let mut conn = Connection::open(path).map_err(sql_err)?;
    conn.execute_batch(TEMPLATE_DDL).map_err(sql_err)?;
    conn.execute(
        "INSERT INTO Information (uuid, schemaVersionMajor, schemaVersionMinor, \
         schemaVersionPatch, currentPlayedIndicator, lastRekordBoxLibraryImportReadCounter) \
         VALUES (?1, ?2, ?3, ?4, 0, 0)",
        params![
            uuid_for(lib_dir),
            TEMPLATE_VERSION.0,
            TEMPLATE_VERSION.1,
            TEMPLATE_VERSION.2
        ],
    )
    .map_err(sql_err)?;
    // Mode is irrelevant for an empty database; Overwrite semantics apply.
    let opts = WriteOptions {
        cue_policy: CuePolicy::Overwrite,
        ..opts.clone()
    };
    with_sqlite_tx_conn(&mut conn, |tx| apply(tx, lib, &opts, ctx, report))?;
    conn.close().map_err(|(_, e)| sql_err(e))?;
    Ok(())
}

struct Ctx {
    lib_dir: CanonicalPath,
    cache: ProbeCache,
}

impl Ctx {
    fn new(dir: &Path) -> Result<Ctx, TruelibError> {
        Ok(Ctx {
            lib_dir: CanonicalPath::from_path(dir)
                .map_err(|e| TruelibError::Other(format!("Engine library path: {e}")))?,
            cache: ProbeCache::new(),
        })
    }
}

/// Blobs to store for one track; `None` = leave what is stored.
#[derive(Default)]
struct PerfOut {
    track_data: Option<Vec<u8>>,
    beat_data: Option<Vec<u8>>,
    quick_cues: Option<Vec<u8>>,
    loops: Option<Vec<u8>>,
    overview: Option<Vec<u8>>,
}

impl PerfOut {
    fn values(&self) -> Vec<(&'static str, Value)> {
        let mut v = Vec::new();
        for (n, b) in [
            ("trackData", &self.track_data),
            ("beatData", &self.beat_data),
            ("quickCues", &self.quick_cues),
            ("loops", &self.loops),
            ("overviewWaveFormData", &self.overview),
        ] {
            if let Some(b) = b {
                v.push((n, Value::Blob(b.clone())));
            }
        }
        v
    }
}

fn load_perf_one(tx: &Connection, schema: &Schema, id: i64) -> Result<Option<Perf>, TruelibError> {
    let sql = match &schema.perf {
        PerfLoc::Inline => "SELECT * FROM Track WHERE id = ?1".to_string(),
        PerfLoc::Table { key } => format!("SELECT * FROM PerformanceData WHERE {} = ?1", q(key)),
        PerfLoc::None => return Ok(None),
    };
    Ok(rows(tx, &sql, &[Value::Integer(id)])?
        .first()
        .map(Perf::from_row))
}

fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.01
}

fn quick_cues_equal(a: &QuickCues, b: &QuickCues) -> bool {
    let get = |q: &QuickCues, i: usize| q.cues.get(i).cloned().unwrap_or_else(RawCue::unset);
    (0..8).all(|i| {
        let (x, y) = (get(a, i), get(b, i));
        same(x.pos, y.pos) && x.label == y.label && (!x.is_set() || x.color == y.color)
    })
}

fn loops_equal(a: &[RawLoop], b: &[RawLoop]) -> bool {
    let get = |l: &[RawLoop], i: usize| l.get(i).cloned().unwrap_or_else(RawLoop::unset);
    (0..8).all(|i| {
        let (x, y) = (get(a, i), get(b, i));
        x.is_set() == y.is_set()
            && (!x.is_set()
                || (same(x.start, y.start)
                    && same(x.end, y.end)
                    && x.label == y.label
                    && x.color == y.color))
    })
}

fn grids_equal(a: &BeatGrid, b: &BeatGrid) -> bool {
    a.markers.len() == b.markers.len()
        && a.markers.iter().zip(&b.markers).all(|(x, y)| {
            x.pos.approx_eq(y.pos, 0.01)
                && (x.bpm - y.bpm).abs() < 1e-6
                && x.beat_in_bar == y.beat_in_bar
        })
}

/// Everything needed to write one track's performance data.
struct TrackPerf<'a> {
    t: &'a Track,
    timing: &'a Timing,
    existing: Option<&'a Perf>,
    is_new: bool,
    policy: CuePolicy,
}

fn perf_for(tp: &TrackPerf<'_>, report: &mut WriteReport) -> PerfOut {
    let TrackPerf {
        t,
        timing,
        existing,
        is_new,
        policy,
    } = tp;
    let mut out = PerfOut::default();
    let ex_td = existing
        .and_then(|p| p.track_data.as_deref())
        .and_then(blob::decode_track_data);
    let ex_bd = existing
        .and_then(|p| p.beat_data.as_deref())
        .and_then(blob::decode_beat_data);
    let extra_f = |k: &str| t.extras.get(k).and_then(serde_json::Value::as_f64);
    let sr = timing
        .sample_rate()
        .or_else(|| ex_td.as_ref().map(|d| d.sample_rate))
        .or_else(|| ex_bd.as_ref().map(|d| d.sample_rate))
        .or_else(|| extra_f("engine.sample_rate"))
        .or_else(|| t.file.sample_rate.map(f64::from))
        .filter(|s| *s > 0.0)
        .unwrap_or(DEFAULT_SAMPLE_RATE);
    let duration = timing
        .probe()
        .and_then(|p| p.duration)
        .or(t.file.duration_ms)
        .filter(|d| d.0 > 0.0);
    let total = duration
        .map(|d| (d.0 * sr / 1000.0).round())
        .or_else(|| ex_td.as_ref().map(|d| d.samples as f64))
        .or_else(|| extra_f("engine.samples"))
        .unwrap_or(0.0);
    let to_samples = |m: Ms| timing.to_native(m) * sr / 1000.0;

    // trackData: written for new tracks, or when the key changed.
    let key = t.key.map_or(-1, key_to_engine);
    match &ex_td {
        None => {
            if *is_new || existing.is_some() {
                out.track_data = Some(blob::encode_track_data(&TrackData {
                    sample_rate: sr,
                    samples: total as i64,
                    loudness: extra_f("engine.loudness").unwrap_or(0.0),
                    key: key as i32,
                }));
            }
        }
        Some(td) => {
            if t.key.is_some() && i64::from(td.key) != key {
                out.track_data = Some(blob::encode_track_data(&TrackData {
                    key: key as i32,
                    ..td.clone()
                }));
            }
        }
    }

    // beatData: rewritten only if the stored grid differs from the model's.
    if let Some(g) = &t.grid {
        match grid_to_raw(g, &to_samples, duration) {
            Some(raw) => {
                let to_ms = |s: f64| timing.to_canonical(s / sr * 1000.0);
                let unchanged = ex_bd.as_ref().is_some_and(|b| {
                    let stored = if b.adjusted_grid.is_empty() {
                        &b.default_grid
                    } else {
                        &b.adjusted_grid
                    };
                    grid_from_raw(stored, b.sample_rate, &to_ms)
                        .is_some_and(|sg| grids_equal(&sg, g))
                });
                if !unchanged {
                    out.beat_data = Some(blob::encode_beat_data(&BeatData {
                        sample_rate: sr,
                        samples: total,
                        flag: 1,
                        default_grid: raw.clone(),
                        adjusted_grid: raw,
                    }));
                }
            }
            None => report.push_loss(
                Some(t.id),
                None,
                LossKind::FieldUnsupported("beat grid".into()),
                "beat grid has an unusable tempo and was not written",
            ),
        }
    }

    // Cues.
    let mut hot: Vec<Option<RawCue>> = vec![None; 8];
    let mut loops: Vec<Option<RawLoop>> = vec![None; 8];
    for c in &t.cues {
        place_cue(c, &to_samples, &mut hot, &mut loops, report, t.id);
    }
    let any = !t.cues.is_empty();
    let write_cues = match (is_new, policy) {
        (true, _) => any,
        (false, CuePolicy::Skip) => false,
        (false, _) => any,
    };
    if write_cues {
        let ex_q = existing.and_then(existing_quick_cues);
        let ex_l = existing
            .and_then(|p| p.loops.as_deref())
            .and_then(blob::decode_loops);
        let fill = !is_new && matches!(policy, CuePolicy::FillEmpty);
        let mut q = QuickCues {
            cues: vec![RawCue::unset(); 8],
            main: -1.0,
            main_overridden: false,
            default_main: -1.0,
        };
        match &ex_q {
            Some(e) => {
                q.main = e.main;
                q.main_overridden = e.main_overridden;
                q.default_main = e.default_main;
            }
            None => {
                if let Some(m) = t.extras.get("engine.main_cue") {
                    q.main = m["main"].as_f64().unwrap_or(-1.0);
                    q.main_overridden = m["overridden"].as_bool().unwrap_or(false);
                    q.default_main = m["default"].as_f64().unwrap_or(-1.0);
                }
            }
        }
        let mut ls = vec![RawLoop::unset(); 8];
        for i in 0..8 {
            let old_c = ex_q
                .as_ref()
                .and_then(|e| e.cues.get(i))
                .filter(|c| c.is_set());
            let old_l = ex_l.as_ref().and_then(|e| e.get(i)).filter(|l| l.is_set());
            q.cues[i] = match (fill, old_c, &hot[i]) {
                (true, Some(o), _) => o.clone(),
                (_, _, Some(n)) => n.clone(),
                _ => RawCue::unset(),
            };
            ls[i] = match (fill, old_l, &loops[i]) {
                (true, Some(o), _) => o.clone(),
                (_, _, Some(n)) => n.clone(),
                _ => RawLoop::unset(),
            };
        }
        if !ex_q.as_ref().is_some_and(|e| quick_cues_equal(e, &q)) {
            out.quick_cues = Some(blob::encode_quick_cues(&q));
        }
        if !ex_l.as_ref().is_some_and(|e| loops_equal(e, &ls)) {
            out.loops = Some(blob::encode_loops(&ls));
        }
    }

    if *is_new {
        if let Some(b) = t
            .extras
            .get("engine.overview_waveform")
            .and_then(serde_json::Value::as_str)
            .and_then(|s| base64::engine::general_purpose::STANDARD.decode(s).ok())
        {
            out.overview = Some(b);
        }
    }
    out
}

fn place_cue(
    c: &Cue,
    to_samples: &dyn Fn(Ms) -> f64,
    hot: &mut [Option<RawCue>],
    loops: &mut [Option<RawLoop>],
    report: &mut WriteReport,
    track: TrackId,
) {
    let mut lost = |kind: LossKind, why: &str| {
        report.push_loss(Some(track), None, kind, why.to_string());
    };
    if !matches!(c.kind, CueKind::Cue | CueKind::Loop) {
        lost(
            LossKind::CueKindConverted(format!("{:?}", c.kind)),
            "Engine stores only plain hot cues and loops; cue dropped",
        );
        return;
    }
    let Some(slot) = c.slot else {
        lost(
            if c.is_loop() {
                LossKind::LoopDropped
            } else {
                LossKind::MemoryCueDropped
            },
            "Engine has no memory cues or memory loops",
        );
        return;
    };
    let slot = usize::from(slot);
    if slot >= 8 {
        lost(
            if c.is_loop() {
                LossKind::LoopDropped
            } else {
                LossKind::HotCueDropped
            },
            "Engine has 8 hot cue and 8 loop slots",
        );
        return;
    }
    let name = &c.name;
    let label = match name {
        Some(n) if n.chars().count() > MAX_LABEL_CHARS => {
            lost(
                LossKind::NameTruncated,
                &format!("cue name {n:?} shortened to {MAX_LABEL_CHARS} characters"),
            );
            n.chars().take(MAX_LABEL_CHARS).collect()
        }
        Some(n) => n.clone(),
        None => String::new(),
    };
    let color = color_to_argb(c.color);
    match c.kind {
        CueKind::Cue => {
            if hot[slot].is_some() {
                lost(LossKind::HotCueDropped, "two hot cues share a slot");
                return;
            }
            hot[slot] = Some(RawCue {
                label,
                pos: to_samples(c.start),
                color,
            });
        }
        CueKind::Loop => {
            let Some(end) = c.end else {
                lost(LossKind::LoopDropped, "loop without an end");
                return;
            };
            if loops[slot].is_some() {
                lost(LossKind::LoopDropped, "two loops share a slot");
                return;
            }
            loops[slot] = Some(RawLoop {
                label,
                start: to_samples(c.start),
                end: to_samples(end),
                start_set: true,
                end_set: true,
                color,
            });
        }
        _ => {}
    }
}

/// Column values of a track row. `new` also sets the columns only a new row needs.
fn track_values(
    t: &Track,
    new: bool,
    stored_path: Option<&str>,
    grid_written: bool,
) -> Vec<(&'static str, Value)> {
    let mut v: Vec<(&'static str, Value)> = Vec::new();
    let mut s = |col: &'static str, x: &Option<String>| {
        if let Some(x) = x {
            v.push((col, Value::Text(x.clone())));
        }
    };
    s("title", &t.tags.title);
    s("artist", &t.tags.artist);
    s("album", &t.tags.album);
    s("genre", &t.tags.genre);
    s("comment", &t.tags.comment);
    s("label", &t.tags.label);
    s("composer", &t.tags.composer);
    s("remixer", &t.tags.remixer);
    if let Some(y) = t.tags.year {
        v.push(("year", Value::Integer(i64::from(y))));
    }
    if let Some(k) = t.key {
        v.push(("key", Value::Integer(key_to_engine(k))));
    }
    if let Some(r) = t.rating {
        v.push(("rating", Value::Integer(i64::from(r.min(5)) * 20)));
    }
    if let Some(b) = t.bpm.filter(|b| b.is_finite() && *b > 0.0) {
        v.push(("bpmAnalyzed", Value::Real(b)));
        v.push(("bpm", Value::Integer(b.round() as i64)));
    }
    if let Some(l) = t.last_played {
        v.push(("timeLastPlayed", Value::Integer(l.timestamp())));
    }
    if let Some(a) = t.date_added {
        v.push(("dateAdded", Value::Integer(a.timestamp())));
    }
    if let Some(sz) = t.file.size {
        v.push((
            "fileBytes",
            Value::Integer(i64::try_from(sz).unwrap_or(i64::MAX)),
        ));
    }
    if let Some(b) = t.file.bitrate {
        v.push(("bitrate", Value::Integer(i64::from(b))));
    }
    if let Some(d) = t.file.duration_ms.filter(|d| d.0 > 0.0) {
        v.push(("length", Value::Integer((d.0 / 1000.0).ceil() as i64)));
    }
    if grid_written {
        v.push(("isBeatGridLocked", Value::Integer(1)));
    }
    if new {
        let path = stored_path.unwrap_or_default();
        v.push(("path", Value::Text(path.to_string())));
        let file = path.rsplit('/').next().unwrap_or(path);
        v.push(("filename", Value::Text(file.to_string())));
        if let Some(ext) = file.rsplit_once('.').map(|x| x.1) {
            v.push(("fileType", Value::Text(ext.to_ascii_lowercase())));
        }
        let created = t.date_added.map(|d| d.timestamp()).unwrap_or_else(now_secs);
        v.push(("dateCreated", Value::Integer(created)));
        if t.date_added.is_none() {
            v.push(("dateAdded", Value::Integer(created)));
        }
        v.push(("lastEditTime", Value::Integer(now_secs())));
        v.push(("isAnalyzed", Value::Integer(0)));
        v.push(("isAvailable", Value::Integer(1)));
        v.push(("isPlayed", Value::Integer(0)));
        v.push(("isMetadataImported", Value::Integer(0)));
        v.push(("albumArtId", Value::Integer(1)));
        // Columns preserved from an Engine source library (not row references).
        if let Some(serde_json::Value::Object(cols)) = t.extras.get("engine.columns") {
            for (k, val) in cols {
                if MODELLED_COLUMNS.contains(&k.as_str()) || LOCAL_COLUMNS.contains(&k.as_str()) {
                    continue;
                }
                let value = match val {
                    serde_json::Value::Number(n) => match n.as_i64() {
                        Some(i) => Value::Integer(i),
                        None => Value::Real(n.as_f64().unwrap_or(0.0)),
                    },
                    serde_json::Value::String(s) => Value::Text(s.clone()),
                    _ => continue,
                };
                // Leaked once per distinct name would be wasteful; names come from the
                // database schema, so they are matched against known columns by the caller.
                v.push((leak_name(k), value));
            }
        }
    }
    v
}

/// Column names from `engine.columns` need a `'static` lifetime for the value list; the set
/// of distinct column names is tiny, so each is leaked at most once.
fn leak_name(name: &str) -> &'static str {
    use std::sync::{Mutex, OnceLock};
    static NAMES: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let map = NAMES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut g = map.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = g.get(name) {
        return s;
    }
    let leaked: &'static str = Box::leak(name.to_string().into_boxed_str());
    g.insert(name.to_string(), leaked);
    leaked
}

/// Runs the whole write inside `tx`.
fn apply(
    tx: &Connection,
    lib: &Library,
    opts: &WriteOptions,
    ctx: &Ctx,
    report: &mut WriteReport,
) -> Result<(), TruelibError> {
    let schema = Schema::load(tx)?;
    schema.check_writable()?;
    let replace = opts.mode == WriteMode::Replace;

    // Existing tracks, by canonical path key.
    let mut by_key: HashMap<String, Vec<i64>> = HashMap::new();
    let mut existing_ids: BTreeSet<i64> = BTreeSet::new();
    for r in rows(tx, "SELECT id, path FROM Track ORDER BY id", &[])? {
        let Some(id) = int(&r, "id") else { continue };
        existing_ids.insert(id);
        if let Some(p) = text(&r, "path") {
            if let Ok(cp) = engine_path::decode(&p, &ctx.lib_dir) {
                by_key.entry(cp.match_key()).or_default().push(id);
            }
        }
    }
    let mut claimed: BTreeSet<i64> = BTreeSet::new();
    let mut db_ids: Vec<Option<i64>> = vec![None; lib.tracks.len()];

    for (i, t) in lib.tracks.iter().enumerate() {
        let cp = match CanonicalPath::from_path(&t.location.path) {
            Ok(cp) => cp,
            Err(e) => {
                report.push_loss(
                    Some(t.id),
                    None,
                    LossKind::TrackSkipped(format!("unusable path: {e}")),
                    format!("track {} skipped", t.location.path.display()),
                );
                continue;
            }
        };
        let matched = t
            .source_ids
            .get(&FormatId::ENGINE)
            .and_then(|s| s.parse::<i64>().ok())
            .filter(|id| existing_ids.contains(id) && !claimed.contains(id))
            .or_else(|| {
                by_key
                    .get(&cp.match_key())
                    .and_then(|v| v.iter().copied().find(|id| !claimed.contains(id)))
            });
        let timing = Timing::resolve(&ctx.cache, &t.location.path);
        let existing = match matched {
            Some(id) => load_perf_one(tx, &schema, id)?,
            None => None,
        };
        let perf = perf_for(
            &TrackPerf {
                t,
                timing: &timing,
                existing: existing.as_ref(),
                is_new: matched.is_none(),
                policy: opts.cue_policy,
            },
            report,
        );
        let grid_written = perf.beat_data.is_some();
        let id = match matched {
            Some(id) => {
                claimed.insert(id);
                let mut vals = track_values(t, false, None, grid_written);
                if matches!(schema.perf, PerfLoc::Inline) {
                    vals.extend(perf.values());
                }
                update(tx, "Track", &schema.track_cols, "id", id, vals)?;
                id
            }
            None => {
                let stored = engine_path::encode(&cp, &ctx.lib_dir);
                let mut vals = track_values(t, true, Some(&stored), grid_written);
                if matches!(schema.perf, PerfLoc::Inline) {
                    vals.extend(perf.values());
                }
                let id = insert(tx, "Track", &schema.track_cols, vals)?;
                claimed.insert(id);
                id
            }
        };
        if let PerfLoc::Table { key } = &schema.perf {
            let vals = perf.values();
            let have = !rows(
                tx,
                &format!("SELECT 1 AS x FROM PerformanceData WHERE {} = ?1", q(key)),
                &[Value::Integer(id)],
            )?
            .is_empty();
            if have {
                update(tx, "PerformanceData", &schema.perf_cols, key, id, vals)?;
            } else if matched.is_none() || !vals.is_empty() {
                let mut all = vec![(leak_name(key), Value::Integer(id))];
                all.extend(vals);
                insert(tx, "PerformanceData", &schema.perf_cols, all)?;
            }
        }
        db_ids[i] = Some(id);
        report.tracks_written += 1;
    }

    let uuid = if schema.uuid.is_empty() {
        uuid_for(Path::new(&ctx.lib_dir.as_str()))
    } else {
        schema.uuid.clone()
    };
    sync_playlists(tx, &schema, lib, &db_ids, &uuid, replace, report)?;

    if replace {
        let doomed: Vec<i64> = existing_ids.difference(&claimed).copied().collect();
        for id in doomed {
            let idv = [Value::Integer(id)];
            tx.execute(
                "DELETE FROM Track WHERE id = ?1",
                rusqlite::params_from_iter(&idv),
            )
            .map_err(sql_err)?;
            if let PerfLoc::Table { key } = &schema.perf {
                tx.execute(
                    &format!("DELETE FROM PerformanceData WHERE {} = ?1", q(key)),
                    rusqlite::params_from_iter(&idv),
                )
                .map_err(sql_err)?;
            }
            tx.execute(
                "DELETE FROM PlaylistEntity WHERE trackId = ?1",
                rusqlite::params_from_iter(&idv),
            )
            .map_err(sql_err)?;
        }
    }
    Ok(())
}

struct PlState<'a> {
    tx: &'a Connection,
    schema: &'a Schema,
    uuid: &'a str,
    db_ids: &'a [Option<i64>],
    lib: &'a Library,
    /// parent id -> existing children in list order.
    children: HashMap<i64, Vec<i64>>,
    titles: HashMap<i64, String>,
    next_list_id: i64,
    next_entity_id: i64,
    kept: BTreeSet<i64>,
    final_order: HashMap<i64, Vec<i64>>,
    playlists_written: usize,
}

fn sync_playlists(
    tx: &Connection,
    schema: &Schema,
    lib: &Library,
    db_ids: &[Option<i64>],
    uuid: &str,
    replace: bool,
    report: &mut WriteReport,
) -> Result<(), TruelibError> {
    let lists = rows(tx, "SELECT * FROM Playlist ORDER BY id", &[])?;
    let mut raw: HashMap<i64, Vec<(i64, i64)>> = HashMap::new();
    let mut titles = HashMap::new();
    let mut max_id = 0;
    for l in &lists {
        let Some(id) = int(l, "id") else { continue };
        max_id = max_id.max(id);
        titles.insert(id, text(l, "title").unwrap_or_default());
        raw.entry(int(l, "parentListId").unwrap_or(0))
            .or_default()
            .push((id, int(l, "nextListId").unwrap_or(0)));
    }
    let children: HashMap<i64, Vec<i64>> = raw.iter().map(|(p, v)| (*p, order_chain(v))).collect();
    let max_entity = rows(tx, "SELECT MAX(id) AS m FROM PlaylistEntity", &[])?
        .first()
        .and_then(|r| int(r, "m"))
        .unwrap_or(0);
    let mut st = PlState {
        tx,
        schema,
        uuid,
        db_ids,
        lib,
        children,
        titles,
        next_list_id: max_id + 1,
        next_entity_id: max_entity + 1,
        kept: BTreeSet::new(),
        final_order: HashMap::new(),
        playlists_written: 0,
    };
    st.level(0, &lib.playlists, report)?;
    if replace {
        // Delete every playlist row that was not matched or created.
        let doomed: Vec<i64> = lists
            .iter()
            .filter_map(|l| int(l, "id"))
            .filter(|id| !st.kept.contains(id))
            .collect();
        for id in doomed {
            tx.execute("DELETE FROM PlaylistEntity WHERE listId = ?1", params![id])
                .map_err(sql_err)?;
            tx.execute("DELETE FROM Playlist WHERE id = ?1", params![id])
                .map_err(sql_err)?;
        }
    }
    // Relink every level that was visited.
    let orders: Vec<(i64, Vec<i64>)> = st.final_order.drain().collect();
    for (_parent, order) in orders {
        let order: Vec<i64> = order
            .into_iter()
            .filter(|id| !replace || st.kept.contains(id))
            .collect();
        for (i, id) in order.iter().enumerate() {
            let next = order.get(i + 1).copied().unwrap_or(0);
            tx.execute(
                "UPDATE Playlist SET nextListId = ?1 WHERE id = ?2 AND nextListId IS NOT ?1",
                params![next, id],
            )
            .map_err(sql_err)?;
        }
    }
    report.playlists_written = st.playlists_written;
    Ok(())
}

impl PlState<'_> {
    fn level(
        &mut self,
        parent: i64,
        nodes: &[Node],
        report: &mut WriteReport,
    ) -> Result<(), TruelibError> {
        let existing = self.children.get(&parent).cloned().unwrap_or_default();
        let mut order = existing.clone();
        let mut taken: BTreeSet<i64> = BTreeSet::new();
        for node in nodes {
            let id = node
                .source_ids()
                .get(&FormatId::ENGINE)
                .and_then(|s| s.parse::<i64>().ok())
                .filter(|id| existing.contains(id) && !taken.contains(id))
                .or_else(|| {
                    existing.iter().copied().find(|id| {
                        !taken.contains(id) && self.titles.get(id) == Some(&node.name().to_string())
                    })
                });
            let id = match id {
                Some(id) => id,
                None => {
                    let id = self.next_list_id;
                    self.next_list_id += 1;
                    insert(
                        self.tx,
                        "Playlist",
                        &self.schema.playlist_cols,
                        vec![
                            ("id", Value::Integer(id)),
                            ("title", Value::Text(node.name().to_string())),
                            ("parentListId", Value::Integer(parent)),
                            ("isPersisted", Value::Integer(1)),
                            ("nextListId", Value::Integer(0)),
                            ("lastEditTime", Value::Integer(now_secs())),
                            ("isExplicitlyExported", Value::Integer(0)),
                        ],
                    )?;
                    order.push(id);
                    id
                }
            };
            taken.insert(id);
            self.kept.insert(id);
            self.titles.insert(id, node.name().to_string());
            match node {
                Node::Folder { children, .. } if !children.is_empty() => {
                    self.level(id, children, report)?;
                }
                other => {
                    if matches!(other, Node::Folder { .. }) {
                        report.push_loss(
                            None,
                            Some(other.name().to_string()),
                            LossKind::FieldUnsupported("empty folder".into()),
                            "Engine cannot tell an empty folder from an empty playlist; \
                             written as an empty playlist",
                        );
                    }
                    if matches!(other, Node::Smart { .. }) {
                        report.push_loss(
                            None,
                            Some(other.name().to_string()),
                            LossKind::SmartPlaylistMaterialized,
                            "smart playlists are written as plain playlists",
                        );
                    }
                    self.entries(id, other.track_ids(), other.name(), report)?;
                    self.playlists_written += 1;
                }
            }
        }
        self.final_order.insert(parent, order);
        Ok(())
    }

    fn entries(
        &mut self,
        list: i64,
        want: &[TrackId],
        name: &str,
        report: &mut WriteReport,
    ) -> Result<(), TruelibError> {
        let mut tracks = Vec::new();
        for id in want {
            match self.db_ids.get(id.index()).copied().flatten() {
                Some(db) => tracks.push(db),
                None => report.push_loss(
                    Some(*id),
                    Some(name.to_string()),
                    LossKind::TrackSkipped("track not written".into()),
                    "playlist entry dropped because its track was skipped",
                ),
            }
        }
        let have = rows(
            self.tx,
            "SELECT id, trackId, nextEntityId FROM PlaylistEntity WHERE listId = ?1",
            &[Value::Integer(list)],
        )?;
        let chain: Vec<(i64, i64)> = have
            .iter()
            .filter_map(|r| Some((int(r, "id")?, int(r, "nextEntityId").unwrap_or(0))))
            .collect();
        let track_of: HashMap<i64, i64> = have
            .iter()
            .filter_map(|r| Some((int(r, "id")?, int(r, "trackId")?)))
            .collect();
        let current: Vec<i64> = order_chain(&chain)
            .iter()
            .filter_map(|e| track_of.get(e).copied())
            .collect();
        if current == tracks && current.len() == have.len() {
            return Ok(());
        }
        self.tx
            .execute(
                "DELETE FROM PlaylistEntity WHERE listId = ?1",
                params![list],
            )
            .map_err(sql_err)?;
        let start = self.next_entity_id;
        let n = tracks.len() as i64;
        for (j, track) in tracks.iter().enumerate() {
            let id = start + j as i64;
            let next = if (j as i64) + 1 < n { id + 1 } else { 0 };
            insert(
                self.tx,
                "PlaylistEntity",
                &self.schema.entity_cols,
                vec![
                    ("id", Value::Integer(id)),
                    ("listId", Value::Integer(list)),
                    ("trackId", Value::Integer(*track)),
                    ("databaseUuid", Value::Text(self.uuid.to_string())),
                    ("nextEntityId", Value::Integer(next)),
                    ("membershipReference", Value::Integer(0)),
                ],
            )?;
        }
        self.next_entity_id += n;
        let _ = self.lib;
        Ok(())
    }
}
