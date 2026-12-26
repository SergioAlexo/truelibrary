//! Cue sections of the device analysis files: `PCO2` (`.EXT`, names, colours) and the
//! active-loop mark of `PCOB` (`.DAT`). The beat grid and the plain cue list come from
//! [`crate::db::anlz`].
//!
//! Layout, big-endian, as rekordbox 7 writes it for devices: a `PCO2` section is the
//! 12-byte section header, `u32` list type (`1` hot, `0` memory), `u16` entry count, 2 bytes
//! padding, then `PCP2` entries: tag, `u32` header length (0x10), `u32` entry length,
//! `u32` hot cue number (0 = memory cue, 1 = A), `u8` type (1 cue, 2 loop), 3 bytes, `u32`
//! start ms, `u32` end ms (`0xFFFFFFFF` = none), `u8` memory-cue colour (0 none, 1..8 =
//! rekordbox's eight colours), 7 bytes, `u16` loop beats numerator and denominator,
//! `u32` comment byte length, the comment (UTF-16BE, NUL-terminated), then four colour bytes
//! `code, r, g, b` of a hot cue and padding.

/// One `PCP2` entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pcp2 {
    /// `0` = memory cue, `n` = hot cue slot `n` (1 = A).
    pub hot_cue: u32,
    pub is_loop: bool,
    pub start_ms: u32,
    pub end_ms: Option<u32>,
    /// Memory-cue colour, `1..=8`.
    pub memory_color: Option<u8>,
    pub comment: String,
    /// Hot cue colour code (`0` = none or green).
    pub color_code: u8,
    pub color_bytes: [u8; 3],
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// All `PCP2` entries of all `PCO2` sections of an `.EXT` file. Truncated entries end the
/// list; a file without `PMAI` gives nothing.
pub(crate) fn parse_pco2(data: &[u8]) -> Vec<Pcp2> {
    let mut out = Vec::new();
    if data.get(..4) != Some(b"PMAI") {
        return out;
    }
    let mut at = be32(data, 4).unwrap_or(u32::MAX) as usize;
    while at.checked_add(12).is_some_and(|e| e <= data.len()) {
        let (Some(header), Some(len)) = (be32(data, at + 4), be32(data, at + 8)) else {
            break;
        };
        let (header, len) = (header as usize, len as usize);
        if len < 12 || header < 12 {
            break;
        }
        let end = at.saturating_add(len).min(data.len());
        if &data[at..at + 4] == b"PCO2" {
            entries(&data[at..end], header, &mut out);
        }
        at = at.saturating_add(len);
    }
    out
}

fn entries(sec: &[u8], header: usize, out: &mut Vec<Pcp2>) {
    let Some(count) = sec
        .get(0x10..0x12)
        .map(|b| u16::from_be_bytes([b[0], b[1]]))
    else {
        return;
    };
    let mut at = header.max(0x14);
    for _ in 0..count {
        if sec.get(at..at + 4) != Some(b"PCP2") {
            break;
        }
        let Some(len) = be32(sec, at + 8).map(|l| l as usize) else {
            break;
        };
        let Some(e) = at.checked_add(len).and_then(|end| sec.get(at..end)) else {
            break;
        };
        if let Some(p) = entry(e) {
            out.push(p);
        }
        if len < 0x2c {
            break;
        }
        at += len;
    }
}

fn entry(e: &[u8]) -> Option<Pcp2> {
    let hot_cue = be32(e, 0x0c)?;
    let is_loop = *e.get(0x10)? == 2;
    let start_ms = be32(e, 0x14)?;
    let end = be32(e, 0x18)?;
    let memory_color = e.get(0x1c).copied().filter(|c| (1..=8).contains(c));
    let clen = be32(e, 0x28)? as usize;
    let cbytes = e.get(0x2c..0x2c_usize.checked_add(clen)?)?;
    let units: Vec<u16> = cbytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_be_bytes(*c))
        .take_while(|u| *u != 0)
        .collect();
    let comment = String::from_utf16_lossy(&units);
    let c = 0x2c + clen;
    let (color_code, color_bytes) = match e.get(c..c + 4) {
        Some(&[code, r, g, b]) => (code, [r, g, b]),
        _ => (0, [0; 3]),
    };
    Some(Pcp2 {
        hot_cue,
        is_loop,
        start_ms,
        end_ms: (end != u32::MAX && end > start_ms).then_some(end),
        memory_color,
        comment,
        color_code,
        color_bytes,
    })
}

/// Start positions (ms) of the `PCPT` entries a `.DAT` marks as the active loop (status 4).
pub(crate) fn active_loop_starts(data: &[u8]) -> Vec<u32> {
    let mut out = Vec::new();
    if data.get(..4) != Some(b"PMAI") {
        return out;
    }
    let mut at = be32(data, 4).unwrap_or(u32::MAX) as usize;
    while at.checked_add(12).is_some_and(|e| e <= data.len()) {
        let (Some(header), Some(len)) = (be32(data, at + 4), be32(data, at + 8)) else {
            break;
        };
        let (header, len) = (header as usize, len as usize);
        if len < 12 || header < 12 {
            break;
        }
        let end = at.saturating_add(len).min(data.len());
        if &data[at..at + 4] == b"PCOB" {
            let sec = &data[at..end];
            let count = sec
                .get(0x12..0x14)
                .map_or(0, |b| u16::from_be_bytes([b[0], b[1]]));
            let mut p = header.max(0x18);
            for _ in 0..count {
                if sec.get(p..p + 4) != Some(b"PCPT") {
                    break;
                }
                let plen = be32(sec, p + 8).unwrap_or(0) as usize;
                if plen < 0x24 {
                    break;
                }
                if be32(sec, p + 0x10) == Some(4) {
                    if let Some(s) = be32(sec, p + 0x20) {
                        out.push(s);
                    }
                }
                p += plen;
            }
        }
        at = at.saturating_add(len);
    }
    out
}
