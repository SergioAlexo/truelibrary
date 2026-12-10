//! ISO base media (MP4/M4A) box parsing for AAC/ALAC: sample rate, channels, duration and the
//! AAC priming/remainder from `iTunSMPB` or the edit list.
//!
//! Written from ISO/IEC 14496-12 (box layouts of `mvhd`, `mdhd`, `hdlr`, `stsd`, `elst`) and
//! Apple's published description of the `iTunSMPB` gapless-info string.

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Seek, SeekFrom};

/// Largest `moov` box we are willing to load into memory.
const MAX_MOOV: u64 = 64 * 1024 * 1024;

/// Where the AAC priming/remainder came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AacDelaySource {
    /// The iTunes `iTunSMPB` freeform tag.
    ITunSmpb,
    /// The first non-empty edit of the audio track's edit list (`elst` media time).
    EditList,
}

/// Gapless information of an AAC file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AacInfo {
    /// Priming (encoder delay) in samples, typically 2112.
    pub priming: Option<u32>,
    /// Remainder (end padding) in samples.
    pub remainder: Option<u32>,
    /// Number of real (gapless) samples, from `iTunSMPB`.
    pub original_samples: Option<u64>,
    /// Where `priming` came from.
    pub source: Option<AacDelaySource>,
}

/// What the MP4 boxes say about the first audio track.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Mp4Parse {
    /// Sample entry four-cc (`mp4a`, `alac`, ...).
    pub sample_entry: Option<[u8; 4]>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u8>,
    /// Duration in seconds (gapless when gapless info is present).
    pub duration_secs: Option<f64>,
    pub aac: Option<AacInfo>,
}

#[derive(Debug, Default)]
struct TrackData {
    is_audio: bool,
    media_timescale: Option<u32>,
    media_duration: Option<u64>,
    sample_entry: Option<[u8; 4]>,
    channels: Option<u16>,
    entry_rate: Option<u32>,
    /// (segment duration in movie timescale, media time in media timescale).
    first_edit: Option<(u64, i64)>,
}

fn be_u16(b: &[u8], at: usize) -> Option<u16> {
    let s = b.get(at..at + 2)?;
    Some(u16::from_be_bytes([s[0], s[1]]))
}
fn be_u32(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at + 4)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}
fn be_u64(b: &[u8], at: usize) -> Option<u64> {
    let s = b.get(at..at + 8)?;
    let mut a = [0u8; 8];
    a.copy_from_slice(s);
    Some(u64::from_be_bytes(a))
}

/// Iterates the boxes inside `data`: yields `(type, payload)`. Stops at the first malformed box.
fn boxes(data: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut p = 0usize;
    while p + 8 <= data.len() {
        let Some(size32) = be_u32(data, p) else { break };
        let mut typ = [0u8; 4];
        typ.copy_from_slice(&data[p + 4..p + 8]);
        let (header, size) = match size32 {
            0 => (8usize, (data.len() - p) as u64),
            1 => match be_u64(data, p + 8) {
                Some(s) => (16, s),
                None => break,
            },
            s => (8, u64::from(s)),
        };
        let Ok(size) = usize::try_from(size) else {
            break;
        };
        if size < header || p + size > data.len() {
            break;
        }
        out.push((typ, &data[p + header..p + size]));
        p += size;
    }
    out
}

/// `(timescale, duration)` of an `mvhd`/`mdhd` payload.
fn header_times(p: &[u8]) -> Option<(u32, u64)> {
    match p.first()? {
        0 => Some((be_u32(p, 12)?, u64::from(be_u32(p, 16)?))),
        1 => Some((be_u32(p, 20)?, be_u64(p, 24)?)),
        _ => None,
    }
}

fn parse_elst(p: &[u8]) -> Option<(u64, i64)> {
    let version = *p.first()?;
    let count = be_u32(p, 4)?;
    let mut at = 8;
    for _ in 0..count {
        let (seg, media, len) = if version == 1 {
            (be_u64(p, at)?, be_u64(p, at + 8)? as i64, 20)
        } else {
            (
                u64::from(be_u32(p, at)?),
                i64::from(be_u32(p, at + 4)? as i32),
                12,
            )
        };
        if media >= 0 {
            return Some((seg, media));
        }
        at += len;
    }
    None
}

fn parse_stsd(p: &[u8], t: &mut TrackData) {
    // version/flags (4) + entry_count (4), then the first sample entry box.
    let Some(&(typ, entry)) = boxes(p.get(8..).unwrap_or_default()).first() else {
        return;
    };
    t.sample_entry = Some(typ);
    // SampleEntry: reserved(6) + data_reference_index(2); AudioSampleEntry: reserved(8),
    // channelcount(2), samplesize(2), pre_defined(2), reserved(2), samplerate(16.16).
    t.channels = be_u16(entry, 16);
    t.entry_rate = be_u32(entry, 24).map(|r| r >> 16);
}

fn walk_trak(data: &[u8], t: &mut TrackData) {
    for (typ, p) in boxes(data) {
        match &typ {
            b"edts" => {
                for (ct, cp) in boxes(p) {
                    if &ct == b"elst" {
                        t.first_edit = parse_elst(cp);
                    }
                }
            }
            b"mdia" | b"minf" | b"stbl" => walk_trak(p, t),
            b"mdhd" => {
                if let Some((ts, d)) = header_times(p) {
                    t.media_timescale = Some(ts);
                    t.media_duration = Some(d);
                }
            }
            b"hdlr" => t.is_audio = p.get(8..12) == Some(b"soun".as_slice()),
            b"stsd" => parse_stsd(p, t),
            _ => {}
        }
    }
}

/// Payload of a `meta` box without its version/flags (QuickTime-style `meta` has none).
fn meta_children(p: &[u8]) -> &[u8] {
    if p.get(4..8) == Some(b"hdlr".as_slice()) {
        p
    } else {
        p.get(4..).unwrap_or_default()
    }
}

/// Finds the `iTunSMPB` value in an `ilst` payload.
fn find_itunsmpb(ilst: &[u8]) -> Option<String> {
    for (typ, item) in boxes(ilst) {
        if &typ != b"----" {
            continue;
        }
        let mut name = None;
        let mut value = None;
        for (ct, cp) in boxes(item) {
            match &ct {
                b"name" => name = cp.get(4..).map(|s| String::from_utf8_lossy(s).into_owned()),
                b"data" => value = cp.get(8..).map(|s| String::from_utf8_lossy(s).into_owned()),
                _ => {}
            }
        }
        if name.as_deref() == Some("iTunSMPB") {
            return value;
        }
    }
    None
}

fn find_itunsmpb_in_udta(udta: &[u8]) -> Option<String> {
    for (typ, p) in boxes(udta) {
        if &typ == b"meta" {
            for (ct, cp) in boxes(meta_children(p)) {
                if &ct == b"ilst" {
                    if let Some(v) = find_itunsmpb(cp) {
                        return Some(v);
                    }
                }
            }
        }
    }
    None
}

/// Parses `" 00000000 00000840 000001CA 00000000003F31F6 ..."` into
/// `(priming, remainder, original sample count)`.
pub(crate) fn parse_itunsmpb(s: &str) -> Option<(u32, u32, u64)> {
    let f: Vec<&str> = s.split_whitespace().collect();
    let priming = u32::from_str_radix(f.get(1)?, 16).ok()?;
    let remainder = u32::from_str_radix(f.get(2)?, 16).ok()?;
    let count = u64::from_str_radix(f.get(3)?, 16).ok()?;
    Some((priming, remainder, count))
}

/// Parses the boxes of a `moov` payload.
pub(crate) fn parse_moov(moov: &[u8]) -> Mp4Parse {
    let mut movie_timescale = None;
    let mut track: Option<TrackData> = None;
    let mut smpb = None;
    for (typ, p) in boxes(moov) {
        match &typ {
            b"mvhd" => movie_timescale = header_times(p).map(|(ts, _)| ts),
            b"trak" if track.is_none() => {
                let mut t = TrackData::default();
                walk_trak(p, &mut t);
                if t.is_audio {
                    track = Some(t);
                }
            }
            b"udta" => smpb = smpb.or_else(|| find_itunsmpb_in_udta(p)),
            b"meta" => {
                for (ct, cp) in boxes(meta_children(p)) {
                    if &ct == b"ilst" {
                        smpb = smpb.or_else(|| find_itunsmpb(cp));
                    }
                }
            }
            _ => {}
        }
    }
    let Some(t) = track else {
        return Mp4Parse::default();
    };
    let sample_rate = t.entry_rate.filter(|&r| r > 0).or(t.media_timescale);
    let is_aac = t.sample_entry == Some(*b"mp4a");
    let mut out = Mp4Parse {
        sample_entry: t.sample_entry,
        sample_rate,
        channels: t.channels.and_then(|c| u8::try_from(c).ok()),
        duration_secs: None,
        aac: None,
    };
    let smpb = smpb.as_deref().and_then(parse_itunsmpb);
    if is_aac {
        let mut aac = AacInfo {
            priming: None,
            remainder: None,
            original_samples: None,
            source: None,
        };
        if let Some((pr, rem, count)) = smpb {
            aac.priming = Some(pr);
            aac.remainder = Some(rem);
            aac.original_samples = (count > 0).then_some(count);
            aac.source = Some(AacDelaySource::ITunSmpb);
        } else if let Some((_, media)) = t.first_edit.filter(|&(_, m)| m > 0) {
            aac.priming = u32::try_from(media).ok();
            aac.source = Some(AacDelaySource::EditList);
        }
        out.aac = Some(aac);
    }
    // Duration, best source first.
    let smpb_dur = smpb
        .filter(|&(_, _, c)| c > 0)
        .zip(sample_rate)
        .map(|((_, _, c), sr)| c as f64 / f64::from(sr));
    let edit_dur = t
        .first_edit
        .filter(|&(seg, _)| seg > 0)
        .zip(movie_timescale.filter(|&ts| ts > 0))
        .map(|((seg, _), ts)| seg as f64 / f64::from(ts));
    let media_dur = t
        .media_duration
        .zip(t.media_timescale.filter(|&ts| ts > 0))
        .map(|(d, ts)| {
            let prime = if is_aac {
                out.aac.as_ref().and_then(|a| a.priming).unwrap_or(0)
            } else {
                0
            };
            d.saturating_sub(u64::from(prime)) as f64 / f64::from(ts)
        });
    out.duration_secs = smpb_dur.or(edit_dur).or(media_dur);
    out
}

/// Reads the top-level boxes of a stream and parses `moov`. `None` if there is no `moov`.
pub(crate) fn parse_mp4<R: Read + Seek>(r: &mut R, len: u64) -> io::Result<Option<Mp4Parse>> {
    let mut pos = 0u64;
    while pos + 8 <= len {
        r.seek(SeekFrom::Start(pos))?;
        let mut h = [0u8; 16];
        r.read_exact(&mut h[..8])?;
        let size32 = u32::from_be_bytes([h[0], h[1], h[2], h[3]]);
        let (header, size) = match size32 {
            0 => (8u64, len - pos),
            1 => {
                r.read_exact(&mut h[8..16])?;
                let mut a = [0u8; 8];
                a.copy_from_slice(&h[8..16]);
                (16, u64::from_be_bytes(a))
            }
            s => (8, u64::from(s)),
        };
        if size < header {
            return Ok(None);
        }
        if &h[4..8] == b"moov" {
            let body = size - header;
            if body > MAX_MOOV {
                return Ok(None);
            }
            let mut moov = vec![0u8; body as usize];
            r.seek(SeekFrom::Start(pos + header))?;
            r.read_exact(&mut moov)?;
            return Ok(Some(parse_moov(&moov)));
        }
        pos += size;
    }
    Ok(None)
}

/// `true` if the stream starts with an `ftyp` box.
pub(crate) fn sniff(head: &[u8]) -> bool {
    head.get(4..8) == Some(b"ftyp".as_slice())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn itunsmpb_fields() {
        let s = " 00000000 00000840 000001CA 00000000003F31F6 00000000 00000000";
        assert_eq!(parse_itunsmpb(s), Some((0x840, 0x1CA, 0x3F31F6)));
        assert_eq!(parse_itunsmpb("garbage"), None);
    }

    #[test]
    fn malformed_boxes_stop_cleanly() {
        assert!(boxes(&[0, 0, 0, 4, b'a', b'b', b'c', b'd']).is_empty());
        assert!(boxes(&[0, 0, 1, 0, b'a', b'b', b'c', b'd']).is_empty());
        assert_eq!(parse_moov(&[1, 2, 3]), Mp4Parse::default());
    }
}
