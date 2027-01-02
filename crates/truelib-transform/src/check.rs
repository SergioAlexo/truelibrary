//! [`satisfies`] / [`violations`]: does a library fit a capability set?

use std::collections::BTreeSet;
use truelib_core::{Capabilities, ColorSupport, CueKindTag, GridSupport, Limit, LoopSupport};
use truelib_model::{Library, Node, Rgb, Track};

use crate::cues::{duration, loops_supported, slot_cap, slot_space};
use crate::fit::{color_target, ColorTarget};

/// True if `lib` stores nothing `caps` cannot hold (see [`violations`]).
pub fn satisfies(lib: &Library, caps: &Capabilities) -> bool {
    violations(lib, caps).is_empty()
}

/// Everything in `lib` that a target with `caps` cannot store, one message each; empty when
/// the library fits. This is the post-condition of [`fit`](crate::fit) with the default
/// policy.
///
/// Checked: cue presence and kinds, hot cue/loop slots (range and uniqueness per slot
/// space), memory cue count (memory loops count only if the format has no memory cues), cue names and
/// their length in characters, cue and track colours (palette membership), grid marker
/// count, rating, play count, folders, smart playlists, and that every cue position is
/// finite and within `0..=duration` (when the duration is known and positive).
pub fn violations(lib: &Library, caps: &Capabilities) -> Vec<String> {
    let mut out = Vec::new();
    for t in &lib.tracks {
        track_violations(t, caps, &mut out);
    }
    node_violations(&lib.playlists, caps, &mut out);
    out
}

fn color_ok(c: Rgb, target: &ColorTarget) -> bool {
    match target {
        ColorTarget::Keep => true,
        ColorTarget::Drop => false,
        ColorTarget::Palette(p) => p.contains(&c),
    }
}

fn track_violations(t: &Track, caps: &Capabilities, out: &mut Vec<String>) {
    let tr = format!("track {}", t.id.0);
    if !caps.rating && t.rating.is_some() {
        out.push(format!("{tr}: rating not supported"));
    }
    if !caps.play_count && t.play_count.is_some() {
        out.push(format!("{tr}: play count not supported"));
    }
    if let Some(c) = &t.color {
        if !color_ok(c.rgb, &color_target(caps.track_colors)) {
            out.push(format!("{tr}: track colour {} not storable", c.rgb));
        }
    }
    if let Some(g) = &t.grid {
        match caps.grid {
            GridSupport::None => out.push(format!("{tr}: beat grid not supported")),
            GridSupport::VariableFromDownbeat if g.from_first_downbeat() != *g => {
                out.push(format!("{tr}: grid does not start on a downbeat"));
            }
            GridSupport::VariableNoBars if crate::fit::needs_beat_map(t, g) => {
                if g.with_bars_from_first_beat() != *g {
                    out.push(format!("{tr}: grid bars do not start at its first beat"));
                }
                if t.bpm.is_none() {
                    out.push(format!("{tr}: track BPM missing"));
                }
            }
            GridSupport::Constant | GridSupport::VariableNoBars if g.markers.len() > 1 => out.push(
                format!("{tr}: {} grid markers, format stores one", g.markers.len()),
            ),
            GridSupport::Constant | GridSupport::VariableNoBars if !g.markers.is_empty() => {
                // `fit` normalises a lone marker: onto a downbeat, and the track BPM
                // follows the grid it stores.
                let m = &g.markers[0];
                let usable = m.bpm.is_finite() && m.bpm > 0.0;
                if usable && m.beat_in_bar != 1 {
                    out.push(format!(
                        "{tr}: grid marker on beat {}, format anchors on a downbeat",
                        m.beat_in_bar
                    ));
                }
                if usable && t.bpm.is_none() {
                    out.push(format!("{tr}: track BPM missing, grid has {:.3}", m.bpm));
                }
            }
            _ => {}
        }
    }
    if t.cues.is_empty() {
        return;
    }
    if !caps.has_cues() {
        out.push(format!("{tr}: {} cue(s), format has none", t.cues.len()));
        return;
    }
    let dur = duration(t);
    let in_range = |v: f64| v.is_finite() && v >= 0.0 && dur.is_none_or(|d| v <= d);
    let cue_color = color_target(caps.cue_colors);
    let mut used: [BTreeSet<u8>; 2] = [BTreeSet::new(), BTreeSet::new()];
    let mut memory = 0usize;
    for (i, c) in t.cues.iter().enumerate() {
        let cue = format!("{tr} cue {i}");
        let tag = CueKindTag::of(&c.kind);
        if !caps.supports_cue_kind(tag) {
            out.push(format!("{cue}: kind {tag:?} not supported"));
        }
        if c.is_loop() && !loops_supported(caps) {
            out.push(format!("{cue}: loops not supported"));
        }
        match c.slot {
            // Loops do not count against a number of memory cues.
            None if c.is_loop() && caps.memory_cues != Limit::None => {}
            None => memory += 1,
            Some(s) => {
                if c.is_loop() && matches!(caps.loops, LoopSupport::MemoryOnly) {
                    out.push(format!("{cue}: hot loop, format has memory loops only"));
                }
                if u16::from(s) >= slot_cap(caps, c.is_loop()) {
                    out.push(format!("{cue}: slot {s} out of range"));
                }
                if !used[slot_space(caps, c.is_loop())].insert(s) {
                    out.push(format!("{cue}: slot {s} used twice"));
                }
            }
        }
        if !in_range(c.start.0) {
            out.push(format!("{cue}: start {} out of range", c.start.0));
        }
        if let Some(e) = c.end {
            if !in_range(e.0) {
                out.push(format!("{cue}: end {} out of range", e.0));
            }
        }
        if let truelib_model::CueKind::Jump { target } = c.kind {
            if !in_range(target.0) {
                out.push(format!("{cue}: jump target {} out of range", target.0));
            }
        }
        if let Some(name) = &c.name {
            if !caps.cue_names {
                out.push(format!("{cue}: cue names not supported"));
            } else if let Some(max) = caps.max_cue_name_len {
                if name.chars().count() > max {
                    out.push(format!("{cue}: name longer than {max} characters"));
                }
            }
        }
        if let Some(col) = c.color {
            if !color_ok(col, &cue_color) {
                out.push(format!("{cue}: colour {col} not storable"));
            }
        } else if caps.default_cue_colors.is_some() && caps.cue_colors != ColorSupport::None {
            out.push(format!("{cue}: format cannot store a cue without a colour"));
        }
    }
    if !caps.memory_cues.allows(memory) {
        out.push(format!(
            "{tr}: {memory} memory cue(s), format allows {:?}",
            caps.memory_cues
        ));
    }
}

fn node_violations(nodes: &[Node], caps: &Capabilities, out: &mut Vec<String>) {
    for n in nodes {
        match n {
            Node::Folder { name, children, .. } => {
                if !caps.folders {
                    out.push(format!("folder {name:?}: folders not supported"));
                }
                node_violations(children, caps, out);
            }
            Node::Smart { name, .. } if !caps.smart_playlists => {
                out.push(format!(
                    "smart playlist {name:?}: smart playlists not supported"
                ));
            }
            _ => {}
        }
    }
}
