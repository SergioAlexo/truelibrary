//! Playlist tree fitting: smart playlist materialization and folder flattening.

use truelib_core::{Capabilities, LossKind};
use truelib_model::{FormatId, Library, Node, TrackId};

use crate::policy::FitPolicy;
use crate::rules::rules_match;
use crate::sink::Sink;

/// The fitted playlist tree of `lib`. Smart rules are evaluated against `lib`'s (unfitted)
/// tracks.
pub(crate) fn fit_playlists(
    lib: &Library,
    caps: &Capabilities,
    policy: &FitPolicy,
    sink: &mut Sink,
) -> Vec<Node> {
    let mut nodes = lib.playlists.clone();
    // Without native smart playlists every smart playlist is materialized; with them, all
    // that the target cannot write (rules of another app, canonical-only rules) when the
    // target is known.
    if !caps.smart_playlists {
        materialize(&mut nodes, &mut Vec::new(), lib, policy, sink, Which::All);
    } else if let Some(target) = &policy.target {
        materialize(
            &mut nodes,
            &mut Vec::new(),
            lib,
            policy,
            sink,
            Which::NotNativeTo(target),
        );
    }
    if !caps.folders {
        let mut out = Vec::new();
        let mut folders = 0;
        flatten(
            nodes,
            &mut Vec::new(),
            &policy.folder_separator,
            &mut out,
            &mut folders,
        );
        sink.field(
            "playlist folders",
            folders,
            "format has no folders; playlist names carry the folder path",
        );
        nodes = out;
    }
    nodes
}

/// Which smart playlists [`materialize`] replaces.
#[derive(Clone, Copy)]
enum Which<'a> {
    All,
    /// Every smart playlist except those whose native rules belong to the target format.
    /// Writers that store smart playlists natively (rekordbox-db, Serato, VirtualDJ) write
    /// only their own rule dialect; none translates the canonical rules.
    NotNativeTo(&'a FormatId),
}

impl Which<'_> {
    fn applies(self, rules: &truelib_model::SmartRules) -> bool {
        match self {
            Which::All => true,
            Which::NotNativeTo(target) => rules
                .native
                .as_ref()
                .is_none_or(|(format, _)| format != target),
        }
    }
}

fn materialize(
    nodes: &mut [Node],
    path: &mut Vec<String>,
    lib: &Library,
    policy: &FitPolicy,
    sink: &mut Sink,
    which: Which<'_>,
) {
    for n in nodes.iter_mut() {
        let replacement = match n {
            Node::Folder { name, children, .. } => {
                path.push(name.clone());
                materialize(children, path, lib, policy, sink, which);
                path.pop();
                None
            }
            Node::Playlist { .. } => None,
            Node::Smart { rules, .. } if !which.applies(rules) => None,
            Node::Smart {
                name,
                rules,
                materialized,
                source_ids,
                extras,
            } => {
                let (entries, how) = if !materialized.is_empty() {
                    (std::mem::take(materialized), "tracks it held when read")
                } else if let (true, Some(rs)) = (policy.evaluate_smart_rules, &rules.canonical) {
                    let now = policy.now.or(lib.source.read_at);
                    let ids: Vec<TrackId> = lib
                        .tracks
                        .iter()
                        .filter(|t| rules_match(rs, t, now))
                        .map(|t| t.id)
                        .collect();
                    (ids, "tracks matching its rules now")
                } else {
                    (Vec::new(), "no materialized tracks and no evaluable rules")
                };
                let mut full = path.clone();
                full.push(name.clone());
                sink.playlist(
                    full.join("/"),
                    LossKind::SmartPlaylistMaterialized,
                    format!(
                        "smart playlist {name:?} written as a plain playlist of {} track(s) ({how})",
                        entries.len()
                    ),
                );
                Some(Node::Playlist {
                    name: std::mem::take(name),
                    entries,
                    source_ids: std::mem::take(source_ids),
                    extras: std::mem::take(extras),
                })
            }
        };
        if let Some(r) = replacement {
            *n = r;
        }
    }
}

fn flatten(
    nodes: Vec<Node>,
    prefix: &mut Vec<String>,
    sep: &str,
    out: &mut Vec<Node>,
    folders: &mut usize,
) {
    for mut n in nodes {
        match n {
            Node::Folder { name, children, .. } => {
                *folders += 1;
                prefix.push(name);
                flatten(children, prefix, sep, out, folders);
                prefix.pop();
            }
            _ => {
                if !prefix.is_empty() {
                    let full = format!("{}{sep}{}", prefix.join(sep), n.name());
                    *n.name_mut() = full;
                }
                out.push(n);
            }
        }
    }
}
