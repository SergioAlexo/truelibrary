//! Builds a synthetic `mixxxdb.sqlite` for the tests. The DDL here is written independently
//! of the crate's own and deliberately differs: extra columns (`x_custom`), an extra table,
//! hidden playlists and cue types the crate does not map, so upsert preservation is real.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use rusqlite::Connection;
use truelib_core::{Location, ReadOptions, WriteMode, WriteOptions};
use truelib_fmt_mixxx::Mixxx;

pub const DDL: &str = "
CREATE TABLE settings (name TEXT UNIQUE NOT NULL, value TEXT, locked INTEGER DEFAULT 0, hidden INTEGER DEFAULT 0);
CREATE TABLE track_locations (id INTEGER PRIMARY KEY AUTOINCREMENT, location TEXT UNIQUE, filename TEXT,
    directory TEXT, filesize INTEGER, fs_deleted INTEGER DEFAULT 0, needs_verification INTEGER DEFAULT 0);
CREATE TABLE library (id INTEGER PRIMARY KEY AUTOINCREMENT, artist TEXT, title TEXT, album TEXT,
    year TEXT, genre TEXT, tracknumber TEXT, location INTEGER, comment TEXT, url TEXT, duration REAL,
    bitrate INTEGER, samplerate INTEGER, cuepoint INTEGER, bpm REAL, channels INTEGER,
    datetime_added TEXT, mixxx_deleted INTEGER DEFAULT 0, played INTEGER DEFAULT 0,
    header_parsed INTEGER DEFAULT 0, filetype TEXT DEFAULT '?', replaygain REAL DEFAULT 0,
    timesplayed INTEGER DEFAULT 0, rating INTEGER DEFAULT 0, key TEXT DEFAULT '',
    beats_version TEXT, beats_sub_version TEXT, beats BLOB, bpm_lock INTEGER DEFAULT 0,
    keys BLOB, keys_version TEXT, keys_sub_version TEXT, key_id INTEGER DEFAULT 0,
    grouping TEXT DEFAULT '', album_artist TEXT DEFAULT '', composer TEXT DEFAULT '',
    color INTEGER, last_played_at TEXT, x_custom TEXT);
CREATE TABLE cues (id INTEGER PRIMARY KEY AUTOINCREMENT, track_id INTEGER NOT NULL, type INTEGER NOT NULL DEFAULT 0,
    position INTEGER NOT NULL DEFAULT -1, length INTEGER NOT NULL DEFAULT 0, hotcue INTEGER NOT NULL DEFAULT -1,
    label TEXT NOT NULL DEFAULT '', color INTEGER NOT NULL DEFAULT 4294901760, source INTEGER DEFAULT 0);
CREATE TABLE Playlists (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT, position INTEGER,
    hidden INTEGER DEFAULT 0 NOT NULL, date_created TEXT, date_modified TEXT, locked INTEGER DEFAULT 0);
CREATE TABLE PlaylistTracks (id INTEGER PRIMARY KEY AUTOINCREMENT, playlist_id INTEGER, track_id INTEGER,
    position INTEGER, pl_datetime_added TEXT);
CREATE TABLE crates (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT UNIQUE NOT NULL, count INTEGER DEFAULT 0,
    show INTEGER DEFAULT 1, locked INTEGER DEFAULT 0, autodj_source INTEGER DEFAULT 0);
CREATE TABLE crate_tracks (crate_id INTEGER NOT NULL, track_id INTEGER NOT NULL, UNIQUE (crate_id, track_id));
CREATE TABLE track_analysis_extra (track_id INTEGER, blob BLOB);

INSERT INTO settings (name, value) VALUES ('mixxx.db.version', '40'), ('user.pref', 'keep me');
INSERT INTO track_locations (id, location, filename, directory, filesize) VALUES
 (1, '/music/Artist - One.mp3', 'Artist - One.mp3', '/music', 4000000),
 (2, '/music/ünïcødé/東京の夜.flac', '東京の夜.flac', '/music/ünïcødé', 9000000),
 (3, '/music/unrelated.wav', 'unrelated.wav', '/music', 1000),
 (4, '/music/deleted.mp3', 'deleted.mp3', '/music', 1000);
INSERT INTO library (id, artist, title, album, year, genre, tracknumber, location, comment, duration, bitrate,
    samplerate, bpm, channels, datetime_added, filetype, replaygain, timesplayed, rating, key, beats_version,
    beats_sub_version, beats, key_id, composer, color, last_played_at, x_custom, header_parsed) VALUES
 (1, 'Artist', 'One', 'Album', '2019-03-01', 'House', '3/12', 1, 'nice', 225.5, 320, 44100, 126.0, 2,
    '2023-11-14 22:13:20', 'mp3', -3.5, 12, 4, 'Am', 'BeatGrid-2.0', '', X'__BEATGRID__', 22, 'Comp',
    16711680, '2024-01-02 03:04:05', 'custom-1', 1),
 (2, 'Ünï', 'Tōkyō', NULL, NULL, NULL, NULL, 2, NULL, 300.0, 900, 48000, 0, 2, '2022-01-01 00:00:00',
    'flac', 0, 0, 0, '', 'BeatMap-1.0', '', X'__BEATMAP__', 0, '', NULL, NULL, 'custom-2', 1),
 (3, 'Other', 'Unrelated', NULL, NULL, NULL, NULL, 3, NULL, 10.0, 0, 44100, 100.0, 2, '2020-01-01 00:00:00',
    'wav', 0, 1, 1, '', NULL, NULL, NULL, 0, '', NULL, NULL, 'custom-3', 1);
INSERT INTO library (id, title, location, mixxx_deleted) VALUES (4, 'Gone', 4, 1);
INSERT INTO cues (track_id, type, position, length, hotcue, label, color, source) VALUES
 (1, 2, 88200, 0, -1, '', 4294901760, 2),
 (1, 1, 441000, 0, 0, 'Drop', 16711680, 2),
 (1, 1, 882000, 0, 3, '', 65280, 2),
 (1, 4, 1764000, 352800, 5, 'Loop A', 255, 2),
 (1, 4, 3528000, 176400, -1, 'Saved loop', 4294901760, 2),
 (1, 6, 0, 882000, -1, '', 4294901760, 1),
 (1, 7, 17640000, 882000, -1, '', 4294901760, 1),
 (1, 3, 100, 0, -1, 'beat marker', 4294901760, 0),
 (1, 8, 99, 0, -1, 'n60db', 4294901760, 1),
 (2, 1, 96000, 0, 1, 'Tokyo', 12345, 2),
 (3, 1, 100, 0, 2, 'keep', 1, 2),
 (3, 5, 200, 50, -1, 'jump', 1, 0);
INSERT INTO Playlists (id, name, position, hidden, locked) VALUES
 (1, 'Warmup', 1, 0, 0), (2, 'Auto DJ', 2, 1, 0), (3, 'Empty', 3, 0, 0), (4, 'Set log 2020', 4, 2, 0);
INSERT INTO PlaylistTracks (playlist_id, track_id, position) VALUES
 (1, 2, 1), (1, 1, 2), (1, 2, 3), (2, 3, 1), (4, 1, 1), (1, 4, 4);
INSERT INTO crates (id, name, count) VALUES (1, 'Peak Time', 2), (2, 'Crate 2', 0);
INSERT INTO crate_tracks (crate_id, track_id) VALUES (1, 3), (1, 1);
INSERT INTO track_analysis_extra VALUES (1, X'DEADBEEF');
";

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

/// BeatGrid-2.0 blob (126 BPM, first beat at frame 22050) in the hypothesised layout.
pub fn beatgrid_blob() -> Vec<u8> {
    let mut bpm = vec![0x09];
    bpm.extend_from_slice(&126.0f64.to_le_bytes());
    let pos = vec![0x08, 0xA2, 0xAC, 0x01]; // 22050
    let mut out = vec![0x0a, bpm.len() as u8];
    out.extend(bpm);
    out.extend([0x12, pos.len() as u8]);
    out.extend(pos);
    out
}

/// BeatMap-1.0 blob: beats every 24000 frames (48 kHz, 120 BPM) starting at frame 4800.
pub fn beatmap_blob() -> Vec<u8> {
    let mut out = Vec::new();
    for i in 0..8u32 {
        let mut f = 4800 + 24000 * i;
        let mut inner = vec![0x08];
        while f >= 0x80 {
            inner.push((f as u8 & 0x7f) | 0x80);
            f >>= 7;
        }
        inner.push(f as u8);
        out.push(0x0a);
        out.push(inner.len() as u8);
        out.extend(inner);
    }
    out
}

/// Creates the synthetic database at `path`.
pub fn build_db(path: &Path) {
    let conn = Connection::open(path).expect("open");
    let sql = DDL
        .replace("__BEATGRID__", &hex(&beatgrid_blob()))
        .replace("__BEATMAP__", &hex(&beatmap_blob()));
    conn.execute_batch(&sql).expect("ddl");
}

/// A temp dir containing the synthetic database.
pub fn fixture() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("mixxxdb.sqlite");
    build_db(&path);
    (dir, path)
}

pub fn read(path: &Path) -> truelib_model::Library {
    use truelib_core::Format;
    Mixxx
        .read(&Location::file(path), &ReadOptions::default())
        .expect("read")
}

pub fn write(
    lib: &truelib_model::Library,
    path: &Path,
    mode: WriteMode,
) -> truelib_core::WriteReport {
    use truelib_core::Format;
    Mixxx
        .write(
            lib,
            &Location::file(path),
            &WriteOptions {
                mode,
                ..WriteOptions::default()
            },
        )
        .expect("write")
}

/// Every row of `sql` as debug strings (for before/after comparisons).
pub fn dump(path: &Path, sql: &str) -> Vec<String> {
    let conn = Connection::open(path).expect("open");
    let mut stmt = conn.prepare(sql).expect("prepare");
    let n = stmt.column_count();
    stmt.query_map([], |r| {
        let mut s = String::new();
        for i in 0..n {
            let v: rusqlite::types::Value = r.get(i)?;
            s.push_str(&format!("{v:?}|"));
        }
        Ok(s)
    })
    .expect("query")
    .map(|r| r.expect("row"))
    .collect()
}
