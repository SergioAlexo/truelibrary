//! `Folders/**/*.vdjfolder` (playlists) and `*.vdjfilter` (smart folders).

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use truelib_core::{LossKind, TruelibError, WriteMode, WriteReport};
use truelib_model::{FormatId, Key, Library, Ms, Node, SmartRules, Track, TrackId, TrackLocation};
use truelib_paths::virtualdj as vdj_path;

use crate::conv::{fmt_f64, fmt_secs, pf, pu, sanitize_file_name, unescape_name};
use crate::xml::{self, Document, Element, XNode};

/// Extras key on a playlist node: attributes of the `<VirtualFolder>` root.
pub const FOLDER_ATTRS_KEY: &str = "virtualdj.folder_attrs";

/// Maps `match_key` of a track path to its id.
pub type TrackIndex = HashMap<String, TrackId>;

fn sort_key(name: &str) -> (String, String) {
    (name.to_lowercase(), name.to_string())
}

fn strip_ci<'a>(name: &'a str, suffix: &str) -> Option<&'a str> {
    let n = name.len().checked_sub(suffix.len())?;
    (name.is_char_boundary(n) && name[n..].eq_ignore_ascii_case(suffix)).then(|| &name[..n])
}

/// Reads the playlist tree below `dir`. Entries naming tracks that are not in the database
/// are added to the library as minimal tracks.
pub fn read_tree(
    dir: &Path,
    lib: &mut Library,
    index: &mut TrackIndex,
    warnings: &mut Vec<String>,
) -> Vec<Node> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = e.path();
        if path.is_dir() {
            let shown = strip_ci(&name, ".subfolders")
                .or_else(|| strip_ci(&name, ".subfolder"))
                .unwrap_or(&name)
                .to_string();
            dirs.push((unescape_name(&shown), path));
        } else if let Some(stem) = strip_ci(&name, ".vdjfolder") {
            files.push((unescape_name(stem), path, false));
        } else if let Some(stem) = strip_ci(&name, ".vdjfilter") {
            files.push((unescape_name(stem), path, true));
        }
    }
    dirs.sort_by_key(|(n, _)| sort_key(n));
    files.sort_by_key(|(n, _, _)| sort_key(n));
    let mut out = Vec::new();
    for (name, path) in dirs {
        let children = read_tree(&path, lib, index, warnings);
        out.push(Node::folder(name, children));
    }
    for (name, path, is_filter) in files {
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) => {
                warnings.push(format!("{}: {e}", path.display()));
                continue;
            }
        };
        let text = xml::decode_bytes(&bytes);
        if is_filter {
            out.push(Node::smart(
                name,
                SmartRules {
                    canonical: None,
                    native: Some((FormatId::VIRTUALDJ, text)),
                },
                Vec::new(),
            ));
            continue;
        }
        match xml::parse(&text) {
            Ok((doc, w)) => {
                for m in w {
                    warnings.push(format!("{}: {m}", path.display()));
                }
                let entries = read_entries(&doc.root, lib, index, warnings, &path);
                let mut node = Node::playlist(name, entries);
                if !doc.root.attrs.is_empty() {
                    if let Ok(v) = serde_json::to_value(&doc.root.attrs) {
                        node.extras_mut().insert(FOLDER_ATTRS_KEY.to_string(), v);
                    }
                }
                out.push(node);
            }
            Err(e) => warnings.push(format!("{}: {e}; playlist skipped", path.display())),
        }
    }
    out
}

fn read_entries(
    root: &Element,
    lib: &mut Library,
    index: &mut TrackIndex,
    warnings: &mut Vec<String>,
    file: &Path,
) -> Vec<TrackId> {
    let mut items: Vec<(Option<u64>, usize, TrackId)> = Vec::new();
    for (n, song) in root.elements().filter(|e| e.name == "song").enumerate() {
        let Some(p) = song.attr("path") else { continue };
        let cp = match vdj_path::decode(p) {
            Ok(cp) => cp,
            Err(e) => {
                warnings.push(format!("{}: entry {p:?} skipped: {e}", file.display()));
                continue;
            }
        };
        let key = cp.match_key();
        let id = match index.get(&key) {
            Some(id) => *id,
            None => {
                let mut t = Track {
                    location: TrackLocation {
                        path: cp.to_disk_path(),
                        original: p.to_string(),
                        volume: None,
                    },
                    ..Track::default()
                };
                t.file.size = song.attr("size").and_then(pu);
                t.file.duration_ms = song
                    .attr("songlength")
                    .and_then(pf)
                    .filter(|s| *s >= 0.0)
                    .map(Ms::from_secs);
                t.tags.artist = song
                    .attr("artist")
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                t.tags.title = song
                    .attr("title")
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                t.key = song.attr("key").and_then(|k| Key::parse(k).ok());
                let id = lib.add_track(t);
                index.insert(key, id);
                id
            }
        };
        items.push((song.attr("idx").and_then(pu), n, id));
    }
    // Sort by idx when every entry has one; otherwise keep file order.
    if items.iter().all(|i| i.0.is_some()) {
        items.sort_by_key(|i| (i.0, i.1));
    }
    items.into_iter().map(|i| i.2).collect()
}

/// Writes playlist nodes below a `Folders` directory.
pub struct PlaylistWriter<'a> {
    /// Library whose tracks the playlists reference.
    pub lib: &'a Library,
    /// Write mode.
    pub mode: WriteMode,
    /// Plan only.
    pub dry_run: bool,
    /// Receives losses and the file list.
    pub report: &'a mut WriteReport,
    /// Files (playlists) written so far.
    pub written: BTreeSet<PathBuf>,
    /// Directories written so far.
    pub dirs: BTreeSet<PathBuf>,
}

fn unique(used: &mut BTreeSet<String>, name: String) -> String {
    let mut candidate = name.clone();
    let mut n = 2;
    while !used.insert(candidate.to_lowercase()) {
        candidate = format!("{name} ({n})");
        n += 1;
    }
    candidate
}

impl PlaylistWriter<'_> {
    /// Writes `nodes` into `dir`.
    pub fn write_nodes(&mut self, nodes: &[Node], dir: &Path) -> Result<(), TruelibError> {
        let mut sorted: Vec<&Node> = nodes.iter().collect();
        sorted.sort_by_key(|n| (!n.is_folder(), sort_key(n.name())));
        if sorted.iter().zip(nodes).any(|(a, b)| !std::ptr::eq(*a, b)) {
            self.report.push_loss(
                None,
                Some(dir.display().to_string()),
                LossKind::FieldUnsupported("playlist order".into()),
                "VirtualDJ lists folders first, then playlists, sorted by name; the order of \
                 siblings was not kept",
            );
        }
        let mut used_dirs = BTreeSet::new();
        let mut used_files = BTreeSet::new();
        for node in sorted {
            let (file_name, changed) = sanitize_file_name(node.name());
            let (mut file_name, mut changed) = (file_name, changed);
            let used = if node.is_folder() {
                &mut used_dirs
            } else {
                &mut used_files
            };
            let unique_name = unique(used, file_name.clone());
            if unique_name != file_name {
                changed = true;
                file_name = unique_name;
            }
            if changed {
                self.report.push_loss(
                    None,
                    Some(node.name().to_string()),
                    LossKind::NameTruncated,
                    format!("playlist name stored as file name {file_name:?}"),
                );
            }
            match node {
                Node::Folder { children, .. } => {
                    let sub = dir.join(&file_name);
                    if !self.dry_run {
                        std::fs::create_dir_all(&sub)?;
                    }
                    self.dirs.insert(sub.clone());
                    self.write_nodes(children, &sub)?;
                }
                Node::Playlist { entries, .. } => {
                    let path = dir.join(format!("{file_name}.vdjfolder"));
                    self.write_playlist(node, entries, &path)?;
                }
                Node::Smart {
                    name,
                    rules,
                    materialized,
                    ..
                } => match &rules.native {
                    Some((fmt, text)) if *fmt == FormatId::VIRTUALDJ => {
                        let path = dir.join(format!("{file_name}.vdjfilter"));
                        self.put(&path, text.as_bytes())?;
                    }
                    _ => {
                        self.report.push_loss(
                            None,
                            Some(name.clone()),
                            LossKind::SmartPlaylistMaterialized,
                            "no VirtualDJ filter expression; written as a plain list",
                        );
                        let path = dir.join(format!("{file_name}.vdjfolder"));
                        self.write_playlist(node, materialized, &path)?;
                    }
                },
            }
        }
        Ok(())
    }

    fn put(&mut self, path: &Path, bytes: &[u8]) -> Result<(), TruelibError> {
        if !self.dry_run {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            truelib_core::io::atomic_write(path, bytes)?;
        }
        self.written.insert(path.to_path_buf());
        self.report.files_written.push(path.to_path_buf());
        self.report.playlists_written += 1;
        Ok(())
    }

    fn write_playlist(
        &mut self,
        node: &Node,
        entries: &[TrackId],
        path: &Path,
    ) -> Result<(), TruelibError> {
        let mut root = Element::new("VirtualFolder");
        let mut prolog = Vec::new();
        if self.mode != WriteMode::Create {
            if let Ok(bytes) = std::fs::read(path) {
                if let Ok((doc, w)) = xml::parse(&xml::decode_bytes(&bytes)) {
                    if w.is_empty() && doc.root.name == "VirtualFolder" {
                        root = doc.root;
                        prolog = doc.prolog;
                        root.children
                            .retain(|c| !matches!(c, XNode::Element(e) if e.name == "song"));
                    }
                }
            }
        }
        if root.attrs.is_empty() {
            let saved: Option<Vec<(String, String)>> = node
                .extras()
                .get(FOLDER_ATTRS_KEY)
                .and_then(|v| serde_json::from_value(v.clone()).ok());
            match saved.filter(|a| !a.is_empty()) {
                Some(a) => root.attrs = a,
                None => root.set_attr("noDuplicates", "no"),
            }
        }
        // Duplicates must be allowed, or VirtualDJ drops them on load.
        if entries.iter().collect::<BTreeSet<_>>().len() != entries.len()
            && root.attr("noDuplicates") == Some("yes")
        {
            root.set_attr("noDuplicates", "no");
        }
        let mut idx = 0usize;
        for id in entries {
            let Some(t) = self.lib.track(*id) else {
                continue;
            };
            let Ok(cp) = truelib_paths::CanonicalPath::from_path(&t.location.path) else {
                continue;
            };
            let mut s = Element::new("song").with_attr("path", vdj_path::encode(&cp));
            if let Some(sz) = t.file.size {
                s.set_attr("size", sz.to_string());
            }
            if let Some(d) = t.file.duration_ms {
                s.set_attr("songlength", fmt_secs(d.as_secs()));
            }
            if let Some(b) = t.bpm {
                s.set_attr("bpm", fmt_f64((b * 1_000_000.0).round() / 1_000_000.0));
            }
            if let Some(k) = t.key {
                s.set_attr("key", k.to_musical_sharp());
            }
            if let Some(a) = &t.tags.artist {
                s.set_attr("artist", a.clone());
            }
            if let Some(a) = &t.tags.title {
                s.set_attr("title", a.clone());
            }
            s.set_attr("idx", idx.to_string());
            idx += 1;
            root.children.push(XNode::Element(s));
        }
        let text = xml::to_string(&Document { prolog, root });
        self.put(path, text.as_bytes())
    }
}

/// Removes playlist files (and then-empty directories) that were not written.
pub fn prune(dir: &Path, keep_files: &BTreeSet<PathBuf>, keep_dirs: &BTreeSet<PathBuf>) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return true;
    };
    let mut empty = true;
    for e in rd.flatten() {
        let path = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        // `file_type` does not follow symlinks: never recurse out of the Folders directory.
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            let sub_empty = prune(&path, keep_files, keep_dirs);
            if sub_empty && !keep_dirs.contains(&path) && std::fs::remove_dir(&path).is_ok() {
                continue;
            }
            empty = false;
        } else if (strip_ci(&name, ".vdjfolder").is_some()
            || strip_ci(&name, ".vdjfilter").is_some())
            && !keep_files.contains(&path)
        {
            if std::fs::remove_file(&path).is_err() {
                empty = false;
            }
        } else {
            empty = false;
        }
    }
    empty
}
