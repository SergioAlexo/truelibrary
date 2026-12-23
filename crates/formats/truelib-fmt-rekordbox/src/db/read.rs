//! master.db reader: tables to [`Library`].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use chrono::{NaiveDate, NaiveDateTime, Utc};
use rusqlite::types::Value;
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Map, Value as Json};
use truelib_core::model::{
    BeatGrid, Cue, CueKind, DateTimeUtc, FormatId, GridMarker, Library, Ms, Node, Rgb, SmartRules,
    Track, TrackColor, TrackId,
};
use truelib_core::{ReadOptions, TimingFrame, TruelibError};
use truelib_paths::{file_url, CanonicalPath};
use truelib_timing::{to_canonical, AudioProbe, ProbeCache};

use super::anlz::{self, Anlz};
use super::smart;
use crate::common::{rating_to_stars, tonality_to_key, track_color_name, TRACK_COLORS};

pub(crate) const ID: FormatId = FormatId::REKORDBOX_DB;

/// Extras keys (all `rekordbox-db.` namespaced).
pub(crate) mod keys {
    /// Track: `djmdContent` columns the reader does not map (non-NULL, non-blob), as an object.
    pub const COLUMNS: &str = "rekordbox-db.columns";
    /// Track: `djmdCue` rows with an unknown `Kind`, as objects.
    pub const CUES: &str = "rekordbox-db.unmapped_cues";
    /// Library: `djmdProperty.DBVersion`.
    pub const DB_VERSION: &str = "rekordbox-db.db_version";
    /// Library: warnings from reading.
    pub const WARNINGS: &str = "rekordbox-db.read_warnings";
    /// Playlist: why a smart list has no canonical rules.
    pub const SMART_NOTE: &str = "rekordbox-db.smart_note";
    /// Playlist: raw `Attribute` of nodes with an unknown value.
    pub const ATTRIBUTE: &str = "rekordbox-db.attribute";
}

type Row = BTreeMap<String, Value>;

fn text(r: &Row, col: &str) -> Option<String> {
    match r.get(col)? {
        Value::Text(s) => Some(s.clone()),
        Value::Integer(i) => Some(i.to_string()),
        Value::Real(f) => Some(f.to_string()),
        _ => None,
    }
    .filter(|s| !s.is_empty())
}

fn int(r: &Row, col: &str) -> Option<i64> {
    match r.get(col)? {
        Value::Integer(i) => Some(*i),
        Value::Real(f) if f.is_finite() => Some(*f as i64),
        Value::Text(s) => s
            .trim()
            .parse::<i64>()
            .ok()
            .or_else(|| s.trim().parse::<f64>().ok().map(|f| f as i64)),
        _ => None,
    }
}

fn deleted(r: &Row) -> bool {
    int(r, "rb_local_deleted").unwrap_or(0) != 0
}

/// Every table the reader looks at, as plain rows.
#[derive(Default)]
struct Raw {
    content: Vec<Row>,
    artist: Vec<Row>,
    album: Vec<Row>,
    genre: Vec<Row>,
    label: Vec<Row>,
    key: Vec<Row>,
    cue: Vec<Row>,
    playlist: Vec<Row>,
    song_playlist: Vec<Row>,
    property: Vec<Row>,
}

fn table(conn: &Connection, name: &str) -> Result<Option<Vec<Row>>, String> {
    let exists: bool = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [name],
            |_| Ok(true),
        )
        .unwrap_or(false);
    if !exists {
        return Ok(None);
    }
    let e = |e: rusqlite::Error| format!("{name}: {e}");
    let mut st = conn
        .prepare(&format!("SELECT * FROM \"{name}\""))
        .map_err(e)?;
    let cols: Vec<String> = st.column_names().map(|c| c.to_string()).collect();
    let rows = st
        .query_map([], |r| {
            let mut row = Row::new();
            for (i, c) in cols.iter().enumerate() {
                row.insert(c.clone(), r.get::<_, Value>(i)?);
            }
            Ok(row)
        })
        .map_err(e)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(e)?);
    }
    Ok(Some(out))
}

fn load(conn: &Connection) -> Result<Raw, String> {
    let Some(content) = table(conn, "djmdContent")? else {
        return Err("no djmdContent table: not a rekordbox master.db".into());
    };
    let t = |n: &str| table(conn, n).map(Option::unwrap_or_default);
    Ok(Raw {
        content,
        artist: t("djmdArtist")?,
        album: t("djmdAlbum")?,
        genre: t("djmdGenre")?,
        label: t("djmdLabel")?,
        key: t("djmdKey")?,
        cue: t("djmdCue")?,
        playlist: t("djmdPlaylist")?,
        song_playlist: t("djmdSongPlaylist")?,
        property: t("djmdProperty")?,
    })
}

/// Loads the raw tables from a temporary, decrypted (or copied) database. The original is
/// only read.
fn load_raw(path: &Path) -> Result<Raw, TruelibError> {
    let sqlite_err = |m: String| TruelibError::Sqlite(m.into());
    if super::is_plain_sqlite(path)? {
        let dir = tempfile::tempdir()?;
        let copy = dir.path().join("master-copy.db");
        std::fs::copy(path, &copy)?;
        let conn = Connection::open_with_flags(&copy, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| sqlite_err(e.to_string()))?;
        let raw = load(&conn).map_err(sqlite_err);
        drop(conn);
        raw
    } else {
        rb_exp::rekordbox::with_plain_db(path, load).map_err(sqlite_err)
    }
}

/// Reads `master.db` at `path`.
pub(crate) fn read_db(path: &Path, opts: &ReadOptions) -> Result<Library, TruelibError> {
    if !path.is_file() {
        return Err(TruelibError::NotFound(format!(
            "rekordbox master.db {}",
            path.display()
        )));
    }
    let raw = load_raw(path)?;
    let share = path.parent().map(|p| p.join("share"));
    Ok(convert(raw, path, share.as_deref(), opts))
}

/// Per-read state.
struct Ctx {
    cache: ProbeCache,
    warnings: Vec<String>,
    missing_audio: usize,
    missing_anlz: usize,
}

/// Converts between stored seconds and canonical milliseconds for one track.
struct Timing {
    frame: TimingFrame,
    probe: Arc<AudioProbe>,
}

impl Timing {
    fn resolve(ctx: &mut Ctx, path: &Path, id: &str) -> Timing {
        if !path.is_file() {
            ctx.missing_audio += 1;
            return Timing {
                frame: TimingFrame::Gapless,
                probe: Arc::new(AudioProbe::from_extension(path)),
            };
        }
        let r = ctx.cache.resolve(&ID, path);
        if let Some(w) = &r.warning {
            ctx.warnings.push(format!("track {id}: {w}"));
        }
        Timing {
            frame: r.frame,
            probe: r.probe,
        }
    }

    fn to_canonical(&self, ms: f64) -> Ms {
        to_canonical(ms, &self.frame, &self.probe)
    }
}

fn names(rows: &[Row], col: &str) -> HashMap<String, String> {
    rows.iter()
        .filter(|r| !deleted(r))
        .filter_map(|r| Some((text(r, "ID")?, text(r, col)?)))
        .collect()
}

/// Columns of `djmdContent` the reader maps (everything else goes to extras).
const MAPPED: &[&str] = &[
    "ID",
    "FolderPath",
    "Title",
    "ArtistID",
    "AlbumID",
    "GenreID",
    "KeyID",
    "ColorID",
    "LabelID",
    "RemixerID",
    "ComposerID",
    "OrgArtistID",
    "BPM",
    "Length",
    "BitRate",
    "SampleRate",
    "Rating",
    "DJPlayCount",
    "Commnt",
    "ReleaseYear",
    "DateCreated",
    "StockDate",
    "AnalysisDataPath",
    "FileSize",
    "TrackNo",
    "DiscNo",
    "rb_local_deleted",
];

fn value_json(v: &Value) -> Option<Json> {
    match v {
        Value::Null | Value::Blob(_) => None,
        Value::Integer(i) => Some(json!(i)),
        Value::Real(f) => Some(json!(f)),
        Value::Text(s) => Some(json!(s)),
    }
}

fn leftover(r: &Row, mapped: &[&str]) -> Option<Json> {
    let m: Map<String, Json> = r
        .iter()
        .filter(|(k, _)| !mapped.contains(&k.as_str()))
        .filter_map(|(k, v)| Some((k.clone(), value_json(v)?)))
        .collect();
    (!m.is_empty()).then_some(Json::Object(m))
}

fn parse_date(s: &str) -> Option<DateTimeUtc> {
    let s = s.trim();
    if let Some(head) = s.get(..19) {
        let head = head.replace('T', " ");
        if let Ok(d) = NaiveDateTime::parse_from_str(&head, "%Y-%m-%d %H:%M:%S") {
            return Some(d.and_utc());
        }
    }
    let d = NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok()?;
    Some(d.and_hms_opt(0, 0, 0)?.and_utc())
}

/// The sixteen hot cue colours rekordbox's menu offers, as `(ColorTableIndex, RGB)`. Table
/// from baken-export via rb-exp (MIT, see THIRD_PARTY.md); stored indexes in between map to
/// the nearest entry.
const HOT_CUE_MENU: [(i64, Rgb); 16] = [
    (0x01, Rgb(48, 90, 255)),
    (0x05, Rgb(80, 180, 255)),
    (0x09, Rgb(0, 224, 255)),
    (0x0e, Rgb(31, 163, 146)),
    (0x12, Rgb(16, 177, 118)),
    (0x16, Rgb(40, 226, 20)),
    (0x1a, Rgb(165, 225, 22)),
    (0x1e, Rgb(180, 190, 4)),
    (0x20, Rgb(195, 175, 4)),
    (0x26, Rgb(224, 100, 27)),
    (0x2a, Rgb(230, 40, 40)),
    (0x2d, Rgb(255, 18, 123)),
    (0x31, Rgb(222, 68, 207)),
    (0x38, Rgb(180, 50, 255)),
    (0x3c, Rgb(170, 114, 255)),
    (0x3e, Rgb(100, 115, 255)),
];

fn hot_cue_rgb(index: i64) -> Option<Rgb> {
    if index <= 0 {
        return None;
    }
    HOT_CUE_MENU
        .iter()
        .min_by_key(|(code, _)| (code - index).abs())
        .map(|(_, rgb)| *rgb)
}

/// `djmdCue.Kind` to hot cue slot (`0` = A). `Some(None)` = memory cue (kind 0, or the
/// Active Loop, kind 4). `None` = unknown kind.
fn slot_of(kind: i64) -> Option<Option<u8>> {
    match kind {
        0 | 4 => Some(None),
        1..=3 => Some(Some(kind as u8 - 1)),
        5..=17 => Some(Some(kind as u8 - 2)),
        _ => None,
    }
}

fn convert(raw: Raw, path: &Path, share: Option<&Path>, opts: &ReadOptions) -> Library {
    let mut ctx = Ctx {
        cache: ProbeCache::new(),
        warnings: Vec::new(),
        missing_audio: 0,
        missing_anlz: 0,
    };
    let mut lib = Library::default();
    lib.source.format = Some(ID);
    lib.source.path = Some(path.to_path_buf());
    lib.source.read_at = Some(Utc::now());
    if let Some(v) = raw.property.iter().find_map(|r| text(r, "DBVersion")) {
        lib.source.app_version = Some(v.clone());
        lib.extras.insert(keys::DB_VERSION.into(), json!(v));
    }

    let artists = names(&raw.artist, "Name");
    let albums = names(&raw.album, "Name");
    let album_artist: HashMap<String, String> = raw
        .album
        .iter()
        .filter(|r| !deleted(r))
        .filter_map(|r| {
            let a = artists.get(&text(r, "AlbumArtistID")?)?;
            Some((text(r, "ID")?, a.clone()))
        })
        .collect();
    let genres = names(&raw.genre, "Name");
    let labels = names(&raw.label, "Name");
    let keys_by_id = names(&raw.key, "ScaleName");

    // Cues by content ID.
    let mut cues_of: HashMap<String, Vec<&Row>> = HashMap::new();
    for r in raw.cue.iter().filter(|r| !deleted(r)) {
        if let Some(c) = text(r, "ContentID") {
            cues_of.entry(c).or_default().push(r);
        }
    }

    let mut by_id: HashMap<String, TrackId> = HashMap::new();
    for r in raw.content.iter().filter(|r| !deleted(r)) {
        let native = text(r, "ID").unwrap_or_default();
        let cues = cues_of.get(&native).map(Vec::as_slice).unwrap_or(&[]);
        let lookups = Lookups {
            artists: &artists,
            albums: &albums,
            album_artist: &album_artist,
            genres: &genres,
            labels: &labels,
            keys: &keys_by_id,
        };
        match read_track(r, cues, &lookups, share, &mut ctx) {
            Ok(t) => {
                let id = lib.add_track(t);
                by_id.entry(native).or_insert(id);
            }
            Err(why) => ctx.warnings.push(format!("track {native} skipped: {why}")),
        }
    }

    read_playlists(&raw, &by_id, &mut lib, &mut ctx);

    if !opts.playlists_filter.is_empty() {
        lib.playlists = filter_nodes(
            std::mem::take(&mut lib.playlists),
            "",
            &opts.playlists_filter,
        );
    }
    if !opts.include_unreferenced_tracks {
        drop_unreferenced(&mut lib);
    }
    if ctx.missing_audio > 0 {
        ctx.warnings.push(format!(
            "{} audio files not found, positions kept as stored",
            ctx.missing_audio
        ));
    }
    if ctx.missing_anlz > 0 {
        ctx.warnings.push(format!(
            "{} tracks have no readable analysis file (ANLZ), so no beat grid",
            ctx.missing_anlz
        ));
    }
    if !ctx.warnings.is_empty() {
        lib.extras.insert(
            keys::WARNINGS.into(),
            Json::Array(ctx.warnings.into_iter().map(Json::from).collect()),
        );
    }
    lib
}

struct Lookups<'a> {
    artists: &'a HashMap<String, String>,
    albums: &'a HashMap<String, String>,
    album_artist: &'a HashMap<String, String>,
    genres: &'a HashMap<String, String>,
    labels: &'a HashMap<String, String>,
    keys: &'a HashMap<String, String>,
}

fn look(map: &HashMap<String, String>, r: &Row, col: &str) -> Option<String> {
    map.get(&text(r, col)?).cloned()
}

fn read_track(
    r: &Row,
    cue_rows: &[&Row],
    lk: &Lookups<'_>,
    share: Option<&Path>,
    ctx: &mut Ctx,
) -> Result<Track, String> {
    let native = text(r, "ID").unwrap_or_default();
    let raw_path = text(r, "FolderPath").ok_or("no FolderPath (streaming or missing file)")?;
    let cp = if file_url::is_file_url(&raw_path) {
        file_url::decode(&raw_path)
    } else {
        CanonicalPath::parse(&raw_path)
    }
    .map_err(|e| format!("bad FolderPath {raw_path:?}: {e}"))?;

    let mut t = Track::default();
    t.location.path = cp.to_path_buf();
    t.location.original = raw_path.clone();
    if !native.is_empty() {
        t.source_ids.insert(ID, native.clone());
    }

    let tags = &mut t.tags;
    tags.title = text(r, "Title");
    tags.artist = look(lk.artists, r, "ArtistID");
    tags.album = look(lk.albums, r, "AlbumID");
    tags.album_artist = text(r, "AlbumID").and_then(|a| lk.album_artist.get(&a).cloned());
    tags.genre = look(lk.genres, r, "GenreID");
    tags.label = look(lk.labels, r, "LabelID");
    tags.remixer = look(lk.artists, r, "RemixerID");
    tags.composer = look(lk.artists, r, "ComposerID");
    tags.original_artist = look(lk.artists, r, "OrgArtistID");
    tags.comment = text(r, "Commnt");
    tags.year = int(r, "ReleaseYear")
        .filter(|y| *y != 0)
        .and_then(|y| i32::try_from(y).ok());
    tags.track_no = int(r, "TrackNo")
        .filter(|n| *n > 0)
        .and_then(|n| u32::try_from(n).ok());
    tags.disc_no = int(r, "DiscNo")
        .filter(|n| *n > 0)
        .and_then(|n| u32::try_from(n).ok());

    t.file.codec = cp
        .extension()
        .filter(|x| !x.is_empty())
        .map(truelib_core::model::Codec::from_extension);
    t.file.size = int(r, "FileSize")
        .filter(|n| *n > 0)
        .and_then(|n| u64::try_from(n).ok());
    t.file.bitrate = int(r, "BitRate")
        .filter(|n| *n > 0)
        .and_then(|n| u32::try_from(n).ok());
    t.file.sample_rate = int(r, "SampleRate")
        .filter(|n| *n > 0)
        .and_then(|n| u32::try_from(n).ok());
    t.file.duration_ms = int(r, "Length")
        .filter(|s| *s > 0)
        .map(|s| Ms(s as f64 * 1000.0));

    t.bpm = int(r, "BPM").filter(|b| *b > 0).map(|b| b as f64 / 100.0);
    t.rating = int(r, "Rating").map(|v| {
        // Stored as stars 0..=5; tolerate the XML scale (0, 51, ..., 255).
        if v > 5 {
            rating_to_stars(u32::try_from(v).unwrap_or(0))
        } else {
            v.max(0) as u8
        }
    });
    t.play_count = int(r, "DJPlayCount").and_then(|n| u32::try_from(n).ok());
    t.date_added = text(r, "StockDate")
        .and_then(|s| parse_date(&s))
        .or_else(|| text(r, "DateCreated").and_then(|s| parse_date(&s)));
    if let Some(name) = look(lk.keys, r, "KeyID") {
        t.key = tonality_to_key(&name);
        if t.key.is_none() {
            ctx.warnings
                .push(format!("track {native}: unknown key {name:?}"));
        }
    }
    if let Some(idx) = int(r, "ColorID").filter(|c| (1..=8).contains(c)) {
        let rgb = TRACK_COLORS[(idx - 1) as usize];
        t.color = Some(TrackColor {
            rgb,
            name: track_color_name(rgb).map(str::to_string),
        });
    }

    let timing = Timing::resolve(ctx, &t.location.path, &native);

    // Analysis file: beat grid, cue fallback.
    let anlz = text(r, "AnalysisDataPath")
        .zip(share)
        .and_then(|(rel, share)| {
            let mut p = share.to_path_buf();
            for seg in rel.split(['/', '\\']).filter(|s| !s.is_empty()) {
                p.push(seg);
            }
            std::fs::read(&p).ok()
        })
        .and_then(|bytes| anlz::parse(&bytes).ok());
    match &anlz {
        Some(a) => t.grid = grid_from(a, &timing),
        None => ctx.missing_anlz += 1,
    }

    read_cues(cue_rows, anlz.as_ref(), &timing, &mut t, ctx, &native);

    if let Some(extra) = leftover(r, MAPPED) {
        t.extras.insert(keys::COLUMNS.into(), extra);
    }
    Ok(t)
}

/// Markers from the per-beat `PQTZ` entries: a new marker wherever the tempo changes or the
/// beat-in-bar sequence breaks.
fn grid_from(a: &Anlz, timing: &Timing) -> Option<BeatGrid> {
    let mut markers: Vec<GridMarker> = Vec::new();
    let mut last: Option<(u16, u16, u32)> = None; // beat, tempo, time of the previous entry
    for b in &a.beats {
        if b.tempo == 0 || !(1..=4).contains(&b.beat) {
            continue;
        }
        let continues = match (last, markers.last()) {
            (Some((pb, pt, ptime)), Some(_)) => {
                pt == b.tempo && b.beat == pb % 4 + 1 && b.time_ms > ptime
            }
            _ => false,
        };
        if !continues {
            let pos = timing.to_canonical(f64::from(b.time_ms));
            if markers.last().is_some_and(|m| pos.0 <= m.pos.0) {
                continue;
            }
            markers.push(GridMarker::new(
                pos,
                f64::from(b.tempo) / 100.0,
                b.beat as u8,
            ));
        }
        last = Some((b.beat, b.tempo, b.time_ms));
    }
    (!markers.is_empty()).then_some(BeatGrid { markers })
}

fn read_cues(
    rows: &[&Row],
    anlz: Option<&Anlz>,
    timing: &Timing,
    t: &mut Track,
    ctx: &mut Ctx,
    id: &str,
) {
    let mut sorted: Vec<&Row> = rows.to_vec();
    sorted.sort_by_key(|r| (int(r, "InMsec").unwrap_or(0), int(r, "Kind").unwrap_or(0)));
    let mut unknown: Vec<Json> = Vec::new();
    for r in sorted {
        let kind = int(r, "Kind").unwrap_or(0);
        let Some(slot) = slot_of(kind) else {
            if let Some(o) = leftover(r, &[]) {
                unknown.push(o);
            }
            continue;
        };
        let Some(in_ms) = int(r, "InMsec").filter(|v| *v >= 0) else {
            ctx.warnings
                .push(format!("track {id}: cue without InMsec skipped"));
            continue;
        };
        // `CueMicrosec` is more precise when present and consistent with `InMsec`.
        let start_ms = int(r, "CueMicrosec")
            .filter(|us| *us > 0 && ((*us as f64) / 1000.0 - in_ms as f64).abs() <= 1.0)
            .map_or(in_ms as f64, |us| us as f64 / 1000.0);
        let out_ms = int(r, "OutMsec").filter(|o| *o > in_ms);
        let is_loop = out_ms.is_some();
        let mut cue = Cue::new(
            if is_loop { CueKind::Loop } else { CueKind::Cue },
            timing.to_canonical(start_ms),
        );
        cue.end = out_ms.map(|o| timing.to_canonical(o as f64));
        cue.slot = slot;
        cue.name = text(r, "Comment");
        cue.active_loop = is_loop && (kind == 4 || int(r, "ActiveLoop").unwrap_or(0) != 0);
        cue.color = match slot {
            Some(_) => int(r, "ColorTableIndex").and_then(hot_cue_rgb),
            None => int(r, "Color")
                .filter(|c| (0..8).contains(c))
                .map(|c| TRACK_COLORS[c as usize]),
        };
        t.cues.push(cue);
    }
    if !unknown.is_empty() {
        t.extras.insert(keys::CUES.into(), Json::Array(unknown));
    }
    // Fallback: the analysis file's PCOB list when the database has no cue rows at all.
    if rows.is_empty() {
        if let Some(a) = anlz {
            for c in &a.cues {
                let mut cue = Cue::new(
                    if c.end_ms.is_some() {
                        CueKind::Loop
                    } else {
                        CueKind::Cue
                    },
                    timing.to_canonical(f64::from(c.start_ms)),
                );
                cue.end = c.end_ms.map(|e| timing.to_canonical(f64::from(e)));
                cue.slot = (c.hot_cue > 0).then(|| (c.hot_cue - 1).min(255) as u8);
                t.cues.push(cue);
            }
        }
    }
}

fn read_playlists(raw: &Raw, by_id: &HashMap<String, TrackId>, lib: &mut Library, ctx: &mut Ctx) {
    // Members per playlist, in TrackNo order.
    let mut members: HashMap<String, Vec<(i64, TrackId)>> = HashMap::new();
    let mut dangling = 0usize;
    for r in raw.song_playlist.iter().filter(|r| !deleted(r)) {
        let (Some(p), Some(c)) = (text(r, "PlaylistID"), text(r, "ContentID")) else {
            continue;
        };
        match by_id.get(&c) {
            Some(id) => members
                .entry(p)
                .or_default()
                .push((int(r, "TrackNo").unwrap_or(0), *id)),
            None => dangling += 1,
        }
    }
    if dangling > 0 {
        ctx.warnings.push(format!(
            "{dangling} playlist entries refer to missing or deleted tracks, skipped"
        ));
    }
    for v in members.values_mut() {
        v.sort_by_key(|(n, _)| *n);
    }

    let mut children: HashMap<String, Vec<&Row>> = HashMap::new();
    for r in raw.playlist.iter().filter(|r| !deleted(r)) {
        let parent = text(r, "ParentID")
            .filter(|p| p != "root" && p != "0")
            .unwrap_or_default();
        children.entry(parent).or_default().push(r);
    }
    for v in children.values_mut() {
        v.sort_by_key(|r| int(r, "Seq").unwrap_or(0));
    }

    struct Walk<'a> {
        children: &'a HashMap<String, Vec<&'a Row>>,
        members: &'a HashMap<String, Vec<(i64, TrackId)>>,
        warnings: Vec<String>,
        // Smart lists whose rules matched: filled in after the walk (needs all tracks).
        seen: HashSet<String>,
    }
    impl Walk<'_> {
        fn nodes(&mut self, parent: &str) -> Vec<Node> {
            let Some(list) = self.children.get(parent) else {
                return Vec::new();
            };
            let mut out = Vec::new();
            for r in list {
                let id = text(r, "ID").unwrap_or_default();
                if !self.seen.insert(id.clone()) {
                    self.warnings
                        .push(format!("playlist {id}: parent cycle or duplicate, skipped"));
                    continue;
                }
                let name = text(r, "Name").unwrap_or_default();
                let attr = int(r, "Attribute").unwrap_or(0);
                let mut node = match attr {
                    1 => Node::folder(name, self.nodes(&id)),
                    4 => {
                        let xml = text(r, "SmartList").unwrap_or_default();
                        let mut rules = SmartRules {
                            canonical: None,
                            native: Some((ID, xml.clone())),
                        };
                        let mut note = None;
                        match smart::parse(&xml).and_then(|l| smart::to_rule_set(&l)) {
                            Ok(rs) => rules.canonical = Some(rs),
                            Err(why) => note = Some(why),
                        }
                        let mut n = Node::smart(name, rules, Vec::new());
                        if let Some(why) = note {
                            n.extras_mut().insert(keys::SMART_NOTE.into(), json!(why));
                        }
                        n
                    }
                    _ => {
                        let entries = self
                            .members
                            .get(&id)
                            .map(|v| v.iter().map(|(_, t)| *t).collect())
                            .unwrap_or_default();
                        let mut n = Node::playlist(name, entries);
                        if attr != 0 {
                            n.extras_mut().insert(keys::ATTRIBUTE.into(), json!(attr));
                        }
                        n
                    }
                };
                node.source_ids_mut().insert(ID, id);
                if let Some(extra) = leftover(
                    r,
                    &[
                        "ID",
                        "Seq",
                        "Name",
                        "Attribute",
                        "ParentID",
                        "SmartList",
                        "rb_local_deleted",
                    ],
                ) {
                    node.extras_mut().insert(keys::COLUMNS.into(), extra);
                }
                out.push(node);
            }
            out
        }
    }
    let mut w = Walk {
        children: &children,
        members: &members,
        warnings: Vec::new(),
        seen: HashSet::new(),
    };
    let mut nodes = w.nodes("");
    ctx.warnings.append(&mut w.warnings);
    materialize(&mut nodes, &lib.tracks);
    lib.playlists = nodes;
}

/// Fills `materialized` of smart lists whose rules were translated.
fn materialize(nodes: &mut [Node], tracks: &[Track]) {
    for n in nodes {
        match n {
            Node::Folder { children, .. } => materialize(children, tracks),
            Node::Smart {
                rules,
                materialized,
                ..
            } => {
                if let Some(rs) = &rules.canonical {
                    *materialized = tracks
                        .iter()
                        .filter(|t| smart::matches(rs, t))
                        .map(|t| t.id)
                        .collect();
                }
            }
            Node::Playlist { .. } => {}
        }
    }
}

fn filter_nodes(nodes: Vec<Node>, prefix: &str, filters: &[String]) -> Vec<Node> {
    let mut out = Vec::new();
    for n in nodes {
        let full = if prefix.is_empty() {
            n.name().to_string()
        } else {
            format!("{prefix}/{}", n.name())
        };
        if filters.iter().any(|f| f == n.name() || *f == full) {
            out.push(n);
            continue;
        }
        if let Node::Folder {
            name,
            children,
            source_ids,
            extras,
        } = n
        {
            let kept = filter_nodes(children, &full, filters);
            if !kept.is_empty() {
                out.push(Node::Folder {
                    name,
                    children: kept,
                    source_ids,
                    extras,
                });
            }
        }
    }
    out
}

/// Removes tracks no playlist references and renumbers ids.
fn drop_unreferenced(lib: &mut Library) {
    fn collect(nodes: &[Node], set: &mut HashSet<TrackId>) {
        for n in nodes {
            match n {
                Node::Folder { children, .. } => collect(children, set),
                _ => set.extend(n.track_ids().iter().copied()),
            }
        }
    }
    fn remap(nodes: &mut [Node], map: &HashMap<TrackId, TrackId>) {
        for n in nodes {
            match n {
                Node::Folder { children, .. } => remap(children, map),
                Node::Playlist { entries, .. } => {
                    *entries = entries.iter().filter_map(|i| map.get(i).copied()).collect()
                }
                Node::Smart { materialized, .. } => {
                    *materialized = materialized
                        .iter()
                        .filter_map(|i| map.get(i).copied())
                        .collect()
                }
            }
        }
    }
    let mut used = HashSet::new();
    collect(&lib.playlists, &mut used);
    let mut map = HashMap::new();
    let mut kept = Vec::new();
    for (i, mut t) in std::mem::take(&mut lib.tracks).into_iter().enumerate() {
        let old = TrackId(i as u32);
        if used.contains(&old) {
            let new = TrackId(kept.len() as u32);
            t.id = new;
            map.insert(old, new);
            kept.push(t);
        }
    }
    lib.tracks = kept;
    remap(&mut lib.playlists, &map);
}
