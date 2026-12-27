//! Reading an Engine Library into the canonical model.

use crate::blob::{self, BeatData, QuickCues};
use crate::conv::{color_from_argb, grid_from_raw, key_from_engine};
use crate::db::{self, blob as blob_col, int, real, rows, text, PerfLoc, Row, Schema};
use crate::{resolve_dirs, Timing};
use base64::Engine as _;
use rusqlite::{Connection, OpenFlags};
use serde_json::{json, Value as Json};
use std::collections::{BTreeSet, HashMap};
use truelib_core::{Location, ReadOptions, TruelibError};
use truelib_model::{
    Codec, Cue, CueKind, DateTimeUtc, FormatId, Library, Ms, Node, SourceInfo, Track, TrackId,
};
use truelib_paths::{engine as engine_path, CanonicalPath};
use truelib_timing::ProbeCache;

/// Sample rate assumed when nothing else is known.
pub(crate) const DEFAULT_SAMPLE_RATE: f64 = 44100.0;

/// Track columns that become model fields (everything else is kept in `engine.columns`).
pub(crate) const MODELLED_COLUMNS: &[&str] = &[
    "id",
    "path",
    "filename",
    "title",
    "artist",
    "album",
    "genre",
    "comment",
    "label",
    "composer",
    "remixer",
    "year",
    "key",
    "rating",
    "bpm",
    "bpmAnalyzed",
    "length",
    "bitrate",
    "fileBytes",
    "fileType",
    "timeLastPlayed",
    "dateAdded",
    "dateCreated",
    "isAnalyzed",
    "isBeatGridLocked",
];

/// Columns that point into other tables or identify the row; never copied between databases.
pub(crate) const LOCAL_COLUMNS: &[&str] = &[
    "albumArtId",
    "idAlbumArt",
    "albumArt",
    "originDatabaseUuid",
    "originTrackId",
    "idTrackInExternalDatabase",
    "uuidOfExternalDatabase",
    "isExternalTrack",
    "pdbImportKey",
    "lastEditTime",
    "playedIndicator",
];

pub(crate) struct Perf {
    pub track_data: Option<Vec<u8>>,
    pub beat_data: Option<Vec<u8>>,
    pub quick_cues: Option<Vec<u8>>,
    pub loops: Option<Vec<u8>>,
    pub overview: Option<Vec<u8>>,
}

impl Perf {
    pub fn from_row(r: &Row) -> Perf {
        let g = |k: &str| blob_col(r, k).map(<[u8]>::to_vec);
        Perf {
            track_data: g("trackData"),
            beat_data: g("beatData"),
            quick_cues: g("quickCues"),
            loops: g("loops"),
            overview: g("overviewWaveFormData"),
        }
    }
}

/// Loads the performance blobs of every track, keyed by track id.
pub(crate) fn load_perf(
    conn: &Connection,
    schema: &Schema,
    track_rows: &[Row],
) -> Result<HashMap<i64, Perf>, TruelibError> {
    let mut out = HashMap::new();
    match &schema.perf {
        PerfLoc::Inline => {
            for r in track_rows {
                if let Some(id) = int(r, "id") {
                    out.insert(id, Perf::from_row(r));
                }
            }
        }
        PerfLoc::Table { key } => {
            for r in rows(conn, "SELECT * FROM PerformanceData", &[])? {
                if let Some(id) = int(&r, key) {
                    out.insert(id, Perf::from_row(&r));
                }
            }
        }
        PerfLoc::None => {}
    }
    Ok(out)
}

fn ts(v: Option<i64>) -> Option<DateTimeUtc> {
    v.filter(|s| *s > 0)
        .and_then(|s| chrono::DateTime::from_timestamp(s, 0))
}

fn json_of(v: &rusqlite::types::Value) -> Option<Json> {
    use rusqlite::types::Value as V;
    match v {
        V::Integer(i) => Some(json!(i)),
        V::Real(f) if f.is_finite() => Some(json!(f)),
        V::Text(t) => Some(json!(t)),
        _ => None,
    }
}

pub(crate) struct Ctx {
    pub lib_dir: CanonicalPath,
    pub cache: ProbeCache,
    pub warnings: Vec<String>,
    pub missing_audio: usize,
}

/// Builds the model track for one `Track` row. `None` (with a warning) if it is unusable.
pub(crate) fn build_track(r: &Row, perf: Option<&Perf>, ctx: &mut Ctx) -> Option<Track> {
    let id = int(r, "id")?;
    let Some(stored) = text(r, "path") else {
        ctx.warnings
            .push(format!("track {id}: no path (streaming track?), skipped"));
        return None;
    };
    let cp = match engine_path::decode(&stored, &ctx.lib_dir) {
        Ok(cp) => cp,
        Err(e) => {
            ctx.warnings
                .push(format!("track {id}: bad path {stored:?}: {e}, skipped"));
            return None;
        }
    };
    let path = cp.to_disk_path();
    let timing = Timing::resolve(&ctx.cache, &path);
    if timing.missing() {
        ctx.missing_audio += 1;
    }
    if let Some(w) = timing.warning() {
        ctx.warnings.push(format!("track {id}: {w}"));
    }

    let mut t = Track::default();
    t.location.path = path;
    t.location.original = stored.clone();
    t.source_ids.insert(FormatId::ENGINE, id.to_string());
    t.tags.title = text(r, "title");
    t.tags.artist = text(r, "artist");
    t.tags.album = text(r, "album");
    t.tags.genre = text(r, "genre");
    t.tags.comment = text(r, "comment");
    t.tags.label = text(r, "label");
    t.tags.composer = text(r, "composer");
    t.tags.remixer = text(r, "remixer");
    t.tags.year = int(r, "year")
        .filter(|y| *y > 0)
        .and_then(|y| i32::try_from(y).ok());
    t.key = int(r, "key").and_then(key_from_engine);
    t.rating = int(r, "rating")
        .filter(|v| *v > 0)
        .map(|v| u8::try_from((v / 20).min(5)).unwrap_or(5));
    t.bpm = real(r, "bpmAnalyzed")
        .filter(|b| *b > 0.0)
        .or_else(|| real(r, "bpm").filter(|b| *b > 0.0));
    t.last_played = ts(int(r, "timeLastPlayed"));
    t.date_added = ts(int(r, "dateAdded")).or_else(|| ts(int(r, "dateCreated")));
    t.file.size = int(r, "fileBytes").and_then(|v| u64::try_from(v).ok());
    t.file.bitrate = int(r, "bitrate")
        .filter(|v| *v > 0)
        .and_then(|v| u32::try_from(v).ok());
    t.file.codec = Some(match text(r, "fileType") {
        Some(ft) => Codec::from_extension(&ft),
        None => Codec::from_extension(cp.extension().unwrap_or("")),
    });

    // Performance data.
    let td = perf
        .and_then(|p| p.track_data.as_deref())
        .and_then(blob::decode_track_data);
    let bd: Option<BeatData> = perf
        .and_then(|p| p.beat_data.as_deref())
        .and_then(blob::decode_beat_data);
    let sr = td
        .as_ref()
        .map(|t| t.sample_rate)
        .or_else(|| bd.as_ref().map(|b| b.sample_rate))
        .or_else(|| timing.sample_rate())
        .unwrap_or(DEFAULT_SAMPLE_RATE);
    t.file.sample_rate = Some(sr as u32);
    let total = td
        .as_ref()
        .map(|t| t.samples as f64)
        .or_else(|| bd.as_ref().map(|b| b.samples))
        .filter(|s| *s > 0.0);
    t.file.duration_ms = match total {
        Some(s) => Some(Ms(s / sr * 1000.0)),
        None => int(r, "length")
            .filter(|l| *l > 0)
            .map(|l| Ms(l as f64 * 1000.0)),
    };
    let to_ms = |samples: f64| timing.to_canonical(samples / sr * 1000.0);

    if let Some(bd) = &bd {
        let adjusted = grid_from_raw(&bd.adjusted_grid, bd.sample_rate, &to_ms);
        t.grid = adjusted.or_else(|| grid_from_raw(&bd.default_grid, bd.sample_rate, &to_ms));
        if t.grid.is_none() && !(bd.default_grid.is_empty() && bd.adjusted_grid.is_empty()) {
            ctx.warnings
                .push(format!("track {id}: unusable beat grid ignored"));
        }
    } else if perf.is_some_and(|p| p.beat_data.is_some()) {
        ctx.warnings
            .push(format!("track {id}: unreadable beatData ignored"));
    }

    let mut main_cue = None;
    if let Some(blob) = perf.and_then(|p| p.quick_cues.as_deref()) {
        match blob::decode_quick_cues(blob) {
            Some(q) => {
                for (slot, c) in q.cues.iter().enumerate().take(8) {
                    if !c.is_set() {
                        continue;
                    }
                    t.cues.push(Cue {
                        kind: CueKind::Cue,
                        start: to_ms(c.pos),
                        end: None,
                        slot: Some(slot as u8),
                        name: (!c.label.is_empty()).then(|| c.label.clone()),
                        color: color_from_argb(c.color),
                        active_loop: false,
                        locked: false,
                    });
                }
                main_cue = Some(q);
            }
            None => ctx
                .warnings
                .push(format!("track {id}: unreadable quickCues ignored")),
        }
    }
    if let Some(blob) = perf.and_then(|p| p.loops.as_deref()) {
        match blob::decode_loops(blob) {
            Some(loops) => {
                for (slot, l) in loops.iter().enumerate().take(8) {
                    if !l.is_set() {
                        continue;
                    }
                    t.cues.push(Cue {
                        kind: CueKind::Loop,
                        start: to_ms(l.start),
                        end: Some(to_ms(l.end)),
                        slot: Some(slot as u8),
                        name: (!l.label.is_empty()).then(|| l.label.clone()),
                        color: color_from_argb(l.color),
                        active_loop: false,
                        locked: false,
                    });
                }
            }
            None => ctx
                .warnings
                .push(format!("track {id}: unreadable loops ignored")),
        }
    }
    // A loop whose converted end collapsed onto its start would be invalid in the model.
    t.cues.retain(|c| {
        c.end
            .is_none_or(|e| e.0 > c.start.0 && c.start.0.is_finite())
    });

    // Extras: everything the model has no field for.
    t.extras.insert("engine.sample_rate".into(), json!(sr));
    if let Some(s) = total {
        t.extras.insert("engine.samples".into(), json!(s));
    }
    if let Some(td) = &td {
        t.extras
            .insert("engine.loudness".into(), json!(td.loudness));
    }
    if let Some(q) = main_cue {
        t.extras.insert(
            "engine.main_cue".into(),
            json!({"main": q.main, "overridden": q.main_overridden, "default": q.default_main}),
        );
    }
    if let Some(o) = perf.and_then(|p| p.overview.as_deref()) {
        t.extras.insert(
            "engine.overview_waveform".into(),
            json!(base64::engine::general_purpose::STANDARD.encode(o)),
        );
    }
    let mut cols = serde_json::Map::new();
    let mut names: Vec<&String> = r.keys().collect();
    names.sort();
    for n in names {
        if MODELLED_COLUMNS.contains(&n.as_str()) || LOCAL_COLUMNS.contains(&n.as_str()) {
            continue;
        }
        if perf.is_some() && matches!(n.as_str(), "trackData" | "beatData" | "quickCues" | "loops")
        {
            continue;
        }
        if let Some(j) = json_of(&r[n]) {
            cols.insert(n.clone(), j);
        }
    }
    if !cols.is_empty() {
        t.extras.insert("engine.columns".into(), Json::Object(cols));
    }
    Some(t)
}

/// Reads the library at `loc`.
pub(crate) fn read(loc: &Location, opts: &ReadOptions) -> Result<Library, TruelibError> {
    let dirs = resolve_dirs(loc);
    if !dirs.db.is_file() {
        return Err(TruelibError::NotFound(format!(
            "Engine database {}",
            dirs.db.display()
        )));
    }
    let conn = Connection::open_with_flags(
        &dirs.db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(db::sql_err)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))
        .map_err(db::sql_err)?;
    let schema = Schema::load(&conn)?;
    if !schema.tables.contains("Track") {
        return Err(TruelibError::parse(
            FormatId::ENGINE,
            format!("{} has no Track table", dirs.db.display()),
        ));
    }
    let lib_dir = CanonicalPath::from_path(&dirs.lib_dir)
        .map_err(|e| TruelibError::Other(format!("Engine library path: {e}")))?;
    let mut ctx = Ctx {
        lib_dir,
        cache: ProbeCache::new(),
        warnings: Vec::new(),
        missing_audio: 0,
    };

    let track_rows = rows(&conn, "SELECT * FROM Track ORDER BY id", &[])?;
    let perf = load_perf(&conn, &schema, &track_rows)?;
    let mut lib = Library::default();
    let mut ids: HashMap<i64, TrackId> = HashMap::new();
    for r in &track_rows {
        let Some(row_id) = int(r, "id") else { continue };
        if let Some(t) = build_track(r, perf.get(&row_id), &mut ctx) {
            ids.insert(row_id, lib.add_track(t));
        }
    }

    lib.playlists = if schema.has_playlists() {
        read_playlists(&conn, &ids, &mut ctx.warnings)?
    } else if schema.tables.contains("Crate") {
        read_crates(&conn, &ids, &mut ctx.warnings)?
    } else {
        Vec::new()
    };

    filter_library(&mut lib, opts);

    if ctx.missing_audio > 0 {
        ctx.warnings.push(format!(
            "{} track(s) have no audio file at the stored path; cue and grid positions are kept \
             as stored (no encoder-delay correction)",
            ctx.missing_audio
        ));
    }
    lib.source = SourceInfo {
        format: Some(FormatId::ENGINE),
        app_version: Some(format!("schema {}", schema.version_string())),
        path: Some(dirs.lib_dir.clone()),
        read_at: Some(chrono::Utc::now()),
    };
    lib.extras.insert(
        "engine.schema_version".into(),
        json!(schema.version_string()),
    );
    if !schema.uuid.is_empty() {
        lib.extras.insert("engine.uuid".into(), json!(schema.uuid));
    }
    if !ctx.warnings.is_empty() {
        lib.extras
            .insert("engine.read_warnings".into(), json!(ctx.warnings));
    }
    Ok(lib)
}

fn read_playlists(
    conn: &Connection,
    ids: &HashMap<i64, TrackId>,
    warnings: &mut Vec<String>,
) -> Result<Vec<Node>, TruelibError> {
    let lists = rows(conn, "SELECT * FROM Playlist ORDER BY id", &[])?;
    let ents = rows(conn, "SELECT * FROM PlaylistEntity ORDER BY id", &[])?;
    let mut by_parent: HashMap<i64, Vec<(i64, i64)>> = HashMap::new();
    let mut title: HashMap<i64, String> = HashMap::new();
    for l in &lists {
        let Some(id) = int(l, "id") else { continue };
        by_parent
            .entry(int(l, "parentListId").unwrap_or(0))
            .or_default()
            .push((id, int(l, "nextListId").unwrap_or(0)));
        title.insert(id, text(l, "title").unwrap_or_default());
    }
    let mut by_list: HashMap<i64, Vec<(i64, i64)>> = HashMap::new();
    let mut entity_track: HashMap<i64, i64> = HashMap::new();
    for e in &ents {
        let (Some(id), Some(list), Some(track)) =
            (int(e, "id"), int(e, "listId"), int(e, "trackId"))
        else {
            continue;
        };
        by_list
            .entry(list)
            .or_default()
            .push((id, int(e, "nextEntityId").unwrap_or(0)));
        entity_track.insert(id, track);
    }
    let mut seen = BTreeSet::new();
    let roots = db::order_chain(by_parent.get(&0).map_or(&[][..], Vec::as_slice));
    let mut dropped = 0usize;
    let nodes = roots
        .into_iter()
        .filter_map(|id| {
            build_node(
                id,
                &by_parent,
                &by_list,
                &entity_track,
                &title,
                ids,
                &mut seen,
                &mut dropped,
                0,
            )
        })
        .collect();
    if dropped > 0 {
        warnings.push(format!(
            "{dropped} playlist entr(ies) reference tracks that were not read and were skipped"
        ));
    }
    Ok(nodes)
}

#[allow(clippy::too_many_arguments)]
fn build_node(
    id: i64,
    by_parent: &HashMap<i64, Vec<(i64, i64)>>,
    by_list: &HashMap<i64, Vec<(i64, i64)>>,
    entity_track: &HashMap<i64, i64>,
    title: &HashMap<i64, String>,
    ids: &HashMap<i64, TrackId>,
    seen: &mut BTreeSet<i64>,
    dropped: &mut usize,
    depth: usize,
) -> Option<Node> {
    if depth > 32 || !seen.insert(id) {
        return None;
    }
    let name = title.get(&id).cloned().unwrap_or_default();
    let mut node = match by_parent.get(&id) {
        Some(children) => {
            let kids = db::order_chain(children)
                .into_iter()
                .filter_map(|c| {
                    build_node(
                        c,
                        by_parent,
                        by_list,
                        entity_track,
                        title,
                        ids,
                        seen,
                        dropped,
                        depth + 1,
                    )
                })
                .collect();
            Node::folder(name, kids)
        }
        None => {
            let mut entries = Vec::new();
            for e in db::order_chain(by_list.get(&id).map_or(&[][..], Vec::as_slice)) {
                match entity_track.get(&e).and_then(|t| ids.get(t)) {
                    Some(t) => entries.push(*t),
                    None => *dropped += 1,
                }
            }
            Node::playlist(name, entries)
        }
    };
    node.source_ids_mut()
        .insert(FormatId::ENGINE, id.to_string());
    Some(node)
}

/// Older libraries (and Engine Prime) use crates instead of playlists.
fn read_crates(
    conn: &Connection,
    ids: &HashMap<i64, TrackId>,
    warnings: &mut Vec<String>,
) -> Result<Vec<Node>, TruelibError> {
    let tables: BTreeSet<String> = rows(
        conn,
        "SELECT name FROM sqlite_master WHERE type = 'table'",
        &[],
    )?
    .iter()
    .filter_map(|r| text(r, "name"))
    .collect();
    let crates = rows(conn, "SELECT * FROM Crate ORDER BY id", &[])?;
    let mut parent: HashMap<i64, i64> = HashMap::new();
    if tables.contains("CrateParentList") {
        for r in rows(conn, "SELECT * FROM CrateParentList", &[])? {
            if let (Some(c), Some(p)) = (int(&r, "crateOriginId"), int(&r, "crateParentId")) {
                if c != p {
                    parent.insert(c, p);
                }
            }
        }
    }
    let mut members: HashMap<i64, Vec<TrackId>> = HashMap::new();
    if tables.contains("CrateTrackList") {
        for r in rows(conn, "SELECT * FROM CrateTrackList ORDER BY rowid", &[])? {
            if let (Some(c), Some(t)) = (int(&r, "crateId"), int(&r, "trackId")) {
                if let Some(id) = ids.get(&t) {
                    members.entry(c).or_default().push(*id);
                }
            }
        }
    }
    let known: BTreeSet<i64> = crates.iter().filter_map(|c| int(c, "id")).collect();
    let mut children: HashMap<i64, Vec<i64>> = HashMap::new();
    for c in &crates {
        let Some(id) = int(c, "id") else { continue };
        let p = parent.get(&id).copied().filter(|p| known.contains(p));
        children.entry(p.unwrap_or(0)).or_default().push(id);
    }
    let title = |id: i64| {
        crates
            .iter()
            .find(|c| int(c, "id") == Some(id))
            .and_then(|c| text(c, "title"))
            .unwrap_or_default()
    };
    fn build(
        id: i64,
        depth: usize,
        children: &HashMap<i64, Vec<i64>>,
        members: &HashMap<i64, Vec<TrackId>>,
        title: &dyn Fn(i64) -> String,
    ) -> Option<Node> {
        if depth > 32 {
            return None;
        }
        let mut n = match children.get(&id) {
            Some(kids) => Node::folder(
                title(id),
                kids.iter()
                    .filter_map(|k| build(*k, depth + 1, children, members, title))
                    .collect(),
            ),
            None => Node::playlist(title(id), members.get(&id).cloned().unwrap_or_default()),
        };
        n.source_ids_mut()
            .insert(FormatId::ENGINE, format!("crate:{id}"));
        Some(n)
    }
    warnings.push("playlists were read from the legacy Crate tables (read-only)".into());
    Ok(children
        .get(&0)
        .map(|roots| {
            roots
                .iter()
                .filter_map(|r| build(*r, 0, &children, &members, &title))
                .collect()
        })
        .unwrap_or_default())
}

/// Applies `playlists_filter` and `include_unreferenced_tracks`.
fn filter_library(lib: &mut Library, opts: &ReadOptions) {
    if !opts.playlists_filter.is_empty() {
        fn keep(nodes: Vec<Node>, path: &str, filter: &[String]) -> Vec<Node> {
            nodes
                .into_iter()
                .filter_map(|n| {
                    let p = if path.is_empty() {
                        n.name().to_string()
                    } else {
                        format!("{path}/{}", n.name())
                    };
                    match n {
                        Node::Folder {
                            name,
                            children,
                            source_ids,
                            extras,
                        } => {
                            let children = keep(children, &p, filter);
                            (!children.is_empty() || filter.contains(&p)).then_some(Node::Folder {
                                name,
                                children,
                                source_ids,
                                extras,
                            })
                        }
                        other => (filter.contains(&p) || filter.iter().any(|f| f == other.name()))
                            .then_some(other),
                    }
                })
                .collect()
        }
        lib.playlists = keep(
            std::mem::take(&mut lib.playlists),
            "",
            &opts.playlists_filter,
        );
    }
    if !opts.include_unreferenced_tracks {
        let mut used = BTreeSet::new();
        for (_, n) in lib.all_playlists_flat() {
            used.extend(n.track_ids().iter().copied());
        }
        let mut map: HashMap<TrackId, TrackId> = HashMap::new();
        let old = std::mem::take(&mut lib.tracks);
        for t in old {
            if used.contains(&t.id) {
                let before = t.id;
                let new = lib.add_track(t);
                map.insert(before, new);
            }
        }
        fn remap(nodes: &mut [Node], map: &HashMap<TrackId, TrackId>) {
            for n in nodes {
                match n {
                    Node::Folder { children, .. } => remap(children, map),
                    Node::Playlist { entries, .. } => {
                        *entries = entries.iter().filter_map(|e| map.get(e).copied()).collect()
                    }
                    Node::Smart { materialized, .. } => {
                        *materialized = materialized
                            .iter()
                            .filter_map(|e| map.get(e).copied())
                            .collect()
                    }
                }
            }
        }
        remap(&mut lib.playlists, &map);
    }
}

/// Used by the writer to decode what is already stored for a track.
pub(crate) fn existing_quick_cues(p: &Perf) -> Option<QuickCues> {
    p.quick_cues.as_deref().and_then(blob::decode_quick_cues)
}
