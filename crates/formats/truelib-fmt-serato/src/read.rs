//! Assembles a [`Library`] from `_Serato_` folders.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::{json, Value};
use truelib_core::{ReadOptions, TruelibError};
use truelib_model::{FormatId, Library, Node, SmartRules, SourceInfo, Track, TrackId};
use truelib_paths::{serato as spath, CanonicalPath};
use truelib_timing::ProbeCache;

use crate::db::{crate_path, parse_crate, parse_database, parse_neworder};
use crate::track::{apply_audio_tags, track_from_db};

pub(crate) const X_VERSION: &str = "serato.db_version";
pub(crate) const X_OTHER: &str = "serato.db_other";
pub(crate) const X_WARNINGS: &str = "serato.read_warnings";
pub(crate) const X_CRATE_FIELDS: &str = "serato.crate_fields";
pub(crate) const X_CRATE_FILE: &str = "serato.crate_file";
pub(crate) const X_FOLDER_CRATE: &str = "serato.folder_crate";

fn raw_json(fields: &[(String, Vec<u8>)]) -> Value {
    Value::Array(
        fields
            .iter()
            .map(|(t, d)| json!({"tag": t, "b64": STANDARD.encode(d)}))
            .collect(),
    )
}

/// Drive root for a `_Serato_` folder.
pub(crate) fn root_for(dir: &Path, over: Option<&Path>) -> Result<CanonicalPath, TruelibError> {
    if let Some(o) = over {
        return CanonicalPath::from_path(o).map_err(|e| TruelibError::Other(e.to_string()));
    }
    let parent = dir.parent().unwrap_or(dir);
    let p = CanonicalPath::from_path(parent).map_err(|e| TruelibError::Other(e.to_string()))?;
    Ok(spath::drive_root(&p))
}

/// A crate or smart crate waiting to be placed in the tree.
struct Pending {
    path: Vec<String>,
    kind: PendingKind,
    file: String,
}

enum PendingKind {
    Static {
        tracks: Vec<TrackId>,
        fields: Vec<(String, Vec<u8>)>,
    },
    Smart {
        b64: String,
    },
}

#[derive(Default)]
struct Tree {
    name: String,
    children: Vec<Tree>,
    own: Option<Pending>,
}

impl Tree {
    fn child(&mut self, name: &str) -> &mut Tree {
        if let Some(i) = self.children.iter().position(|c| c.name == name) {
            return &mut self.children[i];
        }
        self.children.push(Tree {
            name: name.to_string(),
            ..Tree::default()
        });
        self.children.last_mut().expect("just pushed")
    }

    fn insert(&mut self, p: Pending) {
        let mut node = &mut *self;
        for seg in p.path.clone() {
            node = node.child(&seg);
        }
        match (&mut node.own, p.kind) {
            // Same crate on several drives: merge the entries.
            (
                Some(Pending {
                    kind: PendingKind::Static { tracks, .. },
                    ..
                }),
                PendingKind::Static { tracks: more, .. },
            ) => tracks.extend(more),
            (slot @ None, kind) => {
                *slot = Some(Pending {
                    path: p.path,
                    kind,
                    file: p.file,
                })
            }
            _ => {}
        }
    }

    fn into_nodes(self) -> Vec<Node> {
        self.children
            .into_iter()
            .flat_map(Tree::into_node)
            .collect()
    }

    fn into_node(self) -> Vec<Node> {
        let Tree {
            name,
            children,
            own,
        } = self;
        let own_node = own.map(|p| match p.kind {
            PendingKind::Static { tracks, fields } => {
                let mut n = Node::playlist(name.clone(), tracks);
                let x = n.extras_mut();
                x.insert(X_CRATE_FILE.into(), Value::String(p.file));
                if !fields.is_empty() {
                    x.insert(X_CRATE_FIELDS.into(), raw_json(&fields));
                }
                n
            }
            PendingKind::Smart { b64 } => {
                let rules = SmartRules {
                    canonical: None,
                    native: Some((FormatId::SERATO, b64)),
                };
                let mut n = Node::smart(name.clone(), rules, Vec::new());
                n.extras_mut()
                    .insert(X_CRATE_FILE.into(), Value::String(p.file));
                n
            }
        });
        if children.is_empty() {
            return own_node.into_iter().collect();
        }
        let mut kids: Vec<Node> = Vec::new();
        if let Some(mut n) = own_node {
            // A crate that is also a folder: its own tracks go into a same-named child.
            if n.track_ids().is_empty() && !matches!(n, Node::Smart { .. }) {
                let mut folder = Node::folder(name, Vec::new());
                let x = n.extras().clone();
                folder.extras_mut().extend(x);
                folder
                    .extras_mut()
                    .insert(X_FOLDER_CRATE.into(), Value::Bool(true));
                if let Node::Folder { children: c, .. } = &mut folder {
                    c.extend(children.into_iter().flat_map(Tree::into_node));
                }
                return vec![folder];
            }
            n.extras_mut()
                .insert(X_FOLDER_CRATE.into(), Value::Bool(true));
            kids.push(n);
        }
        kids.extend(children.into_iter().flat_map(Tree::into_node));
        vec![Node::folder(name, kids)]
    }
}

struct Ctx<'a> {
    lib: Library,
    index: HashMap<String, TrackId>,
    cache: ProbeCache,
    warnings: Vec<String>,
    root_override: Option<&'a Path>,
}

impl Ctx<'_> {
    fn track_for(
        &mut self,
        stored: &str,
        root: &CanonicalPath,
        from_db: Option<&crate::db::DbTrack>,
    ) -> Option<TrackId> {
        let cp = match spath::decode(stored, root) {
            Ok(c) => c,
            Err(e) => {
                self.warnings.push(format!("{stored}: {e}"));
                return None;
            }
        };
        let key = cp.match_key();
        if let Some(id) = self.index.get(&key) {
            return Some(*id);
        }
        let t = match from_db {
            Some(d) => track_from_db(d, cp.to_disk_path()),
            None => {
                let mut t = Track::default();
                t.location.path = cp.to_disk_path();
                t.location.original = stored.to_string();
                if let Some(ext) = cp.extension() {
                    t.file.codec = Some(truelib_model::Codec::from_extension(ext));
                }
                t
            }
        };
        let id = self.lib.add_track(t);
        self.index.insert(key, id);
        Some(id)
    }
}

fn list_files(dir: &Path, ext: &str) -> Vec<PathBuf> {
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

/// Reads one or more `_Serato_` folders (the first is the primary one).
pub fn read_dirs(
    dirs: &[PathBuf],
    root_override: Option<&Path>,
    opts: &ReadOptions,
) -> Result<Library, TruelibError> {
    let mut cx = Ctx {
        lib: Library::default(),
        index: HashMap::new(),
        cache: ProbeCache::new(),
        warnings: Vec::new(),
        root_override,
    };
    let mut tree = Tree::default();
    let mut order: Vec<String> = Vec::new();
    let mut version = None;
    let mut other: Vec<(String, Vec<u8>)> = Vec::new();

    for (n, dir) in dirs.iter().enumerate() {
        let root = root_for(dir, cx.root_override)?;
        let dbfile = dir.join("database V2");
        match std::fs::read(&dbfile) {
            Ok(bytes) => {
                let db = parse_database(&bytes);
                cx.warnings.extend(db.warnings.iter().cloned());
                if n == 0 {
                    version = db.version.clone();
                    other = db.other.clone();
                    if db.version.is_none() {
                        cx.warnings
                            .push("database V2 has no vrsn field".to_string());
                    }
                }
                for t in &db.tracks {
                    cx.track_for(&t.path, &root, Some(t));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && n > 0 => {
                cx.warnings
                    .push(format!("{}: no database V2", dir.display()));
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(TruelibError::NotFound(dbfile.display().to_string()));
            }
            Err(e) => return Err(e.into()),
        }
        if let Ok(b) = std::fs::read(dir.join("neworder.pref")) {
            order.extend(parse_neworder(&b));
        }

        // Crates.
        let mut pending: Vec<(Vec<String>, Pending)> = Vec::new();
        for f in list_files(&dir.join("Subcrates"), "crate") {
            let stem = f
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let bytes = match std::fs::read(&f) {
                Ok(b) => b,
                Err(e) => {
                    cx.warnings.push(format!("{}: {e}", f.display()));
                    continue;
                }
            };
            let c = parse_crate(&bytes);
            cx.warnings
                .extend(c.warnings.iter().map(|w| format!("{stem}: {w}")));
            let tracks: Vec<TrackId> = c
                .paths
                .iter()
                .filter_map(|p| cx.track_for(p, &root, None))
                .collect();
            let path = crate_path(&stem);
            pending.push((
                path.clone(),
                Pending {
                    path,
                    kind: PendingKind::Static {
                        tracks,
                        fields: c.other,
                    },
                    file: format!("{stem}.crate"),
                },
            ));
        }
        for f in list_files(&dir.join("SmartCrates"), "scrate") {
            let stem = f
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            match std::fs::read(&f) {
                Ok(b) => {
                    let path = crate_path(&stem);
                    pending.push((
                        path.clone(),
                        Pending {
                            path,
                            kind: PendingKind::Smart {
                                b64: STANDARD.encode(b),
                            },
                            file: format!("{stem}.scrate"),
                        },
                    ));
                }
                Err(e) => cx.warnings.push(format!("{}: {e}", f.display())),
            }
        }
        // neworder.pref first (in its order), the rest alphabetically.
        let pos = |p: &[String]| order.iter().position(|o| *o == p.join("%%"));
        pending.sort_by(|a, b| {
            let (pa, pb) = (pos(&a.0), pos(&b.0));
            match (pa, pb) {
                (Some(x), Some(y)) => x.cmp(&y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => a.0.cmp(&b.0),
            }
        });
        for (_, p) in pending {
            tree.insert(p);
        }
    }
    cx.lib.playlists = tree.into_nodes();

    // Per-file tags (cues, grid, colour).
    let mut tag_warnings = Vec::new();
    let mut missing = 0usize;
    for t in &mut cx.lib.tracks {
        if t.location.path.is_file() {
            apply_audio_tags(t, &cx.cache, &mut tag_warnings);
        } else {
            missing += 1;
        }
    }
    cx.warnings.extend(tag_warnings);
    if missing > 0 {
        cx.warnings.push(format!(
            "{missing} audio file(s) not found; their cues, grid and colour were not read"
        ));
    }

    let mut lib = cx.lib;
    if let Some(v) = &version {
        lib.extras
            .insert(X_VERSION.into(), Value::String(v.clone()));
    }
    if !other.is_empty() {
        lib.extras.insert(X_OTHER.into(), raw_json(&other));
    }
    if !cx.warnings.is_empty() {
        lib.extras
            .insert(X_WARNINGS.into(), Value::from(cx.warnings));
    }
    lib.source = SourceInfo {
        format: Some(FormatId::SERATO),
        app_version: version,
        path: dirs.first().cloned(),
        read_at: Some(chrono::Utc::now()),
    };
    apply_read_options(&mut lib, opts);
    Ok(lib)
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
            other => out.extend(other.track_ids()),
        }
    }
}

fn remap_nodes(nodes: &mut [Node], map: &BTreeMap<TrackId, TrackId>) {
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
        let mut map = BTreeMap::new();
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
