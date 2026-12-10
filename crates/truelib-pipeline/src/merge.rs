//! Merging a source library into an existing target (upsert / replace).

use std::collections::BTreeMap;

use truelib_core::{CuePolicy, TruelibError, WriteMode};
use truelib_model::{Cue, CueKind, Extras, FormatId, Library, Node, Track, TrackId};

use crate::progress::{CancelToken, Progress};
use crate::seams::Matches;
use crate::select::{remap_nodes, retain_tracks};

/// What the merge did, for warnings.
#[derive(Debug, Default)]
pub(crate) struct MergeNotes {
    /// Source tracks skipped because their match was ambiguous (source paths).
    pub(crate) ambiguous: Vec<String>,
}

/// Merges `source` into `target`.
///
/// - Matched tracks: every tag / field the source has a value for overwrites the target's;
///   fields the source lacks keep the target's value. The grid is replaced when the source
///   has one. Cues follow `policy` ([`merge_cues`]). The target's location, `source_ids` and
///   `extras` win; source `source_ids`/`extras` keys the target lacks are added.
/// - Unmatched source tracks are appended; ambiguous ones are skipped (reported).
/// - Playlists: a source playlist replaces the target node with the same folder path and
///   name (keeping the target node's native ids/extras); others are added, creating folders
///   as needed. Target-only nodes are untouched.
/// - `Replace` additionally drops target tracks no source track matched and target
///   playlists/folders that do not exist in the source.
pub(crate) fn merge(
    source: &Library,
    target: &Library,
    matches: &Matches,
    mode: WriteMode,
    policy: CuePolicy,
    cancel: &CancelToken,
    progress: &dyn Progress,
) -> Result<(Library, MergeNotes), TruelibError> {
    let mut out = target.clone();
    let mut notes = MergeNotes::default();
    let mut id_map: Vec<Option<TrackId>> = Vec::with_capacity(source.tracks.len());
    let mut touched = vec![false; target.tracks.len()];

    for s in &source.tracks {
        cancel.check()?;
        let matched = matches.by_source.get(s.id.index()).copied().flatten();
        if let Some(tid) = matched {
            if let Some(t) = out.track_mut(tid) {
                merge_track(t, s, policy);
                if let Some(flag) = touched.get_mut(tid.index()) {
                    *flag = true;
                }
                id_map.push(Some(tid));
            } else {
                id_map.push(None);
            }
        } else if matches.ambiguous.iter().any(|(sid, _)| *sid == s.id) {
            notes.ambiguous.push(s.location.path.display().to_string());
            id_map.push(None);
        } else {
            id_map.push(Some(out.add_track(s.clone())));
        }
        progress.inc(1);
    }

    let mut src_nodes = source.playlists.clone();
    remap_nodes(&mut src_nodes, &id_map);
    merge_nodes(&mut out.playlists, src_nodes);

    if mode == WriteMode::Replace {
        prune_nodes(&mut out.playlists, &source.playlists);
        let n_target = target.tracks.len();
        let keep: Vec<bool> = (0..out.tracks.len())
            .map(|i| i >= n_target || touched[i])
            .collect();
        retain_tracks(&mut out, |t| {
            keep.get(t.id.index()).copied().unwrap_or(false)
        });
    }
    Ok((out, notes))
}

macro_rules! take_some {
    ($dst:expr, $src:expr, $($f:ident),+ $(,)?) => {
        $( if $src.$f.is_some() { $dst.$f = $src.$f.clone(); } )+
    };
}

fn merge_track(t: &mut Track, s: &Track, policy: CuePolicy) {
    take_some!(
        t.tags,
        s.tags,
        title,
        artist,
        album,
        album_artist,
        remixer,
        original_artist,
        composer,
        label,
        genre,
        grouping,
        comment,
        year,
        track_no,
        disc_no,
        mix_name,
        isrc,
    );
    take_some!(
        t,
        s,
        bpm,
        key,
        rating,
        play_count,
        date_added,
        last_played,
        color,
        grid
    );
    // File info: only fill what the target does not know.
    let (tf, sf) = (&mut t.file, &s.file);
    macro_rules! fill {
        ($($f:ident),+) => { $( if tf.$f.is_none() { tf.$f = sf.$f.clone(); } )+ };
    }
    fill!(
        size,
        mtime,
        codec,
        sample_rate,
        bitrate,
        channels,
        duration_ms
    );
    merge_cues(&mut t.cues, &s.cues, policy);
    merge_maps(&mut t.source_ids, &s.source_ids);
    merge_maps(&mut t.extras, &s.extras);
}

/// Applies `policy` to a matched track's cues.
///
/// - `Overwrite`: the target's cues are replaced by the source's, but only if the source
///   has at least one cue (a source without cues never wipes the target's).
/// - `FillEmpty`: a target without cues takes all source cues; otherwise only source hot
///   cues / hot loops whose slot is free in the target are added.
/// - `Skip`: the target's cues are kept.
pub(crate) fn merge_cues(target: &mut Vec<Cue>, source: &[Cue], policy: CuePolicy) {
    match policy {
        CuePolicy::Overwrite => {
            if !source.is_empty() {
                *target = source.to_vec();
            }
        }
        CuePolicy::FillEmpty => {
            if target.is_empty() {
                *target = source.to_vec();
                return;
            }
            let is_loop = |c: &Cue| matches!(c.kind, CueKind::Loop);
            for c in source {
                let Some(slot) = c.slot else { continue };
                let taken = target
                    .iter()
                    .any(|t| t.slot == Some(slot) && is_loop(t) == is_loop(c));
                if !taken {
                    target.push(c.clone());
                }
            }
        }
        CuePolicy::Skip => {}
    }
}

/// Inserts `src` entries whose key `dst` lacks (the target's values win).
fn merge_maps<K: Ord + Clone, V: Clone>(dst: &mut BTreeMap<K, V>, src: &BTreeMap<K, V>) {
    for (k, v) in src {
        dst.entry(k.clone()).or_insert_with(|| v.clone());
    }
}

fn merge_node_meta(new_ids: &mut BTreeMap<FormatId, String>, new_extras: &mut Extras, old: &Node) {
    // The target's native ids/extras win over the source's so the writer updates the
    // existing playlist instead of creating a new one.
    let mut ids = old.source_ids().clone();
    merge_maps(&mut ids, new_ids);
    *new_ids = ids;
    let mut ex = old.extras().clone();
    merge_maps(&mut ex, new_extras);
    *new_extras = ex;
}

/// Merges source nodes (entries already remapped to target ids) into `target`.
fn merge_nodes(target: &mut Vec<Node>, source: Vec<Node>) {
    for sn in source {
        match sn {
            Node::Folder {
                name,
                children,
                source_ids,
                extras,
            } => {
                let idx = target
                    .iter()
                    .position(|n| n.is_folder() && n.name() == name);
                let idx = match idx {
                    Some(i) => i,
                    None => {
                        target.push(Node::Folder {
                            name,
                            children: Vec::new(),
                            source_ids,
                            extras,
                        });
                        target.len() - 1
                    }
                };
                if let Node::Folder { children: tc, .. } = &mut target[idx] {
                    merge_nodes(tc, children);
                }
            }
            mut leaf => {
                match target
                    .iter()
                    .position(|n| !n.is_folder() && n.name() == leaf.name())
                {
                    Some(i) => {
                        let old = &target[i];
                        let mut ids = leaf.source_ids().clone();
                        let mut ex = leaf.extras().clone();
                        merge_node_meta(&mut ids, &mut ex, old);
                        *leaf.source_ids_mut() = ids;
                        *leaf.extras_mut() = ex;
                        target[i] = leaf;
                    }
                    None => target.push(leaf),
                }
            }
        }
    }
}

/// `Replace`: drops target nodes with no node of the same kind (folder / leaf) and name at
/// the same place in the source tree.
fn prune_nodes(target: &mut Vec<Node>, source: &[Node]) {
    target.retain_mut(|n| {
        let twin = source
            .iter()
            .find(|s| s.is_folder() == n.is_folder() && s.name() == n.name());
        match (twin, n) {
            (None, _) => false,
            (Some(Node::Folder { children: sc, .. }), Node::Folder { children: tc, .. }) => {
                prune_nodes(tc, sc);
                true
            }
            _ => true,
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use truelib_model::Ms;

    fn hot(slot: u8, ms: f64) -> Cue {
        Cue {
            slot: Some(slot),
            ..Cue::new(CueKind::Cue, Ms(ms))
        }
    }

    #[test]
    fn cue_policies() {
        let src = vec![hot(0, 1.0), hot(1, 2.0)];
        let mut t = vec![hot(0, 9.0)];
        merge_cues(&mut t, &src, CuePolicy::Overwrite);
        assert_eq!(t, src);

        let mut t = vec![hot(0, 9.0)];
        merge_cues(&mut t, &[], CuePolicy::Overwrite);
        assert_eq!(t, vec![hot(0, 9.0)]);

        let mut t = vec![hot(0, 9.0)];
        merge_cues(&mut t, &src, CuePolicy::FillEmpty);
        assert_eq!(t, vec![hot(0, 9.0), hot(1, 2.0)]);

        let mut t = Vec::new();
        merge_cues(&mut t, &src, CuePolicy::FillEmpty);
        assert_eq!(t, src);

        let mut t = vec![hot(0, 9.0)];
        merge_cues(&mut t, &src, CuePolicy::Skip);
        assert_eq!(t, vec![hot(0, 9.0)]);
    }

    #[test]
    fn tags_only_overwritten_where_source_has_values() {
        let mut t = Track::default();
        t.tags.title = Some("Old".into());
        t.tags.genre = Some("House".into());
        t.source_ids.insert(FormatId::TRAKTOR, "T1".into());
        let mut s = Track::default();
        s.tags.title = Some("New".into());
        s.bpm = Some(124.0);
        s.source_ids.insert(FormatId::TRAKTOR, "OTHER".into());
        s.source_ids.insert(FormatId::SERATO, "S1".into());
        merge_track(&mut t, &s, CuePolicy::Overwrite);
        assert_eq!(t.tags.title.as_deref(), Some("New"));
        assert_eq!(t.tags.genre.as_deref(), Some("House"));
        assert_eq!(t.bpm, Some(124.0));
        assert_eq!(t.source_ids[&FormatId::TRAKTOR], "T1");
        assert_eq!(t.source_ids[&FormatId::SERATO], "S1");
    }
}
