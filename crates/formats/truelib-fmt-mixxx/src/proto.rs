//! Minimal hand-written protobuf wire reader/writer for the beat blobs.
//!
//! Clean-room: this is a generic protobuf wire-format decoder (public protobuf encoding
//! documentation) plus the message layouts described in `docs/formats/mixxx.md`. No `.proto`
//! files or Mixxx code were used. All were checked against blobs in real databases. The decoder
//! is deliberately tolerant about number encodings.
//!
//! Layouts (all fields optional):
//!
//! ```text
//! BeatGrid  (beats_version "BeatGrid-2.0"): 1: Bpm { 1: double bpm }
//!                                           2: FramePos { 1: int32 frame }
//! BeatMap   (beats_version "BeatMap-1.0"):  1 (repeated): Beat { 1: uint32 frame }
//! KeyMap    (keys_version "KeyMap-1.0"):    1: key id, 2: key text,
//!                                           3 (repeated): key change, 4: source
//! ```

/// One field of a protobuf message.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Field<'a> {
    Varint(u64),
    Fixed64(u64),
    Bytes(&'a [u8]),
    Fixed32(u32),
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for shift in (0..70).step_by(7) {
        let b = *buf.get(*pos)?;
        *pos += 1;
        if shift < 64 {
            v |= u64::from(b & 0x7f) << shift;
        }
        if b & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// Parses a whole message into `(field number, value)` pairs; `None` if malformed.
pub(crate) fn parse(buf: &[u8]) -> Option<Vec<(u32, Field<'_>)>> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < buf.len() {
        let key = read_varint(buf, &mut pos)?;
        let number = u32::try_from(key >> 3).ok()?;
        let field = match key & 7 {
            0 => Field::Varint(read_varint(buf, &mut pos)?),
            1 => {
                let b: [u8; 8] = buf.get(pos..pos + 8)?.try_into().ok()?;
                pos += 8;
                Field::Fixed64(u64::from_le_bytes(b))
            }
            2 => {
                let len = usize::try_from(read_varint(buf, &mut pos)?).ok()?;
                let end = pos.checked_add(len)?;
                let s = buf.get(pos..end)?;
                pos = end;
                Field::Bytes(s)
            }
            5 => {
                let b: [u8; 4] = buf.get(pos..pos + 4)?.try_into().ok()?;
                pos += 4;
                Field::Fixed32(u32::from_le_bytes(b))
            }
            _ => return None,
        };
        out.push((number, field));
    }
    Some(out)
}

fn first<'a>(fields: &'a [(u32, Field<'a>)], n: u32) -> Option<&'a Field<'a>> {
    fields.iter().find(|(k, _)| *k == n).map(|(_, f)| f)
}

/// A number stored as varint (signed 64-bit two's complement), fixed or double.
fn number(f: &Field<'_>) -> Option<f64> {
    match f {
        Field::Varint(v) => Some(*v as i64 as f64),
        Field::Fixed64(v) => Some(f64::from_bits(*v)),
        Field::Fixed32(v) => Some(f64::from(f32::from_bits(*v))),
        Field::Bytes(_) => None,
    }
}

fn submessage<'a>(fields: &'a [(u32, Field<'a>)], n: u32) -> Option<Vec<(u32, Field<'a>)>> {
    match first(fields, n)? {
        Field::Bytes(b) => parse(b),
        _ => None,
    }
}

/// Decoded `BeatGrid-2.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct BeatGridBlob {
    pub bpm: f64,
    /// Position of the first beat in frames (one frame = both channels).
    pub first_beat_frame: f64,
}

pub(crate) fn decode_beatgrid(blob: &[u8]) -> Option<BeatGridBlob> {
    let top = parse(blob)?;
    let bpm_msg = submessage(&top, 1)?;
    let bpm = match first(&bpm_msg, 1)? {
        Field::Fixed64(v) => f64::from_bits(*v),
        other => number(other)?,
    };
    let first_beat_frame = submessage(&top, 2)
        .and_then(|m| first(&m, 1).and_then(number))
        .unwrap_or(0.0);
    (bpm.is_finite() && bpm > 0.0).then_some(BeatGridBlob {
        bpm,
        first_beat_frame,
    })
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8 & 0x7f) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

pub(crate) fn encode_beatgrid(bpm: f64, first_beat_frame: i64) -> Vec<u8> {
    let mut bpm_msg = vec![0x09]; // field 1, fixed64
    bpm_msg.extend_from_slice(&bpm.to_le_bytes());
    let mut pos_msg = vec![0x08]; // field 1, varint
    put_varint(&mut pos_msg, first_beat_frame as u64);
    let mut out = vec![0x0a]; // field 1, bytes
    put_varint(&mut out, bpm_msg.len() as u64);
    out.extend(bpm_msg);
    out.push(0x12); // field 2, bytes
    put_varint(&mut out, pos_msg.len() as u64);
    out.extend(pos_msg);
    out
}

/// `KeyMap-1.0` blob holding one key for the whole track. Source 1 is what real databases
/// hold for keys that did not come from Mixxx's own analysis (those have 0).
pub(crate) fn encode_keymap(key_id: i64, text: &str) -> Vec<u8> {
    let mut out = vec![0x08]; // field 1, varint
    put_varint(&mut out, key_id as u64);
    out.push(0x12); // field 2, bytes
    put_varint(&mut out, text.len() as u64);
    out.extend(text.as_bytes());
    out.extend([0x20, 0x01]); // field 4, varint 1
    out
}

/// Key id of a `KeyMap-1.0` blob.
pub(crate) fn decode_keymap_id(blob: &[u8]) -> Option<i64> {
    match first(&parse(blob)?, 1)? {
        Field::Varint(v) => i64::try_from(*v).ok(),
        _ => None,
    }
}

/// `BeatMap-1.0` blob listing every beat (frames).
pub(crate) fn encode_beatmap(frames: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(frames.len() * 7);
    for f in frames {
        let mut beat = vec![0x08]; // field 1, varint
        put_varint(&mut beat, u64::from(*f));
        out.push(0x0a); // field 1, bytes
        put_varint(&mut out, beat.len() as u64);
        out.extend(beat);
    }
    out
}

/// Beat positions (frames) of a `BeatMap-1.0` blob.
pub(crate) fn decode_beatmap(blob: &[u8]) -> Option<Vec<f64>> {
    let top = parse(blob)?;
    let mut beats = Vec::new();
    for (n, f) in &top {
        if *n != 1 {
            continue;
        }
        let Field::Bytes(b) = f else { return None };
        let inner = parse(b)?;
        if let Some(v) = first(&inner, 1).and_then(number) {
            beats.push(v);
        }
    }
    Some(beats)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beatgrid_round_trip() {
        let blob = encode_beatgrid(127.5, 22_050);
        let d = decode_beatgrid(&blob).expect("decode");
        assert_eq!(d.bpm, 127.5);
        assert_eq!(d.first_beat_frame, 22_050.0);
        let blob = encode_beatgrid(90.0, -1000);
        assert_eq!(
            decode_beatgrid(&blob).expect("decode").first_beat_frame,
            -1000.0
        );
    }

    #[test]
    fn beatgrid_accepts_double_frame_position() {
        let mut pos = vec![0x09];
        pos.extend_from_slice(&1234.5f64.to_le_bytes());
        let mut bpm = vec![0x09];
        bpm.extend_from_slice(&120f64.to_le_bytes());
        let mut blob = vec![0x0a, bpm.len() as u8];
        blob.extend(bpm);
        blob.extend([0x12, pos.len() as u8]);
        blob.extend(pos);
        let d = decode_beatgrid(&blob).expect("decode");
        assert_eq!(d.first_beat_frame, 1234.5);
    }

    #[test]
    fn beatmap_decodes_positions() {
        let blob = encode_beatmap(&[100, 22_150, 44_200]);
        assert_eq!(decode_beatmap(&blob), Some(vec![100.0, 22_150.0, 44_200.0]));
        // Start of a blob Mixxx itself wrote.
        let real = [
            0x0a, 0x03, 0x08, 0xb0, 0x01, 0x0a, 0x04, 0x08, 0xfb, 0xa2, 0x01, 0x0a, 0x04, 0x08,
            0xc6, 0xc4, 0x02,
        ];
        assert_eq!(encode_beatmap(&[176, 20_859, 41_542]), real);
    }

    #[test]
    fn real_blobs() {
        // Layouts as stored by Mixxx (schema version 40).
        assert_eq!(
            encode_keymap(14, "Dbm"),
            [0x08, 0x0E, 0x12, 0x03, 0x44, 0x62, 0x6D, 0x20, 0x01]
        );
        assert_eq!(decode_keymap_id(&encode_keymap(14, "Dbm")), Some(14));
        assert_eq!(decode_keymap_id(&[]), None);
        let grid = [
            0x0A, 0x09, 0x09, 0, 0, 0, 0, 0, 0xC0, 0x55, 0x40, 0x12, 0x03, 0x08, 0xD8, 0x08,
        ];
        assert_eq!(encode_beatgrid(87.0, 1112), grid);
    }

    #[test]
    fn garbage_is_rejected_not_panicking() {
        assert!(decode_beatgrid(&[0x0a, 0xff]).is_none());
        assert!(decode_beatgrid(&[]).is_none());
        assert!(decode_beatmap(&[0x0b]).is_none());
        assert!(parse(&[0x80; 20]).is_none());
    }
}
