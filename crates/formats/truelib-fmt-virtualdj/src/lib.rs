//! VirtualDJ (`database.xml` + `Folders/**/*.vdjfolder`) format for TrueLibrary.
//!
//! Format ID `virtualdj`. See `docs/formats/virtualdj.md` for every mapped field, the units
//! and the open questions (the cue/loop encodings are unverified until real fixtures exist).
//!
//! * [`VirtualDj::read`] reads `database.xml` and the playlist tree in `Folders/` next to
//!   it; [`VirtualDj::read_merged`] (or `ReadOptions::include_drive_databases`) also merges the
//!   databases of external drives.
//! * Writing edits a DOM in place: unknown elements and attributes survive an upsert, and
//!   whatever the model cannot express is kept in `extras["virtualdj.native"]` so that
//!   writing a library read from VirtualDJ is lossless.
//! * VirtualDJ must be closed while writing (it rewrites `database.xml` on exit).
//!
//! Owning task: T12 (see `docs/plan/tasks/`).

#![warn(missing_docs)]

mod conv;
mod playlists;
mod poi;
mod song;
mod xml;

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use truelib_core::{
    Capabilities, ColorSupport, CueKindTag, Format, GridSupport, Limit, Location, LocationKind,
    LoopSupport, ReadOptions, TruelibError, WriteMode, WriteOptions, WriteReport,
};
use truelib_model::{FormatId, Library, Node, SourceInfo, TrackId};
use truelib_paths::{virtualdj as vdj_path, CanonicalPath};
use truelib_timing::ProbeCache;

use crate::conv::TimeMap;
use crate::playlists::{prune, read_tree, PlaylistWriter};
use crate::song::{apply_track, match_key, new_song, read_song};
use crate::xml::{Document, Element, XNode};

/// Database version written by `Create` mode.
const CREATE_VERSION: &str = "8.0";
const ROOT: &str = "VirtualDJ_Database";
const EXTRAS_ROOT_ATTRS: &str = "virtualdj.root_attrs";
const EXTRAS_ROOT_OTHER: &str = "virtualdj.root_other";
const EXTRAS_WARNINGS: &str = "virtualdj.read_warnings";

static CAPS: Capabilities = Capabilities {
    read: true,
    write: true,
    // VirtualDJ numbers its cue points freely (`Num`); 128 is a generous upper bound, most
    // controllers expose 8.
    hot_cues: 128,
    memory_cues: Limit::Unlimited,
    loops: LoopSupport::HotAndMemory {
        max_hot: 128,
        shares_slots: true,
    },
    // Automix fade points (`fadeStart`/`fadeEnd`) are read as `Outro` sections and written
    // back when present, but are not advertised: they cannot carry a hot cue slot.
    cue_kinds: &[CueKindTag::Cue, CueKindTag::Loop],
    max_cue_name_len: None,
    process_names: &["VirtualDJ.exe", "VirtualDJ"],
    // Variable grids are read, but only one anchor is written (see docs).
    grid: GridSupport::Constant,
    cue_colors: ColorSupport::Rgb,
    default_cue_colors: None,
    track_colors: ColorSupport::Rgb,
    cue_names: true,
    rating: true,
    play_count: true,
    folders: true,
    smart_playlists: true,
    writes_audio_files: false,
    requires_app_closed: true,
    write_modes: &[WriteMode::Create, WriteMode::Upsert, WriteMode::Replace],
};

/// The VirtualDJ format.
#[derive(Debug, Clone, Copy, Default)]
pub struct VirtualDj;

/// Formats provided by this crate.
pub fn formats() -> Vec<Box<dyn Format>> {
    vec![Box::new(VirtualDj)]
}

/// `database.xml` for a location: the file itself, `<dir>/database.xml` for a directory, or
/// `<drive>/VirtualDJ/database.xml` for a drive root.
pub fn database_path(loc: &Location) -> PathBuf {
    match loc.kind {
        LocationKind::File => loc.path.clone(),
        LocationKind::Directory => loc.path.join("database.xml"),
        LocationKind::Drive => loc.path.join("VirtualDJ").join("database.xml"),
    }
}

/// `Folders` directory next to a `database.xml`.
pub fn folders_dir(db: &Path) -> PathBuf {
    db.parent().unwrap_or(Path::new(".")).join("Folders")
}

fn parse_err(file: &Path, msg: impl Into<String>) -> TruelibError {
    TruelibError::Parse {
        format: FormatId::VIRTUALDJ,
        file: Some(file.to_path_buf()),
        line: None,
        msg: msg.into(),
    }
}

/// Parses a database file; returns the document and parser warnings.
fn load_document(path: &Path) -> Result<(Document, Vec<String>), TruelibError> {
    let bytes = std::fs::read(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            TruelibError::NotFound(path.display().to_string())
        } else {
            e.into()
        }
    })?;
    let (doc, warnings) = xml::parse(&xml::decode_bytes(&bytes)).map_err(|m| parse_err(path, m))?;
    if doc.root.name != ROOT {
        return Err(parse_err(
            path,
            format!("root element is <{}>, expected <{ROOT}>", doc.root.name),
        ));
    }
    Ok((doc, warnings))
}

/// Reads the songs of one database into `lib`; skips tracks already present.
fn read_songs(
    doc: &Document,
    lib: &mut Library,
    index: &mut HashMap<String, TrackId>,
    cache: &ProbeCache,
    warnings: &mut Vec<String>,
    missing_audio: &mut usize,
) {
    for s in doc.root.elements().filter(|e| e.name == "Song") {
        if let Some(t) = read_song(s, cache, warnings, missing_audio) {
            let Some(key) = match_key(&t.location.path) else {
                continue;
            };
            if index.contains_key(&key) {
                continue;
            }
            let id = lib.add_track(t);
            index.insert(key, id);
        }
    }
}

fn path_matches_filter(prefix: &[String], node: &Node, filter: &[String]) -> bool {
    let mut full = prefix.to_vec();
    full.push(node.name().to_string());
    let joined = full.join("/");
    filter.iter().any(|f| *f == joined || f == node.name())
}

fn filter_nodes(nodes: Vec<Node>, prefix: &[String], filter: &[String]) -> Vec<Node> {
    let mut out = Vec::new();
    for n in nodes {
        if path_matches_filter(prefix, &n, filter) {
            out.push(n);
        } else if let Node::Folder {
            name,
            children,
            source_ids,
            extras,
        } = n
        {
            let mut p = prefix.to_vec();
            p.push(name.clone());
            let kept = filter_nodes(children, &p, filter);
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

fn collect_ids(nodes: &[Node], out: &mut BTreeSet<TrackId>) {
    for n in nodes {
        match n {
            Node::Folder { children, .. } => collect_ids(children, out),
            Node::Smart { materialized, .. } => out.extend(materialized),
            Node::Playlist { entries, .. } => out.extend(entries),
        }
    }
}

fn remap_nodes(nodes: &mut [Node], map: &HashMap<TrackId, TrackId>) {
    for n in nodes {
        match n {
            Node::Folder { children, .. } => remap_nodes(children, map),
            Node::Smart { materialized, .. } => {
                *materialized = materialized
                    .iter()
                    .filter_map(|i| map.get(i))
                    .copied()
                    .collect()
            }
            Node::Playlist { entries, .. } => {
                *entries = entries.iter().filter_map(|i| map.get(i)).copied().collect()
            }
        }
    }
}

fn apply_read_options(lib: &mut Library, opts: &ReadOptions) {
    if !opts.playlists_filter.is_empty() {
        let nodes = std::mem::take(&mut lib.playlists);
        lib.playlists = filter_nodes(nodes, &[], &opts.playlists_filter);
    }
    if !opts.include_unreferenced_tracks {
        let mut used = BTreeSet::new();
        collect_ids(&lib.playlists, &mut used);
        let old = std::mem::take(&mut lib.tracks);
        let mut map = HashMap::new();
        for mut t in old {
            if used.contains(&t.id) {
                let new_id = TrackId(lib.tracks.len() as u32);
                map.insert(t.id, new_id);
                t.id = new_id;
                lib.tracks.push(t);
            }
        }
        remap_nodes(&mut lib.playlists, &map);
    }
}

impl VirtualDj {
    /// `read` with an injectable drive-database lookup (used only when
    /// `opts.include_drive_databases` is set).
    fn read_with_drives(
        &self,
        loc: &Location,
        opts: &ReadOptions,
        drives: impl FnOnce() -> Vec<PathBuf>,
    ) -> Result<Library, TruelibError> {
        if opts.include_drive_databases {
            // The database being read is not one of the extra drive databases.
            let home = database_path(loc);
            let more: Vec<PathBuf> = drives().into_iter().filter(|p| p != &home).collect();
            self.read_merged(loc, &more, opts)
        } else {
            self.read_merged(loc, &[], opts)
        }
    }

    /// Reads `loc` and merges the tracks of the databases in `more` (typically the
    /// `<drive>/VirtualDJ/database.xml` files of external drives; see
    /// [`VirtualDj::detect_drives`]). Tracks already present (same path) win. Playlists are
    /// only read from `loc`.
    pub fn read_merged(
        &self,
        loc: &Location,
        more: &[PathBuf],
        opts: &ReadOptions,
    ) -> Result<Library, TruelibError> {
        let db = database_path(loc);
        let (doc, mut warnings) = load_document(&db)?;
        let cache = ProbeCache::new();
        let mut lib = Library::default();
        let mut index = HashMap::new();
        let mut missing = 0usize;
        read_songs(
            &doc,
            &mut lib,
            &mut index,
            &cache,
            &mut warnings,
            &mut missing,
        );
        for extra in more {
            match load_document(extra) {
                Ok((d, w)) => {
                    warnings.extend(w.into_iter().map(|m| format!("{}: {m}", extra.display())));
                    read_songs(
                        &d,
                        &mut lib,
                        &mut index,
                        &cache,
                        &mut warnings,
                        &mut missing,
                    );
                }
                Err(e) => warnings.push(format!("{}: {e}", extra.display())),
            }
        }
        let folders = folders_dir(&db);
        if folders.is_dir() {
            lib.playlists = read_tree(&folders, &mut lib, &mut index, &mut warnings);
        }
        if missing > 0 {
            warnings.push(format!(
                "{missing} audio file(s) not found; their positions were used as stored"
            ));
        }
        if !doc.root.attrs.is_empty() {
            if let Ok(v) = serde_json::to_value(&doc.root.attrs) {
                lib.extras.insert(EXTRAS_ROOT_ATTRS.into(), v);
            }
        }
        let other: Vec<&Element> = doc.root.elements().filter(|e| e.name != "Song").collect();
        if !other.is_empty() {
            if let Ok(v) = serde_json::to_value(other) {
                lib.extras.insert(EXTRAS_ROOT_OTHER.into(), v);
            }
        }
        if !warnings.is_empty() {
            lib.extras
                .insert(EXTRAS_WARNINGS.into(), serde_json::Value::from(warnings));
        }
        lib.source = SourceInfo {
            format: Some(FormatId::VIRTUALDJ),
            app_version: doc.root.attr("Version").map(str::to_string),
            path: Some(db),
            read_at: Some(chrono::Utc::now()),
        };
        apply_read_options(&mut lib, opts);
        Ok(lib)
    }

    /// `database.xml` files on external drives (`<drive>/VirtualDJ/database.xml`).
    pub fn detect_drives(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if cfg!(windows) {
            for c in 'C'..='Z' {
                let p = PathBuf::from(format!("{c}:\\VirtualDJ\\database.xml"));
                if p.is_file() {
                    out.push(p);
                }
            }
        } else if let Ok(rd) = std::fs::read_dir("/Volumes") {
            let mut v: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path().join("VirtualDJ").join("database.xml"))
                .filter(|p| p.is_file())
                .collect();
            v.sort();
            out.extend(v);
        }
        out
    }

    fn home_database(&self) -> Option<PathBuf> {
        let docs = directories::UserDirs::new()
            .and_then(|d| d.document_dir().map(Path::to_path_buf))
            .or_else(|| directories::BaseDirs::new().map(|d| d.home_dir().join("Documents")))?;
        Some(docs.join("VirtualDJ").join("database.xml"))
    }
}

/// Refuses databases written by versions this crate does not know.
fn check_version(root: &Element, path: &Path) -> Result<(), TruelibError> {
    let found = root.attr("Version").unwrap_or("");
    let major: String = found.chars().take_while(char::is_ascii_digit).collect();
    let ok = match major.parse::<u32>() {
        Ok(8) => true,
        Ok(y) => (2018..=2100).contains(&y),
        Err(_) => false,
    };
    if ok {
        Ok(())
    } else {
        let _ = path;
        Err(TruelibError::UnsupportedVersion {
            format: FormatId::VIRTUALDJ,
            found: if found.is_empty() {
                "(no Version attribute)".to_string()
            } else {
                found.to_string()
            },
            supported: "8.x and 20xx".to_string(),
        })
    }
}

fn planned_playlist_files(lib: &Library, folders: &Path) -> BTreeSet<PathBuf> {
    let mut scratch = WriteReport::default();
    let mut w = PlaylistWriter {
        lib,
        mode: WriteMode::Create,
        dry_run: true,
        report: &mut scratch,
        written: BTreeSet::new(),
        dirs: BTreeSet::new(),
    };
    let _ = w.write_nodes(&lib.playlists, folders);
    w.written
}

fn existing_playlist_files(dir: &Path, out: &mut BTreeSet<PathBuf>) {
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_lowercase();
            if p.is_dir() {
                existing_playlist_files(&p, out);
            } else if name.ends_with(".vdjfolder") || name.ends_with(".vdjfilter") {
                out.insert(p);
            }
        }
    }
}

impl Format for VirtualDj {
    fn id(&self) -> FormatId {
        FormatId::VIRTUALDJ
    }

    fn display_name(&self) -> &'static str {
        "VirtualDJ"
    }

    fn capabilities(&self) -> &Capabilities {
        &CAPS
    }

    fn detect(&self) -> Vec<Location> {
        let mut out = Vec::new();
        if let Some(p) = self.home_database().filter(|p| p.is_file()) {
            out.push(Location::file(p).with_label("VirtualDJ (home library)"));
        }
        for p in self.detect_drives() {
            let label = format!(
                "VirtualDJ (drive {})",
                p.ancestors()
                    .nth(2)
                    .map_or_else(String::new, |d| d.display().to_string())
            );
            out.push(Location::file(p).with_label(label));
        }
        out
    }

    fn read(&self, loc: &Location, opts: &ReadOptions) -> Result<Library, TruelibError> {
        self.read_with_drives(loc, opts, || self.detect_drives())
    }

    fn files_touched(&self, lib: &Library, loc: &Location) -> Vec<PathBuf> {
        let db = database_path(loc);
        let folders = folders_dir(&db);
        let mut files = planned_playlist_files(lib, &folders);
        existing_playlist_files(&folders, &mut files);
        let mut out = vec![db];
        out.extend(files);
        out
    }

    fn write(
        &self,
        lib: &Library,
        loc: &Location,
        opts: &WriteOptions,
    ) -> Result<WriteReport, TruelibError> {
        let db = database_path(loc);
        let folders = folders_dir(&db);
        // VirtualDJ lists folders first, then playlists by name (the pipeline compares
        // siblings by name).
        let mut report = WriteReport {
            unordered_playlists: true,
            ..WriteReport::default()
        };

        let mut doc = if opts.mode != WriteMode::Create && db.is_file() {
            let (doc, warnings) = load_document(&db)?;
            check_version(&doc.root, &db)?;
            if !warnings.is_empty() {
                return Err(parse_err(
                    &db,
                    format!(
                        "refusing to edit a damaged database in place: {}",
                        warnings.join("; ")
                    ),
                ));
            }
            doc
        } else {
            fresh_document(lib)
        };

        // Replace: drop songs that are not in the source library.
        let cache = ProbeCache::new();
        let mut keys: Vec<Option<(String, CanonicalPath)>> = Vec::new();
        for t in &lib.tracks {
            keys.push(
                CanonicalPath::from_path(&t.location.path)
                    .ok()
                    .map(|c| (c.match_key(), c)),
            );
        }
        if opts.mode == WriteMode::Replace {
            let wanted: BTreeSet<&str> = keys.iter().flatten().map(|(k, _)| k.as_str()).collect();
            doc.root.children.retain(|c| match c {
                XNode::Element(e) if e.name == "Song" => e
                    .attr("FilePath")
                    .and_then(|p| vdj_path::decode(p).ok())
                    .is_some_and(|cp| wanted.contains(cp.match_key().as_str())),
                _ => true,
            });
        }
        let mut index: HashMap<String, usize> = HashMap::new();
        for (i, c) in doc.root.children.iter().enumerate() {
            if let XNode::Element(e) = c {
                if e.name == "Song" {
                    if let Some(cp) = e.attr("FilePath").and_then(|p| vdj_path::decode(p).ok()) {
                        index.entry(cp.match_key()).or_insert(i);
                    }
                }
            }
        }

        let mut unsupported: [usize; 4] = [0; 4];
        let mut unprobed = 0usize;
        let mut first_unprobed = None;
        for (track, key) in lib.tracks.iter().zip(&keys) {
            let Some((key, cp)) = key else {
                report.push_loss(
                    Some(track.id),
                    None,
                    truelib_core::LossKind::TrackSkipped(
                        "path is not an absolute file path".to_string(),
                    ),
                    track.location.path.display().to_string(),
                );
                continue;
            };
            let tm = TimeMap::new(&cache, &track.location.path);
            if let Some(w) = &tm.warning {
                unprobed += 1;
                first_unprobed.get_or_insert_with(|| w.to_loss(Some(track.id)));
            }
            let (idx, existing) = match index.get(key) {
                Some(i) => (*i, true),
                None => {
                    doc.root
                        .children
                        .push(XNode::Element(new_song(&vdj_path::encode(cp), track)));
                    let i = doc.root.children.len() - 1;
                    index.insert(key.clone(), i);
                    (i, false)
                }
            };
            if let XNode::Element(el) = &mut doc.root.children[idx] {
                apply_track(
                    el,
                    track,
                    &tm,
                    existing,
                    opts.cue_policy,
                    &mut report.losses,
                );
            }
            let t = &track.tags;
            unsupported[0] += usize::from(t.album_artist.is_some());
            unsupported[1] += usize::from(t.original_artist.is_some());
            unsupported[2] += usize::from(t.isrc.is_some());
            unsupported[3] += usize::from(t.disc_no.is_some());
            report.tracks_written += 1;
        }
        if let Some(mut loss) = first_unprobed {
            // One entry for the whole library; the detail names the first track.
            loss.detail = format!(
                "{unprobed} track(s) could not be probed (positions written as given); first: {}",
                loss.detail
            );
            report.losses.push(loss);
        }
        for (n, field) in
            unsupported
                .iter()
                .zip(["album artist", "original artist", "ISRC", "disc number"])
        {
            if *n > 0 {
                report.push_loss(
                    None,
                    None,
                    truelib_core::LossKind::FieldUnsupported(field.to_string()),
                    format!("{n} track(s) have a {field}, which VirtualDJ does not store"),
                );
            }
        }

        let text = xml::to_string(&doc);
        report.files_written.push(db.clone());
        if !opts.dry_run {
            if let Some(parent) = db.parent() {
                std::fs::create_dir_all(parent)?;
            }
            truelib_core::io::atomic_write(&db, text.as_bytes())?;
        }

        if !lib.playlists.is_empty() || opts.mode == WriteMode::Replace {
            let mut w = PlaylistWriter {
                lib,
                mode: opts.mode,
                dry_run: opts.dry_run,
                report: &mut report,
                written: BTreeSet::new(),
                dirs: BTreeSet::new(),
            };
            w.write_nodes(&lib.playlists, &folders)?;
            let (files, dirs) = (w.written, w.dirs);
            if opts.mode == WriteMode::Replace && !opts.dry_run {
                prune(&folders, &files, &dirs);
            }
        }
        report.notes.push(
            "Start VirtualDJ after writing; it must be closed while TrueLibrary writes because it \
             rewrites database.xml on exit."
                .to_string(),
        );
        Ok(report)
    }
}

fn fresh_document(lib: &Library) -> Document {
    let mut root = Element::new(ROOT);
    if let Some(attrs) = lib
        .extras
        .get(EXTRAS_ROOT_ATTRS)
        .and_then(|v| serde_json::from_value::<Vec<(String, String)>>(v.clone()).ok())
    {
        root.attrs = attrs;
    }
    if root.attr("Version").is_none() {
        root.attrs
            .insert(0, ("Version".into(), CREATE_VERSION.into()));
    }
    if let Some(other) = lib
        .extras
        .get(EXTRAS_ROOT_OTHER)
        .and_then(|v| serde_json::from_value::<Vec<Element>>(v.clone()).ok())
    {
        root.children.extend(other.into_iter().map(XNode::Element));
    }
    Document {
        prolog: Vec::new(),
        root,
    }
}

#[cfg(test)]
mod drive_tests {
    use super::*;

    fn db(song: &str) -> String {
        format!(
            "<VirtualDJ_Database Version=\"8\">\n <Song FilePath=\"/m/{song}.mp3\" FileSize=\"1\">\n  <Tags Title=\"{song}\" />\n </Song>\n</VirtualDJ_Database>\n"
        )
    }

    #[test]
    fn include_drive_databases_merges_only_when_set() {
        let home = tempfile::tempdir().expect("tempdir");
        let drive = tempfile::tempdir().expect("tempdir");
        let home_db = home.path().join("database.xml");
        let drive_db = drive.path().join("database.xml");
        std::fs::write(&home_db, db("a")).expect("write");
        std::fs::write(&drive_db, db("b")).expect("write");
        let loc = Location::file(&home_db);
        let lookup = || vec![drive_db.clone()];
        let off = VirtualDj
            .read_with_drives(&loc, &ReadOptions::default(), lookup)
            .expect("read");
        assert_eq!(off.tracks.len(), 1);
        let on = ReadOptions {
            include_drive_databases: true,
            ..ReadOptions::default()
        };
        let merged = VirtualDj.read_with_drives(&loc, &on, lookup).expect("read");
        assert_eq!(merged.tracks.len(), 2);
    }
}
