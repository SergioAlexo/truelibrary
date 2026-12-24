//! Reader and writer shared by the three playlist file formats (M3U, PLS, XSPF): a single
//! playlist file, or a directory tree of them (sub-directories are folders).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use truelib_core::model::{FormatId, Library, Node, Track, TrackId};
use truelib_core::{
    Capabilities, Format, Location, LocationKind, LossKind, ReadOptions, TruelibError, WriteMode,
    WriteOptions, WriteReport,
};
use truelib_paths::{CanonicalPath, EntryMode};

use crate::codec::{Codec, M3uCodec, OutEntry, OutPlaylist, PlsCodec, XspfCodec};
use crate::common::{absolute, parse_err, sanitize_name, unique_name, Builder};
use crate::WriteConfig;

/// Maximum directory depth read.
const MAX_DEPTH: usize = 16;

static M3U: M3uCodec = M3uCodec;
static PLS: PlsCodec = PlsCodec;
static XSPF: XspfCodec = XspfCodec;

/// Capabilities of the three playlist file formats: no cues, grids or colours; folders are
/// directories.
pub static FILE_CAPABILITIES: Capabilities = Capabilities {
    read: true,
    write: true,
    folders: true,
    write_modes: &[WriteMode::Create, WriteMode::Upsert],
    ..Capabilities::NONE
};

/// One of the playlist file formats (`m3u`, `pls`, `xspf`).
pub struct PlaylistFileFormat {
    codec: &'static dyn Codec,
    cfg: WriteConfig,
}

impl PlaylistFileFormat {
    /// M3U / M3U8 (`m3u`).
    pub fn m3u(cfg: WriteConfig) -> Self {
        Self { codec: &M3U, cfg }
    }
    /// PLS (`pls`).
    pub fn pls(cfg: WriteConfig) -> Self {
        Self { codec: &PLS, cfg }
    }
    /// XSPF (`xspf`).
    pub fn xspf(cfg: WriteConfig) -> Self {
        Self { codec: &XSPF, cfg }
    }
}

impl Format for PlaylistFileFormat {
    fn id(&self) -> FormatId {
        self.codec.id()
    }

    fn display_name(&self) -> &'static str {
        self.codec.display_name()
    }

    fn capabilities(&self) -> &Capabilities {
        &FILE_CAPABILITIES
    }

    fn detect(&self) -> Vec<Location> {
        // Playlist files have no default location.
        Vec::new()
    }

    fn read(&self, loc: &Location, opts: &ReadOptions) -> Result<Library, TruelibError> {
        let root = absolute(&loc.path);
        let mut b = Builder::new(self.codec.id(), &loc.path);
        if root.is_dir() {
            let nodes = self.read_dir(&root, &mut b, 0)?;
            b.lib.playlists = nodes;
        } else if root.is_file() {
            let node = self.read_file(&root, &mut b)?;
            b.lib.playlists.push(node);
        } else {
            return Err(TruelibError::NotFound(format!(
                "{} playlist {}",
                self.codec.id(),
                loc.path.display()
            )));
        }
        Ok(b.finish(opts))
    }

    fn files_touched(&self, lib: &Library, loc: &Location) -> Vec<PathBuf> {
        match self.plan(lib, loc, false) {
            Ok(plan) => plan
                .files
                .into_iter()
                .map(|(p, _)| p)
                .filter(|p| p.exists())
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    fn write(
        &self,
        lib: &Library,
        loc: &Location,
        opts: &WriteOptions,
    ) -> Result<WriteReport, TruelibError> {
        if opts.mode == WriteMode::Replace {
            return Err(TruelibError::Other(format!(
                "{}: write mode replace is not supported (use create or upsert)",
                self.codec.id()
            )));
        }
        let absolute_paths = self.fmt_absolute(opts);
        let plan = self.plan(lib, loc, absolute_paths)?;
        let mut report = plan.report;
        if !opts.dry_run {
            for (path, bytes) in &plan.files {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                truelib_core::io::atomic_write(path, bytes)?;
                report.files_written.push(path.clone());
            }
        }
        Ok(report)
    }
}

// ----------------------------------------------------------------------------- reading

impl PlaylistFileFormat {
    fn read_file(&self, path: &Path, b: &mut Builder) -> Result<Node, TruelibError> {
        let id = self.codec.id();
        let bytes = std::fs::read(path)?;
        let dir = path
            .parent()
            .and_then(|d| CanonicalPath::from_path(d).ok())
            .ok_or_else(|| parse_err(&id, path, "cannot resolve the playlist's directory"))?;
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        let parsed = self
            .codec
            .parse(&bytes, ext, &dir, &mut b.warnings)
            .map_err(|m| parse_err(&id, path, m))?;
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut entries: Vec<TrackId> = Vec::new();
        for e in &parsed.entries {
            if let Some(p) = &e.path {
                entries.push(b.track_for(e, p));
            }
        }
        let mut node = Node::playlist(parsed.name.unwrap_or(stem), entries);
        *node.extras_mut() = parsed.extras;
        Ok(node)
    }

    fn read_dir(
        &self,
        dir: &Path,
        b: &mut Builder,
        depth: usize,
    ) -> Result<Vec<Node>, TruelibError> {
        // (lower-case name, is a file, name, path)
        let mut items: Vec<(String, bool, String, PathBuf)> = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let Ok(ft) = entry.file_type() else { continue };
            let path = entry.path();
            if ft.is_dir() {
                if depth < MAX_DEPTH {
                    items.push((name.to_lowercase(), false, name, path));
                }
            } else if ft.is_file() {
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if self.codec.extensions().contains(&ext.as_str()) {
                    let stem = path
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    items.push((stem.to_lowercase(), true, stem, path));
                }
            }
        }
        items.sort();
        let mut nodes = Vec::new();
        for (_, is_file, name, path) in items {
            if is_file {
                match self.read_file(&path, b) {
                    Ok(n) => nodes.push(n),
                    Err(e) => b
                        .warnings
                        .push(format!("skipped playlist {}: {e}", path.display())),
                }
            } else {
                let children = self.read_dir(&path, b, depth + 1)?;
                if !children.is_empty() {
                    nodes.push(Node::folder(name, children));
                }
            }
        }
        Ok(nodes)
    }
}

// ----------------------------------------------------------------------------- writing

struct Plan {
    files: Vec<(PathBuf, Vec<u8>)>,
    report: WriteReport,
}

struct Planner<'a> {
    fmt: &'a PlaylistFileFormat,
    absolute_paths: bool,
    lib: &'a Library,
    files: Vec<(PathBuf, Vec<u8>)>,
    report: WriteReport,
    referenced: HashSet<TrackId>,
}

impl PlaylistFileFormat {
    /// Absolute paths requested via [`WriteConfig`] or `format_options["absolute_paths"]`.
    fn fmt_absolute(&self, opts: &WriteOptions) -> bool {
        self.cfg.absolute_paths
            || opts
                .format_options
                .get("absolute_paths")
                .is_some_and(|v| v.eq_ignore_ascii_case("true"))
    }

    fn plan(
        &self,
        lib: &Library,
        loc: &Location,
        absolute_paths: bool,
    ) -> Result<Plan, TruelibError> {
        let target = absolute(&loc.path);
        let dir_mode =
            target.is_dir() || matches!(loc.kind, LocationKind::Directory | LocationKind::Drive);
        let mut p = Planner {
            fmt: self,
            absolute_paths,
            lib,
            files: Vec::new(),
            report: WriteReport {
                // A directory is read back alphabetically, empty folders do not exist.
                unordered_playlists: dir_mode,
                ..WriteReport::default()
            },
            referenced: HashSet::new(),
        };
        let has_playlists = !lib.all_playlists_flat().is_empty();
        if dir_mode {
            if has_playlists {
                p.plan_nodes(&lib.playlists, &target, "");
            } else if !lib.tracks.is_empty() {
                let all: Vec<TrackId> = lib.tracks.iter().map(|t| t.id).collect();
                let ext = self.codec.extensions()[0];
                p.plan_playlist(
                    "Library",
                    "Library",
                    &all,
                    &Default::default(),
                    &target,
                    ext,
                    "",
                );
                p.report.notes.push(
                    "the library has no playlists: all tracks were written to Library".to_string(),
                );
            }
        } else {
            p.plan_single_file(&target)?;
        }
        if has_playlists {
            let skipped = lib
                .tracks
                .iter()
                .filter(|t| !p.referenced.contains(&t.id))
                .count();
            if skipped > 0 {
                p.report.push_loss(
                    None,
                    None,
                    LossKind::TrackSkipped("in no playlist".into()),
                    format!(
                        "{skipped} track(s) belong to no playlist and cannot be stored in {} files",
                        self.codec.id()
                    ),
                );
            }
        }
        let tracks: HashSet<_> = p.referenced.iter().collect();
        p.report.tracks_written = tracks.len();
        Ok(Plan {
            files: p.files,
            report: p.report,
        })
    }
}

fn has_playlist(nodes: &[Node]) -> bool {
    nodes.iter().any(|n| match n {
        Node::Folder { children, .. } => has_playlist(children),
        _ => true,
    })
}

impl Planner<'_> {
    fn plan_nodes(&mut self, nodes: &[Node], dir: &Path, folder_path: &str) {
        let mut used_dirs = HashSet::new();
        let mut used_files = HashSet::new();
        let ext = self.fmt.codec.extensions()[0];
        for n in nodes {
            let path = if folder_path.is_empty() {
                n.name().to_string()
            } else {
                format!("{folder_path}/{}", n.name())
            };
            match n {
                Node::Folder { name, children, .. } => {
                    if !has_playlist(children) {
                        self.report.push_loss(
                            None,
                            Some(path),
                            LossKind::FieldUnsupported("empty folder".into()),
                            "folders without playlists cannot be stored as directories",
                        );
                        continue;
                    }
                    let dname = unique_name(&sanitize_name(name), &mut used_dirs);
                    if dname != *name {
                        self.report.push_loss(
                            None,
                            Some(path.clone()),
                            LossKind::NameTruncated,
                            format!("folder {name:?} written as directory {dname:?}"),
                        );
                    }
                    self.plan_nodes(children, &dir.join(&dname), &path);
                }
                Node::Playlist { name, extras, .. } | Node::Smart { name, extras, .. } => {
                    if matches!(n, Node::Smart { .. }) {
                        self.report.push_loss(
                            None,
                            Some(path.clone()),
                            LossKind::SmartPlaylistMaterialized,
                            "smart playlist written as a plain list of its tracks",
                        );
                    }
                    let stem = unique_name(&sanitize_name(name), &mut used_files);
                    self.plan_playlist(name, &stem, n.track_ids(), extras, dir, ext, &path);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn plan_playlist(
        &mut self,
        name: &str,
        stem: &str,
        ids: &[TrackId],
        extras: &truelib_core::model::Extras,
        dir: &Path,
        requested_ext: &str,
        loss_path: &str,
    ) -> Option<PathBuf> {
        let tracks: Vec<&Track> = ids.iter().filter_map(|id| self.lib.track(*id)).collect();
        let (entries, skipped) = self.out_entries(&tracks, loss_path);
        for t in &entries {
            self.referenced.insert(t.track.id);
        }
        self.report.losses.extend(skipped);
        let ser = self.serialize(name, stem, &entries, extras, dir, requested_ext);
        if self.fmt.codec.stores_name() || name == stem {
            // name preserved
        } else {
            self.report.push_loss(
                None,
                Some(loss_path.to_string()),
                LossKind::NameTruncated,
                format!(
                    "{} cannot store the name {name:?}; stored as the file name {stem:?}",
                    self.fmt.codec.id()
                ),
            );
        }
        let ext = ser.0.unwrap_or(requested_ext);
        let path = dir.join(format!("{stem}.{ext}"));
        self.report.notes.extend(ser.2);
        self.files.push((path.clone(), ser.1));
        self.report.playlists_written += 1;
        Some(path)
    }

    fn plan_single_file(&mut self, target: &Path) -> Result<(), TruelibError> {
        let stem = target
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "playlist".into());
        let dir = target.parent().map(Path::to_path_buf).unwrap_or_default();
        let requested = target
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_else(|| self.fmt.codec.extensions()[0])
            .to_string();
        let flat = self.lib.all_playlists_flat();
        let (name, ids, extras): (String, Vec<TrackId>, truelib_core::model::Extras) =
            match flat.as_slice() {
                [] => (
                    stem.clone(),
                    self.lib.tracks.iter().map(|t| t.id).collect(),
                    Default::default(),
                ),
                [(_, n)] => (
                    n.name().to_string(),
                    n.track_ids().to_vec(),
                    n.extras().clone(),
                ),
                many => {
                    // Merging would silently turn N playlists into one and the result could not
                    // be verified against the library; refuse instead of guessing.
                    return Err(TruelibError::Other(format!(
                        "{} cannot store {} playlists in the single file {}; write to a directory \
                     (one file per playlist) or select one playlist",
                        self.fmt.codec.id(),
                        many.len(),
                        target.display()
                    )));
                }
            };
        if flat.iter().any(|(_, n)| matches!(n, Node::Smart { .. })) {
            self.report.push_loss(
                None,
                None,
                LossKind::SmartPlaylistMaterialized,
                "smart playlist written as a plain list of its tracks",
            );
        }
        let tracks: Vec<&Track> = ids.iter().filter_map(|id| self.lib.track(*id)).collect();
        let (entries, skipped) = self.out_entries(&tracks, &name);
        for t in &entries {
            self.referenced.insert(t.track.id);
        }
        self.report.losses.extend(skipped);
        let (ext_override, bytes, notes) =
            self.serialize(&name, &stem, &entries, &extras, &dir, &requested);
        self.report.notes.extend(notes);
        let path = match ext_override {
            Some(ext) => target.with_extension(ext),
            None => target.to_path_buf(),
        };
        self.files.push((path, bytes));
        self.report.playlists_written += 1;
        Ok(())
    }

    fn out_entries<'t>(
        &self,
        tracks: &[&'t Track],
        loss_path: &str,
    ) -> (Vec<OutEntry<'t>>, Vec<truelib_core::Loss>) {
        let mut entries = Vec::new();
        let mut losses = Vec::new();
        for t in tracks {
            match CanonicalPath::from_path(&t.location.path) {
                Ok(path) => entries.push(OutEntry { track: t, path }),
                Err(e) => losses.push(truelib_core::Loss {
                    track: Some(t.id),
                    playlist: Some(loss_path.to_string()),
                    kind: LossKind::TrackSkipped("path is not absolute".into()),
                    detail: format!("{}: {e}", t.location.path.display()),
                }),
            }
        }
        (entries, losses)
    }

    /// Returns (extension override, bytes, notes).
    fn serialize(
        &self,
        name: &str,
        stem: &str,
        entries: &[OutEntry<'_>],
        extras: &truelib_core::model::Extras,
        dir: &Path,
        requested_ext: &str,
    ) -> (Option<&'static str>, Vec<u8>, Vec<String>) {
        let dir_cp = CanonicalPath::from_path(dir).ok();
        let mode = if self.absolute_paths || dir_cp.is_none() {
            EntryMode::Absolute
        } else {
            EntryMode::Relative
        };
        let dir_cp = dir_cp
            .or_else(|| entries.first().map(|e| e.path.root_path()))
            .or_else(|| CanonicalPath::parse("/").ok());
        let Some(dir_cp) = dir_cp else {
            return (None, Vec::new(), Vec::new());
        };
        let s = self.fmt.codec.serialize(&OutPlaylist {
            name,
            stem,
            dir: &dir_cp,
            mode,
            entries,
            extras,
            requested_ext: Some(requested_ext),
        });
        (s.ext_override, s.bytes, s.notes)
    }
}
