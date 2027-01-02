//! Codecs for the per-file Serato tag payloads (the bodies of the ID3 `GEOB` frames, and
//! of the equivalent Vorbis comments / MP4 freeform atoms).
//!
//! Each codec has `decode` and `encode`; `encode(decode(x))` reproduces the *meaning* of `x`
//! (T20 reuses the encoders to write tags). Layouts follow the public write-ups of
//! Holzhaus/serato-tags (MIT); see `docs/formats/serato.md` for what is verified.
//!
//! * [`Markers2`]: hot cues, saved loops, track colour, BPM lock.
//! * [`BeatGridTag`]: `Serato BeatGrid`.
//! * [`Autotags`]: BPM / auto gain / gain.
//! * [`LegacyMarkers`]: `Serato Markers_` (decode only).
//! * [`unwrap_container`]: the Vorbis / MP4 wrapper around a payload.

use base64::engine::general_purpose::{GeneralPurpose, NO_PAD_INDIFFERENT};
use base64::{alphabet, Engine};
use truelib_model::Rgb;

/// A tag payload could not be decoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodecError(pub String);

impl std::fmt::Display for CodecError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CodecError {}

fn err<T>(msg: impl Into<String>) -> Result<T, CodecError> {
    Err(CodecError(msg.into()))
}

/// Base64 engine that accepts padded or unpadded input and non-canonical trailing bits.
fn b64() -> GeneralPurpose {
    GeneralPurpose::new(
        &alphabet::STANDARD,
        NO_PAD_INDIFFERENT.with_decode_allow_trailing_bits(true),
    )
}

/// Decodes Serato's quirky base64: ASCII whitespace and NUL bytes are ignored, padding is
/// optional, and a length of `4n + 1` characters (Serato cuts the final `A==` off) is
/// completed with `A`.
pub fn decode_serato_base64(text: &[u8]) -> Result<Vec<u8>, CodecError> {
    let mut clean: Vec<u8> = text
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace() && *b != 0)
        .collect();
    while clean.last() == Some(&b'=') {
        clean.pop();
    }
    if clean.len() % 4 == 1 {
        clean.push(b'A');
    }
    b64()
        .decode(&clean)
        .map_err(|e| CodecError(format!("invalid base64: {e}")))
}

/// Encodes with standard base64 without padding, broken into lines of 72 characters (the
/// way Serato lays out `Markers2`; unverified against a real file, see the docs).
pub fn encode_serato_base64(data: &[u8]) -> String {
    let flat = base64::engine::general_purpose::STANDARD_NO_PAD.encode(data);
    let mut out = String::with_capacity(flat.len() + flat.len() / 72 + 1);
    for (i, chunk) in flat.as_bytes().chunks(72).enumerate() {
        if i > 0 {
            out.push('\n');
        }
        // base64 output is ASCII, so this cannot fail.
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
    }
    out
}

/// Strips the container Vorbis comments and MP4 atoms put around a payload
/// (`mime \0 filename \0 description \0 data`, the GEOB layout without the encoding byte).
/// Input that does not start with a MIME type is returned unchanged.
pub fn unwrap_container(bytes: &[u8]) -> Vec<u8> {
    if bytes.starts_with(b"application/") || bytes.starts_with(b"text/") {
        let mut pos = 0;
        for _ in 0..3 {
            match bytes[pos..].iter().position(|b| *b == 0) {
                Some(i) => pos += i + 1,
                None => return bytes.to_vec(),
            }
        }
        return bytes[pos..].to_vec();
    }
    bytes.to_vec()
}

/// Wraps a payload the way Vorbis comments store it (inverse of [`unwrap_container`]).
pub fn wrap_container(description: &str, data: &[u8]) -> Vec<u8> {
    let mut out = b"application/octet-stream\0\0".to_vec();
    out.extend_from_slice(description.as_bytes());
    out.push(0);
    out.extend_from_slice(data);
    out
}

fn rgb(b: &[u8]) -> Rgb {
    Rgb(b[0], b[1], b[2])
}

/// One entry of `Serato Markers2`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Marker2Entry {
    /// Hot cue.
    Cue {
        /// Slot, `0..`.
        index: u8,
        /// Position in milliseconds.
        pos_ms: u32,
        /// Colour.
        color: Rgb,
        /// Name (empty = none).
        name: String,
    },
    /// Saved loop.
    Loop {
        /// Slot, `0..`.
        index: u8,
        /// Start in milliseconds.
        start_ms: u32,
        /// End in milliseconds.
        end_ms: u32,
        /// Colour.
        color: Rgb,
        /// Locked against editing.
        locked: bool,
        /// Name (empty = none).
        name: String,
    },
    /// Track colour.
    Color(Rgb),
    /// BPM lock.
    BpmLock(bool),
    /// Anything else (`FLIP`, ...), kept verbatim.
    Unknown {
        /// Entry name.
        name: String,
        /// Raw payload.
        data: Vec<u8>,
    },
}

/// Size of the smallest `Serato Markers2` body Serato writes.
const MARKERS2_MIN_LEN: usize = 470;

/// `Serato Markers2`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Markers2 {
    /// Entries in file order.
    pub entries: Vec<Marker2Entry>,
}

fn cstr(data: &[u8]) -> String {
    let end = data.iter().position(|b| *b == 0).unwrap_or(data.len());
    String::from_utf8_lossy(&data[..end]).into_owned()
}

impl Markers2 {
    /// Decodes a GEOB body: `01 01` followed by the base64 text.
    pub fn decode(geob: &[u8]) -> Result<Markers2, CodecError> {
        if geob.len() < 2 || geob[0] != 1 || geob[1] != 1 {
            return err("Markers2: missing 01 01 header");
        }
        let raw = decode_serato_base64(&geob[2..])?;
        if raw.len() < 2 || raw[0] != 1 || raw[1] != 1 {
            return err("Markers2: missing 01 01 header inside the base64 data");
        }
        let mut entries = Vec::new();
        let mut pos = 2usize;
        while pos < raw.len() {
            let Some(nl) = raw[pos..].iter().position(|b| *b == 0) else {
                break;
            };
            if nl == 0 {
                break; // empty name terminates the list
            }
            let name = String::from_utf8_lossy(&raw[pos..pos + nl]).into_owned();
            pos += nl + 1;
            if raw.len() < pos + 4 {
                return err(format!("Markers2: truncated entry {name}"));
            }
            let len =
                u32::from_be_bytes([raw[pos], raw[pos + 1], raw[pos + 2], raw[pos + 3]]) as usize;
            pos += 4;
            let Some(end) = pos.checked_add(len).filter(|e| *e <= raw.len()) else {
                return err(format!("Markers2: truncated payload of {name}"));
            };
            entries.push(Self::decode_entry(&name, &raw[pos..end]));
            pos = end;
        }
        Ok(Markers2 { entries })
    }

    fn decode_entry(name: &str, p: &[u8]) -> Marker2Entry {
        let u32_at = |i: usize| u32::from_be_bytes([p[i], p[i + 1], p[i + 2], p[i + 3]]);
        let unknown = || Marker2Entry::Unknown {
            name: name.to_string(),
            data: p.to_vec(),
        };
        match name {
            "CUE" if p.len() >= 12 => Marker2Entry::Cue {
                index: p[1],
                pos_ms: u32_at(2),
                color: rgb(&p[7..10]),
                name: cstr(&p[12..]),
            },
            "LOOP" if p.len() >= 20 => Marker2Entry::Loop {
                index: p[1],
                start_ms: u32_at(2),
                end_ms: u32_at(6),
                color: rgb(&p[15..18]),
                locked: p[19] != 0,
                name: cstr(&p[20..]),
            },
            "COLOR" if p.len() == 4 => Marker2Entry::Color(rgb(&p[1..4])),
            "BPMLOCK" if p.len() == 1 => Marker2Entry::BpmLock(p[0] != 0),
            _ => unknown(),
        }
    }

    /// Encodes to a GEOB body.
    pub fn encode(&self) -> Vec<u8> {
        let mut raw = vec![1u8, 1];
        for e in &self.entries {
            let (name, payload): (&str, Vec<u8>) = match e {
                Marker2Entry::Cue {
                    index,
                    pos_ms,
                    color,
                    name,
                } => {
                    let mut p = vec![0, *index];
                    p.extend_from_slice(&pos_ms.to_be_bytes());
                    p.push(0);
                    p.extend_from_slice(&[color.0, color.1, color.2]);
                    p.extend_from_slice(&[0, 0]);
                    p.extend_from_slice(name.as_bytes());
                    p.push(0);
                    ("CUE", p)
                }
                Marker2Entry::Loop {
                    index,
                    start_ms,
                    end_ms,
                    color,
                    locked,
                    name,
                } => {
                    let mut p = vec![0, *index];
                    p.extend_from_slice(&start_ms.to_be_bytes());
                    p.extend_from_slice(&end_ms.to_be_bytes());
                    p.extend_from_slice(&[0xFF; 4]);
                    p.extend_from_slice(&[0, color.0, color.1, color.2]);
                    p.push(0);
                    p.push(u8::from(*locked));
                    p.extend_from_slice(name.as_bytes());
                    p.push(0);
                    ("LOOP", p)
                }
                Marker2Entry::Color(c) => ("COLOR", vec![0, c.0, c.1, c.2]),
                Marker2Entry::BpmLock(b) => ("BPMLOCK", vec![u8::from(*b)]),
                Marker2Entry::Unknown { name, data } => (name.as_str(), data.clone()),
            };
            raw.extend_from_slice(name.as_bytes());
            raw.push(0);
            raw.extend_from_slice(
                &u32::try_from(payload.len())
                    .unwrap_or(u32::MAX)
                    .to_be_bytes(),
            );
            raw.extend_from_slice(&payload);
        }
        raw.push(0);
        let mut out = vec![1u8, 1];
        out.extend_from_slice(encode_serato_base64(&raw).as_bytes());
        // Serato fills short tags up with NUL bytes (seen in files written by DJ Lite 5.2).
        if out.len() < MARKERS2_MIN_LEN {
            out.resize(MARKERS2_MIN_LEN, 0);
        }
        out
    }
}

/// A non-terminal beat grid marker.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridSegment {
    /// Position of the marker in seconds.
    pub pos_secs: f32,
    /// Number of beats from this marker to the next one.
    pub beats_to_next: u32,
}

/// `Serato BeatGrid`.
#[derive(Debug, Clone, PartialEq)]
pub struct BeatGridTag {
    /// Non-terminal markers.
    pub segments: Vec<GridSegment>,
    /// Terminal marker: `(position in seconds, bpm)`.
    pub terminal: Option<(f32, f32)>,
    /// The unknown footer byte (usually 0).
    pub footer: u8,
}

impl BeatGridTag {
    /// Decodes a GEOB body (`01 00`, count, markers, footer).
    pub fn decode(d: &[u8]) -> Result<BeatGridTag, CodecError> {
        if d.len() < 6 || d[0] != 1 || d[1] != 0 {
            return err("BeatGrid: bad header");
        }
        let count = u32::from_be_bytes([d[2], d[3], d[4], d[5]]) as usize;
        let need = count
            .checked_mul(8)
            .and_then(|n| n.checked_add(6))
            .filter(|n| *n <= d.len());
        let Some(need) = need else {
            return err(format!(
                "BeatGrid: {count} markers do not fit in the payload"
            ));
        };
        let f32_at = |i: usize| f32::from_be_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]]);
        let mut segments = Vec::new();
        let mut terminal = None;
        for k in 0..count {
            let o = 6 + k * 8;
            if k + 1 == count {
                terminal = Some((f32_at(o), f32_at(o + 4)));
            } else {
                segments.push(GridSegment {
                    pos_secs: f32_at(o),
                    beats_to_next: u32::from_be_bytes([d[o + 4], d[o + 5], d[o + 6], d[o + 7]]),
                });
            }
        }
        Ok(BeatGridTag {
            segments,
            terminal,
            footer: d.get(need).copied().unwrap_or(0),
        })
    }

    /// Encodes to a GEOB body.
    pub fn encode(&self) -> Vec<u8> {
        let count = self.segments.len() + usize::from(self.terminal.is_some());
        let mut out = vec![1u8, 0];
        out.extend_from_slice(&u32::try_from(count).unwrap_or(u32::MAX).to_be_bytes());
        for s in &self.segments {
            out.extend_from_slice(&s.pos_secs.to_be_bytes());
            out.extend_from_slice(&s.beats_to_next.to_be_bytes());
        }
        if let Some((pos, bpm)) = self.terminal {
            out.extend_from_slice(&pos.to_be_bytes());
            out.extend_from_slice(&bpm.to_be_bytes());
        }
        out.push(self.footer);
        out
    }
}

/// `Serato Autotags`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Autotags {
    /// BPM (two decimals in the file).
    pub bpm: f64,
    /// Auto gain (three decimals).
    pub auto_gain: f64,
    /// Gain in dB (three decimals).
    pub gain_db: f64,
}

impl Autotags {
    /// Decodes a GEOB body (`01 01`, three NUL-terminated ASCII numbers).
    pub fn decode(d: &[u8]) -> Result<Autotags, CodecError> {
        if d.len() < 2 || d[0] != 1 || d[1] != 1 {
            return err("Autotags: bad header");
        }
        let mut parts = d[2..].split(|b| *b == 0);
        let mut num = |what: &str| -> Result<f64, CodecError> {
            let s = parts
                .next()
                .map(|p| String::from_utf8_lossy(p).into_owned())
                .unwrap_or_default();
            s.trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or_else(|| CodecError(format!("Autotags: bad {what} {s:?}")))
        };
        Ok(Autotags {
            bpm: num("bpm")?,
            auto_gain: num("auto gain")?,
            gain_db: num("gain")?,
        })
    }

    /// Encodes to a GEOB body.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![1u8, 1];
        for s in [
            format!("{:.2}", self.bpm),
            format!("{:.3}", self.auto_gain),
            format!("{:.3}", self.gain_db),
        ] {
            out.extend_from_slice(s.as_bytes());
            out.push(0);
        }
        out
    }
}

/// Decodes Serato's 7-bit-per-byte 32 bit integers (legacy `Markers_`).
pub fn serato32_decode(b: [u8; 4]) -> u32 {
    (u32::from(b[0] & 0x7F) << 21)
        | (u32::from(b[1] & 0x7F) << 14)
        | (u32::from(b[2] & 0x7F) << 7)
        | u32::from(b[3] & 0x7F)
}

/// Inverse of [`serato32_decode`] (values above 2^28 are truncated).
pub fn serato32_encode(v: u32) -> [u8; 4] {
    [
        ((v >> 21) & 0x7F) as u8,
        ((v >> 14) & 0x7F) as u8,
        ((v >> 7) & 0x7F) as u8,
        (v & 0x7F) as u8,
    ]
}

/// One entry of the legacy `Serato Markers_` tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyEntry {
    /// Start in milliseconds (`None` = unset, `7F 7F 7F 7F`).
    pub start_ms: Option<u32>,
    /// End in milliseconds (loops only).
    pub end_ms: Option<u32>,
    /// Colour.
    pub color: Rgb,
    /// Entry type: 0 = invalid/unused, 1 = cue, 3 = loop.
    pub kind: u8,
    /// Locked.
    pub locked: bool,
}

/// Legacy `Serato Markers_` (decode only): `02 05`, entry count, 22-byte entries, track colour.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyMarkers {
    /// Entries (unused slots included, in slot order).
    pub entries: Vec<LegacyEntry>,
    /// Track colour (the 4 bytes after the entries).
    pub track_color: Option<Rgb>,
}

impl LegacyMarkers {
    const ENTRY: usize = 22;

    /// Decodes a GEOB body. Layout (UNVERIFIED against a real file, from public write-ups):
    /// `start[4] 00 end[4] 00 00 7F 7F 7F 7F 7F color[4] type locked`, positions and colours
    /// in [`serato32_decode`] encoding.
    pub fn decode(d: &[u8]) -> Result<LegacyMarkers, CodecError> {
        if d.len() < 6 || d[0] != 2 || d[1] != 5 {
            return err("Markers_: bad header");
        }
        let count = u32::from_be_bytes([d[2], d[3], d[4], d[5]]) as usize;
        let end = count
            .checked_mul(Self::ENTRY)
            .and_then(|n| n.checked_add(6))
            .filter(|n| *n <= d.len());
        let Some(end) = end else {
            return err(format!(
                "Markers_: {count} entries do not fit in the payload"
            ));
        };
        let pos = |b: &[u8]| {
            let v = [b[0], b[1], b[2], b[3]];
            (v != [0x7F; 4]).then(|| serato32_decode(v))
        };
        let color = |b: &[u8]| {
            let v = serato32_decode([b[0], b[1], b[2], b[3]]);
            Rgb::from_u32(v)
        };
        let mut entries = Vec::new();
        for k in 0..count {
            let e = &d[6 + k * Self::ENTRY..6 + (k + 1) * Self::ENTRY];
            entries.push(LegacyEntry {
                start_ms: pos(&e[0..4]),
                end_ms: pos(&e[5..9]),
                color: color(&e[16..20]),
                kind: e[20],
                locked: e[21] != 0,
            });
        }
        let track_color = d.get(end..end + 4).filter(|b| b != &[0x7F; 4]).map(color);
        Ok(LegacyMarkers {
            entries,
            track_color,
        })
    }

    /// Test helper: builds a payload (the inverse of [`LegacyMarkers::decode`]).
    pub fn encode(&self) -> Vec<u8> {
        let mut out = vec![2u8, 5];
        out.extend_from_slice(
            &u32::try_from(self.entries.len())
                .unwrap_or(u32::MAX)
                .to_be_bytes(),
        );
        let pos = |p: Option<u32>| p.map_or([0x7F; 4], serato32_encode);
        for e in &self.entries {
            out.extend_from_slice(&pos(e.start_ms));
            out.push(0);
            out.extend_from_slice(&pos(e.end_ms));
            out.push(0);
            out.extend_from_slice(&[0, 0x7F, 0x7F, 0x7F, 0x7F, 0x7F]);
            out.extend_from_slice(&serato32_encode(e.color.to_u32()));
            out.push(e.kind);
            out.push(u8::from(e.locked));
        }
        out.extend_from_slice(
            &self
                .track_color
                .map_or([0x7F; 4], |c| serato32_encode(c.to_u32())),
        );
        out
    }
}
