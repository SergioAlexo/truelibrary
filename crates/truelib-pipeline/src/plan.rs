//! The plan / diff shown before writing (and returned by `--dry-run`).

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use truelib_core::{Location, WriteMode};
use truelib_model::{Library, Node, Track};

/// What writing one target will change, computed by comparing the existing target library
/// (if read) with the library about to be written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    /// Target format.
    pub target: truelib_model::FormatId,
    /// Target location.
    pub location: Location,
    /// Write mode.
    pub mode: WriteMode,
    /// The target file/folder already exists and was not read (create mode overwrites it).
    pub overwrites_existing: bool,
    /// Tracks that will be added (canonical paths).
    pub tracks_added: Vec<PathBuf>,
    /// Existing tracks whose data changes.
    pub tracks_updated: Vec<PathBuf>,
    /// Existing tracks that will be removed (replace mode).
    pub tracks_removed: Vec<PathBuf>,
    /// Tracks (added or existing) whose cues change.
    pub cues_changed: Vec<PathBuf>,
    /// Playlists added (`/`-separated folder path + name).
    pub playlists_added: Vec<String>,
    /// Existing playlists whose content changes.
    pub playlists_replaced: Vec<String>,
    /// Existing playlists that will be removed (replace mode).
    pub playlists_removed: Vec<String>,
    /// Files the write will modify (and that are backed up first).
    pub files_touched: Vec<PathBuf>,
}

impl Plan {
    /// Diffs `before` (the existing target, `None` if absent or not read) against `after`.
    pub(crate) fn compute(
        target: truelib_model::FormatId,
        location: Location,
        mode: WriteMode,
        before: Option<&Library>,
        after: &Library,
        files_touched: Vec<PathBuf>,
    ) -> Plan {
        let empty = Library::default();
        let before_lib = before.unwrap_or(&empty);
        let overwrites_existing = before.is_none() && location.path.exists();
        let mut plan = Plan {
            target,
            location,
            mode,
            overwrites_existing,
            tracks_added: Vec::new(),
            tracks_updated: Vec::new(),
            tracks_removed: Vec::new(),
            cues_changed: Vec::new(),
            playlists_added: Vec::new(),
            playlists_replaced: Vec::new(),
            playlists_removed: Vec::new(),
            files_touched,
        };

        let old: HashMap<&Path, &Track> = before_lib
            .tracks
            .iter()
            .map(|t| (t.location.path.as_path(), t))
            .collect();
        let new: HashMap<&Path, &Track> = after
            .tracks
            .iter()
            .map(|t| (t.location.path.as_path(), t))
            .collect();
        for t in &after.tracks {
            let p = t.location.path.clone();
            match old.get(t.location.path.as_path()) {
                None => {
                    if !t.cues.is_empty() {
                        plan.cues_changed.push(p.clone());
                    }
                    plan.tracks_added.push(p);
                }
                Some(o) => {
                    let mut a = (*o).clone();
                    a.id = t.id;
                    if a != *t {
                        plan.tracks_updated.push(p.clone());
                    }
                    if o.cues != t.cues {
                        plan.cues_changed.push(p);
                    }
                }
            }
        }
        for t in &before_lib.tracks {
            if !new.contains_key(t.location.path.as_path()) {
                plan.tracks_removed.push(t.location.path.clone());
            }
        }

        let old_pl = playlist_index(before_lib);
        let new_pl = playlist_index(after);
        for (name, content) in &new_pl {
            match old_pl.get(name) {
                None => plan.playlists_added.push(name.clone()),
                Some(o) if o != content => plan.playlists_replaced.push(name.clone()),
                Some(_) => {}
            }
        }
        for name in old_pl.keys() {
            if !new_pl.contains_key(name) {
                plan.playlists_removed.push(name.clone());
            }
        }
        plan
    }

    /// True if writing would change nothing in the library data.
    pub fn is_noop(&self) -> bool {
        !self.overwrites_existing
            && self.tracks_added.is_empty()
            && self.tracks_updated.is_empty()
            && self.tracks_removed.is_empty()
            && self.cues_changed.is_empty()
            && self.playlists_added.is_empty()
            && self.playlists_replaced.is_empty()
            && self.playlists_removed.is_empty()
    }
}

/// Playlist path → comparable content (kind + entries as paths + smart rules as JSON).
fn playlist_index(lib: &Library) -> BTreeMap<String, String> {
    let path_of = |ids: &[truelib_model::TrackId]| -> Vec<String> {
        ids.iter()
            .map(|id| {
                lib.track(*id)
                    .map(|t| t.location.path.display().to_string())
                    .unwrap_or_default()
            })
            .collect()
    };
    let mut out = BTreeMap::new();
    for (folders, node) in lib.all_playlists_flat() {
        let mut key = folders.join("/");
        if !key.is_empty() {
            key.push('/');
        }
        key.push_str(node.name());
        let content = match node {
            Node::Smart { rules, .. } => format!(
                "smart {} {:?}",
                serde_json::to_string(rules).unwrap_or_default(),
                path_of(node.track_ids())
            ),
            _ => format!("playlist {:?}", path_of(node.track_ids())),
        };
        // Duplicate names in one folder: the first wins (matches the merge rule).
        out.entry(key).or_insert(content);
    }
    out
}

/// How many items of each list `Display` prints before "... and N more".
const DISPLAY_ITEMS: usize = 10;

fn list<T: fmt::Display>(
    f: &mut fmt::Formatter<'_>,
    title: &str,
    items: impl ExactSizeIterator<Item = T>,
) -> fmt::Result {
    let n = items.len();
    if n == 0 {
        return Ok(());
    }
    writeln!(f, "  {title}: {n}")?;
    for it in items.take(DISPLAY_ITEMS) {
        writeln!(f, "    {it}")?;
    }
    if n > DISPLAY_ITEMS {
        writeln!(f, "    ... and {} more", n - DISPLAY_ITEMS)?;
    }
    Ok(())
}

impl fmt::Display for Plan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            f,
            "{} ({:?}) -> {}",
            self.target,
            self.mode,
            self.location.path.display()
        )?;
        if self.overwrites_existing {
            writeln!(f, "  overwrites the existing file")?;
        }
        if self.is_noop() {
            writeln!(f, "  no library changes")?;
        }
        list(
            f,
            "tracks added",
            self.tracks_added.iter().map(|p| p.display()),
        )?;
        list(
            f,
            "tracks updated",
            self.tracks_updated.iter().map(|p| p.display()),
        )?;
        list(
            f,
            "tracks removed",
            self.tracks_removed.iter().map(|p| p.display()),
        )?;
        list(
            f,
            "tracks with cue changes",
            self.cues_changed.iter().map(|p| p.display()),
        )?;
        list(f, "playlists added", self.playlists_added.iter())?;
        list(f, "playlists replaced", self.playlists_replaced.iter())?;
        list(f, "playlists removed", self.playlists_removed.iter())?;
        list(
            f,
            "files to write",
            self.files_touched.iter().map(|p| p.display()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use truelib_model::{Cue, CueKind, FormatId, Ms, TrackId};

    fn track(p: &str) -> Track {
        let mut t = Track::default();
        t.location.path = PathBuf::from(p);
        t
    }

    #[test]
    fn diff_lists_changes() {
        let mut before = Library::default();
        before.add_track(track("/keep"));
        before.add_track(track("/change"));
        before.add_track(track("/gone"));
        before.playlists = vec![
            Node::playlist("Same", vec![TrackId(0)]),
            Node::playlist("Edit", vec![TrackId(0)]),
            Node::playlist("Old", vec![]),
        ];
        let mut after = Library::default();
        after.add_track(track("/keep"));
        let mut c = track("/change");
        c.cues.push(Cue::new(CueKind::Cue, Ms(1.0)));
        after.add_track(c);
        after.add_track(track("/new"));
        after.playlists = vec![
            Node::playlist("Same", vec![TrackId(0)]),
            Node::playlist("Edit", vec![TrackId(1)]),
            Node::folder("F", vec![Node::playlist("New", vec![TrackId(2)])]),
        ];
        let plan = Plan::compute(
            FormatId::TRAKTOR,
            Location::file("/nonexistent/collection.nml"),
            WriteMode::Replace,
            Some(&before),
            &after,
            vec![PathBuf::from("/nonexistent/collection.nml")],
        );
        assert_eq!(plan.tracks_added, vec![PathBuf::from("/new")]);
        assert_eq!(plan.tracks_updated, vec![PathBuf::from("/change")]);
        assert_eq!(plan.tracks_removed, vec![PathBuf::from("/gone")]);
        assert_eq!(plan.cues_changed, vec![PathBuf::from("/change")]);
        assert_eq!(plan.playlists_added, vec!["F/New".to_string()]);
        assert_eq!(plan.playlists_replaced, vec!["Edit".to_string()]);
        assert_eq!(plan.playlists_removed, vec!["Old".to_string()]);
        assert!(!plan.is_noop());
        let text = plan.to_string();
        assert!(text.contains("tracks added: 1"), "{text}");
        assert!(text.contains("playlists removed: 1"), "{text}");

        let same = Plan::compute(
            FormatId::TRAKTOR,
            Location::file("/nonexistent/x"),
            WriteMode::Upsert,
            Some(&after),
            &after,
            vec![],
        );
        assert!(same.is_noop(), "{same}");
    }
}
