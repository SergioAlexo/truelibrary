//! Our own DDL for fresh databases, version constants and small SQLite helpers.
//!
//! The DDL is deliberately minimal: only the tables and columns this crate reads or writes,
//! plain TEXT/INTEGER/REAL/BLOB affinities, our own column order, no declared widths and no
//! copied defaults. Names are facts (see `docs/formats/mixxx.md`); it is not Mixxx's schema. Every reader/writer query discovers the columns that really
//! exist (`PRAGMA table_info`) and only touches those, so databases created by real Mixxx
//! with more or fewer columns work.

use std::collections::{BTreeSet, HashMap};

use rusqlite::types::Value;
use rusqlite::Connection;
use truelib_core::TruelibError;

/// Database versions (`settings.mixxx.schema.version`) the writer accepts for upsert.
pub const SUPPORTED_DB_VERSIONS: std::ops::RangeInclusive<i64> = 30..=45;
/// Version stamped on databases created by `WriteMode::Create`.
pub const CREATE_DB_VERSION: i64 = 40;
/// `settings` key holding the schema version.
pub const VERSION_KEY: &str = "mixxx.schema.version";
/// `settings` rows stamped on databases created by `WriteMode::Create`, with the values a
/// real version 40 database holds.
pub(crate) const CREATE_SETTINGS: [(&str, i64); 3] = [
    (VERSION_KEY, CREATE_DB_VERSION),
    ("mixxx.schema.min_compatible_version", 3),
    ("mixxx.schema.last_used_version", CREATE_DB_VERSION),
];

pub(crate) const DDL: &str = "
CREATE TABLE settings (
    name TEXT UNIQUE,
    value TEXT,
    locked INTEGER,
    hidden INTEGER
);
CREATE TABLE track_locations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    location TEXT UNIQUE,
    directory TEXT,
    filename TEXT,
    filesize INTEGER,
    fs_deleted INTEGER,
    needs_verification INTEGER
);
CREATE TABLE library (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    location INTEGER,
    title TEXT,
    artist TEXT,
    album TEXT,
    album_artist TEXT,
    genre TEXT,
    composer TEXT,
    grouping TEXT,
    comment TEXT,
    year TEXT,
    tracknumber TEXT,
    url TEXT,
    duration REAL,
    bpm REAL,
    bpm_lock INTEGER,
    key TEXT,
    key_id INTEGER,
    rating INTEGER,
    color INTEGER,
    timesplayed INTEGER,
    last_played_at TEXT,
    datetime_added TEXT,
    bitrate INTEGER,
    samplerate INTEGER,
    channels INTEGER,
    filetype TEXT,
    replaygain REAL,
    header_parsed INTEGER,
    mixxx_deleted INTEGER,
    beats_version TEXT,
    beats_sub_version TEXT,
    beats BLOB,
    keys_version TEXT,
    keys_sub_version TEXT,
    keys BLOB
);
CREATE TABLE cues (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    track_id INTEGER,
    type INTEGER,
    position INTEGER,
    length INTEGER,
    hotcue INTEGER,
    label TEXT,
    color INTEGER,
    source INTEGER
);
CREATE INDEX cues_track_id ON cues (track_id);
CREATE TABLE Playlists (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT,
    position INTEGER,
    hidden INTEGER
);
CREATE TABLE PlaylistTracks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    playlist_id INTEGER,
    track_id INTEGER,
    position INTEGER
);
CREATE TABLE crates (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT UNIQUE,
    count INTEGER
);
CREATE TABLE crate_tracks (
    crate_id INTEGER,
    track_id INTEGER,
    UNIQUE (crate_id, track_id)
);
";

/// One row as column name -> value.
pub(crate) type Row = HashMap<String, Value>;

pub(crate) fn table_exists(conn: &Connection, table: &str) -> Result<bool, TruelibError> {
    let n: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND lower(name) = lower(?1)",
        [table],
        |r| r.get(0),
    )?;
    Ok(n > 0)
}

/// Lower-cased column names of `table` (empty if it does not exist).
pub(crate) fn columns(conn: &Connection, table: &str) -> Result<BTreeSet<String>, TruelibError> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info(\"{table}\")"))?;
    let names = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(names.into_iter().map(|n| n.to_lowercase()).collect())
}

/// Runs `sql` and returns every row with lower-cased column names.
pub(crate) fn query_rows(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<Row>, TruelibError> {
    let mut stmt = conn.prepare(sql)?;
    let names: Vec<String> = stmt.column_names().map(|n| n.to_lowercase()).collect();
    let rows = stmt
        .query_map(params, |r| {
            let mut row = Row::new();
            for (i, n) in names.iter().enumerate() {
                row.insert(n.clone(), r.get::<_, Value>(i)?);
            }
            Ok(row)
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Text value; numbers are formatted, empty text is `None`.
pub(crate) fn txt(r: &Row, k: &str) -> Option<String> {
    match r.get(k)? {
        Value::Text(s) if !s.is_empty() => Some(s.clone()),
        Value::Integer(i) => Some(i.to_string()),
        Value::Real(f) => Some(f.to_string()),
        _ => None,
    }
}

pub(crate) fn int(r: &Row, k: &str) -> Option<i64> {
    match r.get(k)? {
        Value::Integer(i) => Some(*i),
        Value::Real(f) if f.is_finite() => Some(*f as i64),
        Value::Text(s) => s.trim().parse().ok(),
        _ => None,
    }
}

pub(crate) fn real(r: &Row, k: &str) -> Option<f64> {
    match r.get(k)? {
        Value::Integer(i) => Some(*i as f64),
        Value::Real(f) if f.is_finite() => Some(*f),
        Value::Text(s) => s.trim().parse().ok().filter(|f: &f64| f.is_finite()),
        _ => None,
    }
}

pub(crate) fn blob(r: &Row, k: &str) -> Option<Vec<u8>> {
    match r.get(k)? {
        Value::Blob(b) => Some(b.clone()),
        _ => None,
    }
}

/// Reads `settings.mixxx.schema.version`; `Ok(None)` if there is no settings table or key.
pub(crate) fn db_version(conn: &Connection) -> Result<Option<i64>, TruelibError> {
    if !table_exists(conn, "settings")? {
        return Ok(None);
    }
    let v: Option<String> = conn
        .query_row(
            "SELECT value FROM settings WHERE name = ?1",
            [VERSION_KEY],
            |r| r.get(0),
        )
        .ok();
    Ok(v.and_then(|s| s.trim().parse().ok()))
}
