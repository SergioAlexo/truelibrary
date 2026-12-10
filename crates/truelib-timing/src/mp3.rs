//! MPEG audio (Layer III) header parsing: ID3v2 skipping, frame sync, Xing/Info, LAME and
//! VBRI headers.
//!
//! Written from the public specifications only: ISO/IEC 11172-3 / 13818-3 frame header layout,
//! the Xing VBR header description and the "LAME tag" (Info tag) rev 1 write-up published with
//! LAME (`http://gabriel.mp3-tech.org/mp3infotag.html`), and the ID3v2.4 structure document.

use serde::{Deserialize, Serialize};
use std::io::{self, Read, Seek, SeekFrom};

/// Decoder delay (samples) of the standard MP3 synthesis filterbank. Added on top of the
/// encoder delay by decoders that are not gapless-aware.
pub const MP3_DECODER_DELAY: u32 = 529;

/// Encoder delay (samples) LAME writes for most files; used as the assumed value when a file
/// has no LAME header.
pub const LAME_DEFAULT_ENCODER_DELAY: u32 = 576;

/// How far past the ID3v2 tag(s) to look for the first frame sync.
const SYNC_SEARCH_BYTES: usize = 128 * 1024;

/// MPEG version of a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MpegVersion {
    /// MPEG-1.
    Mpeg1,
    /// MPEG-2 (LSF).
    Mpeg2,
    /// MPEG-2.5 (unofficial extension).
    Mpeg25,
}

/// What the MP3 header bytes of a file say.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Mp3Info {
    /// MPEG version of the first frame.
    pub version: MpegVersion,
    /// Samples per frame (1152 for MPEG-1, 576 for MPEG-2/2.5 Layer III).
    pub samples_per_frame: u32,
    /// Byte offset of the first MPEG frame header (the Xing/Info frame if there is one),
    /// i.e. the size of the leading ID3v2 tag(s) plus any junk.
    pub first_frame_offset_bytes: u64,
    /// Byte offset of the first frame that carries audio (after the Xing/Info/VBRI frame).
    pub audio_data_offset_bytes: u64,
    /// A Xing (`"Xing"`, VBR) or Info (`"Info"`, CBR) header was found.
    pub has_xing: bool,
    /// `true` if that header was tagged `"Info"` (CBR) rather than `"Xing"`.
    pub xing_is_info: bool,
    /// A Fraunhofer VBRI header was found.
    pub has_vbri: bool,
    /// A LAME extension (LAME, or the same layout written by FFmpeg's `Lavf`/`Lavc`) was found
    /// after the Xing/Info header.
    pub has_lame: bool,
    /// Encoder version string from the LAME extension, e.g. `"LAME3.100"`.
    pub lame_version: Option<String>,
    /// Encoder delay in samples (12 bits in the LAME extension).
    pub encoder_delay: Option<u32>,
    /// End padding in samples (12 bits in the LAME extension).
    pub padding: Option<u32>,
    /// Number of audio frames from the Xing/VBRI header (excludes the header frame itself).
    pub frame_count: Option<u32>,
    /// Number of audio bytes from the Xing/VBRI header.
    pub byte_count: Option<u32>,
}

/// Sample rate, channel count and bitrate of the first audio frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct FrameHeader {
    pub version: MpegVersion,
    pub bitrate_kbps: u32,
    pub sample_rate: u32,
    pub padding: bool,
    pub protected: bool,
    pub mono: bool,
}

impl FrameHeader {
    /// Parses a 4-byte Layer III frame header. `None` for anything invalid (other layers,
    /// free-format, reserved values).
    pub fn parse(b: &[u8]) -> Option<FrameHeader> {
        if b.len() < 4 || b[0] != 0xFF || (b[1] & 0xE0) != 0xE0 {
            return None;
        }
        let version = match (b[1] >> 3) & 0b11 {
            0b00 => MpegVersion::Mpeg25,
            0b10 => MpegVersion::Mpeg2,
            0b11 => MpegVersion::Mpeg1,
            _ => return None,
        };
        // Layer bits: 01 = Layer III.
        if (b[1] >> 1) & 0b11 != 0b01 {
            return None;
        }
        let protected = b[1] & 1 == 0;
        let br_idx = (b[2] >> 4) as usize;
        let sr_idx = ((b[2] >> 2) & 0b11) as usize;
        if br_idx == 0 || br_idx == 15 || sr_idx == 3 {
            return None;
        }
        const BR_V1: [u32; 15] = [
            0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
        ];
        const BR_V2: [u32; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
        const SR_V1: [u32; 3] = [44100, 48000, 32000];
        let (bitrate_kbps, sample_rate) = match version {
            MpegVersion::Mpeg1 => (BR_V1[br_idx], SR_V1[sr_idx]),
            MpegVersion::Mpeg2 => (BR_V2[br_idx], SR_V1[sr_idx] / 2),
            MpegVersion::Mpeg25 => (BR_V2[br_idx], SR_V1[sr_idx] / 4),
        };
        Some(FrameHeader {
            version,
            bitrate_kbps,
            sample_rate,
            padding: (b[2] >> 1) & 1 == 1,
            protected,
            mono: (b[3] >> 6) == 0b11,
        })
    }

    pub fn samples_per_frame(&self) -> u32 {
        match self.version {
            MpegVersion::Mpeg1 => 1152,
            _ => 576,
        }
    }

    /// Frame length in bytes, header included.
    pub fn frame_len(&self) -> usize {
        let coef = match self.version {
            MpegVersion::Mpeg1 => 144,
            _ => 72,
        };
        (coef * self.bitrate_kbps * 1000 / self.sample_rate) as usize + usize::from(self.padding)
    }

    /// Size of the Layer III side information.
    fn side_info_len(&self) -> usize {
        match (self.version, self.mono) {
            (MpegVersion::Mpeg1, true) => 17,
            (MpegVersion::Mpeg1, false) => 32,
            (_, true) => 9,
            (_, false) => 17,
        }
    }

    fn compatible(&self, other: &FrameHeader) -> bool {
        self.version == other.version && self.sample_rate == other.sample_rate
    }
}

/// Result of [`parse_mp3`]: the header info plus the first frame's stream parameters.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Mp3Parse {
    pub info: Mp3Info,
    pub header: FrameHeader,
    pub channels: u8,
}

/// Total size of the ID3v2 tag(s) at the start of the stream (0 if none). Leaves the reader
/// positioned anywhere.
fn id3v2_len<R: Read + Seek>(r: &mut R) -> io::Result<u64> {
    let mut pos = 0u64;
    loop {
        r.seek(SeekFrom::Start(pos))?;
        let mut h = [0u8; 10];
        if read_full(r, &mut h)? < 10 || &h[0..3] != b"ID3" {
            return Ok(pos);
        }
        // Syncsafe 28-bit size; high bit of each byte must be clear.
        if h[6..10].iter().any(|b| b & 0x80 != 0) {
            return Ok(pos);
        }
        let size = (u64::from(h[6]) << 21)
            | (u64::from(h[7]) << 14)
            | (u64::from(h[8]) << 7)
            | u64::from(h[9]);
        let footer = if h[5] & 0x10 != 0 { 10 } else { 0 };
        pos += 10 + size + footer;
    }
}

/// `read` until `buf` is full or EOF; returns the number of bytes read.
fn read_full<R: Read>(r: &mut R, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

fn be_u32(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at + 4)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

/// Finds the first plausible frame in `buf`: a valid header whose successor (if it lies inside
/// the buffer) is also a valid, compatible header.
fn find_sync(buf: &[u8]) -> Option<(usize, FrameHeader)> {
    let mut i = 0;
    while i + 4 <= buf.len() {
        if let Some(h) = FrameHeader::parse(&buf[i..]) {
            let next = i + h.frame_len();
            let ok = match buf.get(next..next + 4) {
                Some(nb) => FrameHeader::parse(nb).is_some_and(|n| n.compatible(&h)),
                None => true,
            };
            if ok {
                return Some((i, h));
            }
        }
        i += 1;
    }
    None
}

/// Parses the LAME extension starting at `at` (the 9-byte version string).
fn parse_lame(frame: &[u8], at: usize, info: &mut Mp3Info) {
    let Some(ver) = frame.get(at..at + 9) else {
        return;
    };
    let known = [b"LAME".as_slice(), b"Lavf", b"Lavc", b"L3.9"];
    if !known.iter().any(|p| ver.starts_with(p)) {
        return;
    }
    let version: String = ver
        .iter()
        .take_while(|b| b.is_ascii_graphic())
        .map(|&b| b as char)
        .collect();
    info.has_lame = true;
    // LAME versions before 3.90 wrote the version string but not the rest of the tag.
    let pre_390 = version
        .strip_prefix("LAME3.")
        .map(|m| {
            m.chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>()
        })
        .and_then(|m| m.parse::<u32>().ok())
        .is_some_and(|minor| minor < 90);
    info.lame_version = Some(version);
    if pre_390 {
        return;
    }
    if let Some(d) = frame.get(at + 21..at + 24) {
        info.encoder_delay = Some((u32::from(d[0]) << 4) | (u32::from(d[1]) >> 4));
        info.padding = Some((u32::from(d[1] & 0x0F) << 8) | u32::from(d[2]));
    }
}

/// Parses a Xing/Info header (and LAME extension) at `at` inside `frame`. Returns `false` if
/// there is no Xing/Info magic there.
fn parse_xing(frame: &[u8], at: usize, info: &mut Mp3Info) -> bool {
    let Some(magic) = frame.get(at..at + 4) else {
        return false;
    };
    let is_info = magic == b"Info";
    if magic != b"Xing" && !is_info {
        return false;
    }
    let Some(flags) = be_u32(frame, at + 4) else {
        return false;
    };
    info.has_xing = true;
    info.xing_is_info = is_info;
    let mut p = at + 8;
    if flags & 0x1 != 0 {
        info.frame_count = be_u32(frame, p);
        p += 4;
    }
    if flags & 0x2 != 0 {
        info.byte_count = be_u32(frame, p);
        p += 4;
    }
    if flags & 0x4 != 0 {
        p += 100;
    }
    if flags & 0x8 != 0 {
        p += 4;
    }
    parse_lame(frame, p, info);
    true
}

/// Parses a VBRI header (always 32 bytes after the frame header).
fn parse_vbri(frame: &[u8], info: &mut Mp3Info) -> bool {
    const AT: usize = 4 + 32;
    if frame.get(AT..AT + 4) != Some(b"VBRI".as_slice()) {
        return false;
    }
    info.has_vbri = true;
    info.byte_count = be_u32(frame, AT + 10);
    info.frame_count = be_u32(frame, AT + 14);
    true
}

/// Reads the MP3 header info from a stream. `None` if no Layer III frame is found near the
/// start of the stream.
pub(crate) fn parse_mp3<R: Read + Seek>(r: &mut R) -> io::Result<Option<Mp3Parse>> {
    let start = id3v2_len(r)?;
    r.seek(SeekFrom::Start(start))?;
    let mut buf = vec![0u8; SYNC_SEARCH_BYTES];
    let n = read_full(r, &mut buf)?;
    buf.truncate(n);
    let Some((off, header)) = find_sync(&buf) else {
        return Ok(None);
    };
    let frame_end = (off + header.frame_len()).min(buf.len());
    let frame = &buf[off..frame_end];
    let mut info = Mp3Info {
        version: header.version,
        samples_per_frame: header.samples_per_frame(),
        first_frame_offset_bytes: start + off as u64,
        audio_data_offset_bytes: start + off as u64,
        has_xing: false,
        xing_is_info: false,
        has_vbri: false,
        has_lame: false,
        lame_version: None,
        encoder_delay: None,
        padding: None,
        frame_count: None,
        byte_count: None,
    };
    let side = 4 + header.side_info_len();
    // Some writers put the Xing header after the CRC word, some ignore it; try both.
    let found = parse_xing(frame, side, &mut info)
        || (header.protected && parse_xing(frame, side + 2, &mut info))
        || parse_vbri(frame, &mut info);
    if found {
        info.audio_data_offset_bytes += header.frame_len() as u64;
    }
    let channels = if header.mono { 1 } else { 2 };
    Ok(Some(Mp3Parse {
        info,
        header,
        channels,
    }))
}

/// `true` if the last 128 bytes of the stream are an ID3v1 tag.
pub(crate) fn has_id3v1<R: Read + Seek>(r: &mut R, len: u64) -> io::Result<bool> {
    if len < 128 {
        return Ok(false);
    }
    r.seek(SeekFrom::Start(len - 128))?;
    let mut t = [0u8; 3];
    Ok(read_full(r, &mut t)? == 3 && &t == b"TAG")
}

/// `true` if the stream looks like MPEG audio (ID3v2 tag or a frame sync at offset 0).
pub(crate) fn sniff(head: &[u8]) -> bool {
    head.starts_with(b"ID3") || find_sync(&head[..head.len().min(4)]).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_tables() {
        // MPEG-1 Layer III, 128 kbit/s, 44.1 kHz, no padding, stereo.
        let h = FrameHeader::parse(&[0xFF, 0xFB, 0x90, 0x00]).unwrap();
        assert_eq!(h.version, MpegVersion::Mpeg1);
        assert_eq!(h.bitrate_kbps, 128);
        assert_eq!(h.sample_rate, 44100);
        assert_eq!(h.frame_len(), 417);
        assert_eq!(h.samples_per_frame(), 1152);
        assert!(!h.protected);
        // MPEG-2, 64 kbit/s, 22.05 kHz, padded, mono.
        let h = FrameHeader::parse(&[0xFF, 0xF3, 0x82, 0xC0]).unwrap();
        assert_eq!(h.version, MpegVersion::Mpeg2);
        assert_eq!(h.bitrate_kbps, 64);
        assert_eq!(h.sample_rate, 22050);
        assert!(h.mono);
        assert_eq!(h.frame_len(), 72 * 64000 / 22050 + 1);
        // Layer II, reserved bitrate, reserved sample rate are all rejected.
        assert!(FrameHeader::parse(&[0xFF, 0xFD, 0x90, 0x00]).is_none());
        assert!(FrameHeader::parse(&[0xFF, 0xFB, 0xF0, 0x00]).is_none());
        assert!(FrameHeader::parse(&[0xFF, 0xFB, 0x9C, 0x00]).is_none());
        assert!(FrameHeader::parse(&[0xFF, 0xEB, 0x90, 0x00]).is_none());
    }

    #[test]
    fn lame_pre_390_has_no_delay() {
        let mut frame = vec![0u8; 64];
        frame[..9].copy_from_slice(b"LAME3.88 ");
        frame[21..24].copy_from_slice(&[0x24, 0x00, 0x10]);
        let mut info = Mp3Info {
            version: MpegVersion::Mpeg1,
            samples_per_frame: 1152,
            first_frame_offset_bytes: 0,
            audio_data_offset_bytes: 0,
            has_xing: true,
            xing_is_info: false,
            has_vbri: false,
            has_lame: false,
            lame_version: None,
            encoder_delay: None,
            padding: None,
            frame_count: None,
            byte_count: None,
        };
        parse_lame(&frame, 0, &mut info);
        assert!(info.has_lame);
        assert_eq!(info.lame_version.as_deref(), Some("LAME3.88"));
        assert_eq!(info.encoder_delay, None);
        frame[..9].copy_from_slice(b"LAME3.100");
        parse_lame(&frame, 0, &mut info);
        assert_eq!(info.encoder_delay, Some(0x240));
        assert_eq!(info.padding, Some(0x010));
    }
}
