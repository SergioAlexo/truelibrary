//! `rekordbox-usb` reader: `export.pdb` + analysis files to a [`Library`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{NaiveDate, Utc};
use serde_json::{json, Value as Json};
use truelib_core::model::{
    BeatGrid, Cue, CueKind, FormatId, GridMarker, Library, Ms, Node, Track, TrackColor, TrackId,
};
use truelib_core::{ReadOptions, TimingFrame, TruelibError};
use truelib_paths::CanonicalPath;
use truelib_timing::{to_canonical, AudioProbe, ProbeCache};

use super::anlz as usb_anlz;
use super::pdb::{self, Pdb, PlaylistRow};
use super::{hot_cue_rgb, Stick};
use crate::common::{rating_to_stars, tonality_to_key, track_color_name, TRACK_COLORS};
use crate::db::anlz as dat;

pub(crate) const ID: FormatId = FormatId::REKORDBOX_USB;

/// Extras keys (all `rekordbox-usb.` namespaced).
pub(crate) mod keys {
    /// Track: native values with no model field, as an object.
    pub const NATIVE: &str = "rekordbox-usb.native";
    /// Library: warnings from reading.
    pub const WARNINGS: &str = "rekordbox-usb.read_warnings";
    /// Library: the stick's `PIONEER` folder name (`PIONEER` or `.PIONEER`).
    pub const ROOT: &str = "rekordbox-usb.root_folder";
}

struct Ctx {
    cache: ProbeCache,
    warnings: Vec<String>,
    missing_audio: usize,
    missing_anlz: usize,
}

struct Timing {
    frame: TimingFrame,
    probe: Arc<AudioProbe>,
}

impl Timing {
    fn resolve(ctx: &mut Ctx, path: &Path, id: u32) -> Timing {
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

/// A path on the stick: `/Contents/a/b.mp3` under `root`.
pub(crate) fn stick_path(root: &Path, usb: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    for seg in usb.split(['/', '\\']).filter(|s| !s.is_empty()) {
        p.push(seg);
    }
    p
}

fn opt(s: &str) -> Option<String> {
    (!s.trim().is_empty()).then(|| s.to_string())
}

fn parse_date(s: &str) -> Option<truelib_core::model::DateTimeUtc> {
    let d = NaiveDate::parse_from_str(s.trim().get(..10)?, "%Y-%m-%d").ok()?;
    Some(d.and_hms_opt(0, 0, 0)?.and_utc())
}

pub(crate) fn read_stick(stick: &Stick, opts: &ReadOptions) -> Result<Library, TruelibError> {
    let pdb_path = stick.pdb_path();
    let bytes = std::fs::read(&pdb_path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            TruelibError::NotFound(format!("rekordbox export.pdb {}", pdb_path.display()))
        } else {
            TruelibError::Io(e)
        }
    })?;
    let pdb = pdb::parse(&bytes).map_err(|msg| TruelibError::Parse {
        format: ID,
        file: Some(pdb_path.clone()),
        line: None,
        msg,
    })?;

    let mut ctx = Ctx {
        cache: ProbeCache::new(),
        warnings: Vec::new(),
        missing_audio: 0,
        missing_anlz: 0,
    };
    if pdb.skipped_rows > 0 {
        ctx.warnings.push(format!(
            "{} track rows with an unknown layout skipped",
            pdb.skipped_rows
        ));
    }
    let mut lib = Library::default();
    lib.source.format = Some(ID);
    lib.source.path = Some(stick.root.clone());
    lib.source.read_at = Some(Utc::now());
    lib.extras
        .insert(keys::ROOT.into(), json!(stick.folder_name()));

    let mut by_id: HashMap<u32, TrackId> = HashMap::new();
    for row in &pdb.tracks {
        match read_track(row, &pdb, stick, &mut ctx) {
            Ok(t) => {
                let id = lib.add_track(t);
                by_id.entry(row.id).or_insert(id);
            }
            Err(why) => ctx
                .warnings
                .push(format!("track {} skipped: {why}", row.id)),
        }
    }

    lib.playlists = read_playlists(&pdb, &by_id, &mut ctx);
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
            "{} audio files not found on the stick, positions kept as stored",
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
    Ok(lib)
}

fn read_track(
    row: &pdb::TrackRow,
    pdb: &Pdb,
    stick: &Stick,
    ctx: &mut Ctx,
) -> Result<Track, String> {
    if row.file_path.trim().is_empty() {
        return Err("no file path".into());
    }
    let abs = stick_path(&stick.root, &row.file_path);
    let cp =
        CanonicalPath::from_path(&abs).map_err(|e| format!("bad path {:?}: {e}", row.file_path))?;

    let mut t = Track::default();
    t.location.path = cp.to_path_buf();
    t.location.original = row.file_path.clone();
    t.source_ids.insert(ID, row.id.to_string());

    let name = |m: &HashMap<u32, String>, id: u32| (id != 0).then(|| m.get(&id).cloned()).flatten();
    let tags = &mut t.tags;
    tags.title = opt(&row.title);
    tags.artist = name(&pdb.artists, row.artist_id);
    tags.album = (row.album_id != 0)
        .then(|| pdb.albums.get(&row.album_id).map(|a| a.1.clone()))
        .flatten();
    tags.album_artist = (row.album_id != 0)
        .then(|| {
            pdb.albums
                .get(&row.album_id)
                .and_then(|a| name(&pdb.artists, a.0))
        })
        .flatten();
    tags.genre = name(&pdb.genres, row.genre_id);
    tags.label = name(&pdb.labels, row.label_id);
    tags.remixer = name(&pdb.artists, row.remixer_id);
    tags.composer = name(&pdb.artists, row.composer_id);
    tags.comment = opt(&row.comment);
    tags.mix_name = opt(&row.mix_name);
    tags.year = (row.year != 0).then_some(i32::from(row.year));
    tags.track_no = (row.track_number != 0).then_some(row.track_number);
    tags.disc_no = (row.disc_number != 0).then_some(u32::from(row.disc_number));

    t.file.codec = cp
        .extension()
        .filter(|x| !x.is_empty())
        .map(truelib_core::model::Codec::from_extension);
    t.file.size = (row.file_size != 0).then_some(u64::from(row.file_size));
    t.file.bitrate = (row.bitrate != 0).then_some(row.bitrate);
    t.file.sample_rate = (row.sample_rate != 0).then_some(row.sample_rate);
    t.file.duration_ms =
        (row.duration_seconds != 0).then(|| Ms(f64::from(row.duration_seconds) * 1000.0));

    t.bpm = (row.tempo > 0).then(|| f64::from(row.tempo) / 100.0);
    t.rating = Some(if row.rating > 5 {
        rating_to_stars(u32::from(row.rating))
    } else {
        row.rating
    });
    t.play_count = Some(u32::from(row.play_count));
    t.date_added = parse_date(&row.date_added).or_else(|| parse_date(&row.date_created));
    if let Some(k) = name(&pdb.keys, row.key_id) {
        t.key = tonality_to_key(&k);
        if t.key.is_none() {
            ctx.warnings
                .push(format!("track {}: unknown key {k:?}", row.id));
        }
    }
    if (1..=8).contains(&row.color_id) {
        let rgb = TRACK_COLORS[usize::from(row.color_id) - 1];
        t.color = Some(TrackColor {
            rgb,
            name: track_color_name(rgb).map(str::to_string),
        });
    }

    let timing = Timing::resolve(ctx, &t.location.path, row.id);

    // Analysis files: `.DAT` has the grid and the first hot cues, `.EXT` all cues.
    let dat_path =
        (!row.analyze_path.trim().is_empty()).then(|| stick_path(&stick.root, &row.analyze_path));
    let dat_bytes = dat_path.as_ref().and_then(|p| std::fs::read(p).ok());
    let ext_bytes = dat_path
        .as_ref()
        .and_then(|p| std::fs::read(p.with_extension("EXT")).ok());
    let parsed = dat_bytes.as_deref().and_then(|b| dat::parse(b).ok());
    match &parsed {
        Some(a) => t.grid = grid_from(a, &timing),
        None => ctx.missing_anlz += 1,
    }
    read_cues(
        parsed.as_ref(),
        dat_bytes.as_deref(),
        ext_bytes.as_deref(),
        &timing,
        &mut t,
    );

    let mut native = serde_json::Map::new();
    native.insert("file_type".into(), json!(row.file_type));
    if row.sample_depth != 0 {
        native.insert("sample_depth".into(), json!(row.sample_depth));
    }
    if !row.analyze_path.is_empty() {
        native.insert("analyze_path".into(), json!(row.analyze_path));
    }
    if !row.release_date.is_empty() {
        native.insert("release_date".into(), json!(row.release_date));
    }
    t.extras.insert(keys::NATIVE.into(), Json::Object(native));
    Ok(t)
}

fn grid_from(a: &dat::Anlz, timing: &Timing) -> Option<BeatGrid> {
    let mut markers: Vec<GridMarker> = Vec::new();
    let mut last: Option<(u16, u16, u32)> = None;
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
    dat_parsed: Option<&dat::Anlz>,
    dat_bytes: Option<&[u8]>,
    ext_bytes: Option<&[u8]>,
    timing: &Timing,
    t: &mut Track,
) {
    let pco2 = ext_bytes.map(usb_anlz::parse_pco2).unwrap_or_default();
    let active: Vec<u32> = dat_bytes
        .map(usb_anlz::active_loop_starts)
        .unwrap_or_default();
    if !pco2.is_empty() {
        for c in &pco2 {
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
            cue.name = opt(&c.comment);
            cue.color = if cue.slot.is_some() {
                hot_cue_rgb(c.color_code, c.color_bytes)
            } else {
                c.memory_color.map(|i| TRACK_COLORS[usize::from(i) - 1])
            };
            cue.active_loop =
                cue.slot.is_none() && c.end_ms.is_some() && active.contains(&c.start_ms);
            t.cues.push(cue);
        }
        return;
    }
    // No `.EXT`: the plain cue list of the `.DAT` (and a `.EXT` without `PCO2`).
    let mut entries: Vec<dat::CueEntry> = dat_parsed.map(|a| a.cues.clone()).unwrap_or_default();
    if let Some(Ok(e)) = ext_bytes.map(dat::parse) {
        for c in e.cues {
            if !entries
                .iter()
                .any(|x| x.hot_cue == c.hot_cue && x.start_ms == c.start_ms)
            {
                entries.push(c);
            }
        }
    }
    for c in entries {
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
        cue.active_loop = cue.slot.is_none() && c.end_ms.is_some() && active.contains(&c.start_ms);
        t.cues.push(cue);
    }
}

fn read_playlists(pdb: &Pdb, by_id: &HashMap<u32, TrackId>, ctx: &mut Ctx) -> Vec<Node> {
    let mut members: HashMap<u32, Vec<(u32, TrackId)>> = HashMap::new();
    let mut dangling = 0usize;
    for &(idx, track, pl) in &pdb.entries {
        match by_id.get(&track) {
            Some(id) => members.entry(pl).or_default().push((idx, *id)),
            None => dangling += 1,
        }
    }
    if dangling > 0 {
        ctx.warnings.push(format!(
            "{dangling} playlist entries refer to missing tracks, skipped"
        ));
    }
    for v in members.values_mut() {
        v.sort_by_key(|(n, _)| *n);
    }
    let mut children: HashMap<u32, Vec<&PlaylistRow>> = HashMap::new();
    for r in &pdb.playlists {
        children.entry(r.parent).or_default().push(r);
    }
    for v in children.values_mut() {
        v.sort_by_key(|r| (r.sort_order, r.id));
    }
    fn walk(
        parent: u32,
        children: &HashMap<u32, Vec<&PlaylistRow>>,
        members: &HashMap<u32, Vec<(u32, TrackId)>>,
        seen: &mut std::collections::HashSet<u32>,
        ctx: &mut Ctx,
    ) -> Vec<Node> {
        let Some(list) = children.get(&parent) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for r in list {
            if !seen.insert(r.id) {
                ctx.warnings.push(format!(
                    "playlist {}: parent cycle or duplicate id, skipped",
                    r.id
                ));
                continue;
            }
            let mut n = if r.is_folder {
                Node::folder(r.name.clone(), walk(r.id, children, members, seen, ctx))
            } else {
                let entries = members
                    .get(&r.id)
                    .map(|v| v.iter().map(|(_, t)| *t).collect())
                    .unwrap_or_default();
                Node::playlist(r.name.clone(), entries)
            };
            n.source_ids_mut().insert(ID, r.id.to_string());
            out.push(n);
        }
        out
    }
    walk(0, &children, &members, &mut Default::default(), ctx)
}

/// Keeps playlists whose `Folder/Name` path is in `filter` (a folder keeps what matches below).
fn filter_nodes(nodes: Vec<Node>, prefix: &str, filter: &[String]) -> Vec<Node> {
    let mut out = Vec::new();
    for n in nodes {
        let path = if prefix.is_empty() {
            n.name().to_string()
        } else {
            format!("{prefix}/{}", n.name())
        };
        match n {
            Node::Folder {
                name,
                children,
                source_ids,
                extras,
            } => {
                let kept = filter_nodes(children, &path, filter);
                if !kept.is_empty() {
                    out.push(Node::Folder {
                        name,
                        children: kept,
                        source_ids,
                        extras,
                    });
                }
            }
            other => {
                if filter.iter().any(|f| f == &path || f == other.name()) {
                    out.push(other);
                }
            }
        }
    }
    out
}

fn collect_ids(nodes: &[Node], out: &mut std::collections::HashSet<TrackId>) {
    for n in nodes {
        match n {
            Node::Folder { children, .. } => collect_ids(children, out),
            other => out.extend(other.track_ids().iter().copied()),
        }
    }
}

fn drop_unreferenced(lib: &mut Library) {
    let mut used = std::collections::HashSet::new();
    collect_ids(&lib.playlists, &mut used);
    lib.tracks.retain(|t| used.contains(&t.id));
}
