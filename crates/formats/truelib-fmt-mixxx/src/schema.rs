//! Our own DDL for fresh databases, version constants and small SQLite helpers.
//!
//! The DDL is written from the table/column names documented in `docs/formats/mixxx.md`; it
//! is not Mixxx's schema file. Every reader/writer query discovers the columns that really
//! exist (`PRAGMA table_info`) and only touches those, so databases created by real Mixxx
//! with more or fewer columns work.

use std::collections::{BTreeSet, HashMap};

use rusqlite::types::Value;
use rusqlite::Connection;
use truelib_core::TruelibError;

/// Database versions (`settings.mixxx.db.version`) the writer accepts for upsert.
pub const SUPPORTED_DB_VERSIONS: std::ops::RangeInclusive<i64> = 30..=45;
/// Version stamped on databases created by `WriteMode::Create`.
pub const CREATE_DB_VERSION: i64 = 40;
/// `settings` key holding the schema version.
pub const VERSION_KEY: &str = "mixxx.db.version";

pub(crate) const DDL: &str = "
CREATE TABLE settings (
    name TEXT UNIQUE NOT NULL,
    value TEXT,
    locked INTEGER DEFAULT 0,
    hidden INTEGER DEFAULT 0
);
CREATE TABLE track_locations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    location VARCHAR(512) UNIQUE,
    filename VARCHAR(512),
    directory VARCHAR(512),
    filesize INTEGER,
    fs_deleted INTEGER DEFAULT 0,
    needs_verification INTEGER DEFAULT 0
);
CREATE TABLE library (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    artist VARCHAR(48),
    title VARCHAR(48),
    album VARCHAR(48),
    year VARCHAR(16),
    genre VARCHAR(32),
    tracknumber VARCHAR(3),
    location INTEGER REFERENCES track_locations(id),
    comment VARCHAR(20),
    url VARCHAR(256),
    duration FLOAT,
    bitrate INTEGER,
    samplerate INTEGER,
    cuepoint INTEGER,
    bpm FLOAT,
    channels INTEGER,
    datetime_added DEFAULT CURRENT_TIMESTAMP,
    mixxx_deleted INTEGER DEFAULT 0,
    played INTEGER DEFAULT 0,
    header_parsed INTEGER DEFAULT 0,
    filetype VARCHAR(8) DEFAULT '?',
    replaygain FLOAT DEFAULT 0,
    timesplayed INTEGER DEFAULT 0,
    rating INTEGER DEFAULT 0,
    key VARCHAR(8) DEFAULT '',
    beats_version TEXT,
    beats_sub_version TEXT,
    beats BLOB,
    bpm_lock INTEGER DEFAULT 0,
    keys BLOB,
    keys_version TEXT,
    keys_sub_version TEXT,
    key_id INTEGER DEFAULT 0,
    grouping TEXT DEFAULT '',
    album_artist TEXT DEFAULT '',
    composer TEXT DEFAULT '',
    color INTEGER,
    last_played_at DATETIME
);
CREATE TABLE cues (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    track_id INTEGER NOT NULL REFERENCES library(id),
    type INTEGER NOT NULL DEFAULT 0,
    position INTEGER NOT NULL DEFAULT -1,
    length INTEGER NOT NULL DEFAULT 0,
    hotcue INTEGER NOT NULL DEFAULT -1,
    label TEXT NOT NULL DEFAULT '',
    color INTEGER,
    source INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX cues_track_id ON cues (track_id);
CREATE TABLE Playlists (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name VARCHAR(48),
    position INTEGER,
    hidden INTEGER DEFAULT 0 NOT NULL,
    date_created DEFAULT CURRENT_TIMESTAMP,
    date_modified DEFAULT CURRENT_TIMESTAMP,
    locked INTEGER DEFAULT 0
);
CREATE TABLE PlaylistTracks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    playlist_id INTEGER REFERENCES Playlists(id),
    track_id INTEGER REFERENCES library(id),
    position INTEGER,
    pl_datetime_added DEFAULT CURRENT_TIMESTAMP
);
CREATE TABLE crates (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT UNIQUE NOT NULL,
    count INTEGER DEFAULT 0,
    show INTEGER DEFAULT 1,
    locked INTEGER DEFAULT 0,
    autodj_source INTEGER DEFAULT 0
);
CREATE TABLE crate_tracks (
    crate_id INTEGER NOT NULL REFERENCES crates(id),
    track_id INTEGER NOT NULL REFERENCES library(id),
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

/// Reads `settings.mixxx.db.version`; `Ok(None)` if there is no settings table or key.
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
