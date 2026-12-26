//! The TLV container shared by `database V2`, `.crate` and `.scrate` files.
//!
//! A file is a sequence of fields: 4 ASCII tag bytes, a big-endian `u32` payload length and
//! the payload. By convention the first tag letter gives the payload type: `v`/`t`/`p` are
//! UTF-16BE text, `u` a big-endian `u32`, `s` a `u16`, `b` a one-byte boolean, `o`/`r` a nested
//! sequence of fields. Strings are NOT NUL-terminated.

/// One field of a TLV sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Field<'a> {
    /// The four tag bytes.
    pub tag: [u8; 4],
    /// The payload.
    pub data: &'a [u8],
}

impl Field<'_> {
    /// The tag as text (non-ASCII bytes are replaced).
    pub fn tag_str(&self) -> String {
        self.tag.iter().map(|b| char::from(*b)).collect()
    }

    /// The payload as UTF-16BE text.
    pub fn text(&self) -> String {
        decode_utf16be(self.data)
    }

    /// The payload as a big-endian `u32` (also accepts shorter integers).
    pub fn u32(&self) -> Option<u32> {
        match self.data.len() {
            1 => Some(u32::from(self.data[0])),
            2 => Some(u32::from(u16::from_be_bytes([self.data[0], self.data[1]]))),
            4 => Some(u32::from_be_bytes([
                self.data[0],
                self.data[1],
                self.data[2],
                self.data[3],
            ])),
            _ => None,
        }
    }
}

/// Splits `buf` into fields. A truncated trailing field ends the sequence; the second return
/// value says how many bytes were left over (0 = clean).
pub fn parse_fields(buf: &[u8]) -> (Vec<Field<'_>>, usize) {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < buf.len() {
        if buf.len() - pos < 8 {
            return (out, buf.len() - pos);
        }
        let tag = [buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]];
        let len =
            u32::from_be_bytes([buf[pos + 4], buf[pos + 5], buf[pos + 6], buf[pos + 7]]) as usize;
        let start = pos + 8;
        let Some(end) = start.checked_add(len).filter(|e| *e <= buf.len()) else {
            return (out, buf.len() - pos);
        };
        out.push(Field {
            tag,
            data: &buf[start..end],
        });
        pos = end;
    }
    (out, 0)
}

/// Appends one field.
pub fn write_field(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(tag);
    // Serato fields are far below 4 GiB; saturate rather than wrap on absurd input.
    let len = u32::try_from(data.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(data);
}

/// UTF-16BE to `String` (lossy; an odd trailing byte is ignored).
pub fn decode_utf16be(data: &[u8]) -> String {
    let units: Vec<u16> = data
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_be_bytes(*c))
        .collect();
    String::from_utf16_lossy(&units)
}

/// `String` to UTF-16BE.
pub fn encode_utf16be(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_be_bytes).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_truncation() {
        let mut buf = Vec::new();
        write_field(&mut buf, b"vrsn", &encode_utf16be("2.0/Serato"));
        write_field(&mut buf, b"uadd", &7u32.to_be_bytes());
        let (f, rest) = parse_fields(&buf);
        assert_eq!(rest, 0);
        assert_eq!(f.len(), 2);
        assert_eq!(f[0].tag_str(), "vrsn");
        assert_eq!(f[0].text(), "2.0/Serato");
        assert_eq!(f[1].u32(), Some(7));
        // Truncated payload and truncated header.
        let (f, rest) = parse_fields(&buf[..buf.len() - 1]);
        assert_eq!((f.len(), rest > 0), (1, true));
        let (f, rest) = parse_fields(&[1, 2, 3]);
        assert_eq!((f.len(), rest), (0, 3));
        // Length larger than the buffer.
        let (f, _) = parse_fields(b"otrk\xff\xff\xff\xffxx");
        assert!(f.is_empty());
    }

    #[test]
    fn utf16_surrogates() {
        let s = "Ünï 日本 🎧";
        assert_eq!(decode_utf16be(&encode_utf16be(s)), s);
    }
}
