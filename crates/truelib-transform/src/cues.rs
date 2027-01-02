//! Cue fitting: positions, kinds, loops, hot cue slots, memory limit, names, colours.

use std::collections::BTreeSet;
use truelib_core::{Capabilities, ColorSupport, CueKindTag, Limit, LoopSupport, LossKind};
use truelib_model::{Cue, CueKind, Ms, Track};

use crate::fit::{color_target, fit_rgb, ColorTarget};
use crate::policy::{FitPolicy, KindFallback};
use crate::sink::{fmt_pos, kind_label, slot_label, Sink};

/// The track duration if it is usable as an upper bound for positions.
pub(crate) fn duration(t: &Track) -> Option<f64> {
    t.file
        .duration_ms
        .map(|d| d.0)
        .filter(|d| d.is_finite() && *d > 0.0)
}

/// Hot-loop slot layout of a target: `(max_hot, shares_slots)`, or `None` when the target
/// has no hot loops.
pub(crate) fn hot_loops(caps: &Capabilities) -> Option<(u8, bool)> {
    match caps.loops {
        LoopSupport::HotAndMemory {
            max_hot,
            shares_slots,
        } => Some((max_hot, shares_slots)),
        _ => None,
    }
}

/// Exclusive upper bound for the slot of a hot cue (`is_loop = false`) or hot loop.
pub(crate) fn slot_cap(caps: &Capabilities, is_loop: bool) -> u16 {
    if !is_loop {
        return u16::from(caps.hot_cues);
    }
    match hot_loops(caps) {
        Some((max_hot, true)) => u16::from(max_hot.min(caps.hot_cues)),
        Some((max_hot, false)) => u16::from(max_hot),
        None => 0,
    }
}

/// Slot space a hot entry lives in: `0` = hot cues (and shared hot loops), `1` = separate
/// hot-loop slots.
pub(crate) fn slot_space(caps: &Capabilities, is_loop: bool) -> usize {
    match (is_loop, hot_loops(caps)) {
        (true, Some((_, false))) => 1,
        _ => 0,
    }
}

/// True if loops can be stored at all.
pub(crate) fn loops_supported(caps: &Capabilities) -> bool {
    caps.loops != LoopSupport::None && caps.supports_cue_kind(CueKindTag::Loop)
}

/// True if a plain memory cue can be stored.
fn memory_cue_ok(caps: &Capabilities) -> bool {
    caps.memory_cues != Limit::None && caps.supports_cue_kind(CueKindTag::Cue)
}

/// Turns `c` into a plain memory cue at its start.
fn into_memory_cue(c: &mut Cue) {
    c.kind = CueKind::Cue;
    c.end = None;
    c.slot = None;
    c.active_loop = false;
}

/// Fits the cues of `t` in place.
pub(crate) fn fit_cues(t: &mut Track, caps: &Capabilities, policy: &FitPolicy, sink: &mut Sink) {
    if t.cues.is_empty() {
        return;
    }
    let id = t.id;
    if !caps.has_cues() {
        sink.field("cues", t.cues.len(), "format stores no cues or loops");
        t.cues.clear();
        return;
    }
    let dur = duration(t);
    let mut cues = std::mem::take(&mut t.cues);

    // 1. Positions.
    if policy.clamp_positions {
        for c in &mut cues {
            clamp_cue(c, dur, id, sink);
        }
    }

    // 2. Cue kinds other than Loop.
    let mut kept = Vec::with_capacity(cues.len());
    for mut c in cues {
        let tag = CueKindTag::of(&c.kind);
        if tag == CueKindTag::Loop || caps.supports_cue_kind(tag) {
            kept.push(c);
            continue;
        }
        let label = kind_label(tag);
        let convert = tag != CueKindTag::Cue
            && policy.unsupported_cue_kinds == KindFallback::MemoryCue
            && memory_cue_ok(caps);
        if convert {
            into_memory_cue(&mut c);
            if c.name.is_none() {
                c.name = Some(label.to_string());
            }
            sink.track(
                id,
                LossKind::CueKindConverted(label.to_string()),
                format!(
                    "{label} cue at {} converted to a memory cue: format has no {label} cues",
                    fmt_pos(c.start)
                ),
            );
            kept.push(c);
        } else {
            sink.track(
                id,
                LossKind::CueKindConverted(label.to_string()),
                format!(
                    "{label} cue at {} dropped: format cannot store it",
                    fmt_pos(c.start)
                ),
            );
        }
    }
    let mut cues = kept;

    // 3. Loops.
    let mut kept = Vec::with_capacity(cues.len());
    for mut c in cues {
        if !c.is_loop() {
            kept.push(c);
            continue;
        }
        if !loops_supported(caps) {
            if policy.loops_to_cues && memory_cue_ok(caps) {
                into_memory_cue(&mut c);
                sink.track(
                    id,
                    LossKind::LoopDropped,
                    format!(
                        "loop at {} converted to cue: format has no loops",
                        fmt_pos(c.start)
                    ),
                );
                kept.push(c);
            } else {
                sink.track(
                    id,
                    LossKind::LoopDropped,
                    format!("loop at {} dropped: format has no loops", fmt_pos(c.start)),
                );
            }
            continue;
        }
        if let (Some(slot), LoopSupport::MemoryOnly) = (c.slot, caps.loops) {
            c.slot = None;
            sink.track(
                id,
                LossKind::HotCueDemotedToMemory,
                format!(
                    "hot loop {} demoted to memory loop: format has no hot loops",
                    slot_label(slot)
                ),
            );
        }
        kept.push(c);
    }
    cues = kept;

    // 4. Hot cue / hot loop slots.
    let mut drop = vec![false; cues.len()];
    for space in 0..2 {
        let mut members: Vec<usize> = (0..cues.len())
            .filter(|&i| cues[i].slot.is_some() && slot_space(caps, cues[i].is_loop()) == space)
            .collect();
        // Cues before loops on equal slots, so a hot cue wins a shared-slot collision.
        members.sort_by_key(|&i| (cues[i].slot, cues[i].is_loop()));
        let mut used = BTreeSet::new();
        for i in members {
            let c = &mut cues[i];
            let Some(old) = c.slot else { continue };
            let cap = slot_cap(caps, c.is_loop());
            let new = if policy.compact_slots {
                (0..cap).find(|s| !used.contains(s))
            } else {
                let s = u16::from(old);
                (s < cap && !used.contains(&s)).then_some(s)
            };
            if let Some(s) = new {
                used.insert(s);
                // s < cap <= u8::MAX + 1 and cap comes from a u8, so s fits in u8.
                c.slot = u8::try_from(s).ok();
                continue;
            }
            let what = if c.is_loop() { "hot loop" } else { "hot cue" };
            let why = if u16::from(old) < cap {
                "its slot is taken".to_string()
            } else {
                format!("format has {cap} slot(s)")
            };
            if policy.demote_hot_cues && caps.memory_cues != Limit::None {
                c.slot = None;
                sink.track(
                    id,
                    LossKind::HotCueDemotedToMemory,
                    format!(
                        "{what} {} demoted to memory {}: {why}",
                        slot_label(old),
                        if c.is_loop() { "loop" } else { "cue" }
                    ),
                );
            } else {
                drop[i] = true;
                let kind = if c.is_loop() {
                    LossKind::LoopDropped
                } else {
                    LossKind::HotCueDropped
                };
                sink.track(
                    id,
                    kind,
                    format!("{what} {} dropped: {why}", slot_label(old)),
                );
            }
        }
    }

    // 5. Memory cues the format has no room for, and memory loops, move to free hot cue slots.
    if policy.promote_memory_cues {
        match caps.memory_cues {
            Limit::None => promote_memory(&mut cues, &mut drop, caps, 0, id, sink),
            Limit::Max(n) => promote_memory(&mut cues, &mut drop, caps, n as usize, id, sink),
            Limit::Unlimited => {}
        }
    }

    // 6. Memory limit: keep the earliest N memory cues. Loops do not count against a number,
    // but a format without any memory entries has no place for them either.
    let mut memory: Vec<usize> = (0..cues.len())
        .filter(|&i| !drop[i] && cues[i].slot.is_none())
        .filter(|&i| caps.memory_cues == Limit::None || !cues[i].is_loop())
        .collect();
    let keep = match caps.memory_cues {
        Limit::None => 0,
        Limit::Max(n) => n as usize,
        Limit::Unlimited => usize::MAX,
    };
    if memory.len() > keep {
        memory.sort_by(|&a, &b| cues[a].start.0.total_cmp(&cues[b].start.0));
        for &i in &memory[keep..] {
            drop[i] = true;
            let c = &cues[i];
            let (kind, what) = if c.is_loop() {
                (LossKind::LoopDropped, "memory loop")
            } else {
                (LossKind::MemoryCueDropped, "memory cue")
            };
            sink.track(
                id,
                kind,
                format!(
                    "{what} at {} dropped: format keeps {keep} memory cue(s)",
                    fmt_pos(c.start)
                ),
            );
        }
    }
    let mut cues: Vec<Cue> = cues
        .into_iter()
        .zip(drop)
        .filter_map(|(c, d)| (!d).then_some(c))
        .collect();

    // 7. Names.
    if !caps.cue_names {
        let n = cues.iter_mut().filter_map(|c| c.name.take()).count();
        sink.field("cue name", n, "format stores no cue names");
    } else if let Some(max) = caps.max_cue_name_len {
        for c in &mut cues {
            let Some(name) = &c.name else { continue };
            if name.chars().count() <= max {
                continue;
            }
            let short: String = name.chars().take(max).collect();
            sink.track(
                id,
                LossKind::NameTruncated,
                format!("cue name {name:?} truncated to {short:?} ({max} characters)"),
            );
            c.name = (!short.is_empty()).then_some(short);
        }
    }

    // 8. Colours.
    if let (Some((cue_default, loop_default)), false) = (
        caps.default_cue_colors,
        caps.cue_colors == ColorSupport::None,
    ) {
        // The format cannot store a cue without a colour: give it the format's default.
        for c in cues.iter_mut().filter(|c| c.color.is_none()) {
            c.color = Some(if c.kind == CueKind::Loop {
                loop_default
            } else {
                cue_default
            });
        }
    }
    match color_target(caps.cue_colors) {
        ColorTarget::Keep => {}
        ColorTarget::Drop => {
            let n = cues.iter_mut().filter_map(|c| c.color.take()).count();
            sink.field("cue color", n, "format stores no cue colours");
        }
        ColorTarget::Palette(palette) => {
            for c in &mut cues {
                let Some(rgb) = c.color else { continue };
                let (new, de) = fit_rgb(rgb, palette);
                c.color = Some(new);
                if de > policy.color_report_threshold {
                    sink.track(
                        id,
                        LossKind::ColorApproximated,
                        format!(
                            "cue colour {rgb} at {} mapped to {new} (ΔE {de:.1})",
                            fmt_pos(c.start)
                        ),
                    );
                }
            }
        }
    }

    t.cues = cues;
}

/// Two entries this close (ms) are the same cue.
const SAME_CUE_MS: f64 = 1.0;

/// Gives memory loops, and memory cues after the earliest `keep`, a free hot cue slot in order
/// of position: first the slots after the last used one, then the gaps between hot cues.
/// Entries that find no slot are left as they are. One that repeats a hot entry (rekordbox
/// users often keep a memory cue under a hot cue) is dropped instead of taking a second slot.
fn promote_memory(
    cues: &mut [Cue],
    drop: &mut [bool],
    caps: &Capabilities,
    keep: usize,
    id: truelib_model::TrackId,
    sink: &mut Sink,
) {
    let mut used = [BTreeSet::new(), BTreeSet::new()];
    let mut memory = Vec::new();
    for (i, c) in cues.iter().enumerate().filter(|(i, _)| !drop[*i]) {
        match c.slot {
            Some(s) => {
                used[slot_space(caps, c.is_loop())].insert(u16::from(s));
            }
            None => memory.push(i),
        }
    }
    memory.sort_by(|&a, &b| cues[a].start.0.total_cmp(&cues[b].start.0));
    let mut kept = 0;
    for i in memory {
        let is_loop = cues[i].is_loop();
        if !is_loop && kept < keep {
            kept += 1;
            continue;
        }
        let what = if is_loop { "loop" } else { "cue" };
        let same = |a: Ms, b: Ms| (a.0 - b.0).abs() <= SAME_CUE_MS;
        let twin = (0..cues.len()).find(|&j| {
            let (c, hot) = (&cues[i], &cues[j]);
            !drop[j]
                && hot.slot.is_some()
                && hot.kind == c.kind
                && same(hot.start, c.start)
                && match (hot.end, c.end) {
                    (Some(a), Some(b)) => same(a, b),
                    (a, b) => a.is_none() && b.is_none(),
                }
        });
        if let Some(slot) = twin.and_then(|j| cues[j].slot) {
            drop[i] = true;
            sink.track(
                id,
                LossKind::CueKindConverted(format!("memory {what}")),
                format!(
                    "memory {what} at {} is already hot {what} {}",
                    fmt_pos(cues[i].start),
                    slot_label(slot)
                ),
            );
            continue;
        }
        let used = &mut used[slot_space(caps, is_loop)];
        let after = used.last().map_or(0, |s| s + 1);
        let cap = slot_cap(caps, is_loop);
        let Some(slot) = (after..cap).chain(0..cap).find(|s| !used.contains(s)) else {
            continue;
        };
        let Ok(new) = u8::try_from(slot) else {
            continue;
        };
        used.insert(slot);
        cues[i].slot = Some(new);
        sink.track(
            id,
            LossKind::CueKindConverted(format!("memory {what}")),
            format!(
                "memory {what} at {} stored as hot {what} {}",
                fmt_pos(cues[i].start),
                slot_label(new)
            ),
        );
    }
}

/// Clamps one position into `0..=dur`; returns whether it changed.
fn clamp_pos(p: &mut Ms, dur: Option<f64>) -> bool {
    let old = p.0;
    let mut v = if old.is_finite() { old.max(0.0) } else { 0.0 };
    if let Some(d) = dur {
        v = v.min(d);
    }
    // Compare bit patterns so NaN → 0 counts as a change; -0.0 → 0.0 is normalized too.
    if v.to_bits() != old.to_bits() {
        p.0 = v;
        true
    } else {
        false
    }
}

/// Clamps a cue's positions; a ranged cue that collapses becomes a plain cue.
fn clamp_cue(c: &mut Cue, dur: Option<f64>, id: truelib_model::TrackId, sink: &mut Sink) {
    let before = c.start;
    let mut changed = clamp_pos(&mut c.start, dur);
    if let Some(end) = &mut c.end {
        changed |= clamp_pos(end, dur);
    }
    if let CueKind::Jump { target } = &mut c.kind {
        changed |= clamp_pos(target, dur);
    }
    let collapsed = match c.end {
        Some(end) => end.0.partial_cmp(&c.start.0) != Some(std::cmp::Ordering::Greater),
        None => false,
    };
    if collapsed {
        if c.kind_has_end() {
            let slot = c.slot;
            into_memory_cue(c);
            c.slot = slot;
        } else {
            c.end = None;
        }
    }
    if changed {
        let mut detail = format!("cue at {} clamped to {}", fmt_pos(before), fmt_pos(c.start));
        if collapsed {
            detail.push_str("; its range collapsed, kept as a plain cue");
        }
        sink.track(id, LossKind::PositionClamped, detail);
    }
}
