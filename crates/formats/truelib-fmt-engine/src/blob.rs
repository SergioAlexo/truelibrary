//! Codecs for the binary performance blobs stored by Engine (`trackData`, `beatData`,
//! `quickCues`, `loops`).
//!
//! Layout (see `docs/formats/engine.md`): every blob is a 4-byte big-endian *uncompressed
//! length* followed by a zlib stream (Qt's `qCompress`); some writers store a blob raw, so
//! [`unpack`] accepts both. Positions are **samples** at the track's sample rate. The byte
//! order of the numbers differs between sources, so decoders try the expected order first
//! and the other one second, and accept the first whose values are plausible.

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::io::{Read, Write};

/// Largest number of markers accepted from a blob (sanity bound).
const MAX_ITEMS: u64 = 100_000;

/// Largest decompressed size accepted (sanity bound against corrupt streams).
const MAX_UNPACKED: u64 = 64 * 1024 * 1024;

/// Decompresses a blob: `u32 BE length` + zlib, or the raw bytes if no zlib stream follows.
pub fn unpack(data: &[u8]) -> Vec<u8> {
    if data.len() > 6 && data[4] == 0x78 {
        let mut out = Vec::new();
        let mut dec = ZlibDecoder::new(&data[4..]).take(MAX_UNPACKED);
        if dec.read_to_end(&mut out).is_ok() && !out.is_empty() {
            return out;
        }
    }
    data.to_vec()
}

/// Compresses a blob in Qt `qCompress` form.
pub fn pack(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() / 2 + 16);
    // Blobs are tiny; saturate instead of failing for an absurd size.
    let len = u32::try_from(raw.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_be_bytes());
    let mut enc = ZlibEncoder::new(out, Compression::default());
    // Writing into a Vec cannot fail.
    let _ = enc.write_all(raw);
    enc.finish().unwrap_or_default()
}

struct Rd<'a> {
    b: &'a [u8],
    p: usize,
    be: bool,
}

impl<'a> Rd<'a> {
    fn new(b: &'a [u8], be: bool) -> Self {
        Rd { b, p: 0, be }
    }
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.p.checked_add(n)?;
        let s = self.b.get(self.p..end)?;
        self.p = end;
        Some(s)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|s| s[0])
    }
    fn arr<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }
    fn u32(&mut self) -> Option<u32> {
        let a = self.arr::<4>()?;
        Some(if self.be {
            u32::from_be_bytes(a)
        } else {
            u32::from_le_bytes(a)
        })
    }
    fn u64(&mut self) -> Option<u64> {
        let a = self.arr::<8>()?;
        Some(if self.be {
            u64::from_be_bytes(a)
        } else {
            u64::from_le_bytes(a)
        })
    }
    fn i64(&mut self) -> Option<i64> {
        self.u64().map(|v| v as i64)
    }
    fn f64(&mut self) -> Option<f64> {
        self.u64().map(f64::from_bits)
    }
    fn label(&mut self) -> Option<String> {
        let n = usize::from(self.u8()?);
        Some(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
}

fn plausible(v: f64) -> bool {
    v.is_finite() && v.abs() < 1e13
}

/// Runs `f` with the preferred byte order, then with the other one.
fn either<T>(prefer_be: bool, f: impl Fn(bool) -> Option<T>) -> Option<T> {
    f(prefer_be).or_else(|| f(!prefer_be))
}

/// Decoded `trackData`.
#[derive(Debug, Clone, PartialEq)]
pub struct TrackData {
    /// Sample rate in Hz.
    pub sample_rate: f64,
    /// Length in samples.
    pub samples: i64,
    /// Average loudness `0..=1`.
    pub loudness: f64,
    /// Engine key index, `-1` if unset.
    pub key: i32,
}

/// Decodes `trackData`.
pub fn decode_track_data(blob: &[u8]) -> Option<TrackData> {
    let raw = unpack(blob);
    either(true, |be| {
        let mut r = Rd::new(&raw, be);
        let sample_rate = r.f64()?;
        let samples = r.i64()?;
        if !(1.0..=1e7).contains(&sample_rate) || !(0..1 << 50).contains(&samples) {
            return None;
        }
        let loudness = r.f64().filter(|v| plausible(*v)).unwrap_or(0.0);
        let key = r.u32().map_or(-1, |k| k as i32);
        Some(TrackData {
            sample_rate,
            samples,
            loudness,
            key,
        })
    })
}

/// Encodes `trackData` (big-endian).
pub fn encode_track_data(t: &TrackData) -> Vec<u8> {
    let mut v = Vec::with_capacity(28);
    v.extend_from_slice(&t.sample_rate.to_be_bytes());
    v.extend_from_slice(&t.samples.to_be_bytes());
    v.extend_from_slice(&t.loudness.to_be_bytes());
    v.extend_from_slice(&(t.key as u32).to_be_bytes());
    pack(&v)
}

/// One beat grid marker as stored.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RawMarker {
    /// Position in samples.
    pub offset: f64,
    /// Beat number (the first marker of a grid is usually beat -4).
    pub beat: i64,
    /// Beats until the next marker (0 for the last).
    pub until_next: u32,
    /// Undocumented field.
    pub unknown: u32,
}

/// Decoded `beatData`.
#[derive(Debug, Clone, PartialEq)]
pub struct BeatData {
    /// Sample rate in Hz.
    pub sample_rate: f64,
    /// Track length in samples.
    pub samples: f64,
    /// "Beat data set" flag.
    pub flag: u8,
    /// Grid as analysed.
    pub default_grid: Vec<RawMarker>,
    /// Grid as adjusted by the user.
    pub adjusted_grid: Vec<RawMarker>,
}

fn read_grid(r: &mut Rd<'_>) -> Option<Vec<RawMarker>> {
    let n = r.u64()?;
    if n > MAX_ITEMS {
        return None;
    }
    let mut v = Vec::new();
    for _ in 0..n {
        let m = RawMarker {
            offset: r.f64()?,
            beat: r.i64()?,
            until_next: r.u32()?,
            unknown: r.u32()?,
        };
        if !plausible(m.offset) || m.beat.unsigned_abs() > 1 << 40 {
            return None;
        }
        v.push(m);
    }
    Some(v)
}

/// Decodes `beatData`.
pub fn decode_beat_data(blob: &[u8]) -> Option<BeatData> {
    let raw = unpack(blob);
    // The header is big-endian; the marker section is little-endian (tried first) or
    // big-endian.
    either(false, |marker_be| {
        let mut h = Rd::new(&raw, true);
        let sample_rate = h.f64()?;
        let samples = h.f64()?;
        let flag = h.u8()?;
        if !(1.0..=1e7).contains(&sample_rate) || !plausible(samples) {
            return None;
        }
        let mut r = Rd::new(&raw, marker_be);
        r.p = h.p;
        let default_grid = read_grid(&mut r)?;
        let adjusted_grid = read_grid(&mut r).unwrap_or_default();
        Some(BeatData {
            sample_rate,
            samples,
            flag,
            default_grid,
            adjusted_grid,
        })
    })
}

/// Encodes `beatData`.
pub fn encode_beat_data(b: &BeatData) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&b.sample_rate.to_be_bytes());
    v.extend_from_slice(&b.samples.to_be_bytes());
    v.push(b.flag);
    for g in [&b.default_grid, &b.adjusted_grid] {
        v.extend_from_slice(&(g.len() as u64).to_le_bytes());
        for m in g.iter() {
            v.extend_from_slice(&m.offset.to_le_bytes());
            v.extend_from_slice(&m.beat.to_le_bytes());
            v.extend_from_slice(&m.until_next.to_le_bytes());
            v.extend_from_slice(&m.unknown.to_le_bytes());
        }
    }
    pack(&v)
}

/// One of the eight hot cue slots.
#[derive(Debug, Clone, PartialEq)]
pub struct RawCue {
    /// Label (empty = none).
    pub label: String,
    /// Position in samples, `-1` = unset.
    pub pos: f64,
    /// Colour as `[A, R, G, B]`.
    pub color: [u8; 4],
}

impl RawCue {
    /// An unset slot.
    pub fn unset() -> RawCue {
        RawCue {
            label: String::new(),
            pos: -1.0,
            color: [0; 4],
        }
    }
    /// `true` if the slot holds a cue.
    pub fn is_set(&self) -> bool {
        self.pos >= 0.0
    }
}

/// Decoded `quickCues`.
#[derive(Debug, Clone, PartialEq)]
pub struct QuickCues {
    /// Slots (normally 8).
    pub cues: Vec<RawCue>,
    /// Main (load) cue in samples, `-1` unset.
    pub main: f64,
    /// Main cue was moved by the user.
    pub main_overridden: bool,
    /// Auto-detected main cue in samples.
    pub default_main: f64,
}

/// Decodes `quickCues`.
pub fn decode_quick_cues(blob: &[u8]) -> Option<QuickCues> {
    let raw = unpack(blob);
    either(true, |be| {
        let mut r = Rd::new(&raw, be);
        let n = r.u64()?;
        if n > 256 {
            return None;
        }
        let mut cues = Vec::new();
        for _ in 0..n {
            let label = r.label()?;
            let pos = r.f64()?;
            let color = r.arr::<4>()?;
            if !plausible(pos) {
                return None;
            }
            cues.push(RawCue { label, pos, color });
        }
        let main = r.f64().filter(|v| plausible(*v)).unwrap_or(-1.0);
        let main_overridden = r.u8().unwrap_or(0) != 0;
        let default_main = r.f64().filter(|v| plausible(*v)).unwrap_or(-1.0);
        Some(QuickCues {
            cues,
            main,
            main_overridden,
            default_main,
        })
    })
}

/// Encodes `quickCues` (big-endian), padding or truncating to 8 slots.
pub fn encode_quick_cues(q: &QuickCues) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&8u64.to_be_bytes());
    let unset = RawCue::unset();
    for i in 0..8 {
        let c = q.cues.get(i).unwrap_or(&unset);
        put_label(&mut v, &c.label);
        v.extend_from_slice(&c.pos.to_be_bytes());
        v.extend_from_slice(&c.color);
    }
    v.extend_from_slice(&q.main.to_be_bytes());
    v.push(u8::from(q.main_overridden));
    v.extend_from_slice(&q.default_main.to_be_bytes());
    pack(&v)
}

fn put_label(v: &mut Vec<u8>, label: &str) {
    let mut end = label.len().min(255);
    while !label.is_char_boundary(end) {
        end -= 1;
    }
    // `end <= 255` by construction.
    v.push(end as u8);
    v.extend_from_slice(&label.as_bytes()[..end]);
}

/// One saved loop slot.
#[derive(Debug, Clone, PartialEq)]
pub struct RawLoop {
    /// Label.
    pub label: String,
    /// Start in samples, `-1` unset.
    pub start: f64,
    /// End in samples, `-1` unset.
    pub end: f64,
    /// Start is set.
    pub start_set: bool,
    /// End is set.
    pub end_set: bool,
    /// Colour `[A, R, G, B]`.
    pub color: [u8; 4],
}

impl RawLoop {
    /// An unset slot.
    pub fn unset() -> RawLoop {
        RawLoop {
            label: String::new(),
            start: -1.0,
            end: -1.0,
            start_set: false,
            end_set: false,
            color: [0; 4],
        }
    }
    /// `true` if the slot holds a usable loop.
    pub fn is_set(&self) -> bool {
        self.start_set && self.end_set && self.start >= 0.0 && self.end > self.start
    }
}

/// Decodes `loops`.
pub fn decode_loops(blob: &[u8]) -> Option<Vec<RawLoop>> {
    let raw = unpack(blob);
    either(false, |be| {
        let mut r = Rd::new(&raw, be);
        let n = r.u64()?;
        if n > 256 {
            return None;
        }
        let mut v = Vec::new();
        for _ in 0..n {
            let label = r.label()?;
            let start = r.f64()?;
            let end = r.f64()?;
            let start_set = r.u8()? != 0;
            let end_set = r.u8()? != 0;
            let color = r.arr::<4>()?;
            if !plausible(start) || !plausible(end) {
                return None;
            }
            v.push(RawLoop {
                label,
                start,
                end,
                start_set,
                end_set,
                color,
            });
        }
        Some(v)
    })
}

/// Encodes `loops` (little-endian), padding to 8 slots.
pub fn encode_loops(loops: &[RawLoop]) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&8u64.to_le_bytes());
    let unset = RawLoop::unset();
    for i in 0..8 {
        let l = loops.get(i).unwrap_or(&unset);
        put_label(&mut v, &l.label);
        v.extend_from_slice(&l.start.to_le_bytes());
        v.extend_from_slice(&l.end.to_le_bytes());
        v.push(u8::from(l.start_set));
        v.push(u8::from(l.end_set));
        v.extend_from_slice(&l.color);
    }
    pack(&v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_unpack_and_raw_passthrough() {
        let data = b"hello hello hello hello".to_vec();
        assert_eq!(unpack(&pack(&data)), data);
        assert_eq!(unpack(&data), data);
        assert!(unpack(&[]).is_empty());
    }

    #[test]
    fn track_data_round_trip_and_garbage() {
        let t = TrackData {
            sample_rate: 44100.0,
            samples: 1_234_567,
            loudness: 0.5,
            key: 7,
        };
        assert_eq!(decode_track_data(&encode_track_data(&t)), Some(t));
        assert_eq!(decode_track_data(&[1, 2, 3]), None);
        assert_eq!(decode_track_data(&[0xff; 40]), None);
    }

    #[test]
    fn beat_data_round_trip_both_endians() {
        let m = |o: f64, b: i64, n: u32| RawMarker {
            offset: o,
            beat: b,
            until_next: n,
            unknown: 0,
        };
        let b = BeatData {
            sample_rate: 48000.0,
            samples: 1e6,
            flag: 1,
            default_grid: vec![m(-100.5, -4, 8), m(900.25, 4, 0)],
            adjusted_grid: vec![m(-100.5, -4, 8), m(900.25, 4, 0)],
        };
        assert_eq!(decode_beat_data(&encode_beat_data(&b)), Some(b.clone()));
        // The same content with big-endian markers is accepted too.
        let mut v = Vec::new();
        v.extend_from_slice(&b.sample_rate.to_be_bytes());
        v.extend_from_slice(&b.samples.to_be_bytes());
        v.push(1);
        for g in [&b.default_grid, &b.adjusted_grid] {
            v.extend_from_slice(&(g.len() as u64).to_be_bytes());
            for x in g.iter() {
                v.extend_from_slice(&x.offset.to_be_bytes());
                v.extend_from_slice(&x.beat.to_be_bytes());
                v.extend_from_slice(&x.until_next.to_be_bytes());
                v.extend_from_slice(&x.unknown.to_be_bytes());
            }
        }
        assert_eq!(decode_beat_data(&v), Some(b));
        assert_eq!(decode_beat_data(&[0; 5]), None);
    }

    #[test]
    fn cues_and_loops_round_trip() {
        let mut q = QuickCues {
            cues: vec![RawCue::unset(); 8],
            main: 100.0,
            main_overridden: true,
            default_main: 50.0,
        };
        q.cues[2] = RawCue {
            label: "Drop \u{fc}".into(),
            pos: 44100.0,
            color: [255, 1, 2, 3],
        };
        assert_eq!(decode_quick_cues(&encode_quick_cues(&q)), Some(q));
        let mut l = vec![RawLoop::unset(); 8];
        l[5] = RawLoop {
            label: "L".into(),
            start: 10.0,
            end: 20.0,
            start_set: true,
            end_set: true,
            color: [255, 9, 8, 7],
        };
        assert!(l[5].is_set());
        assert_eq!(decode_loops(&encode_loops(&l)), Some(l));
        assert_eq!(decode_quick_cues(&[1]), None);
        assert_eq!(decode_loops(&[9; 3]), None);
    }
}
