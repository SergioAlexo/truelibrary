//! Minimal reader for rekordbox analysis files (`ANLZ0000.DAT`): the beat grid (`PQTZ`) and
//! the cue list (`PCOB`).
//!
//! The layout (big-endian, tag + header length + tag length, then the body) is public
//! knowledge from the community write-ups listed in `docs/formats/rekordbox.md`; this is
//! an independent implementation.

use truelib_core::model::{BeatGrid, GridMarker, Ms};

/// One `PQTZ` entry: a beat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BeatEntry {
    /// Beat number within the bar, `1..=4`.
    pub beat: u16,
    /// Tempo times 100.
    pub tempo: u16,
    /// Position in milliseconds.
    pub time_ms: u32,
}

/// One `PCPT` entry of a `PCOB` list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CueEntry {
    /// `0` = memory cue, `n` = hot cue slot `n` (1 = A).
    pub hot_cue: u32,
    /// `true` for a loop.
    pub is_loop: bool,
    /// Start in milliseconds.
    pub start_ms: u32,
    /// Loop end in milliseconds.
    pub end_ms: Option<u32>,
}

/// What [`parse`] found in an analysis file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Anlz {
    /// Beat grid entries in file order (empty without a `PQTZ` section).
    pub beats: Vec<BeatEntry>,
    /// Cues of all `PCOB` sections (hot and memory), in file order.
    pub cues: Vec<CueEntry>,
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4)
        .map(|x| u32::from_be_bytes([x[0], x[1], x[2], x[3]]))
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|x| u16::from_be_bytes([x[0], x[1]]))
}

/// Parses an `ANLZ` file. Truncated sections are read as far as they go; a file without
/// the `PMAI` magic is an error.
pub fn parse(data: &[u8]) -> Result<Anlz, String> {
    if data.get(..4) != Some(b"PMAI") {
        return Err("not an ANLZ file (no PMAI header)".into());
    }
    let mut out = Anlz::default();
    let mut at = be32(data, 4).ok_or("truncated header")? as usize;
    while at + 12 <= data.len() {
        let tag = &data[at..at + 4];
        let len_header = be32(data, at + 4).unwrap_or(0) as usize;
        let len_tag = be32(data, at + 8).unwrap_or(0) as usize;
        if len_tag < 12 || len_header < 12 {
            break;
        }
        let end = (at + len_tag).min(data.len());
        let sec = &data[at..end];
        match tag {
            b"PQTZ" => parse_pqtz(sec, len_header, &mut out.beats),
            b"PCOB" => parse_pcob(sec, len_header, &mut out.cues),
            _ => {}
        }
        at += len_tag;
    }
    Ok(out)
}

fn parse_pqtz(sec: &[u8], header: usize, out: &mut Vec<BeatEntry>) {
    // tag, len_header, len_tag, 4 unknown, 4 unknown, entry count at 0x14, entries at 0x18.
    let Some(count) = be32(sec, 0x14) else { return };
    let start = header.max(0x18);
    for i in 0..count as usize {
        let at = start + i * 8;
        let (Some(beat), Some(tempo), Some(time)) =
            (be16(sec, at), be16(sec, at + 2), be32(sec, at + 4))
        else {
            break;
        };
        out.push(BeatEntry {
            beat,
            tempo,
            time_ms: time,
        });
    }
}

fn parse_pcob(sec: &[u8], header: usize, out: &mut Vec<CueEntry>) {
    // Header: tag, len_header, len_tag, list type u32 (0x0c), 2 bytes, count u16 (0x12).
    let Some(count) = be16(sec, 0x12) else { return };
    let mut at = header.max(0x18);
    for _ in 0..count {
        if sec.get(at..at + 4) != Some(b"PCPT") {
            break;
        }
        let len_tag = be32(sec, at + 8).unwrap_or(0) as usize;
        if len_tag < 0x24 {
            break;
        }
        let (Some(hot), Some(start)) = (be32(sec, at + 0x0c), be32(sec, at + 0x20)) else {
            break;
        };
        let is_loop = sec.get(at + 0x1c) == Some(&2);
        let end = be32(sec, at + 0x24).filter(|e| *e != u32::MAX && *e > start);
        out.push(CueEntry {
            hot_cue: hot,
            is_loop: is_loop && end.is_some(),
            start_ms: start,
            end_ms: if is_loop { end } else { None },
        });
        at += len_tag;
    }
}

/// Beats further than this (ms) from where the marker before them puts them start a new marker.
/// The file rounds every position to 1 ms, so two beats may disagree by that much anyway.
const BEAT_TOLERANCE_MS: f64 = 2.0;

/// Markers from the per-beat entries: a new marker wherever the tempo changes, the beat-in-bar
/// sequence breaks, or a beat is not where the tempo so far puts it.
///
/// The stored tempo is rounded to 0.01 BPM, which can be off by over 100 ms at the end of a
/// track. It is kept if it puts every beat of the segment within 1 ms; otherwise the tempo is
/// taken from the beats.
pub(crate) fn grid_from(beats: &[BeatEntry], to_canonical: impl Fn(f64) -> Ms) -> Option<BeatGrid> {
    struct Segment {
        first: BeatEntry,
        last: BeatEntry,
        /// Beats after the first.
        n: u32,
        /// Beat lengths that put every beat so far within the tolerance.
        len: (f64, f64),
        /// The stored tempo puts every beat so far within 1 ms.
        stored_ok: bool,
    }
    let stored_len = |b: &BeatEntry| 6_000_000.0 / f64::from(b.tempo);
    let mut segments: Vec<Segment> = Vec::new();
    for b in beats {
        if b.tempo == 0 || !(1..=4).contains(&b.beat) {
            continue;
        }
        if let Some(s) = segments.last_mut() {
            if b.time_ms <= s.last.time_ms {
                continue;
            }
            let n = s.n + 1;
            let span = f64::from(b.time_ms - s.first.time_ms);
            let len = (
                s.len.0.max((span - BEAT_TOLERANCE_MS) / f64::from(n)),
                s.len.1.min((span + BEAT_TOLERANCE_MS) / f64::from(n)),
            );
            // The tempo itself must stay close to the stored one: a first beat that is off is
            // a new marker, not a new tempo.
            let near = (span / f64::from(n) - stored_len(b)).abs() <= BEAT_TOLERANCE_MS;
            if b.tempo == s.last.tempo && b.beat == s.last.beat % 4 + 1 && len.0 <= len.1 && near {
                s.stored_ok &= (span - f64::from(n) * stored_len(b)).abs() <= 1.0;
                (s.n, s.len, s.last) = (n, len, *b);
                continue;
            }
        }
        segments.push(Segment {
            first: *b,
            last: *b,
            n: 0,
            len: (0.0, f64::INFINITY),
            stored_ok: true,
        });
    }
    let markers: Vec<GridMarker> = segments
        .iter()
        .map(|s| {
            let bpm = if s.stored_ok {
                f64::from(s.first.tempo) / 100.0
            } else {
                let mean = f64::from(s.last.time_ms - s.first.time_ms) / f64::from(s.n);
                60_000.0 / mean.clamp(s.len.0, s.len.1)
            };
            let pos = to_canonical(f64::from(s.first.time_ms));
            GridMarker::new(pos, bpm, s.first.beat as u8)
        })
        .collect();
    (!markers.is_empty()).then_some(BeatGrid { markers })
}

/// Builds a synthetic `.DAT` file (a `PQTZ` and a `PCOB` section), for tests and fixtures.
pub fn build(beats: &[BeatEntry], cues: &[CueEntry]) -> Vec<u8> {
    fn put32(v: &mut Vec<u8>, x: u32) {
        v.extend_from_slice(&x.to_be_bytes());
    }
    let mut body = Vec::new();
    if !beats.is_empty() {
        let mut s = Vec::new();
        s.extend_from_slice(b"PQTZ");
        put32(&mut s, 0x18);
        put32(&mut s, 0x18 + beats.len() as u32 * 8);
        put32(&mut s, 0);
        put32(&mut s, 0x0008_0000);
        put32(&mut s, beats.len() as u32);
        for b in beats {
            s.extend_from_slice(&b.beat.to_be_bytes());
            s.extend_from_slice(&b.tempo.to_be_bytes());
            put32(&mut s, b.time_ms);
        }
        body.extend(s);
    }
    if !cues.is_empty() {
        let mut s = Vec::new();
        s.extend_from_slice(b"PCOB");
        put32(&mut s, 0x18);
        put32(&mut s, 0x18 + cues.len() as u32 * 0x38);
        put32(&mut s, 1);
        s.extend_from_slice(&[0, 0]);
        s.extend_from_slice(&(cues.len() as u16).to_be_bytes());
        put32(&mut s, 0);
        for c in cues {
            let mut e = Vec::new();
            e.extend_from_slice(b"PCPT");
            put32(&mut e, 0x1c);
            put32(&mut e, 0x38);
            put32(&mut e, c.hot_cue);
            put32(&mut e, 4);
            put32(&mut e, 0x0001_0000);
            e.extend_from_slice(&[0, 0, 0, 0]);
            e.push(if c.is_loop { 2 } else { 1 });
            e.extend_from_slice(&[0, 0, 0]);
            put32(&mut e, c.start_ms);
            put32(&mut e, c.end_ms.unwrap_or(u32::MAX));
            e.resize(0x38, 0);
            s.extend(e);
        }
        body.extend(s);
    }
    let mut f = Vec::new();
    f.extend_from_slice(b"PMAI");
    put32(&mut f, 0x1c);
    put32(&mut f, 0x1c + body.len() as u32);
    f.resize(0x1c, 0);
    f.extend(body);
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Beats `len` ms apart from `start`, rounded to 1 ms like the file does.
    fn beats(start: f64, len: f64, n: usize, tempo: u16, first_beat: usize) -> Vec<BeatEntry> {
        (0..n)
            .map(|i| BeatEntry {
                beat: ((first_beat + i) % 4 + 1) as u16,
                tempo,
                time_ms: (start + i as f64 * len).round() as u32,
            })
            .collect()
    }

    #[test]
    fn grid_keeps_the_stored_tempo_when_the_beats_agree() {
        let g = grid_from(&beats(100.0, 468.75, 400, 12_800, 0), Ms).unwrap();
        assert_eq!(g.markers, [GridMarker::new(Ms(100.0), 128.0, 1)]);
    }

    #[test]
    fn grid_tempo_follows_the_beats_not_the_rounded_tempo() {
        // Seen in a real library: stored as 79.87 BPM, beats at 79.949 BPM.
        let len = 60_000.0 / 79.949;
        let b = beats(2974.0, len, 471, 7987, 2);
        let g = grid_from(&b, Ms).unwrap();
        assert_eq!(g.markers.len(), 1, "{:?}", g.markers);
        assert_eq!(g.markers[0].beat_in_bar, 3);
        for (p, b) in g.beat_positions(Ms(400_000.0)).iter().zip(&b) {
            assert!((p.0 - f64::from(b.time_ms)).abs() <= BEAT_TOLERANCE_MS);
        }
    }

    #[test]
    fn grid_restarted_at_the_same_tempo_gets_a_marker() {
        // Same tempo and unbroken bar count, but the beats jump by 262 ms.
        let mut b = beats(1000.0, 625.0, 16, 9600, 0);
        b.extend(beats(11_262.0, 625.0, 50, 9600, 16));
        let g = grid_from(&b, Ms).unwrap();
        assert_eq!(
            g.markers,
            [
                GridMarker::new(Ms(1000.0), 96.0, 1),
                GridMarker::new(Ms(11_262.0), 96.0, 1)
            ]
        );
    }

    #[test]
    fn round_trip_build_parse() {
        let beats = [
            BeatEntry {
                beat: 1,
                tempo: 12800,
                time_ms: 100,
            },
            BeatEntry {
                beat: 2,
                tempo: 12800,
                time_ms: 569,
            },
        ];
        let cues = [
            CueEntry {
                hot_cue: 0,
                is_loop: false,
                start_ms: 1000,
                end_ms: None,
            },
            CueEntry {
                hot_cue: 2,
                is_loop: true,
                start_ms: 2000,
                end_ms: Some(4000),
            },
        ];
        let a = parse(&build(&beats, &cues)).unwrap();
        assert_eq!(a.beats, beats);
        assert_eq!(a.cues, cues);
    }

    #[test]
    fn garbage_and_truncation() {
        assert!(parse(b"nope").is_err());
        let beats = [BeatEntry {
            beat: 1,
            tempo: 12000,
            time_ms: 0,
        }; 4];
        let full = build(&beats, &[]);
        let cut = &full[..full.len() - 4];
        let a = parse(cut).unwrap();
        assert_eq!(a.beats.len(), 3);
        assert!(parse(&full[..8]).unwrap().beats.is_empty());
    }
}
