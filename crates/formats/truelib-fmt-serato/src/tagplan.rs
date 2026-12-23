//! Decides what to write into one audio file: model track + tags already in the file →
//! [`TagEdit`] (or nothing), plus the losses that arise.
//!
//! Rules (see `docs/formats/serato.md`):
//! * `CUE` / `LOOP` entries of `Serato Markers2` follow the [`CuePolicy`]; every other
//!   `Markers2` entry (`FLIP`, unknown ones, an existing `BPMLOCK`) is kept in place.
//! * `Serato BeatGrid` is written whenever the model has a grid and differs from the file.
//! * Tags this crate does not model (`Serato Autotags`, `Overview`, `Analysis`, `Offsets_`,
//!   legacy `Markers_`) are never touched.

use std::collections::BTreeSet;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use truelib_core::{CuePolicy, LossKind};
use truelib_model::{CueKind, Ms, Track};

use crate::audio::tagwrite::TagEdit;
use crate::geob::{BeatGridTag, GridSegment, Marker2Entry, Markers2};
use crate::palette::{stored_track_color, DEFAULT_LOOP_COLOR};
use crate::tags::RawTags;
use crate::track::{X_BPMLOCK, X_M2_UNKNOWN};

/// Hot cue / loop slots Serato DJ offers.
pub const MAX_SLOTS: u8 = 8;
/// Colour of a hot cue the model gives no colour (Serato's first preset; unverified).
pub const DEFAULT_CUE_COLOR: truelib_model::Rgb = truelib_model::Rgb(0xCC, 0x00, 0x00);

/// Result of planning one file.
#[derive(Debug, Default)]
pub struct TagPlan {
    /// What to write (empty = the file needs no change).
    pub edit: TagEdit,
    /// Things that could not be written exactly.
    pub losses: Vec<(LossKind, String)>,
    /// Informational notes.
    pub notes: Vec<String>,
}

/// Options of [`plan_tags`].
#[derive(Debug, Clone, Copy)]
pub struct PlanOptions {
    /// Cue handling for files that already have cues.
    pub cue_policy: CuePolicy,
    /// `WriteMode::Replace`: the model is the whole truth (cues absent from it are removed).
    pub replace: bool,
    /// Also write the standard BPM / key tags.
    pub standard_tags: bool,
}

fn clean_name(n: &Option<String>) -> String {
    n.as_deref().unwrap_or("").replace('\0', "")
}

fn to_u32_ms(native_ms: f64, what: &str, losses: &mut Vec<(LossKind, String)>) -> u32 {
    if !native_ms.is_finite() || native_ms < 0.0 {
        losses.push((
            LossKind::PositionClamped,
            format!("{what}: negative position clamped to 0"),
        ));
        return 0;
    }
    if native_ms > f64::from(u32::MAX) {
        losses.push((
            LossKind::PositionClamped,
            format!("{what}: position too large"),
        ));
        return u32::MAX;
    }
    native_ms.round() as u32
}

/// Cue / loop entries for the model's hot cues and loops.
fn model_cue_entries(
    t: &Track,
    to_native: &dyn Fn(Ms) -> f64,
    losses: &mut Vec<(LossKind, String)>,
) -> Vec<Marker2Entry> {
    let mut cues: Vec<(u8, Marker2Entry)> = Vec::new();
    let mut loops: Vec<(u8, Marker2Entry)> = Vec::new();
    let mut seen_cue = BTreeSet::new();
    let mut seen_loop = BTreeSet::new();
    for c in &t.cues {
        match (&c.kind, c.slot) {
            (CueKind::Cue, Some(s)) if s < MAX_SLOTS => {
                if !seen_cue.insert(s) {
                    losses.push((
                        LossKind::HotCueDropped,
                        format!("duplicate hot cue slot {s}"),
                    ));
                    continue;
                }
                let pos = to_u32_ms(to_native(c.start), "hot cue", losses);
                cues.push((
                    s,
                    Marker2Entry::Cue {
                        index: s,
                        pos_ms: pos,
                        color: c.color.unwrap_or(DEFAULT_CUE_COLOR),
                        name: clean_name(&c.name),
                    },
                ));
            }
            (CueKind::Cue, Some(s)) => losses.push((
                LossKind::HotCueDropped,
                format!("hot cue slot {s} (Serato has {MAX_SLOTS} slots)"),
            )),
            (CueKind::Cue, None) => losses.push((
                LossKind::MemoryCueDropped,
                "Serato has no memory cues".to_string(),
            )),
            (CueKind::Loop, Some(s)) if s < MAX_SLOTS => {
                let Some(end) = c.end else {
                    losses.push((LossKind::LoopDropped, format!("loop slot {s} has no end")));
                    continue;
                };
                if !seen_loop.insert(s) {
                    losses.push((LossKind::LoopDropped, format!("duplicate loop slot {s}")));
                    continue;
                }
                let start = to_u32_ms(to_native(c.start), "loop start", losses);
                let end = to_u32_ms(to_native(end), "loop end", losses);
                loops.push((
                    s,
                    Marker2Entry::Loop {
                        index: s,
                        start_ms: start,
                        end_ms: end,
                        color: c.color.unwrap_or(DEFAULT_LOOP_COLOR),
                        locked: c.locked,
                        name: clean_name(&c.name),
                    },
                ));
            }
            (CueKind::Loop, _) => losses.push((
                LossKind::LoopDropped,
                format!("loop without a usable slot (slot {:?})", c.slot),
            )),
            (other, _) => losses.push((
                LossKind::FieldUnsupported(format!("cue kind {other:?}")),
                "Serato stores only hot cues and loops".to_string(),
            )),
        }
    }
    cues.sort_by_key(|(s, _)| *s);
    loops.sort_by_key(|(s, _)| *s);
    cues.into_iter().chain(loops).map(|(_, e)| e).collect()
}

fn is_cue_or_loop(e: &Marker2Entry) -> bool {
    matches!(e, Marker2Entry::Cue { .. } | Marker2Entry::Loop { .. })
}

/// Unknown `Markers2` entries carried in the track's extras (from a previous Serato read).
fn extras_unknown(t: &Track) -> Vec<Marker2Entry> {
    let Some(arr) = t.extras.get(X_M2_UNKNOWN).and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|o| {
            let name = o.get("name")?.as_str()?.to_string();
            let data = STANDARD.decode(o.get("b64")?.as_str()?).ok()?;
            Some(Marker2Entry::Unknown { name, data })
        })
        .collect()
}

/// The `Markers2` entries after the edit. `existing` is `None` when the file has no
/// (decodable) `Markers2`.
fn merge_markers2(
    t: &Track,
    existing: Option<&Markers2>,
    new_cues: Vec<Marker2Entry>,
    opts: &PlanOptions,
) -> Vec<Marker2Entry> {
    let had_cues = existing.is_some_and(|m| m.entries.iter().any(is_cue_or_loop));
    let replace_cues = match opts.cue_policy {
        CuePolicy::Skip => false,
        CuePolicy::FillEmpty => !had_cues && !new_cues.is_empty(),
        CuePolicy::Overwrite => !new_cues.is_empty() || (opts.replace && had_cues),
    };
    let model_color = t.color.as_ref().map(|c| stored_track_color(c.rgb));
    let model_lock = t.extras.get(X_BPMLOCK).and_then(|v| v.as_bool());

    let mut out: Vec<Marker2Entry> = Vec::new();
    let mut cues_done = false;
    let mut color_done = false;
    let mut lock_done = false;
    let old: &[Marker2Entry] = existing.map_or(&[], |m| m.entries.as_slice());
    for e in old {
        match e {
            Marker2Entry::Cue { .. } | Marker2Entry::Loop { .. } => {
                if replace_cues {
                    if !cues_done {
                        out.extend(new_cues.iter().cloned());
                        cues_done = true;
                    }
                } else {
                    out.push(e.clone());
                }
            }
            Marker2Entry::Color(c) => {
                out.push(Marker2Entry::Color(model_color.unwrap_or(*c)));
                color_done = true;
            }
            Marker2Entry::BpmLock(b) => {
                out.push(Marker2Entry::BpmLock(model_lock.unwrap_or(*b)));
                lock_done = true;
            }
            Marker2Entry::Unknown { .. } => out.push(e.clone()),
        }
    }
    if replace_cues && !cues_done {
        out.extend(new_cues);
    }
    if !color_done {
        if let Some(c) = model_color {
            out.push(Marker2Entry::Color(c));
        }
    }
    if !lock_done {
        if let Some(b) = model_lock {
            out.push(Marker2Entry::BpmLock(b));
        }
    }
    // Unknown entries the source library carried that the file does not have yet.
    for u in extras_unknown(t) {
        if let Marker2Entry::Unknown { name, .. } = &u {
            let present = out
                .iter()
                .any(|e| matches!(e, Marker2Entry::Unknown { name: n, .. } if n == name));
            if !present {
                out.push(u);
            }
        }
    }
    out
}

/// Model grid → `Serato BeatGrid` (constant = one terminal marker; variable = non-terminal
/// markers with beat counts + the terminal marker).
fn grid_tag(
    t: &Track,
    footer: u8,
    to_native: &dyn Fn(Ms) -> f64,
    losses: &mut Vec<(LossKind, String)>,
) -> Option<BeatGridTag> {
    let grid = t.grid.as_ref().filter(|g| !g.markers.is_empty())?;
    let secs = |ms: Ms, losses: &mut Vec<(LossKind, String)>| -> f32 {
        let v = to_native(ms) / 1000.0;
        if v < 0.0 {
            losses.push((
                LossKind::PositionClamped,
                "grid marker before 0 s clamped".into(),
            ));
            return 0.0;
        }
        v as f32
    };
    if grid.markers.first().is_some_and(|m| m.beat_in_bar != 1) {
        losses.push((
            LossKind::GridSimplified,
            "Serato stores no bar information; the first marker is taken as a downbeat".to_string(),
        ));
    }
    let n = grid.markers.len();
    let mut segments = Vec::new();
    for i in 0..n - 1 {
        let (a, b) = (&grid.markers[i], &grid.markers[i + 1]);
        let beats = ((b.pos.0 - a.pos.0) / 1000.0 * a.bpm / 60.0).round();
        if beats < 1.0 || !beats.is_finite() {
            losses.push((
                LossKind::GridSimplified,
                format!("grid marker {i} spans less than one beat; dropped"),
            ));
            continue;
        }
        let implied = 60.0 * beats / ((b.pos.0 - a.pos.0) / 1000.0);
        if (implied - a.bpm).abs() > 0.05 {
            losses.push((
                LossKind::GridSimplified,
                format!(
                    "grid marker {i}: {:.3} BPM becomes {implied:.3} (whole beats between markers)",
                    a.bpm
                ),
            ));
        }
        segments.push(GridSegment {
            pos_secs: secs(a.pos, losses),
            beats_to_next: beats as u32,
        });
    }
    let last = &grid.markers[n - 1];
    Some(BeatGridTag {
        segments,
        terminal: Some((secs(last.pos, losses), last.bpm as f32)),
        footer,
    })
}

/// Plans the edit of one file.
///
/// `to_native` converts a canonical position to Serato's milliseconds.
pub fn plan_tags(
    t: &Track,
    raw: &RawTags,
    to_native: &dyn Fn(Ms) -> f64,
    opts: &PlanOptions,
) -> TagPlan {
    let mut plan = TagPlan::default();

    // --- Markers2 -------------------------------------------------------------------
    let existing = match raw.markers2.as_deref().map(Markers2::decode) {
        Some(Ok(m)) => Some(m),
        Some(Err(e)) => {
            plan.losses.push((
                LossKind::FieldUnsupported("Serato Markers2".to_string()),
                format!(
                    "the existing tag cannot be decoded ({e}); cues, loops and colour not written"
                ),
            ));
            None
        }
        None => None,
    };
    let broken = raw.markers2.is_some() && existing.is_none();
    let new_cues = model_cue_entries(t, to_native, &mut plan.losses);
    if !broken {
        let merged = merge_markers2(t, existing.as_ref(), new_cues, opts);
        let changed = match &existing {
            Some(m) => m.entries != merged,
            None => !merged.is_empty(),
        };
        if changed {
            plan.edit.markers2 = Some(Markers2 { entries: merged }.encode());
        }
    }

    // --- BeatGrid -------------------------------------------------------------------
    let old_grid = raw.beatgrid.as_deref().map(BeatGridTag::decode);
    let footer = match &old_grid {
        Some(Ok(g)) => g.footer,
        _ => 0,
    };
    if matches!(old_grid, Some(Err(_))) {
        plan.losses.push((
            LossKind::FieldUnsupported("Serato BeatGrid".to_string()),
            "the existing tag cannot be decoded; grid not written".to_string(),
        ));
    } else if let Some(g) = grid_tag(t, footer, to_native, &mut plan.losses) {
        let same = matches!(&old_grid, Some(Ok(o)) if *o == g);
        if !same {
            plan.edit.beatgrid = Some(g.encode());
        }
    }

    // --- standard tags ----------------------------------------------------------------
    if opts.standard_tags {
        plan.edit.bpm = t.bpm.filter(|b| b.is_finite() && *b > 0.0);
        plan.edit.key = t.key.map(|k| k.to_musical_sharp());
    }

    if raw.markers_legacy.is_some() && plan.edit.markers2.is_some() {
        plan.notes.push(
            "legacy Serato Markers_ left as it was (it may disagree with the new Markers2)"
                .to_string(),
        );
    }
    plan
}
