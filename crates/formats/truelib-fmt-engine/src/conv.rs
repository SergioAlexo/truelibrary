//! Conversions between Engine's native representations and the canonical model: key
//! indices, beat grids and colours.

use crate::blob::RawMarker;
use truelib_model::{BeatGrid, GridMarker, Key, Ms, Rgb};

/// Engine key index (`0..=23`) to a key. Index `2n` is the major key `n` steps clockwise on
/// the circle of fifths from C, index `2n + 1` the relative minor.
pub(crate) fn key_from_engine(i: i64) -> Option<Key> {
    if !(0..24).contains(&i) {
        return None;
    }
    let n = (i / 2) as u8;
    let minor = i % 2 == 1;
    let major_tonic = (7 * n) % 12;
    Key::new(
        if minor {
            (major_tonic + 9) % 12
        } else {
            major_tonic
        },
        minor,
    )
}

/// Key to Engine key index.
pub(crate) fn key_to_engine(k: Key) -> i64 {
    // 7 is its own inverse modulo 12.
    let (tonic, minor) = (k.tonic % 12, k.minor);
    let major_tonic = if minor { (tonic + 3) % 12 } else { tonic };
    let n = (7 * major_tonic) % 12;
    i64::from(2 * n + u8::from(minor))
}

/// `[A, R, G, B]` to a colour; fully transparent black means "no colour".
pub(crate) fn color_from_argb(c: [u8; 4]) -> Option<Rgb> {
    if c[0] == 0 && c[1] == 0 && c[2] == 0 && c[3] == 0 {
        None
    } else {
        Some(Rgb(c[1], c[2], c[3]))
    }
}

pub(crate) fn color_to_argb(c: Option<Rgb>) -> [u8; 4] {
    match c {
        Some(Rgb(r, g, b)) => [255, r, g, b],
        None => [0; 4],
    }
}

/// Converts an Engine marker list to model markers. `to_ms` maps samples to canonical ms.
///
/// Engine stores one marker per tempo change plus a first marker (usually beat -4, before
/// the track starts) and a last one past the end; the segment between two markers gives the
/// tempo from the first of them on.
pub(crate) fn grid_from_raw(
    m: &[RawMarker],
    sample_rate: f64,
    to_ms: &dyn Fn(f64) -> Ms,
) -> Option<BeatGrid> {
    if m.len() < 2
        || m.windows(2)
            .any(|w| w[1].offset <= w[0].offset || w[1].beat <= w[0].beat)
    {
        return None;
    }
    struct Seg {
        off: f64,
        beat: i64,
        beats: i64,
        bpm: f64,
    }
    let mut segs: Vec<Seg> = m
        .windows(2)
        .map(|w| {
            let beats = w[1].beat - w[0].beat;
            Seg {
                off: w[0].offset,
                beat: w[0].beat,
                beats,
                bpm: sample_rate * 60.0 * beats as f64 / (w[1].offset - w[0].offset),
            }
        })
        .collect();
    if segs.iter().any(|s| !(s.bpm.is_finite() && s.bpm > 0.0)) {
        return None;
    }
    // Our own writer (and Engine's analysis) puts a lead-in marker before the real first one.
    if segs.len() >= 2 && segs[0].beat < 0 && (segs[0].bpm - segs[1].bpm).abs() < 1e-6 * segs[1].bpm
    {
        segs.remove(0);
    }
    // The first marker must not lie before the start of the track.
    while let Some(first) = segs.first_mut() {
        if first.off >= 0.0 {
            break;
        }
        let beat_len = sample_rate * 60.0 / first.bpm;
        let k = (-first.off / beat_len).ceil() as i64;
        if k < first.beats {
            first.off += k as f64 * beat_len;
            first.beat += k;
            first.beats -= k;
            break;
        }
        segs.remove(0);
    }
    if segs.is_empty() {
        return None;
    }
    Some(BeatGrid {
        markers: segs
            .iter()
            .map(|s| GridMarker {
                pos: to_ms(s.off),
                bpm: s.bpm,
                beat_in_bar: (s.beat.rem_euclid(4) + 1) as u8,
            })
            .collect(),
    })
}

/// Converts a model grid to Engine markers. `to_samples` maps canonical ms to samples;
/// `duration` is the track length on the canonical timeline, if known.
pub(crate) fn grid_to_raw(
    g: &BeatGrid,
    to_samples: &dyn Fn(Ms) -> f64,
    duration: Option<Ms>,
) -> Option<Vec<RawMarker>> {
    let ms = &g.markers;
    let first = ms.first()?;
    if ms.iter().any(|m| !(m.bpm.is_finite() && m.bpm > 0.0)) {
        return None;
    }
    // Beat numbers: beat 0 is a downbeat, so a marker's bar position fixes its number mod 4.
    let phase = if (1..=4).contains(&first.beat_in_bar) {
        i64::from(first.beat_in_bar) - 1
    } else {
        0
    };
    let mut out = Vec::with_capacity(ms.len() + 2);
    let mut beat = phase;
    let lead = Ms(first.pos.0 - 4.0 * first.beat_len());
    out.push((to_samples(lead), beat - 4));
    out.push((to_samples(first.pos), beat));
    for w in ms.windows(2) {
        let n = ((w[1].pos.0 - w[0].pos.0) / w[0].beat_len())
            .round()
            .max(1.0) as i64;
        beat += n;
        out.push((to_samples(w[1].pos), beat));
    }
    let last = ms.last()?;
    let len = last.beat_len();
    let n = match duration {
        Some(d) if d.0 > last.pos.0 => (((d.0 - last.pos.0) / len).ceil() as i64).max(1) + 1,
        _ => 4,
    };
    out.push((to_samples(Ms(last.pos.0 + n as f64 * len)), beat + n));
    if out.windows(2).any(|w| w[1].0 <= w[0].0) {
        return None;
    }
    let mut raw: Vec<RawMarker> = out
        .iter()
        .map(|&(offset, beat)| RawMarker {
            offset,
            beat,
            until_next: 0,
            unknown: 0,
        })
        .collect();
    for i in 0..raw.len() - 1 {
        raw[i].until_next = u32::try_from(raw[i + 1].beat - raw[i].beat).unwrap_or(0);
    }
    Some(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_match_documented_table() {
        // (engine index, tonic, minor): 0 = C major, 1 = A minor, 2 = G major, 14 = Db major,
        // 23 = D minor.
        for (i, t, minor) in [
            (0, 0, false),
            (1, 9, true),
            (2, 7, false),
            (3, 4, true),
            (14, 1, false),
            (23, 2, true),
        ] {
            assert_eq!(key_from_engine(i), Key::new(t, minor), "{i}");
        }
        for i in 0..24 {
            let k = key_from_engine(i).expect("valid");
            assert_eq!(key_to_engine(k), i);
        }
        assert_eq!(key_from_engine(24), None);
        assert_eq!(key_from_engine(-1), None);
    }

    #[test]
    fn grid_round_trip_and_lead_in() {
        let g = BeatGrid {
            markers: vec![
                GridMarker::new(Ms(1234.5), 128.0, 3),
                GridMarker::new(Ms(1234.5 + 16.0 * 60000.0 / 128.0), 140.0, 3),
            ],
        };
        let sr = 44100.0;
        let to_s = |m: Ms| m.0 * sr / 1000.0;
        let raw = grid_to_raw(&g, &to_s, Some(Ms(120_000.0))).expect("raw");
        assert_eq!(raw.len(), 4);
        assert_eq!(raw[0].beat, 2 - 4);
        let back = grid_from_raw(&raw, sr, &|s| Ms(s / sr * 1000.0)).expect("grid");
        assert_eq!(back.markers.len(), 2);
        for (a, b) in g.markers.iter().zip(&back.markers) {
            assert!(a.pos.approx_eq(b.pos, 0.001));
            assert!((a.bpm - b.bpm).abs() < 1e-6);
            assert_eq!(a.beat_in_bar, b.beat_in_bar);
        }
    }

    #[test]
    fn engine_style_two_marker_grid_starts_inside_the_track() {
        // 120 BPM at 44.1 kHz: a beat is 22050 samples. First marker at beat -4.
        let raw = [
            RawMarker {
                offset: -50_000.0,
                beat: -4,
                until_next: 64,
                unknown: 0,
            },
            RawMarker {
                offset: -50_000.0 + 64.0 * 22050.0,
                beat: 60,
                until_next: 0,
                unknown: 0,
            },
        ];
        let g = grid_from_raw(&raw, 44100.0, &|s| Ms(s / 44.1)).expect("grid");
        assert_eq!(g.markers.len(), 1);
        let m = g.markers[0];
        assert!(m.pos.0 >= 0.0);
        assert!((m.bpm - 120.0).abs() < 1e-9);
        // Beat -4 shifted by 3 beats is beat -1, the last beat of a bar.
        assert_eq!(m.beat_in_bar, 4);
        assert!(grid_from_raw(&raw[..1], 44100.0, &|s| Ms(s)).is_none());
    }
}
