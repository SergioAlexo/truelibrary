//! master.db writer (T21, **experimental**): upserts tracks, cues, loops, track metadata and
//! playlists into rekordbox 6/7's `master.db`.
//!
//! Safety rules, all enforced here:
//!
//! - needs `WriteOptions::experimental`; `Create` is refused (use `rekordbox-xml`);
//! - only databases whose `djmdProperty.DBVersion` is 6.x or 7.x are written;
//! - the target is never edited in place: a decrypted temp copy is edited inside **one**
//!   `BEGIN IMMEDIATE` transaction, re-encrypted next to the target, verified by re-reading
//!   (`integrity_check`, dangling-reference counts, tracks/playlists present) and only then
//!   renamed over the target (see [`super::dbio`]);
//! - only columns this module knows are written, and only if the table has them; a table
//!   with a required column nobody supplies makes the write fail instead of guessing;
//! - rows are never physically removed; `Replace` (and `CuePolicy::Overwrite` for cues of
//!   tracks the source has cues for) soft-deletes with `rb_local_deleted = 1`;
//! - every inserted or changed row gets rekordbox's sync bookkeeping (`UUID`, status
//!   columns, `rb_local_usn` from `agentRegistry.localUpdateCount`, timestamps).
//!
//! Beat grids are **not** written: rekordbox keeps them in ANLZ files, which this writer does
//! not touch. See `docs/formats/rekordbox.md` ("master.db write").

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use chrono::Utc;
use rusqlite::types::Value;
use rusqlite::{Connection, Transaction};
use truelib_core::io::with_sqlite_tx_conn;
use truelib_core::model::{Codec, Cue, CueKind, Library, Ms, Node, Rgb, Track};
use truelib_core::{
    CuePolicy, Location, LossKind, ReadOptions, TimingFrame, TruelibError, WriteMode, WriteOptions,
    WriteReport,
};
use truelib_paths::{file_url, CanonicalPath};
use truelib_timing::{from_canonical, AudioProbe, ProbeCache};

use super::dbio;
use super::read::{int, slot_of, text, Row, ID};
use crate::common::{hot_cue_index, key_to_tonality, stars_to_rating, TRACK_COLORS};

/// Shown when `--experimental` is missing.
pub(crate) const EXPERIMENTAL_MSG: &str =
    "rekordbox-db: writing master.db is experimental and can damage a rekordbox library. \
     Prefer the rekordbox-xml format and import it in rekordbox (Preferences > Advanced > \
     Database > rekordbox xml). If you really want to write the database, close rekordbox, \
     back it up and pass --experimental.";

/// `format_options` key: use this timestamp (`YYYY-MM-DD HH:MM:SS.mmm +00:00`) instead of
/// the clock. For reproducible tests.
pub(crate) const OPT_NOW: &str = "rekordbox-db.now";

type Vals = Vec<(&'static str, Value)>;

fn txt(s: impl Into<String>) -> Value {
    Value::Text(s.into())
}

fn val_str(v: &Value) -> Option<String> {
    match v {
        Value::Text(s) => Some(s.clone()),
        Value::Integer(i) => Some(i.to_string()),
        Value::Real(f) => Some(f.to_string()),
        _ => None,
    }
}

/// `hash(seed)` as 64 bits (FNV-1a, then a finaliser), stable across platforms and runs.
fn hash64(seed: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in seed.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^= h >> 33;
    h
}

/// A UUID-shaped identifier (version 4 / variant bits set) derived from `seed`.
fn pseudo_uuid(seed: &str) -> String {
    let a = hash64(seed);
    let b = hash64(&format!("{seed}#2"));
    let hi = (a & !0xF000) | 0x4000;
    let lo = (b & 0x3FFF_FFFF_FFFF_FFFF) | 0x8000_0000_0000_0000;
    format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        (hi >> 32) as u32,
        ((hi >> 16) & 0xFFFF) as u16,
        (hi & 0xFFFF) as u16,
        (lo >> 48) as u16,
        lo & 0xFFFF_FFFF_FFFF
    )
}

// ---------------------------------------------------------------------------------------
// Table introspection and generic insert / update
// ---------------------------------------------------------------------------------------

struct Info {
    name: &'static str,
    cols: Vec<(String, bool)>, // (name, required: NOT NULL without default)
}

impl Info {
    fn has(&self, col: &str) -> bool {
        self.cols.iter().any(|(c, _)| c == col)
    }

    /// `col` if the table has it, else the literal `NULL`, for `SELECT` lists.
    fn sel(&self, cols: &[&str]) -> String {
        cols.iter()
            .map(|c| {
                if self.has(c) {
                    format!("\"{c}\"")
                } else {
                    format!("NULL AS \"{c}\"")
                }
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// `AND COALESCE(rb_local_deleted,0)=0` when the table has the flag.
    fn alive(&self) -> &'static str {
        if self.has("rb_local_deleted") {
            " AND COALESCE(rb_local_deleted,0)=0"
        } else {
            ""
        }
    }
}

fn table_info(conn: &Connection, name: &'static str) -> Result<Option<Info>, TruelibError> {
    let mut st = conn.prepare(&format!("PRAGMA table_info(\"{name}\")"))?;
    let cols: Vec<(String, bool)> = st
        .query_map([], |r| {
            let cname: String = r.get(1)?;
            let ty: String = r.get(2)?;
            let notnull: i64 = r.get(3)?;
            let default: Option<String> = r.get(4)?;
            let pk: i64 = r.get(5)?;
            let auto = pk > 0 && ty.eq_ignore_ascii_case("INTEGER");
            Ok((cname, notnull != 0 && default.is_none() && !auto))
        })?
        .collect::<Result<_, _>>()?;
    Ok((!cols.is_empty()).then_some(Info { name, cols }))
}

fn query_rows(
    conn: &Connection,
    sql: &str,
    params: &[&dyn rusqlite::ToSql],
) -> Result<Vec<Row>, TruelibError> {
    let mut st = conn.prepare(sql)?;
    let names: Vec<String> = st.column_names().map(|c| c.to_string()).collect();
    let rows = st.query_map(params, |r| {
        let mut row = Row::new();
        for (i, c) in names.iter().enumerate() {
            row.insert(c.clone(), r.get::<_, Value>(i)?);
        }
        Ok(row)
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn insert(conn: &Connection, info: &Info, vals: Vals) -> Result<(), TruelibError> {
    let mut cols: Vec<&str> = Vec::new();
    let mut params: Vec<Value> = Vec::new();
    for (c, v) in vals {
        if info.has(c) && !cols.contains(&c) {
            cols.push(c);
            params.push(v);
        }
    }
    if let Some((missing, _)) = info
        .cols
        .iter()
        .find(|(c, required)| *required && !cols.contains(&c.as_str()))
    {
        return Err(TruelibError::Other(format!(
            "rekordbox-db: table {} has a required column {missing} without default that this \
             writer does not know; this database layout is not supported",
            info.name
        )));
    }
    let sql = format!(
        "INSERT INTO \"{}\" ({}) VALUES ({})",
        info.name,
        cols.iter()
            .map(|c| format!("\"{c}\""))
            .collect::<Vec<_>>()
            .join(", "),
        vec!["?"; cols.len()].join(", ")
    );
    conn.execute(&sql, rusqlite::params_from_iter(params))?;
    Ok(())
}

fn update(conn: &Connection, info: &Info, id: &str, vals: Vals) -> Result<(), TruelibError> {
    let vals: Vals = vals.into_iter().filter(|(c, _)| info.has(c)).collect();
    if vals.is_empty() {
        return Ok(());
    }
    let sets = vals
        .iter()
        .map(|(c, _)| format!("\"{c}\" = ?"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut params: Vec<Value> = vals.into_iter().map(|(_, v)| v).collect();
    params.push(txt(id));
    conn.execute(
        &format!("UPDATE \"{}\" SET {sets} WHERE \"ID\" = ?", info.name),
        rusqlite::params_from_iter(params),
    )?;
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------------------

pub(crate) fn write_db(
    lib: &Library,
    loc: &Location,
    opts: &WriteOptions,
) -> Result<WriteReport, TruelibError> {
    if !opts.experimental {
        return Err(TruelibError::Other(EXPERIMENTAL_MSG.into()));
    }
    if opts.mode == WriteMode::Create {
        return Err(TruelibError::Other(
            "rekordbox-db: cannot create a master.db from scratch (rekordbox builds its own); \
             use --mode upsert on an existing library, or write rekordbox-xml"
                .into(),
        ));
    }
    let target = super::db_path(loc);
    if !target.is_file() {
        return Err(TruelibError::NotFound(format!(
            "rekordbox master.db {}",
            target.display()
        )));
    }
    dbio::refuse_wal(&target)?;

    let work = tempfile::tempdir()?;
    let copy = dbio::open_copy(&target, &work.path().join("master.plain.db"))?;
    let encrypted = copy.salt.is_some();

    let mut conn = Connection::open(&copy.plain)?;
    conn.pragma_update(None, "foreign_keys", false)?;
    let result = with_sqlite_tx_conn(&mut conn, |tx| {
        let mut w = Writer::new(tx, lib, opts)?;
        w.run()?;
        w.finish()
    })?;
    drop(conn);
    let Outcome { mut report, expect } = result;

    dbio::integrity_check(&copy.plain, &work.path().join("check0.db"), false)?;
    let staged = dbio::stage(&target, &copy)?;
    dbio::integrity_check(&staged.0, &work.path().join("check1.db"), encrypted)?;
    verify(&staged.0, &expect)?;

    report.notes.push(
        "Experimental master.db write: new tracks have no analysis (beat grid, waveform); \
         rekordbox analyses them when it first loads them. Beat grids from the source were not \
         written. Back-ups of master.db are made by the pipeline; to undo, restore them."
            .into(),
    );
    if opts.dry_run {
        report
            .notes
            .push("Dry run: master.db was not modified.".into());
        return Ok(report);
    }
    dbio::swap(&target, staged)?;
    report.files_written.push(target);
    Ok(report)
}

/// What the re-read of the finished file must show.
#[derive(Default)]
struct Expect {
    /// Canonical match keys of the written tracks.
    tracks: Vec<String>,
    /// Names of the playlists and folders the writer matched or created.
    playlists: Vec<String>,
    /// Count of non-deleted tracks before (Upsert never lowers it).
    min_tracks: usize,
}

struct Outcome {
    report: WriteReport,
    expect: Expect,
}

fn verify(staged: &Path, expect: &Expect) -> Result<(), TruelibError> {
    let lib = super::read::read_db(staged, &ReadOptions::default())?;
    let have: HashSet<String> = lib
        .tracks
        .iter()
        .filter_map(|t| CanonicalPath::from_path(&t.location.path).ok())
        .map(|p| p.match_key())
        .collect();
    for k in &expect.tracks {
        if !have.contains(k) {
            return Err(TruelibError::Other(format!(
                "rekordbox-db: verification failed: written track {k} is missing after re-read; \
                 master.db was not replaced"
            )));
        }
    }
    if lib.tracks.len() < expect.min_tracks {
        return Err(TruelibError::Other(format!(
            "rekordbox-db: verification failed: {} tracks after the write, {} before; \
             master.db was not replaced",
            lib.tracks.len(),
            expect.min_tracks
        )));
    }
    fn names(nodes: &[Node], out: &mut HashSet<String>) {
        for n in nodes {
            out.insert(n.name().to_string());
            if let Node::Folder { children, .. } = n {
                names(children, out);
            }
        }
    }
    let mut got = HashSet::new();
    names(&lib.playlists, &mut got);
    for p in &expect.playlists {
        if !got.contains(p) {
            return Err(TruelibError::Other(format!(
                "rekordbox-db: verification failed: playlist {p:?} is missing after re-read; \
                 master.db was not replaced"
            )));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// The writer proper
// ---------------------------------------------------------------------------------------

const ROOT: &str = "root";

struct Existing {
    id: String,
    /// The row has an analysis file; its BPM/grid belong to that analysis.
    analysed: bool,
    /// `Rating` is stored on the 0, 51..255 scale.
    rating_raw: bool,
    uuid: Option<String>,
}

struct PlRow {
    id: String,
    name: String,
    attr: i64,
    smart: Option<String>,
}

struct Timing {
    frame: TimingFrame,
    probe: Arc<AudioProbe>,
    file_found: bool,
}

struct Writer<'a> {
    tx: &'a Transaction<'a>,
    lib: &'a Library,
    opts: &'a WriteOptions,
    report: WriteReport,
    expect: Expect,
    now: String,
    info: HashMap<&'static str, Info>,
    /// Next `rb_local_usn` (the value of `agentRegistry.localUpdateCount`), if known.
    usn: Option<i64>,
    usn_start: Option<i64>,
    ids: HashMap<&'static str, HashSet<String>>,
    lookups: HashMap<(&'static str, String), Option<String>>,
    cache: ProbeCache,
    /// Content ID per model track (index = `TrackId`), `None` if skipped.
    content_of: Vec<Option<String>>,
    /// Content rows by canonical match key.
    existing: HashMap<String, Existing>,
    /// Every content ID kept (matched or inserted).
    kept: HashSet<String>,
    visited_playlists: HashSet<String>,
    /// Playlist tree: id -> row, parent key -> child ids.
    pl: HashMap<String, PlRow>,
    pl_children: HashMap<String, Vec<String>>,
    pl_seq: HashMap<String, i64>,
}

const REQUIRED: &[(&str, &[&str])] = &[
    ("djmdContent", &["ID", "FolderPath", "Title"]),
    ("djmdCue", &["ID", "ContentID", "InMsec", "Kind"]),
    (
        "djmdPlaylist",
        &["ID", "Name", "Attribute", "ParentID", "Seq"],
    ),
    (
        "djmdSongPlaylist",
        &["ID", "PlaylistID", "ContentID", "TrackNo"],
    ),
];

const TABLES: &[&str] = &[
    "djmdContent",
    "djmdCue",
    "djmdPlaylist",
    "djmdSongPlaylist",
    "djmdArtist",
    "djmdAlbum",
    "djmdGenre",
    "djmdLabel",
    "djmdKey",
    "agentRegistry",
];

fn unsupported(found: &str) -> TruelibError {
    TruelibError::UnsupportedVersion {
        format: ID,
        found: found.to_string(),
        supported: "rekordbox 6.x and 7.x (djmdProperty.DBVersion 6.* or 7.*)".to_string(),
    }
}

fn norm_parent(p: Option<String>) -> String {
    match p.as_deref() {
        None | Some("") | Some("0") | Some(ROOT) => ROOT.to_string(),
        Some(x) => x.to_string(),
    }
}

impl<'a> Writer<'a> {
    fn new(
        tx: &'a Transaction<'a>,
        lib: &'a Library,
        opts: &'a WriteOptions,
    ) -> Result<Writer<'a>, TruelibError> {
        // Version gate first: nothing else is looked at in an unknown database.
        let version = match table_info(tx, "djmdProperty")? {
            Some(i) if i.has("DBVersion") => {
                let rows = query_rows(tx, "SELECT DBVersion FROM djmdProperty", &[])?;
                rows.iter().find_map(|r| text(r, "DBVersion"))
            }
            _ => None,
        };
        let Some(version) = version else {
            return Err(unsupported("unknown (no djmdProperty.DBVersion)"));
        };
        if !(version.starts_with("6.") || version.starts_with("7.")) {
            return Err(unsupported(&version));
        }

        let mut info = HashMap::new();
        for name in TABLES {
            if let Some(i) = table_info(tx, name)? {
                info.insert(*name, i);
            }
        }
        for (table, cols) in REQUIRED {
            let Some(i) = info.get(table) else {
                return Err(TruelibError::Other(format!(
                    "rekordbox-db: table {table} not found; this is not a supported master.db"
                )));
            };
            if let Some(c) = cols.iter().find(|c| !i.has(c)) {
                return Err(TruelibError::Other(format!(
                    "rekordbox-db: column {table}.{c} not found; this database layout is not \
                     supported"
                )));
            }
        }

        // The USN counter.
        let mut usn = None;
        if let Some(a) = info.get("agentRegistry") {
            if a.has("registry_id") && a.has("int_1") {
                let rows = query_rows(
                    tx,
                    "SELECT int_1 FROM agentRegistry WHERE registry_id = 'localUpdateCount'",
                    &[],
                )?;
                usn = rows.first().and_then(|r| int(r, "int_1"));
            }
        }
        let content = &info["djmdContent"];
        if content.has("rb_local_usn") && usn.is_none() {
            return Err(TruelibError::Other(
                "rekordbox-db: agentRegistry has no localUpdateCount, so rb_local_usn cannot be \
                 kept consistent; this database layout is not supported"
                    .into(),
            ));
        }

        let now = opts
            .format_options
            .get(OPT_NOW)
            .cloned()
            .unwrap_or_else(|| {
                Utc::now()
                    .format("%Y-%m-%d %H:%M:%S%.3f +00:00")
                    .to_string()
            });

        Ok(Writer {
            tx,
            lib,
            opts,
            report: WriteReport::default(),
            expect: Expect::default(),
            now,
            info,
            usn,
            usn_start: usn,
            ids: HashMap::new(),
            lookups: HashMap::new(),
            cache: ProbeCache::new(),
            content_of: vec![None; lib.tracks.len()],
            existing: HashMap::new(),
            kept: HashSet::new(),
            visited_playlists: HashSet::new(),
            pl: HashMap::new(),
            pl_children: HashMap::new(),
            pl_seq: HashMap::new(),
        })
    }

    fn run(&mut self) -> Result<(), TruelibError> {
        let dangling_before = self.dangling()?;
        self.load_existing_tracks()?;
        for i in 0..self.lib.tracks.len() {
            self.write_track(i)?;
        }
        self.load_playlists()?;
        let nodes = &self.lib.playlists;
        self.write_nodes(nodes, ROOT, "")?;
        if self.opts.mode == WriteMode::Replace {
            self.replace_cleanup()?;
        }
        let after = self.dangling()?;
        if after > dangling_before {
            return Err(TruelibError::Other(format!(
                "rekordbox-db: the write would leave {} dangling references (had {dangling_before}); \
                 nothing was written",
                after
            )));
        }
        Ok(())
    }

    /// Finishes the transaction's bookkeeping: the USN counter.
    fn finish(mut self) -> Result<Outcome, TruelibError> {
        if let (Some(now), Some(start)) = (self.usn, self.usn_start) {
            if now < start {
                return Err(TruelibError::Other("USN counter went backwards".into()));
            }
            if now > start {
                let a = &self.info["agentRegistry"];
                let mut set = String::from("int_1 = ?");
                let mut params = vec![Value::Integer(now)];
                if a.has("updated_at") {
                    set.push_str(", updated_at = ?");
                    params.push(txt(self.now.clone()));
                }
                self.tx.execute(
                    &format!(
                        "UPDATE agentRegistry SET {set} WHERE registry_id = 'localUpdateCount'"
                    ),
                    rusqlite::params_from_iter(params),
                )?;
            }
        }
        self.expect.tracks.sort();
        self.expect.tracks.dedup();
        self.expect.playlists.sort();
        self.expect.playlists.dedup();
        Ok(Outcome {
            report: self.report,
            expect: self.expect,
        })
    }

    /// Number of references that point nowhere (cues, playlist entries, playlist parents).
    fn dangling(&self) -> Result<i64, TruelibError> {
        let n = |sql: &str| -> Result<i64, TruelibError> {
            Ok(self.tx.query_row(sql, [], |r| r.get::<_, i64>(0))?)
        };
        let alive = |t: &str| {
            if self.info[t].has("rb_local_deleted") {
                format!("COALESCE({t}.rb_local_deleted,0)=0 AND ")
            } else {
                String::new()
            }
        };
        let cue = n(&format!(
            "SELECT COUNT(*) FROM djmdCue WHERE {}ContentID NOT IN (SELECT ID FROM djmdContent)",
            alive("djmdCue")
        ))?;
        let sp_c = n(&format!(
            "SELECT COUNT(*) FROM djmdSongPlaylist WHERE {}ContentID NOT IN (SELECT ID FROM djmdContent)",
            alive("djmdSongPlaylist")
        ))?;
        let sp_p = n(&format!(
            "SELECT COUNT(*) FROM djmdSongPlaylist WHERE {}PlaylistID NOT IN (SELECT ID FROM djmdPlaylist)",
            alive("djmdSongPlaylist")
        ))?;
        let par = n(&format!(
            "SELECT COUNT(*) FROM djmdPlaylist WHERE {}ParentID IS NOT NULL AND ParentID NOT IN ('', '0', 'root') \
             AND ParentID NOT IN (SELECT ID FROM djmdPlaylist)",
            alive("djmdPlaylist")
        ))?;
        Ok(cue + sp_c + sp_p + par)
    }

    // ---- bookkeeping ---------------------------------------------------------------------

    fn bump(&mut self) -> Value {
        match self.usn.as_mut() {
            Some(n) => {
                *n += 1;
                Value::Integer(*n)
            }
            None => Value::Null,
        }
    }

    fn new_id(&mut self, table: &'static str, seed: &str) -> Result<String, TruelibError> {
        if !self.ids.contains_key(table) {
            let rows = query_rows(self.tx, &format!("SELECT ID FROM \"{table}\""), &[])?;
            self.ids
                .insert(table, rows.iter().filter_map(|r| text(r, "ID")).collect());
        }
        let pool = self.ids.get_mut(table).expect("inserted above");
        let mut n = hash64(&format!("{table}:{seed}")) & 0x0FFF_FFFF;
        loop {
            n = n % 0x0FFF_FFFF + 1;
            let id = n.to_string();
            if pool.insert(id.clone()) {
                return Ok(id);
            }
        }
    }

    /// Sync columns of a new row.
    fn stamp_new(&mut self, id: &str, table: &'static str, vals: &mut Vals) {
        let usn = self.bump();
        vals.push(("UUID", txt(pseudo_uuid(&format!("{table}:{id}")))));
        vals.push(("rb_data_status", Value::Integer(0)));
        vals.push(("rb_local_data_status", Value::Integer(0)));
        vals.push(("rb_local_deleted", Value::Integer(0)));
        vals.push(("rb_local_synced", Value::Integer(0)));
        vals.push(("usn", Value::Null));
        vals.push(("rb_local_usn", usn));
        vals.push(("created_at", txt(self.now.clone())));
        vals.push(("updated_at", txt(self.now.clone())));
    }

    /// Sync columns of a changed row.
    fn stamp_touch(&mut self, vals: &mut Vals) {
        let usn = self.bump();
        vals.push(("rb_local_usn", usn));
        vals.push(("updated_at", txt(self.now.clone())));
    }

    fn insert_new(
        &mut self,
        table: &'static str,
        id: &str,
        mut vals: Vals,
    ) -> Result<(), TruelibError> {
        vals.insert(0, ("ID", txt(id)));
        self.stamp_new(id, table, &mut vals);
        insert(self.tx, &self.info[table], vals)
    }

    /// Applies only the columns whose value differs from the stored row. Returns whether
    /// anything changed.
    fn update_changed(
        &mut self,
        table: &'static str,
        id: &str,
        vals: Vals,
    ) -> Result<bool, TruelibError> {
        let rows = query_rows(
            self.tx,
            &format!("SELECT * FROM \"{table}\" WHERE ID = ?"),
            &[&id],
        )?;
        let Some(cur) = rows.first() else {
            return Ok(false);
        };
        let mut changed: Vals = vals
            .into_iter()
            .filter(|(c, v)| {
                let same = match (cur.get(*c), v) {
                    (None, _) => true, // column absent: dropped later anyway
                    (Some(a), b) => val_str(a) == val_str(b),
                };
                !same
            })
            .collect();
        if changed.is_empty() {
            return Ok(false);
        }
        self.stamp_touch(&mut changed);
        update(self.tx, &self.info[table], id, changed)?;
        Ok(true)
    }

    fn soft_delete(&mut self, table: &'static str, id: &str) -> Result<(), TruelibError> {
        if self.info[table].has("rb_local_deleted") {
            let mut vals: Vals = vec![("rb_local_deleted", Value::Integer(1))];
            self.stamp_touch(&mut vals);
            update(self.tx, &self.info[table], id, vals)
        } else {
            self.tx
                .execute(&format!("DELETE FROM \"{table}\" WHERE ID = ?"), [id])?;
            Ok(())
        }
    }

    // ---- lookup tables -------------------------------------------------------------------

    /// ID of the row of `table` whose `col` equals `name`, created when missing. `None` if
    /// the database has no such table.
    fn named(
        &mut self,
        table: &'static str,
        col: &'static str,
        name: &str,
        extra: Vals,
    ) -> Result<Option<String>, TruelibError> {
        let key = (table, format!("{col}\u{0}{name}"));
        if let Some(v) = self.lookups.get(&key) {
            return Ok(v.clone());
        }
        let Some(info) = self.info.get(table) else {
            self.lookups.insert(key, None);
            return Ok(None);
        };
        let rows = query_rows(
            self.tx,
            &format!(
                "SELECT ID FROM \"{table}\" WHERE \"{col}\" = ?{} ORDER BY ID",
                info.alive()
            ),
            &[&name],
        )?;
        let id = match rows.first().and_then(|r| text(r, "ID")) {
            Some(id) => id,
            None => {
                let id = self.new_id(table, name)?;
                let mut vals: Vals = vec![(col, txt(name))];
                vals.extend(extra);
                if table == "djmdKey" && self.info[table].has("Seq") {
                    let n: i64 = self.tx.query_row(
                        "SELECT COALESCE(MAX(Seq),0) + 1 FROM djmdKey",
                        [],
                        |r| r.get(0),
                    )?;
                    vals.push(("Seq", Value::Integer(n)));
                }
                self.insert_new(table, &id, vals)?;
                id
            }
        };
        self.lookups.insert(key, Some(id.clone()));
        Ok(Some(id))
    }

    fn artist(&mut self, name: &str) -> Result<Option<String>, TruelibError> {
        self.named("djmdArtist", "Name", name, Vec::new())
    }

    fn album(&mut self, name: &str, artist: Option<&str>) -> Result<Option<String>, TruelibError> {
        let Some(info) = self.info.get("djmdAlbum") else {
            return Ok(None);
        };
        let (has_aa, alive) = (info.has("AlbumArtistID"), info.alive());
        let aa = artist.map(|a| self.artist(a)).transpose()?.flatten();
        let aa_s = aa.clone().unwrap_or_default();
        let key = ("djmdAlbum", format!("{name}\u{0}{aa_s}"));
        if let Some(v) = self.lookups.get(&key) {
            return Ok(v.clone());
        }
        let found = if has_aa {
            query_rows(
                self.tx,
                &format!(
                    "SELECT ID FROM djmdAlbum WHERE Name = ? AND COALESCE(AlbumArtistID,'') = ?{alive} ORDER BY ID"
                ),
                &[&name, &aa_s],
            )?
        } else {
            query_rows(
                self.tx,
                &format!("SELECT ID FROM djmdAlbum WHERE Name = ?{alive} ORDER BY ID"),
                &[&name],
            )?
        };
        let id = match found.first().and_then(|r| text(r, "ID")) {
            Some(id) => id,
            None => {
                let id = self.new_id("djmdAlbum", &key.1)?;
                let mut vals: Vals = vec![("Name", txt(name))];
                if let Some(a) = &aa {
                    vals.push(("AlbumArtistID", txt(a.clone())));
                }
                self.insert_new("djmdAlbum", &id, vals)?;
                id
            }
        };
        self.lookups.insert(key, Some(id.clone()));
        Ok(Some(id))
    }

    // ---- tracks --------------------------------------------------------------------------

    fn load_existing_tracks(&mut self) -> Result<(), TruelibError> {
        let info = &self.info["djmdContent"];
        let rows = query_rows(
            self.tx,
            &format!(
                "SELECT {} FROM djmdContent WHERE 1=1{}",
                info.sel(&["ID", "FolderPath", "AnalysisDataPath", "Rating", "UUID"]),
                info.alive()
            ),
            &[],
        )?;
        for r in rows {
            let (Some(id), Some(raw)) = (text(&r, "ID"), text(&r, "FolderPath")) else {
                continue;
            };
            let cp = if file_url::is_file_url(&raw) {
                file_url::decode(&raw)
            } else {
                CanonicalPath::parse(&raw)
            };
            // Rows the reader would skip (no usable path) do not count as tracks either.
            let Ok(cp) = cp else { continue };
            if self.opts.mode != WriteMode::Replace {
                self.expect.min_tracks += 1;
            }
            self.existing.insert(
                cp.match_key(),
                Existing {
                    id,
                    analysed: text(&r, "AnalysisDataPath").is_some(),
                    rating_raw: int(&r, "Rating").is_some_and(|v| v > 5),
                    uuid: text(&r, "UUID"),
                },
            );
        }
        Ok(())
    }

    fn timing(&mut self, path: &Path) -> Timing {
        if path.is_file() {
            let r = self.cache.resolve(&ID, path);
            Timing {
                frame: r.frame,
                probe: r.probe,
                file_found: true,
            }
        } else {
            Timing {
                frame: TimingFrame::Gapless,
                probe: Arc::new(AudioProbe::from_extension(path)),
                file_found: false,
            }
        }
    }

    fn write_track(&mut self, idx: usize) -> Result<(), TruelibError> {
        let lib = self.lib;
        let t = &lib.tracks[idx];
        let skip = |w: &mut Writer<'_>, why: String| {
            w.report
                .push_loss(Some(t.id), None, LossKind::TrackSkipped(why.clone()), why);
        };
        let cp = match CanonicalPath::from_path(&t.location.path) {
            Ok(cp) => cp,
            Err(e) => {
                skip(
                    self,
                    format!("path {} is not absolute: {e}", t.location.path.display()),
                );
                return Ok(());
            }
        };
        let key = cp.match_key();
        // The extension is what rekordbox goes by; `file.codec` is only a fallback.
        let codec = cp
            .extension()
            .filter(|x| !x.is_empty())
            .map(Codec::from_extension)
            .or_else(|| t.file.codec.clone());
        let file_type = match &codec {
            Some(Codec::Mp3) => Some(1),
            Some(Codec::Aac | Codec::Alac) => Some(4),
            Some(Codec::Flac) => Some(5),
            Some(Codec::Wav) => Some(11),
            Some(Codec::Aiff) => Some(12),
            _ => None,
        };
        let existing_id = self.existing.get(&key).map(|e| e.id.clone());
        if file_type.is_none() && existing_id.is_none() {
            skip(
                self,
                format!(
                    "rekordbox cannot play {} files: {}",
                    codec
                        .as_ref()
                        .map(|c| format!("{c:?}"))
                        .unwrap_or_else(|| "unknown".into()),
                    cp.as_str()
                ),
            );
            return Ok(());
        }
        let timing = self.timing(&t.location.path);

        // Values common to insert and update.
        let mut vals: Vals = Vec::new();
        let tags = &t.tags;
        if let Some(v) = &tags.title {
            vals.push(("Title", txt(v.clone())));
        }
        for (field, value, col) in [
            ("artist", &tags.artist, "ArtistID"),
            ("remixer", &tags.remixer, "RemixerID"),
            ("composer", &tags.composer, "ComposerID"),
            ("original artist", &tags.original_artist, "OrgArtistID"),
        ] {
            if let Some(v) = value {
                match self.artist(v)? {
                    Some(id) => vals.push((col, txt(id))),
                    None => self.field_lost(t, field),
                }
            }
        }
        if let Some(v) = &tags.album {
            match self.album(v, tags.album_artist.as_deref())? {
                Some(id) => vals.push(("AlbumID", txt(id))),
                None => self.field_lost(t, "album"),
            }
        }
        if let Some(v) = &tags.genre {
            match self.named("djmdGenre", "Name", v, Vec::new())? {
                Some(id) => vals.push(("GenreID", txt(id))),
                None => self.field_lost(t, "genre"),
            }
        }
        if let Some(v) = &tags.label {
            match self.named("djmdLabel", "Name", v, Vec::new())? {
                Some(id) => vals.push(("LabelID", txt(id))),
                None => self.field_lost(t, "label"),
            }
        }
        if let Some(k) = t.key {
            match self.named("djmdKey", "ScaleName", &key_to_tonality(k), Vec::new())? {
                Some(id) => vals.push(("KeyID", txt(id))),
                None => self.field_lost(t, "key"),
            }
        }
        if let Some(v) = &tags.comment {
            vals.push(("Commnt", txt(v.clone())));
        }
        if let Some(v) = tags.year {
            vals.push(("ReleaseYear", Value::Integer(i64::from(v))));
        }
        if let Some(v) = tags.track_no {
            vals.push(("TrackNo", Value::Integer(i64::from(v))));
        }
        if let Some(v) = tags.disc_no {
            vals.push(("DiscNo", Value::Integer(i64::from(v))));
        }
        for (field, present) in [
            ("grouping", tags.grouping.is_some()),
            ("mix name", tags.mix_name.is_some()),
            ("isrc", tags.isrc.is_some()),
        ] {
            if present {
                self.field_lost(t, field);
            }
        }
        if let Some(c) = &t.color {
            let (idx, exact) = nearest_track_color(c.rgb);
            vals.push(("ColorID", Value::Integer(idx as i64 + 1)));
            if !exact {
                self.report.push_loss(
                    Some(t.id),
                    None,
                    LossKind::ColorApproximated,
                    format!(
                        "track colour {:?} mapped to rekordbox colour {}",
                        c.rgb,
                        idx + 1
                    ),
                );
            }
        }
        let bpm = t.bpm.or_else(|| {
            t.grid
                .as_ref()
                .and_then(|g| g.markers.first())
                .map(|m| m.bpm)
        });
        let analysed = self.existing.get(&key).map(|e| e.analysed).unwrap_or(false);
        if let Some(b) = bpm.filter(|b| *b > 0.0 && b.is_finite()) {
            // An analysed track's BPM belongs to its ANLZ grid, which stays as it is.
            if !analysed {
                vals.push(("BPM", Value::Integer((b * 100.0).round() as i64)));
            }
        }
        let length = t
            .file
            .duration_ms
            .or(timing.probe.duration)
            .map(|m| (m.0 / 1000.0).round() as i64)
            .filter(|s| *s > 0);
        if let Some(s) = length {
            vals.push(("Length", Value::Integer(s)));
        }
        if let Some(v) = t.file.bitrate.or(timing.probe.bitrate_kbps) {
            vals.push(("BitRate", Value::Integer(i64::from(v))));
        }
        if let Some(v) = t.file.sample_rate.or(timing.probe.sample_rate) {
            vals.push(("SampleRate", Value::Integer(i64::from(v))));
        }
        if let Some(v) = t.file.size {
            vals.push(("FileSize", Value::Integer(v as i64)));
        }
        if let Some(c) = t.play_count {
            vals.push(("DJPlayCount", Value::Integer(i64::from(c))));
        }
        if t.grid.is_some() {
            self.report.push_loss(
                Some(t.id),
                None,
                LossKind::FieldUnsupported("beat grid".into()),
                "beat grids live in ANLZ files, which the master.db writer does not write",
            );
        }

        let (content_id, uuid, creating, mut touched) = match existing_id {
            Some(id) => {
                let e = &self.existing[&key];
                let rating = t.rating.map(|s| {
                    if e.rating_raw {
                        i64::from(stars_to_rating(s))
                    } else {
                        i64::from(s.min(5))
                    }
                });
                let uuid = e.uuid.clone();
                if let Some(r) = rating {
                    vals.push(("Rating", Value::Integer(r)));
                }
                let changed = self.update_changed("djmdContent", &id, vals)?;
                (id, uuid, false, changed)
            }
            None => {
                let id = self.new_id("djmdContent", &key)?;
                if let Some(s) = t.rating {
                    vals.push(("Rating", Value::Integer(i64::from(s.min(5)))));
                }
                vals.push(("FolderPath", txt(cp.to_forward_slash_string())));
                if let Some(n) = cp.file_name() {
                    vals.push(("FileNameL", txt(n)));
                }
                if let Some(ft) = file_type {
                    vals.push(("FileType", Value::Integer(ft)));
                }
                let added = t.date_added.unwrap_or_else(Utc::now);
                vals.push(("StockDate", txt(added.format("%Y-%m-%d").to_string())));
                vals.push(("DateCreated", txt(self.now.clone())));
                self.insert_new("djmdContent", &id, vals)?;
                let uuid = Some(pseudo_uuid(&format!("djmdContent:{id}")));
                self.existing.insert(
                    key.clone(),
                    Existing {
                        id: id.clone(),
                        analysed: false,
                        rating_raw: false,
                        uuid: uuid.clone(),
                    },
                );
                (id, uuid, true, true)
            }
        };
        self.kept.insert(content_id.clone());
        self.content_of[idx] = Some(content_id.clone());
        self.expect.tracks.push(key);

        touched |= self.write_cues(&content_id, uuid.as_deref(), t, &timing, creating)?;
        if touched {
            self.report.tracks_written += 1;
        }
        Ok(())
    }

    fn field_lost(&mut self, t: &Track, field: &str) {
        self.report.push_loss(
            Some(t.id),
            None,
            LossKind::FieldUnsupported(field.to_string()),
            format!("{field} cannot be stored in this master.db"),
        );
    }

    // ---- cues ----------------------------------------------------------------------------

    fn write_cues(
        &mut self,
        content_id: &str,
        content_uuid: Option<&str>,
        t: &Track,
        timing: &Timing,
        creating: bool,
    ) -> Result<bool, TruelibError> {
        let policy = if creating {
            CuePolicy::Overwrite
        } else {
            self.opts.cue_policy
        };
        if policy == CuePolicy::Skip || t.cues.is_empty() {
            return Ok(false);
        }
        if !timing.file_found {
            self.report.push_loss(
                Some(t.id),
                None,
                LossKind::FieldUnsupported("timing".into()),
                "audio file not found: cue positions written as given, without codec offsets",
            );
        }

        // Model cues to rows.
        let mut model: Vec<(Option<u8>, CueRow)> = Vec::new();
        let mut used_slots: HashSet<u8> = HashSet::new();
        let mut cues: Vec<&Cue> = t.cues.iter().collect();
        cues.sort_by(|a, b| {
            (a.slot.is_none(), a.slot, a.start.0.to_bits())
                .partial_cmp(&(b.slot.is_none(), b.slot, b.start.0.to_bits()))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for c in cues {
            if let Some(s) = c.slot {
                if s > 15 {
                    self.report.push_loss(
                        Some(t.id),
                        None,
                        LossKind::HotCueDropped,
                        format!("hot cue slot {s} does not exist (A-P only)"),
                    );
                    continue;
                }
                if !used_slots.insert(s) {
                    self.report.push_loss(
                        Some(t.id),
                        None,
                        LossKind::HotCueDropped,
                        format!("two hot cues in slot {s}; the second one was dropped"),
                    );
                    continue;
                }
            }
            if !matches!(c.kind, CueKind::Cue | CueKind::Loop) {
                self.report.push_loss(
                    Some(t.id),
                    None,
                    LossKind::CueKindConverted(format!("{:?}", c.kind)),
                    format!(
                        "{:?} cue written as a plain cue (rows of this kind do not exist)",
                        c.kind
                    ),
                );
            }
            let native = |m: Ms| {
                (from_canonical(m, &timing.frame, &timing.probe))
                    .round()
                    .max(0.0) as i64
            };
            let is_loop = c.kind == CueKind::Loop && c.end.is_some();
            let start = native(c.start);
            let end = if is_loop {
                native(c.end.unwrap_or(c.start))
            } else {
                -1
            };
            let end = if is_loop && end <= start { -1 } else { end };
            let (kind, color_idx, color) = match c.slot {
                Some(s) => {
                    let kind = if s <= 2 {
                        i64::from(s) + 1
                    } else {
                        i64::from(s) + 2
                    };
                    let idx = match c.color {
                        Some(rgb) => {
                            let (i, exact) = hot_cue_index(rgb);
                            if !exact {
                                self.report.push_loss(
                                    Some(t.id),
                                    None,
                                    LossKind::ColorApproximated,
                                    format!("hot cue colour {rgb:?} mapped to rekordbox colour index {i}"),
                                );
                            }
                            i
                        }
                        None => 0,
                    };
                    (kind, idx, -1)
                }
                None => {
                    // rekordbox itself colours memory cues only with one of its 8 track
                    // colours (`Color`); the hot cue palette index is stored as well so that
                    // every colour round-trips (rekordbox is expected to ignore it).
                    let (color, idx) = match c.color {
                        Some(rgb) => {
                            let (i, exact) = hot_cue_index(rgb);
                            let own = TRACK_COLORS.iter().position(|x| *x == rgb);
                            if !exact && own.is_none() {
                                self.report.push_loss(
                                    Some(t.id),
                                    None,
                                    LossKind::ColorApproximated,
                                    format!("memory cue colour {rgb:?} mapped to rekordbox colour index {i}"),
                                );
                            }
                            // rekordbox's own colour needs no palette index (and an unchanged row stays
                            // unchanged).
                            own.map_or((-1, i), |p| (p as i64, 0))
                        }
                        None => (-1, 0),
                    };
                    (0, idx, color)
                }
            };
            model.push((
                c.slot,
                CueRow {
                    kind,
                    start,
                    micros: (from_canonical(c.start, &timing.frame, &timing.probe) * 1000.0)
                        .round()
                        .max(0.0) as i64,
                    end,
                    color,
                    color_idx,
                    active: is_loop && c.active_loop,
                    name: c.name.clone().filter(|n| !n.is_empty()),
                },
            ));
        }

        // Existing rows.
        let info = &self.info["djmdCue"];
        let rows = query_rows(
            self.tx,
            &format!(
                "SELECT {} FROM djmdCue WHERE ContentID = ?{}",
                info.sel(&[
                    "ID",
                    "Kind",
                    "InMsec",
                    "OutMsec",
                    "Color",
                    "ColorTableIndex",
                    "ActiveLoop",
                    "Comment"
                ]),
                info.alive()
            ),
            &[&content_id],
        )?;
        struct Old {
            id: String,
            slot: Option<u8>,
            row: CueRow,
        }
        let old: Vec<Old> = rows
            .iter()
            .filter_map(|r| {
                let kind = int(r, "Kind")?;
                let slot = slot_of(kind)?; // unknown kinds stay untouched
                Some(Old {
                    id: text(r, "ID")?,
                    slot,
                    row: CueRow {
                        // Kind 4 (Active Loop) reads as a memory loop with the flag set.
                        kind: if kind == 4 { 0 } else { kind },
                        start: int(r, "InMsec").unwrap_or(0),
                        micros: 0,
                        end: int(r, "OutMsec").filter(|o| *o > 0).unwrap_or(-1),
                        color: int(r, "Color").unwrap_or(-1),
                        color_idx: int(r, "ColorTableIndex").unwrap_or(0),
                        active: kind == 4 || int(r, "ActiveLoop").unwrap_or(0) != 0,
                        name: text(r, "Comment"),
                    },
                })
            })
            .collect();

        let (delete, add): (Vec<&Old>, Vec<&(Option<u8>, CueRow)>) = match policy {
            CuePolicy::Overwrite => {
                // Identical sets: nothing to do (keeps the rows and their USNs).
                let same = old.len() == model.len() && {
                    let mut a: Vec<_> = old.iter().map(|o| o.row.sig()).collect();
                    let mut b: Vec<_> = model.iter().map(|(_, r)| r.sig()).collect();
                    a.sort();
                    b.sort();
                    a == b
                };
                if same {
                    return Ok(false);
                }
                (old.iter().collect(), model.iter().collect())
            }
            CuePolicy::FillEmpty => {
                let old_hot: HashSet<u8> = old.iter().filter_map(|o| o.slot).collect();
                let has_memory = old.iter().any(|o| o.slot.is_none());
                let add = model
                    .iter()
                    .filter(|(slot, _)| match slot {
                        Some(s) => !old_hot.contains(s),
                        None => !has_memory,
                    })
                    .collect();
                (Vec::new(), add)
            }
            CuePolicy::Skip => return Ok(false),
        };
        if delete.is_empty() && add.is_empty() {
            return Ok(false);
        }
        for o in delete {
            self.soft_delete("djmdCue", &o.id)?;
        }
        let ncue = self.info["djmdCue"].has("ContentUUID");
        for (n, (_, r)) in add.into_iter().enumerate() {
            let id = self.new_id(
                "djmdCue",
                &format!("{content_id}:{n}:{}:{}", r.kind, r.start),
            )?;
            let mut vals: Vals = vec![
                ("ContentID", txt(content_id)),
                ("InMsec", Value::Integer(r.start)),
                ("CueMicrosec", Value::Integer(r.micros)),
                ("OutMsec", Value::Integer(r.end)),
                ("Kind", Value::Integer(r.kind)),
                ("Color", Value::Integer(r.color)),
                ("ColorTableIndex", Value::Integer(r.color_idx)),
                ("ActiveLoop", Value::Integer(i64::from(r.active))),
            ];
            if let Some(n) = &r.name {
                vals.push(("Comment", txt(n.clone())));
            }
            if let (true, Some(u)) = (ncue, content_uuid) {
                vals.push(("ContentUUID", txt(u)));
            }
            self.insert_new("djmdCue", &id, vals)?;
        }
        Ok(true)
    }

    // ---- playlists -----------------------------------------------------------------------

    fn load_playlists(&mut self) -> Result<(), TruelibError> {
        let info = &self.info["djmdPlaylist"];
        let rows = query_rows(
            self.tx,
            &format!(
                "SELECT {} FROM djmdPlaylist WHERE 1=1{} ORDER BY Seq, ID",
                info.sel(&["ID", "Name", "Attribute", "ParentID", "Seq", "SmartList"]),
                info.alive()
            ),
            &[],
        )?;
        for r in rows {
            let Some(id) = text(&r, "ID") else { continue };
            let parent = norm_parent(text(&r, "ParentID"));
            let seq = int(&r, "Seq").unwrap_or(0);
            let s = self.pl_seq.entry(parent.clone()).or_insert(0);
            *s = (*s).max(seq);
            self.pl_children.entry(parent).or_default().push(id.clone());
            self.pl.insert(
                id.clone(),
                PlRow {
                    id,
                    name: text(&r, "Name").unwrap_or_default(),
                    attr: int(&r, "Attribute").unwrap_or(0),
                    smart: text(&r, "SmartList"),
                },
            );
        }
        Ok(())
    }

    fn find_child(&self, parent: &str, name: &str, folder: bool) -> Option<&PlRow> {
        self.pl_children
            .get(parent)?
            .iter()
            .filter_map(|id| self.pl.get(id))
            .find(|p| p.name == name && (p.attr == 1) == folder)
    }

    fn write_nodes(
        &mut self,
        nodes: &[Node],
        parent: &str,
        path: &str,
    ) -> Result<(), TruelibError> {
        for node in nodes {
            let name = node.name().to_string();
            let full = if path.is_empty() {
                name.clone()
            } else {
                format!("{path}/{name}")
            };
            match node {
                Node::Folder { children, .. } => {
                    let id = match self.find_child(parent, &name, true) {
                        Some(p) => p.id.clone(),
                        None => self.new_playlist(parent, &name, 1, None)?,
                    };
                    self.visited_playlists.insert(id.clone());
                    self.expect.playlists.push(name);
                    self.write_nodes(children, &id, &full)?;
                }
                Node::Smart {
                    rules,
                    materialized,
                    ..
                } => {
                    let native = rules
                        .native
                        .as_ref()
                        // Only well-formed rekordbox rules are written natively; anything else
                        // could make rekordbox choke on the playlist.
                        .filter(|(f, x)| *f == ID && super::smart::parse(x).is_ok())
                        .map(|(_, x)| x.clone());
                    match native {
                        Some(xml) => {
                            let id = match self.find_child(parent, &name, false) {
                                Some(p) if p.attr == 4 => {
                                    let (id, old) = (p.id.clone(), p.smart.clone());
                                    let xml = with_node_id(&xml, &id);
                                    if old.as_deref() != Some(xml.as_str())
                                        && self.update_changed(
                                            "djmdPlaylist",
                                            &id,
                                            vec![("SmartList", txt(xml.clone()))],
                                        )?
                                    {
                                        self.report.playlists_written += 1;
                                    }
                                    id
                                }
                                Some(p) => {
                                    // A plain playlist of that name exists: do not turn it
                                    // into a smart one.
                                    let pid = p.id.clone();
                                    self.report.push_loss(
                                        None,
                                        Some(full.clone()),
                                        LossKind::SmartPlaylistMaterialized,
                                        "a plain playlist with this name exists in the target; \
                                         the smart rules were not written",
                                    );
                                    pid
                                }
                                None => {
                                    let id = self.new_playlist(parent, &name, 4, Some(&xml))?;
                                    self.report.playlists_written += 1;
                                    id
                                }
                            };
                            self.visited_playlists.insert(id);
                            self.expect.playlists.push(name);
                        }
                        None => {
                            self.report.push_loss(
                                None,
                                Some(full.clone()),
                                LossKind::SmartPlaylistMaterialized,
                                "smart playlist has no rekordbox rules; written as a plain \
                                 playlist of its current tracks",
                            );
                            self.write_plain(parent, &name, &full, materialized)?;
                        }
                    }
                }
                Node::Playlist { entries, .. } => {
                    self.write_plain(parent, &name, &full, entries)?;
                }
            }
        }
        Ok(())
    }

    fn new_playlist(
        &mut self,
        parent: &str,
        name: &str,
        attr: i64,
        smart: Option<&str>,
    ) -> Result<String, TruelibError> {
        let id = self.new_id("djmdPlaylist", &format!("{parent}/{name}"))?;
        let seq = self.pl_seq.entry(parent.to_string()).or_insert(0);
        *seq += 1;
        let seq = *seq;
        let mut vals: Vals = vec![
            ("Seq", Value::Integer(seq)),
            ("Name", txt(name)),
            ("Attribute", Value::Integer(attr)),
            ("ParentID", txt(parent)),
        ];
        let smart = smart.map(|x| with_node_id(x, &id));
        if let Some(x) = &smart {
            vals.push(("SmartList", txt(x.clone())));
        }
        self.insert_new("djmdPlaylist", &id, vals)?;
        self.pl_children
            .entry(parent.to_string())
            .or_default()
            .push(id.clone());
        self.pl.insert(
            id.clone(),
            PlRow {
                id: id.clone(),
                name: name.to_string(),
                attr,
                smart,
            },
        );
        Ok(id)
    }

    fn write_plain(
        &mut self,
        parent: &str,
        name: &str,
        full: &str,
        entries: &[truelib_core::model::TrackId],
    ) -> Result<(), TruelibError> {
        // Replace makes the database match the library: a smart playlist the library holds
        // as a plain one becomes plain (Upsert keeps the user's smart playlist, below).
        if self.opts.mode == WriteMode::Replace {
            if let Some(p) = self.find_child(parent, name, false).filter(|p| p.attr == 4) {
                let id = p.id.clone();
                self.update_changed(
                    "djmdPlaylist",
                    &id,
                    vec![("Attribute", Value::Integer(0)), ("SmartList", Value::Null)],
                )?;
                if let Some(row) = self.pl.get_mut(&id) {
                    row.attr = 0;
                    row.smart = None;
                }
                self.report.playlists_written += 1;
            }
        }
        let (id, created) = match self.find_child(parent, name, false) {
            Some(p) if p.attr == 4 => {
                let id = p.id.clone();
                self.report.push_loss(
                    None,
                    Some(full.to_string()),
                    LossKind::FieldUnsupported("playlist entries".into()),
                    "the target playlist is a smart playlist; entries were not written",
                );
                self.visited_playlists.insert(id);
                self.expect.playlists.push(name.to_string());
                return Ok(());
            }
            Some(p) => (p.id.clone(), false),
            None => (self.new_playlist(parent, name, 0, None)?, true),
        };
        self.visited_playlists.insert(id.clone());
        self.expect.playlists.push(name.to_string());

        let mut desired: Vec<String> = Vec::new();
        for tid in entries {
            match self.content_of.get(tid.0 as usize).cloned().flatten() {
                Some(c) => desired.push(c),
                None => self.report.push_loss(
                    Some(*tid),
                    Some(full.to_string()),
                    LossKind::TrackSkipped("track was not written".into()),
                    "playlist entry dropped: its track is not in master.db",
                ),
            }
        }

        let sp = &self.info["djmdSongPlaylist"];
        let rows = query_rows(
            self.tx,
            &format!(
                "SELECT {} FROM djmdSongPlaylist WHERE PlaylistID = ?{} ORDER BY TrackNo, ID",
                sp.sel(&["ID", "ContentID", "TrackNo"]),
                sp.alive()
            ),
            &[&id],
        )?;
        let have: Vec<(String, String, i64)> = rows
            .iter()
            .filter_map(|r| {
                Some((
                    text(r, "ID")?,
                    text(r, "ContentID")?,
                    int(r, "TrackNo").unwrap_or(0),
                ))
            })
            .collect();

        let mut to_add: Vec<String> = Vec::new();
        let mut next_no = 1;
        if self.opts.mode == WriteMode::Replace {
            let have_ids: Vec<&String> = have.iter().map(|(_, c, _)| c).collect();
            let want: Vec<&String> = desired.iter().collect();
            if have_ids != want {
                for (row_id, _, _) in &have {
                    self.soft_delete("djmdSongPlaylist", row_id)?;
                }
                to_add = desired;
            }
        } else {
            // Upsert only adds what is missing (counting duplicates), at the end.
            let mut counts: HashMap<&str, usize> = HashMap::new();
            for (_, c, _) in &have {
                *counts.entry(c.as_str()).or_default() += 1;
            }
            let mut seen: HashMap<String, usize> = HashMap::new();
            for c in desired {
                let n = seen.entry(c.clone()).or_default();
                *n += 1;
                if *n > counts.get(c.as_str()).copied().unwrap_or(0) {
                    to_add.push(c);
                }
            }
            next_no = have.iter().map(|(_, _, n)| *n).max().unwrap_or(0) + 1;
        }
        let changed = created || !to_add.is_empty();
        for (i, c) in to_add.into_iter().enumerate() {
            let sid = self.new_id("djmdSongPlaylist", &format!("{id}:{i}:{c}"))?;
            let mut vals: Vals = vec![
                ("PlaylistID", txt(id.clone())),
                ("ContentID", txt(c.clone())),
                ("TrackNo", Value::Integer(next_no + i as i64)),
            ];
            let _ = &mut vals;
            self.insert_new("djmdSongPlaylist", &sid, vals)?;
        }
        if changed {
            self.report.playlists_written += 1;
        }
        Ok(())
    }

    // ---- Replace -------------------------------------------------------------------------

    fn replace_cleanup(&mut self) -> Result<(), TruelibError> {
        // Playlists the source does not have (and their entries).
        let stale: Vec<String> = {
            let mut v: Vec<String> = self
                .pl
                .keys()
                .filter(|id| !self.visited_playlists.contains(*id))
                .cloned()
                .collect();
            v.sort();
            v
        };
        for id in &stale {
            let sp = &self.info["djmdSongPlaylist"];
            let rows = query_rows(
                self.tx,
                &format!(
                    "SELECT ID FROM djmdSongPlaylist WHERE PlaylistID = ?{}",
                    sp.alive()
                ),
                &[id],
            )?;
            for r in rows {
                if let Some(sid) = text(&r, "ID") {
                    self.soft_delete("djmdSongPlaylist", &sid)?;
                }
            }
            self.soft_delete("djmdPlaylist", id)?;
        }
        // Tracks the source does not have (only rows with a usable path were indexed).
        let mut stale_tracks: Vec<String> = self
            .existing
            .values()
            .filter(|e| !self.kept.contains(&e.id))
            .map(|e| e.id.clone())
            .collect();
        stale_tracks.sort();
        for id in stale_tracks {
            for (table, col) in [("djmdCue", "ContentID"), ("djmdSongPlaylist", "ContentID")] {
                let info = &self.info[table];
                let rows = query_rows(
                    self.tx,
                    &format!("SELECT ID FROM \"{table}\" WHERE {col} = ?{}", info.alive()),
                    &[&id],
                )?;
                for r in rows {
                    if let Some(rid) = text(&r, "ID") {
                        self.soft_delete(table, &rid)?;
                    }
                }
            }
            self.soft_delete("djmdContent", &id)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
struct CueRow {
    kind: i64,
    start: i64,
    micros: i64,
    end: i64,
    color: i64,
    color_idx: i64,
    active: bool,
    name: Option<String>,
}

impl CueRow {
    /// What identifies a cue for "is it already there?".
    fn sig(&self) -> (i64, i64, i64, i64, i64, bool, String) {
        (
            self.kind,
            self.start,
            self.end,
            self.color,
            self.color_idx,
            self.active,
            self.name.clone().unwrap_or_default(),
        )
    }
}

/// Index into `TRACK_COLORS` of the closest colour, and whether it is exact.
fn nearest_track_color(rgb: Rgb) -> (usize, bool) {
    let dist = |c: &Rgb| {
        let d = |a: u8, b: u8| (i32::from(a) - i32::from(b)).pow(2);
        d(c.0, rgb.0) + d(c.1, rgb.1) + d(c.2, rgb.2)
    };
    let (i, c) = TRACK_COLORS
        .iter()
        .enumerate()
        .min_by_key(|(_, c)| dist(c))
        .unwrap_or((0, &TRACK_COLORS[0]));
    (i, *c == rgb)
}

/// Sets the `Id` attribute of the first `<NODE ...>` of a smart list's XML to `id`.
fn with_node_id(xml: &str, id: &str) -> String {
    let Some(n) = xml.find("<NODE") else {
        return xml.to_string();
    };
    let Some(a) = xml[n..].find(" Id=\"").map(|i| n + i + 5) else {
        return xml.to_string();
    };
    let Some(b) = xml[a..].find('"').map(|i| a + i) else {
        return xml.to_string();
    };
    format!("{}{}{}", &xml[..a], id, &xml[b..])
}
