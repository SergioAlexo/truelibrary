//! Beat grids: tempo markers and the helpers formats need to convert between marker-based,
//! anchor+BPM and beat-list representations.

use crate::{approx_eq, Ms, BPM_TOLERANCE, TIMING_TOLERANCE_MS};
use serde::{Deserialize, Serialize};

/// Two consecutive beat intervals within this many milliseconds belong to the same tempo
/// segment in [`BeatGrid::from_beats`].
pub const FROM_BEATS_TOLERANCE_MS: f64 = 0.5;

/// A beat closer than this (ms) to the next marker is treated as that marker's beat.
const SEGMENT_EPS_MS: f64 = 0.5;

/// See [`BeatGrid::same_beats`]: a little more than one MP3 frame.
pub const START_BEATS_MS: f64 = 30.0;

/// Smallest beat length (ms) the helpers iterate over; guards against absurd BPM values.
const MIN_BEAT_LEN_MS: f64 = 1.0;

/// A tempo marker: from `pos` on, beats are `60000 / bpm` ms apart until the next marker.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GridMarker {
    /// Position of the beat this marker sits on.
    pub pos: Ms,
    /// Tempo from this marker on.
    pub bpm: f64,
    /// Position of this beat in its bar, `1..=4` (1 = downbeat). 4/4 is assumed.
    pub beat_in_bar: u8,
}

impl GridMarker {
    /// A marker.
    pub fn new(pos: Ms, bpm: f64, beat_in_bar: u8) -> GridMarker {
        GridMarker {
            pos,
            bpm,
            beat_in_bar,
        }
    }

    /// Beat length in ms (`60000 / bpm`).
    pub fn beat_len(&self) -> f64 {
        60_000.0 / self.bpm
    }

    /// Beat length if it is usable for iteration (finite and >= 1 ms).
    fn usable_beat_len(&self) -> Option<f64> {
        let len = self.beat_len();
        (len.is_finite() && len >= MIN_BEAT_LEN_MS).then_some(len)
    }

    /// `beat_in_bar` as `0..=3`, treating out-of-range values as a downbeat.
    fn bar_phase(&self) -> i64 {
        if (1..=4).contains(&self.beat_in_bar) {
            i64::from(self.beat_in_bar) - 1
        } else {
            0
        }
    }
}

/// A beat grid: one or more [`GridMarker`]s, sorted by position, non-empty.
///
/// A constant-tempo track has one marker. Formats with only "anchor + BPM" use
/// [`BeatGrid::anchor_bpm`]; formats storing every beat use [`BeatGrid::beat_positions`] and
/// [`BeatGrid::from_beats`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BeatGrid {
    /// Markers, sorted by `pos`.
    pub markers: Vec<GridMarker>,
}

impl BeatGrid {
    /// A constant grid with a single marker.
    pub fn constant(pos: Ms, bpm: f64, beat_in_bar: u8) -> BeatGrid {
        BeatGrid {
            markers: vec![GridMarker::new(pos, bpm, beat_in_bar)],
        }
    }

    /// `true` if every marker has the first marker's BPM (within `bpm_tol`) and lies on the
    /// beat lattice of the marker before it (within [`TIMING_TOLERANCE_MS`]), i.e. the grid
    /// could be expressed by its first marker alone. An empty grid is constant.
    pub fn is_constant(&self, bpm_tol: f64) -> bool {
        let Some(first) = self.markers.first() else {
            return true;
        };
        self.markers.windows(2).all(|w| {
            let len = w[0].beat_len();
            let d = w[1].pos.0 - w[0].pos.0;
            let k = (d / len).round();
            approx_eq(w[1].bpm, first.bpm, bpm_tol) && approx_eq(d, k * len, TIMING_TOLERANCE_MS)
        })
    }

    /// Single anchor + tempo for formats that cannot store variable grids:
    /// `(first downbeat, bpm, lossy)`.
    ///
    /// The anchor is the first downbeat at or after the first marker (4/4 assumed). For a
    /// constant grid (see [`BeatGrid::is_constant`] with [`BPM_TOLERANCE`]) the BPM is the
    /// first marker's and `lossy` is `false`. Otherwise the BPM is the average tempo between
    /// the first and last marker (beats / time) and `lossy` is `true`. `None` for an empty
    /// grid.
    pub fn anchor_bpm(&self) -> Option<(Ms, f64, bool)> {
        let first = self.markers.first()?;
        let len = first.beat_len();
        let beats_to_downbeat = (4 - first.bar_phase()) % 4;
        let anchor = Ms(first.pos.0 + beats_to_downbeat as f64 * len);
        if self.is_constant(BPM_TOLERANCE) {
            return Some((anchor, first.bpm, false));
        }
        let mut beats = 0.0;
        for w in self.markers.windows(2) {
            beats += (w[1].pos.0 - w[0].pos.0) / w[0].beat_len();
        }
        let span = self.markers.last().map_or(0.0, |l| l.pos.0) - first.pos.0;
        let bpm = if span > 0.0 && beats.is_finite() {
            beats * 60_000.0 / span
        } else {
            first.bpm
        };
        Some((anchor, bpm, true))
    }

    /// Every beat from the first marker up to (excluding) `duration`.
    ///
    /// Each marker's segment runs until the next marker; a beat within 0.5 ms before the next
    /// marker is dropped in favour of the marker itself. Segments with a beat length under
    /// 1 ms or a non-finite BPM produce no beats.
    pub fn beat_positions(&self, duration: Ms) -> Vec<Ms> {
        let mut out = Vec::new();
        for (i, m) in self.markers.iter().enumerate() {
            let Some(len) = m.usable_beat_len() else {
                continue;
            };
            let seg_end = match self.markers.get(i + 1) {
                Some(next) => (next.pos.0 - SEGMENT_EPS_MS).min(duration.0),
                None => duration.0,
            };
            let mut j = 0u64;
            loop {
                let p = m.pos.0 + j as f64 * len;
                if p >= seg_end {
                    break;
                }
                out.push(Ms(p));
                j += 1;
            }
        }
        out
    }

    /// The same grid with the first marker as a downbeat and the bar positions of the later
    /// markers counted from it, which is all a format without bar positions gives back.
    pub fn with_bars_from_first_beat(&self) -> BeatGrid {
        let mut g = self.clone();
        let mut phase = 0i64;
        for i in 0..g.markers.len() {
            g.markers[i].beat_in_bar = phase as u8 + 1; // 0..=3
            if let (Some(next), Some(len)) =
                (self.markers.get(i + 1), self.markers[i].usable_beat_len())
            {
                let beats = ((next.pos.0 - SEGMENT_EPS_MS - g.markers[i].pos.0) / len).ceil();
                phase = (phase + beats.max(0.0) as i64) % 4;
            }
        }
        g
    }

    /// The same beats, starting at the first downbeat at or after the first marker (4/4
    /// assumed), with the bar positions of later markers counted from there. For formats whose
    /// first marker is always a downbeat. Markers before that downbeat are dropped.
    pub fn from_first_downbeat(&self) -> BeatGrid {
        let mut g = self.clone();
        let mut missing = g.markers.first().map_or(0, |m| (4 - m.bar_phase()) % 4);
        while missing > 0 {
            let Some(len) = g.markers[0].usable_beat_len() else {
                break;
            };
            let start = g.markers[0].pos.0;
            if let Some(next) = g.markers.get(1) {
                let beats = ((next.pos.0 - SEGMENT_EPS_MS - start) / len)
                    .ceil()
                    .max(0.0) as i64;
                if beats <= missing {
                    missing -= beats;
                    g.markers.remove(0);
                    continue;
                }
            }
            g.markers[0].pos.0 = start + missing as f64 * len;
            missing = 0;
        }
        g.with_bars_from_first_beat()
    }

    /// `true` if `other` has a beat within `tol` ms of every beat of this grid up to `duration`,
    /// and no others in between. Markers and bar positions are not compared. Beats in the first
    /// [`START_BEATS_MS`] may be missing from `other`: a format may not store positions before
    /// its own start of the file.
    pub fn same_beats(&self, other: &BeatGrid, duration: Ms, tol: f64) -> bool {
        let a = self.beat_positions(duration);
        let Some(last) = a.last() else {
            return self.markers.is_empty() == other.markers.is_empty();
        };
        let b = other.beat_positions(Ms(last.0 + tol));
        let Some(first) = b.first() else {
            return false;
        };
        let skip = a
            .iter()
            .take_while(|p| p.0 < START_BEATS_MS && p.0 < first.0 - tol)
            .count();
        a.len() - skip == b.len() && a[skip..].iter().zip(&b).all(|(x, y)| x.approx_eq(*y, tol))
    }

    /// Builds a grid from a list of beat positions, assuming the first beat is a downbeat.
    /// See [`BeatGrid::from_beats_with_phase`].
    pub fn from_beats(beats: &[Ms]) -> Option<BeatGrid> {
        BeatGrid::from_beats_with_phase(beats, 1)
    }

    /// Builds a grid from beat positions, collapsing runs of equal spacing (within
    /// [`FROM_BEATS_TOLERANCE_MS`] of the run's mean interval) into one marker each.
    /// `first_beat_in_bar` (`1..=4`) is the bar position of `beats[0]`; later markers'
    /// bar positions are counted from it.
    ///
    /// `None` if there are fewer than two beats or the positions are not strictly
    /// increasing (a tempo needs at least one interval).
    pub fn from_beats_with_phase(beats: &[Ms], first_beat_in_bar: u8) -> Option<BeatGrid> {
        if beats.len() < 2 || beats.windows(2).any(|w| w[1].0 <= w[0].0) {
            return None;
        }
        let mut markers = Vec::new();
        let mut phase = GridMarker::new(Ms::ZERO, 0.0, first_beat_in_bar).bar_phase();
        let mut s = 0;
        while s + 1 < beats.len() {
            let mut e = s + 1;
            let mut mean = beats[e].0 - beats[s].0;
            // Beat lengths that keep every beat of the run within the tolerance. Without this a
            // small tempo change would be averaged away and the beats in between would drift.
            let mut lo = mean - FROM_BEATS_TOLERANCE_MS;
            let mut hi = mean + FROM_BEATS_TOLERANCE_MS;
            while e + 1 < beats.len()
                && approx_eq(beats[e + 1].0 - beats[e].0, mean, FROM_BEATS_TOLERANCE_MS)
            {
                let (n, span) = ((e + 1 - s) as f64, beats[e + 1].0 - beats[s].0);
                let new_lo = lo.max((span - FROM_BEATS_TOLERANCE_MS) / n);
                let new_hi = hi.min((span + FROM_BEATS_TOLERANCE_MS) / n);
                if new_lo > new_hi {
                    break;
                }
                (lo, hi) = (new_lo, new_hi);
                e += 1;
                mean = span / n;
            }
            let mean = mean.clamp(lo, hi);
            // phase is 0..=3, so the cast cannot truncate.
            markers.push(GridMarker::new(beats[s], 60_000.0 / mean, phase as u8 + 1));
            phase = (phase + (e - s) as i64) % 4;
            s = e;
        }
        Some(BeatGrid { markers })
    }

    /// The downbeat (beat 1 of a bar) at or before `pos`. Before the first marker the first
    /// marker's tempo is extrapolated backwards. `None` for an empty grid or a marker with an
    /// unusable BPM.
    pub fn downbeat_at_or_before(&self, pos: Ms) -> Option<Ms> {
        if self.markers.is_empty() {
            return None;
        }
        let mut s = self
            .markers
            .iter()
            .rposition(|m| m.pos.0 <= pos.0)
            .unwrap_or(0);
        let mut target = pos.0;
        loop {
            let m = &self.markers[s];
            let len = m.usable_beat_len()?;
            // Small epsilon so a position exactly on a beat is not floored to the beat before.
            let j = ((target - m.pos.0) / len + 1e-6).floor() as i64;
            let jd = j - (m.bar_phase() + j).rem_euclid(4);
            if jd >= 0 || s == 0 {
                return Some(Ms(m.pos.0 + jd as f64 * len));
            }
            // The bar started in the previous segment: continue from its last beat.
            let prev = &self.markers[s - 1];
            let plen = prev.usable_beat_len()?;
            let last = ((m.pos.0 - SEGMENT_EPS_MS - prev.pos.0) / plen).ceil() - 1.0;
            target = prev.pos.0 + last.max(0.0) * plen;
            s -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arb::arb_grid;
    use proptest::prelude::*;

    fn grid_approx_eq(a: &BeatGrid, b: &BeatGrid) -> bool {
        a.markers.len() == b.markers.len()
            && a.markers.iter().zip(&b.markers).all(|(x, y)| {
                x.pos.approx_eq(y.pos, 1e-6)
                    && approx_eq(x.bpm, y.bpm, 1e-6)
                    && x.beat_in_bar == y.beat_in_bar
            })
    }

    #[test]
    fn constant_grid() {
        let g = BeatGrid::constant(Ms(100.0), 120.0, 1);
        assert!(g.is_constant(BPM_TOLERANCE));
        assert_eq!(g.anchor_bpm(), Some((Ms(100.0), 120.0, false)));
        let beats = g.beat_positions(Ms(2100.0));
        assert_eq!(beats, vec![Ms(100.0), Ms(600.0), Ms(1100.0), Ms(1600.0)]);
        assert!(grid_approx_eq(&BeatGrid::from_beats(&beats).unwrap(), &g));
        assert!(BeatGrid::default().is_constant(0.0));
        assert_eq!(BeatGrid::default().anchor_bpm(), None);
    }

    #[test]
    fn redundant_marker_is_still_constant() {
        // Second marker on the lattice with the same tempo: constant.
        let mut g = BeatGrid::constant(Ms(0.0), 120.0, 1);
        g.markers.push(GridMarker::new(Ms(4000.0), 120.0, 1));
        assert!(g.is_constant(BPM_TOLERANCE));
        // Phase shift of 100 ms: not constant.
        g.markers[1].pos = Ms(4100.0);
        assert!(!g.is_constant(BPM_TOLERANCE));
    }

    #[test]
    fn anchor_moves_to_downbeat_and_averages() {
        // First marker is beat 3: downbeat is 2 beats later.
        let g = BeatGrid::constant(Ms(0.0), 120.0, 3);
        assert_eq!(g.anchor_bpm(), Some((Ms(1000.0), 120.0, false)));
        // 8 beats at 120 (4 s) then a marker at 128: average over 4 s = 120 but lossy.
        let mut v = BeatGrid::constant(Ms(0.0), 120.0, 1);
        v.markers.push(GridMarker::new(Ms(4000.0), 128.0, 1));
        let (a, bpm, lossy) = v.anchor_bpm().unwrap();
        assert_eq!(a, Ms(0.0));
        assert!(approx_eq(bpm, 120.0, 1e-9));
        assert!(lossy);
        // Three markers: 4 beats @120 (2 s) + 8 beats @ 96 (5 s) = 12 beats / 7 s.
        let w = BeatGrid {
            markers: vec![
                GridMarker::new(Ms(0.0), 120.0, 1),
                GridMarker::new(Ms(2000.0), 96.0, 1),
                GridMarker::new(Ms(7000.0), 140.0, 1),
            ],
        };
        let (_, bpm, lossy) = w.anchor_bpm().unwrap();
        assert!(approx_eq(bpm, 12.0 * 60_000.0 / 7000.0, 1e-9));
        assert!(lossy);
    }

    #[test]
    fn variable_grid_beats_and_back() {
        let g = BeatGrid {
            markers: vec![
                GridMarker::new(Ms(50.0), 120.0, 2),
                GridMarker::new(Ms(1550.0), 100.0, 1),
            ],
        };
        let beats = g.beat_positions(Ms(3000.0));
        assert_eq!(
            beats,
            vec![
                Ms(50.0),
                Ms(550.0),
                Ms(1050.0),
                Ms(1550.0),
                Ms(2150.0),
                Ms(2750.0)
            ]
        );
        let back = BeatGrid::from_beats_with_phase(&beats, 2).unwrap();
        assert!(grid_approx_eq(&back, &g), "{back:?}");
        assert!(!g.is_constant(BPM_TOLERANCE));
    }

    #[test]
    fn from_beats_rejects_bad_input() {
        assert_eq!(BeatGrid::from_beats(&[]), None);
        assert_eq!(BeatGrid::from_beats(&[Ms(1.0)]), None);
        assert_eq!(BeatGrid::from_beats(&[Ms(1.0), Ms(1.0)]), None);
        assert_eq!(BeatGrid::from_beats(&[Ms(2.0), Ms(1.0)]), None);
    }

    #[test]
    fn from_beats_tolerates_jitter() {
        // Sample-quantised beats at 120 BPM / 44.1 kHz with +-0.02 ms jitter: one marker.
        let beats: Vec<Ms> = (0..32)
            .map(|i| Ms(i as f64 * 500.0 + if i % 2 == 0 { 0.02 } else { -0.02 }))
            .collect();
        let g = BeatGrid::from_beats(&beats).unwrap();
        assert_eq!(g.markers.len(), 1);
        assert!(approx_eq(g.markers[0].bpm, 120.0, 0.01));
    }

    #[test]
    fn from_beats_keeps_small_tempo_changes() {
        // 0.05 BPM apart: one averaged marker would be off by several ms in the middle.
        let g = BeatGrid {
            markers: vec![
                GridMarker::new(Ms(0.0), 120.0, 1),
                GridMarker::new(Ms(100_000.0), 120.05, 1),
            ],
        };
        let end = Ms(200_000.0);
        let back = BeatGrid::from_beats(&g.beat_positions(end)).unwrap();
        assert!(g.same_beats(&back, end, TIMING_TOLERANCE_MS), "{back:?}");
    }

    #[test]
    fn bars_and_beats() {
        let g = BeatGrid {
            markers: vec![
                GridMarker::new(Ms(10.0), 120.0, 3),
                GridMarker::new(Ms(1510.0), 100.0, 2),
            ],
        };
        let n = g.with_bars_from_first_beat();
        assert_eq!(
            n.markers.iter().map(|m| m.beat_in_bar).collect::<Vec<_>>(),
            [1, 4]
        );
        assert_eq!(n.with_bars_from_first_beat(), n);
        let end = Ms(10_000.0);
        assert!(g.same_beats(&n, end, 0.01));
        // The beat at 10 ms may be missing, a later one may not.
        let mut beats = g.beat_positions(end);
        beats.remove(0);
        assert!(g.same_beats(&BeatGrid::from_beats(&beats).unwrap(), end, 0.01));
        beats.remove(0);
        assert!(!g.same_beats(&BeatGrid::from_beats(&beats).unwrap(), end, 0.01));
        let mut off = g.clone();
        off.markers[1].bpm = 101.0;
        assert!(!g.same_beats(&off, end, 1.0));
    }

    #[test]
    fn downbeats() {
        let g = BeatGrid::constant(Ms(1000.0), 120.0, 1);
        assert_eq!(g.downbeat_at_or_before(Ms(1000.0)), Some(Ms(1000.0)));
        assert_eq!(g.downbeat_at_or_before(Ms(2999.0)), Some(Ms(1000.0)));
        assert_eq!(g.downbeat_at_or_before(Ms(3000.0)), Some(Ms(3000.0)));
        // Before the first marker: extrapolated backwards.
        assert_eq!(g.downbeat_at_or_before(Ms(500.0)), Some(Ms(-1000.0)));
        // First marker on beat 3: bar started 2 beats earlier.
        let g3 = BeatGrid::constant(Ms(1000.0), 120.0, 3);
        assert_eq!(g3.downbeat_at_or_before(Ms(1200.0)), Some(Ms(0.0)));
        assert_eq!(g3.downbeat_at_or_before(Ms(2000.0)), Some(Ms(2000.0)));
        // Bar spanning a tempo change. Beats: 0(1) 500(2) | 1000(3) 2000(4) 3000(1).
        let v = BeatGrid {
            markers: vec![
                GridMarker::new(Ms(0.0), 120.0, 1),
                GridMarker::new(Ms(1000.0), 60.0, 3),
            ],
        };
        assert_eq!(v.downbeat_at_or_before(Ms(2500.0)), Some(Ms(0.0)));
        assert_eq!(v.downbeat_at_or_before(Ms(999.0)), Some(Ms(0.0)));
        assert_eq!(v.downbeat_at_or_before(Ms(3100.0)), Some(Ms(3000.0)));
        assert_eq!(BeatGrid::default().downbeat_at_or_before(Ms(1.0)), None);
    }

    proptest! {
        #[test]
        fn grid_round_trip(g in arb_grid(), extra_beats in 2u32..32) {
            let last = g.markers[g.markers.len() - 1];
            let duration = Ms(last.pos.0 + (f64::from(extra_beats) + 0.5) * last.beat_len());
            let beats = g.beat_positions(duration);
            let back = BeatGrid::from_beats_with_phase(&beats, g.markers[0].beat_in_bar)
                .expect("grid has at least two beats");
            prop_assert!(grid_approx_eq(&back, &g), "{:?} != {:?}", back, g);
        }

        #[test]
        fn downbeat_is_on_a_beat_and_not_after(g in arb_grid(), t in 0.0f64..600_000.0) {
            let d = g.downbeat_at_or_before(Ms(t)).unwrap();
            prop_assert!(d.0 <= t + 1e-6);
        }
    }
}
