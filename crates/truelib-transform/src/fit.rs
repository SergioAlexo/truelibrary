//! [`fit`]: the entry point, plus track-level rules (fields, colour, grid).

use truelib_core::{Capabilities, ColorSupport, GridSupport, Loss, LossKind};
use truelib_model::{nearest, BeatGrid, Library, Ms, Rgb, Track};

use crate::cues::{duration, fit_cues};
use crate::playlists::fit_playlists;
use crate::policy::FitPolicy;
use crate::sink::{fmt_pos, Sink};

/// Fits `lib` to what a target with capabilities `caps` can store, resolving conflicts as
/// `policy` says. Returns the fitted library and every compromise made.
///
/// Pure: the input is not modified, no clock or file system is read. Track ids, track
/// order, `source_ids` and `extras` (of tracks and playlist nodes) are kept; folders
/// flattened away lose their own ids/extras. See the crate docs for the rules.
///
/// With the default policy the result passes [`satisfies`](crate::satisfies) for `caps`,
/// still passes `Library::validate` if the input did, and is a fixed point:
/// `fit(&fit(x).0) == (fit(x).0, vec![])`.
pub fn fit(lib: &Library, caps: &Capabilities, policy: &FitPolicy) -> (Library, Vec<Loss>) {
    let mut sink = Sink::default();
    let mut out = Library {
        tracks: lib.tracks.clone(),
        playlists: Vec::new(),
        source: lib.source.clone(),
        extras: lib.extras.clone(),
    };
    for t in &mut out.tracks {
        fit_track(t, caps, policy, &mut sink);
    }
    out.playlists = fit_playlists(lib, caps, policy, &mut sink);
    (out, sink.finish())
}

/// Only the cue rules of [`fit`]. For a source that is about to be merged into an existing
/// library, so that its memory cues get hot cue slots (`promote-memory-cues`) and the
/// library's own cues do not.
pub fn fit_cues_only(
    lib: &Library,
    caps: &Capabilities,
    policy: &FitPolicy,
) -> (Library, Vec<Loss>) {
    let mut sink = Sink::default();
    let mut out = lib.clone();
    for t in &mut out.tracks {
        fit_cues(t, caps, policy, &mut sink);
    }
    (out, sink.finish())
}

fn fit_track(t: &mut Track, caps: &Capabilities, policy: &FitPolicy, sink: &mut Sink) {
    if !caps.rating && t.rating.take().is_some() {
        sink.field("rating", 1, "format stores no ratings");
    }
    if !caps.play_count && t.play_count.take().is_some() {
        sink.field("play count", 1, "format stores no play counts");
    }
    fit_track_color(t, caps, policy, sink);
    fit_grid(t, caps, sink);
    fit_cues(t, caps, policy, sink);
}

/// How colours are fitted for a [`ColorSupport`].
pub(crate) enum ColorTarget {
    /// Any RGB is fine.
    Keep,
    /// No colours.
    Drop,
    /// Map to the nearest entry.
    Palette(&'static [Rgb]),
}

/// The fitting action for a colour support level (an empty palette means no colours).
pub(crate) fn color_target(cs: ColorSupport) -> ColorTarget {
    match cs {
        ColorSupport::None => ColorTarget::Drop,
        ColorSupport::Rgb => ColorTarget::Keep,
        ColorSupport::Palette([]) => ColorTarget::Drop,
        ColorSupport::Palette(p) => ColorTarget::Palette(p),
    }
}

/// Nearest palette colour and its CIE76 ΔE from `c` (`palette` must be non-empty).
pub(crate) fn fit_rgb(c: Rgb, palette: &[Rgb]) -> (Rgb, f64) {
    let p = palette[nearest(c, palette)];
    (p, c.lab_distance_sq(p).sqrt())
}

fn fit_track_color(t: &mut Track, caps: &Capabilities, policy: &FitPolicy, sink: &mut Sink) {
    let Some(color) = &mut t.color else { return };
    match color_target(caps.track_colors) {
        ColorTarget::Keep => {}
        ColorTarget::Drop => {
            t.color = None;
            sink.field("track color", 1, "format stores no track colours");
        }
        ColorTarget::Palette(palette) => {
            let old = color.rgb;
            let (new, de) = fit_rgb(old, palette);
            if new != old {
                color.rgb = new;
                // The name described the old colour.
                color.name = None;
            }
            if de > policy.color_report_threshold {
                sink.track(
                    t.id,
                    LossKind::ColorApproximated,
                    format!("track colour {old} mapped to {new} (ΔE {de:.1})"),
                );
            }
        }
    }
}

fn fit_grid(t: &mut Track, caps: &Capabilities, sink: &mut Sink) {
    let Some(grid) = &t.grid else { return };
    match caps.grid {
        GridSupport::Variable => {}
        GridSupport::VariableFromDownbeat => {
            let new = grid.from_first_downbeat();
            if new != *grid {
                // Beats before the new start stay where they were: the target extends the
                // grid backwards at the first marker's tempo.
                sink.track(
                    t.id,
                    LossKind::GridSimplified,
                    format!(
                        "grid starts at the first downbeat ({}); bars are counted from there",
                        fmt_pos(new.markers[0].pos)
                    ),
                );
                t.grid = Some(new);
            }
        }
        GridSupport::VariableNoBars if needs_beat_map(t, grid) => {
            let new = grid.with_bars_from_first_beat();
            if t.bpm.is_none() {
                t.bpm = Some(grid.markers[0].bpm);
            }
            if new != *grid {
                t.grid = Some(new);
                sink.track(
                    t.id,
                    LossKind::GridSimplified,
                    "positions in the bar dropped; beats and tempo changes kept".to_string(),
                );
            }
        }
        GridSupport::None => {
            let bpm = grid
                .anchor_bpm()
                .map(|(_, b, _)| b)
                .filter(|b| b.is_finite() && *b > 0.0);
            t.grid = None;
            if t.bpm.is_none() {
                t.bpm = bpm;
            }
            sink.field("beat grid", 1, "format stores no beat grids (BPM kept)");
        }
        GridSupport::Constant | GridSupport::VariableNoBars => {
            let n = grid.markers.len();
            let first = grid.markers[0];
            match grid.anchor_bpm() {
                Some((anchor, bpm, lossy)) if bpm.is_finite() && bpm > 0.0 => {
                    let mut detail = None;
                    if n > 1 && lossy {
                        let end = grid_end(t, grid);
                        let drift = max_drift(grid, anchor, bpm, end);
                        detail = Some(format!(
                            "variable grid ({n} markers) reduced to {bpm:.3} BPM anchored at {}; \
                             max drift {drift:.1} ms",
                            fmt_pos(anchor)
                        ));
                    } else if first.beat_in_bar != 1 && anchor != first.pos {
                        // Constant tempo (one marker or several): the target anchors on a
                        // downbeat, so move the marker to the next one.
                        detail = Some(format!(
                            "grid marker on beat {} moved to the next downbeat at {}",
                            first.beat_in_bar,
                            fmt_pos(anchor)
                        ));
                    }
                    if let Some(d) = detail {
                        sink.track(t.id, LossKind::GridSimplified, d);
                    }
                    if n > 1 || first.beat_in_bar != 1 {
                        // Keep the first marker's tempo for a plain constant grid; the
                        // lossy average otherwise.
                        let keep = if lossy { bpm } else { first.bpm };
                        let at = if first.beat_in_bar == 1 {
                            first.pos
                        } else {
                            anchor
                        };
                        let at = if lossy { anchor } else { at };
                        t.grid = Some(BeatGrid::constant(at, keep, 1));
                    }
                    if n > 1 || t.bpm.is_none() {
                        // The format's BPM field follows the grid it will store.
                        let b = t.grid.as_ref().map_or(bpm, |g| g.markers[0].bpm);
                        t.bpm = Some(b);
                    }
                }
                _ if n > 1 => {
                    t.grid = None;
                    sink.track(
                        t.id,
                        LossKind::GridSimplified,
                        format!("unusable variable grid ({n} markers) dropped"),
                    );
                }
                _ => {}
            }
        }
    }
}

/// Whether a [`GridSupport::VariableNoBars`] target stores this grid beat by beat: the tempo
/// really changes, and the beats can be listed (sane markers, known track length).
pub(crate) fn needs_beat_map(t: &Track, grid: &BeatGrid) -> bool {
    let m = &grid.markers;
    !grid.is_constant(truelib_model::BPM_TOLERANCE)
        && m.iter()
            .all(|m| m.pos.0.is_finite() && m.bpm > 0.0 && m.beat_len() >= 1.0)
        && m.windows(2).all(|w| w[0].pos.0 < w[1].pos.0)
        && duration(t).is_some_and(|d| m.last().is_some_and(|l| l.pos.0 < d))
}

/// How far to measure grid drift: the track duration, else one beat past the last marker.
fn grid_end(t: &Track, grid: &BeatGrid) -> Ms {
    if let Some(d) = duration(t) {
        return Ms(d);
    }
    grid.markers
        .last()
        .map_or(Ms::ZERO, |m| Ms(m.pos.0 + m.beat_len().abs().min(10_000.0)))
}

/// Largest distance (ms) between a beat of `grid` and the nearest beat of the constant
/// grid `(anchor, bpm)`, over `[first marker, end)`.
pub(crate) fn max_drift(grid: &BeatGrid, anchor: Ms, bpm: f64, end: Ms) -> f64 {
    let len = 60_000.0 / bpm;
    grid.beat_positions(end)
        .into_iter()
        .map(|p| {
            let k = (p.0 - anchor.0) / len;
            (k - k.round()).abs() * len
        })
        .fold(0.0, f64::max)
}

#[cfg(test)]
mod tests {
    use super::*;
    use truelib_model::GridMarker;

    #[test]
    fn drift_is_zero_for_matching_grid() {
        let g = BeatGrid::constant(Ms(100.0), 120.0, 1);
        assert_eq!(max_drift(&g, Ms(100.0), 120.0, Ms(10_000.0)), 0.0);
    }

    #[test]
    fn drift_measures_tempo_change() {
        // 8 beats at 120 (500 ms), then 125 BPM (480 ms).
        let g = BeatGrid {
            markers: vec![
                GridMarker::new(Ms(0.0), 120.0, 1),
                GridMarker::new(Ms(4000.0), 125.0, 1),
            ],
        };
        let d = max_drift(&g, Ms(0.0), 120.0, Ms(8000.0));
        // Beat k after the change sits 20*k ms early; nearest-beat distance up to 160 ms.
        assert!(d > 100.0 && d <= 250.0, "{d}");
    }
}
