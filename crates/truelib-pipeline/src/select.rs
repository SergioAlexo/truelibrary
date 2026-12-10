//! Playlist selection and track pruning.

use std::collections::BTreeSet;

use truelib_core::TruelibError;
use truelib_model::{Library, Node, Track, TrackId};

/// Keeps only the selected playlists/folders (see
/// [`ConvertRequest::playlists`](crate::ConvertRequest::playlists)) and the tracks they
/// reference. Folders on the way to a selected node are kept (with only the selected
/// children). An empty selection returns the library unchanged.
///
/// # Errors
/// [`TruelibError::NotFound`] if a selector matches nothing.
pub(crate) fn select_playlists(
    lib: &Library,
    selectors: &[String],
) -> Result<Library, TruelibError> {
    if selectors.is_empty() {
        return Ok(lib.clone());
    }
    let sels: Vec<&str> = selectors.iter().map(|s| s.trim_matches('/')).collect();
    let mut used = vec![false; sels.len()];
    let mut out = lib.clone();
    out.playlists = prune(&lib.playlists, "", &sels, &mut used);
    let missing: Vec<&str> = sels
        .iter()
        .zip(&used)
        .filter(|(_, u)| !**u)
        .map(|(s, _)| *s)
        .collect();
    if !missing.is_empty() {
        return Err(TruelibError::NotFound(format!(
            "playlist(s) {}",
            missing.join(", ")
        )));
    }
    let mut referenced = BTreeSet::new();
    collect_ids(&out.playlists, &mut referenced);
    retain_tracks(&mut out, |t| referenced.contains(&t.id));
    Ok(out)
}

fn prune(nodes: &[Node], prefix: &str, sels: &[&str], used: &mut [bool]) -> Vec<Node> {
    let mut out = Vec::new();
    for n in nodes {
        let path = format!("{prefix}{}", n.name());
        let mut selected = false;
        for (i, s) in sels.iter().enumerate() {
            let hit = if s.contains('/') {
                *s == path
            } else {
                *s == n.name()
            };
            if hit {
                used[i] = true;
                selected = true;
            }
        }
        if selected {
            // A selected node is kept whole; still mark selectors matched deeper inside.
            if let Node::Folder { children, .. } = n {
                prune(children, &format!("{path}/"), sels, used);
            }
            out.push(n.clone());
        } else if let Node::Folder { children, .. } = n {
            let kept = prune(children, &format!("{path}/"), sels, used);
            if !kept.is_empty() {
                let mut f = n.clone();
                if let Node::Folder { children, .. } = &mut f {
                    *children = kept;
                }
                out.push(f);
            }
        }
    }
    out
}

fn collect_ids(nodes: &[Node], out: &mut BTreeSet<TrackId>) {
    for n in nodes {
        match n {
            Node::Folder { children, .. } => collect_ids(children, out),
            _ => out.extend(n.track_ids().iter().copied()),
        }
    }
}

/// Removes tracks for which `keep` is false, renumbers the remaining ones (`tracks[i].id ==
/// TrackId(i)`) and remaps playlist entries; entries of removed tracks are dropped.
pub(crate) fn retain_tracks(lib: &mut Library, keep: impl Fn(&Track) -> bool) {
    let mut map: Vec<Option<TrackId>> = Vec::with_capacity(lib.tracks.len());
    let mut kept = Vec::new();
    for t in std::mem::take(&mut lib.tracks) {
        if keep(&t) {
            // Fewer tracks than before, so the index fits in u32 like the original ids.
            let id = TrackId(kept.len() as u32);
            map.push(Some(id));
            let mut t = t;
            t.id = id;
            kept.push(t);
        } else {
            map.push(None);
        }
    }
    lib.tracks = kept;
    remap_nodes(&mut lib.playlists, &map);
}

/// Rewrites every playlist entry through `map` (index = old id); unmapped entries are
/// dropped.
pub(crate) fn remap_nodes(nodes: &mut [Node], map: &[Option<TrackId>]) {
    let remap = |ids: &mut Vec<TrackId>| {
        *ids = ids
            .iter()
            .filter_map(|id| map.get(id.index()).copied().flatten())
            .collect();
    };
    for n in nodes {
        match n {
            Node::Folder { children, .. } => remap_nodes(children, map),
            Node::Playlist { entries, .. } => remap(entries),
            Node::Smart { materialized, .. } => remap(materialized),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn lib() -> Library {
        let mut lib = Library::default();
        for p in ["/a", "/b", "/c", "/d"] {
            let mut t = Track::default();
            t.location.path = PathBuf::from(p);
            lib.add_track(t);
        }
        lib.playlists = vec![
            Node::playlist("Top", vec![TrackId(0)]),
            Node::folder(
                "Gigs",
                vec![
                    Node::playlist("Friday", vec![TrackId(1), TrackId(3)]),
                    Node::playlist("Saturday", vec![TrackId(2)]),
                ],
            ),
        ];
        lib
    }

    #[test]
    fn empty_selection_keeps_everything() {
        assert_eq!(select_playlists(&lib(), &[]).expect("ok"), lib());
    }

    #[test]
    fn select_by_name_and_path() {
        let out = select_playlists(&lib(), &["Gigs/Friday".into()]).expect("ok");
        assert_eq!(out.tracks.len(), 2);
        assert_eq!(out.tracks[0].location.path, PathBuf::from("/b"));
        assert_eq!(out.tracks[1].id, TrackId(1));
        assert_eq!(
            out.playlists,
            vec![Node::folder(
                "Gigs",
                vec![Node::playlist("Friday", vec![TrackId(0), TrackId(1)])]
            )]
        );
        let out = select_playlists(&lib(), &["Top".into(), "Saturday".into()]).expect("ok");
        assert_eq!(out.tracks.len(), 2);
        assert!(out.validate().is_empty());
    }

    #[test]
    fn folder_selection_includes_children() {
        let out = select_playlists(&lib(), &["/Gigs/".into()]).expect("ok");
        assert_eq!(out.tracks.len(), 3);
        assert_eq!(out.playlists.len(), 1);
        assert!(out.validate().is_empty());
    }

    #[test]
    fn unknown_selector_is_not_found() {
        let err = select_playlists(&lib(), &["Top".into(), "Nope".into()]).expect_err("err");
        assert!(matches!(err, TruelibError::NotFound(m) if m.contains("Nope")));
    }
}
