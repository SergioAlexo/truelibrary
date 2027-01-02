//! `Format::write` for Serato: plans every change in memory first, then touches audio files
//! (guarded), then the Serato files (atomic).
//!
//! Order of events:
//! 1. group the tracks by drive (each drive has its own `_Serato_`);
//! 2. build the new `database V2` / crates / `neworder.pref` bytes (nothing is written yet;
//!    an unsupported or damaged existing file aborts here);
//! 3. plan the tag edit of every audio file (reads only);
//! 4. `dry_run`: report and stop;
//! 5. write the audio tags, one guarded rewrite per file (a failing file becomes a loss);
//! 6. write the Serato files with `atomic_write`, delete crates only in `Replace` mode.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::Value;
use truelib_core::io::atomic_write;
use truelib_core::{
    Location, LocationKind, LossKind, TruelibError, WriteMode, WriteOptions, WriteReport,
};
use truelib_model::{FormatId, Library, Node, Track, TrackId};
use truelib_paths::{serato as spath, CanonicalPath};
use truelib_timing::{from_canonical, ProbeCache};

use crate::audio::guard::GuardError;
use crate::audio::tagwrite::{write_tags, TagEdit};
use crate::db::parse_crate;
use crate::dbwrite::{
    crate_bytes, db_version_supported, default_crate_fields, model_fields, new_otrk, otrk_bytes,
    NewOrder, DB_VERSION,
};
use crate::read::{X_CRATE_FIELDS, X_FOLDER_CRATE, X_OTHER, X_VERSION};
use crate::tagplan::{plan_tags, PlanOptions};
use crate::tags::read_raw_tags;
use crate::tlv::{encode_utf16be, parse_fields, write_field};
use crate::track::{track_from_db, X_UNMAPPED};
use crate::{Serato, SERATO_DIR};

/// `WriteOptions::format_options` key: also write standard BPM / key tags (`"true"`).
pub const OPT_STANDARD_TAGS: &str = "write_standard_tags";

/// Fields describing the audio file itself; Serato's own values are never touched or
/// added on an existing entry (they are written only for new entries).
const FILE_FACTS: [&str; 5] = ["ttyp", "tlen", "tbit", "tsmp", "uadd"];

type RawFields = Vec<(String, Vec<u8>)>;

/// The `_Serato_` directory a location designates, whether or not it exists yet.
pub(crate) fn target_dir(loc: &Location) -> PathBuf {
    let is_serato = |p: &Path| p.file_name().is_some_and(|n| n == SERATO_DIR);
    match loc.kind {
        LocationKind::File => loc
            .path
            .parent()
            .map_or_else(|| loc.path.join(SERATO_DIR), Path::to_path_buf),
        LocationKind::Drive => loc.path.join(SERATO_DIR),
        LocationKind::Directory => {
            if is_serato(&loc.path) || loc.path.join("database V2").is_file() {
                loc.path.clone()
            } else {
                loc.path.join(SERATO_DIR)
            }
        }
    }
}

struct GTrack {
    id: TrackId,
    /// The path as stored in `pfil` / `ptrk`.
    stored: String,
    key: String,
    /// The audio file (after `--map-path`).
    file: PathBuf,
}

struct Group {
    dir: PathBuf,
    root: CanonicalPath,
    primary: bool,
    tracks: Vec<GTrack>,
}

struct Grouping {
    groups: Vec<Group>,
    /// Tracks that could not be placed: (id, reason).
    skipped: Vec<(TrackId, String)>,
}

fn map_path(p: &Path, map: &[(String, String)]) -> Result<CanonicalPath, truelib_paths::PathError> {
    let s = p.to_string_lossy().replace('\\', "/");
    for (from, to) in map {
        let f = from.replace('\\', "/");
        if !f.is_empty() && s.starts_with(&f) {
            return CanonicalPath::parse(&format!("{to}{}", &s[f.len()..]));
        }
    }
    CanonicalPath::from_path(p)
}

fn group_tracks(
    fmt: &Serato,
    lib: &Library,
    dir: &Path,
    path_map: &[(String, String)],
) -> Result<Grouping, TruelibError> {
    let primary_root = crate::read::root_for(dir, fmt.drive_root.as_deref())?;
    let mut groups: Vec<Group> = vec![Group {
        dir: dir.to_path_buf(),
        root: primary_root.clone(),
        primary: true,
        tracks: Vec::new(),
    }];
    let mut skipped = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for t in &lib.tracks {
        let cp = match map_path(&t.location.path, path_map) {
            Ok(c) => c,
            Err(e) => {
                skipped.push((t.id, format!("path not usable: {e}")));
                continue;
            }
        };
        let key = cp.match_key();
        if !seen.insert(key.clone()) {
            skipped.push((
                t.id,
                "duplicate of an earlier track (same path)".to_string(),
            ));
            continue;
        }
        // Which drive?
        let gi = if let Some(i) = fmt
            .extra_drives
            .iter()
            .position(|(root, _)| cp.starts_with(&root_cp(root)))
        {
            let (root, d) = &fmt.extra_drives[i];
            let rc = root_cp(root);
            match groups
                .iter()
                .position(|g| g.root.match_key() == rc.match_key())
            {
                Some(g) => g,
                None => {
                    groups.push(Group {
                        dir: d.clone(),
                        root: rc,
                        primary: false,
                        tracks: Vec::new(),
                    });
                    groups.len() - 1
                }
            }
        } else {
            let is_primary = if fmt.drive_root.is_some() {
                cp.starts_with(&primary_root)
            } else {
                spath::drive_root(&cp).match_key() == primary_root.match_key()
            };
            if is_primary {
                0
            } else {
                let root = spath::drive_root(&cp);
                match groups
                    .iter()
                    .position(|g| g.root.match_key() == root.match_key())
                {
                    Some(g) => g,
                    None => {
                        groups.push(Group {
                            dir: root.to_path_buf().join(SERATO_DIR),
                            root,
                            primary: false,
                            tracks: Vec::new(),
                        });
                        groups.len() - 1
                    }
                }
            }
        };
        match spath::encode(&cp, &groups[gi].root) {
            Ok(stored) => groups[gi].tracks.push(GTrack {
                id: t.id,
                stored,
                key,
                file: cp.to_disk_path(),
            }),
            Err(e) => skipped.push((t.id, format!("path not representable: {e}"))),
        }
    }
    Ok(Grouping { groups, skipped })
}

fn root_cp(p: &Path) -> CanonicalPath {
    CanonicalPath::from_path(p).unwrap_or_else(|_| {
        // A root that cannot be parsed matches nothing useful; fall back to its text.
        CanonicalPath::parse("/").expect("'/' always parses")
    })
}

// ---------------------------------------------------------------------------------------

fn extras_fields(v: Option<&Value>) -> RawFields {
    let Some(arr) = v.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|o| {
            let tag = o.get("tag")?.as_str()?.to_string();
            let data = STANDARD.decode(o.get("b64")?.as_str()?).ok()?;
            (tag.len() == 4).then_some((tag, data))
        })
        .collect()
}

fn fields_of(inner: &[crate::tlv::Field<'_>]) -> RawFields {
    inner
        .iter()
        .map(|f| (f.tag_str(), f.data.to_vec()))
        .collect()
}

fn pfil_of(fields: &RawFields) -> Option<String> {
    fields
        .iter()
        .find(|(t, _)| t == "pfil")
        .map(|(_, d)| crate::tlv::decode_utf16be(d))
}

/// Existing entry + model track → merged fields, or `None` when nothing needs to change.
fn merge_otrk(old: &RawFields, t: &Track, stored: &str) -> Option<RawFields> {
    let db = crate::db::DbTrack {
        path: stored.to_string(),
        fields: old.clone(),
    };
    let existing = track_from_db(&db, PathBuf::new());
    let old_ulbl = old
        .iter()
        .find(|(t, _)| t == "ulbl")
        .and_then(|(_, d)| <[u8; 4]>::try_from(d.as_slice()).ok())
        .map(u32::from_be_bytes);
    let current: HashMap<&str, Vec<u8>> = model_fields(&existing, old_ulbl).into_iter().collect();
    let mut out = old.clone();
    let mut changed = false;
    for (tag, data) in model_fields(t, old_ulbl) {
        if FILE_FACTS.contains(&tag) {
            continue;
        }
        if current.get(tag) == Some(&data) {
            continue;
        }
        match out.iter_mut().find(|(t, _)| t == tag) {
            Some((_, d)) => *d = data,
            None => out.push((tag.to_string(), data)),
        }
        changed = true;
    }
    changed.then_some(out)
}

/// A file operation decided in the planning phase.
enum FileOp {
    Write(PathBuf, Vec<u8>),
    Delete(PathBuf),
}

struct CrateSpec {
    /// Folder path + name, unsanitised.
    path: Vec<String>,
    tracks: Vec<TrackId>,
    fields: RawFields,
    /// Native smart crate bytes (`.scrate`), when the node is a Serato smart crate.
    smart: Option<Vec<u8>>,
}

fn flatten(
    nodes: &[Node],
    prefix: &mut Vec<String>,
    out: &mut Vec<CrateSpec>,
    rep: &mut WriteReport,
) {
    for n in nodes {
        match n {
            Node::Folder {
                name,
                children,
                extras,
                ..
            } => {
                let before = out.len();
                prefix.push(name.clone());
                if extras.get(X_FOLDER_CRATE).and_then(Value::as_bool) == Some(true) {
                    out.push(CrateSpec {
                        path: prefix.clone(),
                        tracks: Vec::new(),
                        fields: extras_fields(extras.get(X_CRATE_FIELDS)),
                        smart: None,
                    });
                }
                flatten(children, prefix, out, rep);
                prefix.pop();
                if out.len() == before {
                    rep.push_loss(
                        None,
                        Some(name.clone()),
                        LossKind::FieldUnsupported("empty folder".to_string()),
                        "Serato folders exist only through the crates inside them; an empty folder is not written",
                    );
                }
            }
            Node::Playlist {
                name,
                entries,
                extras,
                ..
            } => {
                let own = extras.get(X_FOLDER_CRATE).and_then(Value::as_bool) == Some(true)
                    && prefix.last() == Some(name);
                let mut path = prefix.clone();
                if !own {
                    path.push(name.clone());
                }
                out.push(CrateSpec {
                    path,
                    tracks: entries.clone(),
                    fields: extras_fields(extras.get(X_CRATE_FIELDS)),
                    smart: None,
                });
            }
            Node::Smart {
                name,
                rules,
                materialized,
                ..
            } => {
                let mut path = prefix.clone();
                path.push(name.clone());
                let native = rules
                    .native
                    .as_ref()
                    .filter(|(f, _)| *f == FormatId::SERATO)
                    .and_then(|(_, b64)| STANDARD.decode(b64).ok());
                if native.is_none() {
                    rep.push_loss(
                        None,
                        Some(name.clone()),
                        LossKind::SmartPlaylistMaterialized,
                        "Serato smart crates cannot be created; written as a plain crate",
                    );
                }
                out.push(CrateSpec {
                    path,
                    tracks: materialized.clone(),
                    fields: Vec::new(),
                    smart: native,
                });
            }
        }
    }
}

/// A file-name-safe crate stem; `true` if it had to be changed.
fn stem_for(path: &[String]) -> (String, bool) {
    let mut changed = false;
    let segs: Vec<String> = path
        .iter()
        .map(|s| {
            let mut t: String = s
                .chars()
                .map(|c| {
                    if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
                        || c.is_control()
                    {
                        changed = true;
                        '_'
                    } else {
                        c
                    }
                })
                .collect();
            if t.contains("%%") {
                t = t.replace("%%", "%_");
                changed = true;
            }
            let trimmed = t.trim_end_matches([' ', '.']).to_string();
            if trimmed.len() != t.len() {
                changed = true;
            }
            if trimmed.is_empty() {
                changed = true;
                "_".to_string()
            } else {
                trimmed
            }
        })
        .collect();
    (segs.join("%%"), changed)
}

fn list(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

struct AudioJob {
    id: TrackId,
    file: PathBuf,
    edit: TagEdit,
}

/// Everything decided before the first byte is written.
#[derive(Default)]
struct Plan {
    ops: Vec<FileOp>,
    audio: Vec<AudioJob>,
    tracks_written: usize,
    playlists_written: usize,
}

fn has_taggable_data(t: &Track, standard: bool) -> bool {
    !t.cues.is_empty()
        || t.grid.is_some()
        || t.color.is_some()
        || (standard && (t.bpm.is_some() || t.key.is_some()))
}

/// Decides everything `write` does, without changing any file.
fn plan_write(
    fmt: &Serato,
    lib: &Library,
    loc: &Location,
    opts: &WriteOptions,
) -> Result<(Plan, WriteReport), TruelibError> {
    let dir = target_dir(loc);
    let mut rep = WriteReport::default();
    let g = group_tracks(fmt, lib, &dir, &opts.path_map)?;
    for (id, why) in &g.skipped {
        rep.push_loss(
            Some(*id),
            None,
            LossKind::TrackSkipped(why.clone()),
            why.clone(),
        );
    }
    let standard = opts
        .format_options
        .get(OPT_STANDARD_TAGS)
        .is_some_and(|v| matches!(v.as_str(), "true" | "1" | "yes" | "on"));
    let replace = opts.mode == WriteMode::Replace;

    // ---- plan -------------------------------------------------------------------------
    let mut plan = Plan::default();
    let mut specs: Vec<CrateSpec> = Vec::new();
    flatten(&lib.playlists, &mut Vec::new(), &mut specs, &mut rep);
    // Crate stems, shared by all drives; a stem can be produced only once.
    let mut stems: Vec<(String, usize)> = Vec::new();
    {
        let mut used: HashSet<String> = HashSet::new();
        for (i, s) in specs.iter().enumerate() {
            let (stem, changed) = stem_for(&s.path);
            if changed {
                rep.push_loss(
                    None,
                    s.path.last().cloned(),
                    LossKind::FieldUnsupported("crate name".to_string()),
                    format!("crate name {:?} changed to {stem:?}", s.path.join("%%")),
                );
            }
            if used.insert(stem.to_lowercase()) {
                stems.push((stem, i));
            } else {
                rep.push_loss(
                    None,
                    s.path.last().cloned(),
                    LossKind::FieldUnsupported("crate name".to_string()),
                    format!("another crate is already called {stem:?}; this one is skipped"),
                );
            }
        }
    }

    let cache = ProbeCache::new();
    let by_id: HashMap<TrackId, &Track> = lib.tracks.iter().map(|t| (t.id, t)).collect();

    for grp in &g.groups {
        if grp.tracks.is_empty() && !grp.primary {
            continue;
        }
        let db_path = grp.dir.join("database V2");
        let existing = match std::fs::read(&db_path) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        if existing.is_some() && opts.mode == WriteMode::Create {
            return Err(TruelibError::Other(format!(
                "{} already exists; Create would overwrite a Serato library (use --mode upsert or replace)",
                db_path.display()
            )));
        }

        // -- database V2 --
        let model: HashMap<String, &GTrack> =
            grp.tracks.iter().map(|t| (t.key.clone(), t)).collect();
        let mut used: HashSet<String> = HashSet::new();
        let mut out = Vec::new();
        match &existing {
            Some(bytes) => {
                let (fields, rest) = parse_fields(bytes);
                if rest > 0 {
                    return Err(TruelibError::parse(
                        FormatId::SERATO,
                        format!(
                            "{} is truncated ({rest} trailing bytes); refusing to rewrite it",
                            db_path.display()
                        ),
                    ));
                }
                let version = fields.iter().find(|f| &f.tag == b"vrsn").map(|f| f.text());
                match version {
                    Some(v) if db_version_supported(&v) => {}
                    Some(v) => {
                        return Err(TruelibError::UnsupportedVersion {
                            format: FormatId::SERATO,
                            found: v,
                            supported: DB_VERSION.to_string(),
                        })
                    }
                    None => {
                        return Err(TruelibError::UnsupportedVersion {
                            format: FormatId::SERATO,
                            found: "(no vrsn field)".to_string(),
                            supported: DB_VERSION.to_string(),
                        })
                    }
                }
                let root = &grp.root;
                for f in fields {
                    if &f.tag != b"otrk" {
                        write_field(&mut out, &f.tag, f.data);
                        continue;
                    }
                    let (inner, irest) = parse_fields(f.data);
                    let old = fields_of(&inner);
                    let key = pfil_of(&old)
                        .filter(|_| irest == 0)
                        .and_then(|p| spath::decode(&p, root).ok())
                        .map(|c| c.match_key());
                    match key.as_ref().and_then(|k| model.get(k).map(|m| (k, *m))) {
                        Some((k, m)) if used.insert(k.clone()) => {
                            let t = by_id[&m.id];
                            let merged = merge_otrk(&old, t, &m.stored).unwrap_or(old);
                            out.extend(otrk_bytes(&merged));
                        }
                        Some(_) => {
                            // A second entry for the same file: keep as it was.
                            write_field(&mut out, &f.tag, f.data);
                        }
                        None if replace && key.is_some() => {
                            rep.notes.push(format!(
                                "replace: removed a track from {} that is not in the library",
                                db_path.display()
                            ));
                        }
                        None => write_field(&mut out, &f.tag, f.data),
                    }
                }
            }
            None => {
                let v = if grp.primary {
                    lib.extras
                        .get(X_VERSION)
                        .and_then(Value::as_str)
                        .filter(|v| db_version_supported(v))
                        .unwrap_or(DB_VERSION)
                } else {
                    DB_VERSION
                };
                write_field(&mut out, b"vrsn", &encode_utf16be(v));
                if grp.primary {
                    for (tag, data) in extras_fields(lib.extras.get(X_OTHER)) {
                        let b = tag.as_bytes();
                        write_field(&mut out, &[b[0], b[1], b[2], b[3]], &data);
                    }
                }
            }
        }
        for m in &grp.tracks {
            if used.contains(&m.key) {
                continue;
            }
            let t = by_id[&m.id];
            let extra = extras_fields(t.extras.get(X_UNMAPPED));
            out.extend(new_otrk(&m.stored, t, &extra));
            plan.tracks_written += 1;
        }
        plan.tracks_written += used.len();
        if existing.as_deref() != Some(out.as_slice()) {
            plan.ops.push(FileOp::Write(db_path.clone(), out));
        }

        // -- crates --
        let by_track: HashMap<TrackId, &GTrack> = grp.tracks.iter().map(|t| (t.id, t)).collect();
        let mut written_stems: Vec<String> = Vec::new();
        let mut written_smart: Vec<String> = Vec::new();
        // Crates that did not exist before (only these are added to neworder.pref).
        let mut new_stems: Vec<String> = Vec::new();
        for (stem, si) in &stems {
            let spec = &specs[*si];
            let paths: Vec<String> = spec
                .tracks
                .iter()
                .filter_map(|id| by_track.get(id).map(|t| t.stored.clone()))
                .collect();
            if let Some(raw) = &spec.smart {
                if !grp.primary {
                    continue;
                }
                let f = grp.dir.join("SmartCrates").join(format!("{stem}.scrate"));
                // An existing smart crate is the user's; only Create / Replace overwrite.
                if (!f.exists() || opts.mode != WriteMode::Upsert)
                    && std::fs::read(&f).ok().as_deref() != Some(raw.as_slice())
                {
                    plan.ops.push(FileOp::Write(f, raw.clone()));
                }
                written_smart.push(stem.clone());
                plan.playlists_written += 1;
                continue;
            }
            if paths.is_empty() && !grp.primary {
                continue;
            }
            let f = grp.dir.join("Subcrates").join(format!("{stem}.crate"));
            let old = std::fs::read(&f).ok();
            if old.is_none() {
                new_stems.push(stem.clone());
            }
            let mut fields: RawFields = Vec::new();
            if let Some(b) = &old {
                let c = parse_crate(b);
                if !c.warnings.is_empty() {
                    rep.push_loss(
                        None,
                        spec.path.last().cloned(),
                        LossKind::FieldUnsupported("crate".to_string()),
                        format!("existing {} is damaged; left untouched", f.display()),
                    );
                    written_stems.push(stem.clone());
                    continue;
                }
                fields = c.other;
            }
            if fields.is_empty() {
                fields = if spec.fields.is_empty() {
                    default_crate_fields()
                } else {
                    spec.fields.clone()
                };
            }
            let bytes = crate_bytes(&fields, &paths);
            if old.as_deref() != Some(bytes.as_slice()) {
                plan.ops.push(FileOp::Write(f, bytes));
            }
            written_stems.push(stem.clone());
            plan.playlists_written += 1;
        }
        if replace {
            for (sub, ext, keep) in [
                ("Subcrates", "crate", &written_stems),
                ("SmartCrates", "scrate", &written_smart),
            ] {
                for f in list(&grp.dir.join(sub), ext) {
                    let stem = f
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if !keep.iter().any(|k| k.eq_ignore_ascii_case(&stem)) {
                        plan.ops.push(FileOp::Delete(f));
                    }
                }
            }
        }

        // -- neworder.pref --
        let pref = grp.dir.join("neworder.pref");
        let old = std::fs::read(&pref).ok();
        let new = match (&old, opts.mode) {
            (Some(b), mode) => {
                let mut n = NewOrder::parse(b);
                if mode == WriteMode::Replace {
                    n.retain_crates(&written_stems);
                }
                n.add_crates(&new_stems);
                Some(n)
            }
            (None, WriteMode::Create) if !written_stems.is_empty() => {
                let mut n = NewOrder::new();
                n.add_crates(&written_stems);
                Some(n)
            }
            _ => None,
        };
        if let Some(n) = new {
            let bytes = n.to_bytes();
            if old.as_deref() != Some(bytes.as_slice()) {
                plan.ops.push(FileOp::Write(pref, bytes));
            }
        }

        // -- audio tags --
        for m in &grp.tracks {
            let t = by_id[&m.id];
            if !(replace || has_taggable_data(t, standard)) {
                continue;
            }
            if !m.file.is_file() {
                if has_taggable_data(t, standard) {
                    rep.push_loss(
                        Some(m.id),
                        None,
                        LossKind::TrackSkipped("audio file not found".to_string()),
                        format!(
                            "{}: audio file not found; cues, loops, grid and colour not written",
                            m.file.display()
                        ),
                    );
                }
                continue;
            }
            let raw = match read_raw_tags(&m.file) {
                Ok(r) => r,
                Err(e) => {
                    rep.push_loss(
                        Some(m.id),
                        None,
                        LossKind::TrackSkipped("tags unreadable".to_string()),
                        format!(
                            "{}: cannot read tags ({e}); file left untouched",
                            m.file.display()
                        ),
                    );
                    continue;
                }
            };
            let r = cache.resolve(&FormatId::SERATO, &m.file);
            if r.warning.is_some() {
                rep.notes.push(format!(
                    "{}: audio could not be probed; positions written as they are",
                    m.file.display()
                ));
            }
            let (frame, probe, ok) = (r.frame, r.probe, r.warning.is_none());
            let to_native = move |ms: truelib_model::Ms| {
                if ok {
                    from_canonical(ms, &frame, &probe)
                } else {
                    ms.0
                }
            };
            let p = plan_tags(
                t,
                &raw,
                &to_native,
                &PlanOptions {
                    cue_policy: opts.cue_policy,
                    replace,
                    standard_tags: standard,
                },
            );
            for (kind, detail) in p.losses {
                rep.push_loss(
                    Some(m.id),
                    None,
                    kind,
                    format!("{}: {detail}", m.file.display()),
                );
            }
            rep.notes.extend(
                p.notes
                    .into_iter()
                    .map(|n| format!("{}: {n}", m.file.display())),
            );
            if !p.edit.is_empty() {
                plan.audio.push(AudioJob {
                    id: m.id,
                    file: m.file.clone(),
                    edit: p.edit,
                });
            }
        }
    }

    Ok((plan, rep))
}

pub(crate) fn write(
    fmt: &Serato,
    lib: &Library,
    loc: &Location,
    opts: &WriteOptions,
) -> Result<WriteReport, TruelibError> {
    let (plan, mut rep) = plan_write(fmt, lib, loc, opts)?;

    // ---- dry run ----------------------------------------------------------------------
    if opts.dry_run {
        for j in &plan.audio {
            rep.files_written.push(j.file.clone());
        }
        for op in &plan.ops {
            if let FileOp::Write(p, _) = op {
                rep.files_written.push(p.clone());
            }
        }
        rep.tracks_written = plan.tracks_written;
        rep.playlists_written = plan.playlists_written;
        rep.notes.push("dry run: nothing was written".to_string());
        return Ok(rep);
    }

    // ---- audio files (guarded) -----------------------------------------------------------
    for j in &plan.audio {
        match write_tags(&j.file, &j.edit) {
            Ok(()) => rep.files_written.push(j.file.clone()),
            Err(e) => {
                let why = match &e {
                    GuardError::Unhashable(_)
                    | GuardError::Edit(_)
                    | GuardError::PayloadChanged => "file left untouched",
                    GuardError::Commit(_) => "file left untouched",
                    GuardError::Restored(_) => "file restored to its original",
                    GuardError::RestoreFailed(..) => "RESTORE FAILED, see the backup file",
                };
                rep.push_loss(
                    Some(j.id),
                    None,
                    LossKind::TrackSkipped("audio tags not written".to_string()),
                    format!("{}: {e} ({why})", j.file.display()),
                );
            }
        }
    }

    // ---- Serato files ---------------------------------------------------------------------
    for op in &plan.ops {
        match op {
            FileOp::Write(p, bytes) => {
                if let Some(parent) = p.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                atomic_write(p, bytes)?;
                rep.files_written.push(p.clone());
            }
            FileOp::Delete(p) => {
                std::fs::remove_file(p)?;
                rep.notes.push(format!("replace: deleted {}", p.display()));
            }
        }
    }
    rep.tracks_written = plan.tracks_written;
    rep.playlists_written = plan.playlists_written;
    Ok(rep)
}

/// The files `write` changes with these options, from the same plan `write` uses: audio files
/// whose tags differ, and Serato files that are created, modified or deleted.
pub(crate) fn files_changed(
    fmt: &Serato,
    lib: &Library,
    loc: &Location,
    opts: &WriteOptions,
) -> Result<Vec<PathBuf>, TruelibError> {
    let (plan, _) = plan_write(fmt, lib, loc, opts)?;
    let audio = plan.audio.into_iter().map(|j| j.file);
    let serato = plan.ops.into_iter().map(|op| match op {
        FileOp::Write(p, _) | FileOp::Delete(p) => p,
    });
    Ok(audio.chain(serato).collect())
}

/// Every existing file `write` might modify, whatever the options (audio files that carry data to write, plus the
/// Serato files of every involved `_Serato_` folder), for the pipeline's backup.
pub(crate) fn files_touched(fmt: &Serato, lib: &Library, loc: &Location) -> Vec<PathBuf> {
    let dir = target_dir(loc);
    let Ok(g) = group_tracks(fmt, lib, &dir, &[]) else {
        return Vec::new();
    };
    let by_id: HashMap<TrackId, &Track> = lib.tracks.iter().map(|t| (t.id, t)).collect();
    let mut out: Vec<PathBuf> = Vec::new();
    for grp in &g.groups {
        if grp.tracks.is_empty() && !grp.primary {
            continue;
        }
        for m in &grp.tracks {
            let t = by_id[&m.id];
            // Standard tags are opt-in and unknown here, so bpm / key alone do not count.
            if has_taggable_data(t, false) && m.file.is_file() {
                out.push(m.file.clone());
            }
        }
        for f in ["database V2", "neworder.pref"] {
            let p = grp.dir.join(f);
            if p.is_file() {
                out.push(p);
            }
        }
        out.extend(list(&grp.dir.join("Subcrates"), "crate"));
        out.extend(list(&grp.dir.join("SmartCrates"), "scrate"));
    }
    out
}
