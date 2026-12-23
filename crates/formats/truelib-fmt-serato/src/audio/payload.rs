//! Hash of the *audio payload* of a file: everything that must not change when only the
//! metadata tags are rewritten.
//!
//! The hash is computed by parsing the container ourselves (not with lofty), so it is an
//! independent check of what lofty did:
//!
//! | Container | Hashed | Not hashed |
//! |---|---|---|
//! | MP3 | bytes between the ID3v2 tag(s) at the start and the ID3v1 tag at the end | ID3v2, ID3v1 |
//! | AIFF / WAV | every chunk (id, size, data) except the `ID3 ` / `id3 ` chunk, plus trailing bytes | the ID3 chunk, the FORM/RIFF size |
//! | FLAC | every metadata block except padding / Vorbis comment / picture, then all audio frames | those three block types |
//! | Ogg Vorbis | identification and setup header packets and every audio packet | comment header, page layout |
//! | MP4 / M4A | `ftyp`, every `mdat` payload, every `moov` atom except `udta`, and each chunk offset *relative to its `mdat`* | `udta` (where `ilst` lives), `free` / `skip` |
//!
//! A file whose container cannot be parsed completely gets an `Err`; the writer never
//! touches a file it cannot hash.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use sha2::{Digest, Sha256};

/// A SHA-256 digest.
pub type Hash = [u8; 32];

/// Audio container families this module understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Container {
    /// MPEG audio with ID3 tags.
    Mp3,
    /// AIFF / AIFF-C.
    Aiff,
    /// RIFF WAVE.
    Wav,
    /// FLAC.
    Flac,
    /// Ogg Vorbis (single logical stream).
    Ogg,
    /// MP4 / M4A.
    Mp4,
}

/// Detects the container from the file contents (not the extension).
///
/// # Errors
/// A message when the file cannot be read or is not a supported container.
pub fn detect(path: &Path) -> Result<Container, String> {
    let mut f = open(path)?;
    detect_in(&mut f)
}

fn open(path: &Path) -> Result<BufReader<File>, String> {
    File::open(path)
        .map(BufReader::new)
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn io<T>(r: std::io::Result<T>) -> Result<T, String> {
    r.map_err(|e| e.to_string())
}

fn len_of<R: Seek>(r: &mut R) -> Result<u64, String> {
    io(r.seek(SeekFrom::End(0)))
}

/// Offset just after any ID3v2 tags at the start of the file.
fn skip_id3v2<R: Read + Seek>(r: &mut R) -> Result<u64, String> {
    let total = len_of(r)?;
    let mut off = 0u64;
    loop {
        if total < off + 10 {
            return Ok(off);
        }
        io(r.seek(SeekFrom::Start(off)))?;
        let mut h = [0u8; 10];
        io(r.read_exact(&mut h))?;
        if &h[..3] != b"ID3" {
            return Ok(off);
        }
        if h[6..10].iter().any(|b| b & 0x80 != 0) {
            return Err("ID3v2 header has an invalid size".to_string());
        }
        let size = (u64::from(h[6]) << 21)
            | (u64::from(h[7]) << 14)
            | (u64::from(h[8]) << 7)
            | u64::from(h[9]);
        let footer = if h[5] & 0x10 != 0 { 10 } else { 0 };
        let end = off + 10 + size + footer;
        if end > total {
            return Err("ID3v2 tag extends past the end of the file".to_string());
        }
        off = end;
    }
}

fn detect_in<R: Read + Seek>(r: &mut R) -> Result<Container, String> {
    let total = len_of(r)?;
    io(r.seek(SeekFrom::Start(0)))?;
    let mut head = [0u8; 12];
    let n = io(r.read(&mut head))?;
    let head = &head[..n];
    if head.starts_with(b"RIFF") && head.len() >= 12 && &head[8..12] == b"WAVE" {
        return Ok(Container::Wav);
    }
    if head.starts_with(b"FORM")
        && head.len() >= 12
        && (&head[8..12] == b"AIFF" || &head[8..12] == b"AIFC")
    {
        return Ok(Container::Aiff);
    }
    if head.starts_with(b"OggS") {
        return Ok(Container::Ogg);
    }
    if head.len() >= 8 && &head[4..8] == b"ftyp" {
        return Ok(Container::Mp4);
    }
    let off = skip_id3v2(r)?;
    io(r.seek(SeekFrom::Start(off)))?;
    let mut buf = [0u8; 4096];
    let n = io(r.read(&mut buf))?;
    let buf = &buf[..n];
    if buf.starts_with(b"fLaC") {
        return Ok(Container::Flac);
    }
    // MPEG: after the tag, optional zero padding, then a frame sync (11 set bits).
    let first = buf.iter().position(|b| *b != 0);
    if let Some(i) = first {
        if buf[i] == 0xFF && buf.get(i + 1).is_some_and(|b| b & 0xE0 == 0xE0) {
            return Ok(Container::Mp3);
        }
    }
    let _ = total;
    Err("not a recognised audio container".to_string())
}

/// Hashes the audio payload of `path`.
///
/// # Errors
/// A message when the file cannot be read, is not a supported container or is damaged.
pub fn payload_hash(path: &Path) -> Result<(Container, Hash), String> {
    let mut f = open(path)?;
    let c = detect_in(&mut f)?;
    let mut h = Sha256::new();
    match c {
        Container::Mp3 => hash_mp3(&mut f, &mut h)?,
        Container::Aiff => hash_iff(&mut f, &mut h, true)?,
        Container::Wav => hash_iff(&mut f, &mut h, false)?,
        Container::Flac => hash_flac(&mut f, &mut h)?,
        Container::Ogg => hash_ogg(&mut f, &mut h)?,
        Container::Mp4 => hash_mp4(&mut f, &mut h)?,
    }
    Ok((c, h.finalize().into()))
}

/// Streams `len` bytes starting at `start` into `h`.
fn feed_range<R: Read + Seek>(
    r: &mut R,
    start: u64,
    len: u64,
    h: &mut Sha256,
) -> Result<(), String> {
    io(r.seek(SeekFrom::Start(start)))?;
    let mut left = len;
    let mut buf = vec![0u8; 64 * 1024];
    while left > 0 {
        let want = usize::try_from(left.min(buf.len() as u64)).unwrap_or(buf.len());
        let n = io(r.read(&mut buf[..want]))?;
        if n == 0 {
            return Err("unexpected end of file".to_string());
        }
        h.update(&buf[..n]);
        left -= n as u64;
    }
    Ok(())
}

fn feed_u64(h: &mut Sha256, v: u64) {
    h.update(v.to_be_bytes());
}

fn hash_mp3<R: Read + Seek>(r: &mut R, h: &mut Sha256) -> Result<(), String> {
    let total = len_of(r)?;
    let start = skip_id3v2(r)?;
    let mut end = total;
    // ID3v1 (128 bytes, "TAG") possibly preceded by an enhanced "TAG+" block (227 bytes).
    if end >= start + 128 {
        io(r.seek(SeekFrom::Start(end - 128)))?;
        let mut t = [0u8; 3];
        io(r.read_exact(&mut t))?;
        if &t == b"TAG" {
            end -= 128;
            if end >= start + 227 {
                io(r.seek(SeekFrom::Start(end - 227)))?;
                let mut p = [0u8; 4];
                io(r.read_exact(&mut p))?;
                if &p == b"TAG+" {
                    end -= 227;
                }
            }
        }
    }
    if end <= start {
        return Err("MP3 has no audio data".to_string());
    }
    feed_range(r, start, end - start, h)
}

fn hash_iff<R: Read + Seek>(r: &mut R, h: &mut Sha256, big_endian: bool) -> Result<(), String> {
    let total = len_of(r)?;
    io(r.seek(SeekFrom::Start(0)))?;
    let mut head = [0u8; 12];
    io(r.read_exact(&mut head))?;
    h.update(&head[..4]);
    h.update(&head[8..12]);
    let declared = if big_endian {
        u32::from_be_bytes([head[4], head[5], head[6], head[7]])
    } else {
        u32::from_le_bytes([head[4], head[5], head[6], head[7]])
    };
    let form_end = (u64::from(declared) + 8).min(total);
    let mut pos = 12u64;
    while pos + 8 <= form_end {
        io(r.seek(SeekFrom::Start(pos)))?;
        let mut ch = [0u8; 8];
        io(r.read_exact(&mut ch))?;
        let size = u64::from(if big_endian {
            u32::from_be_bytes([ch[4], ch[5], ch[6], ch[7]])
        } else {
            u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]])
        });
        let data_start = pos + 8;
        let data_end = data_start + size;
        if data_end > total {
            return Err(format!(
                "chunk {:?} extends past the end of the file",
                String::from_utf8_lossy(&ch[..4])
            ));
        }
        let is_id3 = ch[..4].eq_ignore_ascii_case(b"id3 ");
        if !is_id3 {
            h.update(ch);
            feed_range(r, data_start, size, h)?;
            if size & 1 == 1 {
                // Chunks are padded to even length; only the fact of the pad is hashed.
                h.update([0u8]);
            }
        }
        pos = data_end + (size & 1);
    }
    // Trailing bytes after the declared end of the FORM / RIFF.
    if form_end < total {
        h.update(b"trailing");
        feed_range(r, form_end, total - form_end, h)?;
    }
    Ok(())
}

fn hash_flac<R: Read + Seek>(r: &mut R, h: &mut Sha256) -> Result<(), String> {
    let total = len_of(r)?;
    let mut pos = skip_id3v2(r)?;
    io(r.seek(SeekFrom::Start(pos)))?;
    let mut magic = [0u8; 4];
    io(r.read_exact(&mut magic))?;
    if &magic != b"fLaC" {
        return Err("missing fLaC marker".to_string());
    }
    pos += 4;
    loop {
        io(r.seek(SeekFrom::Start(pos)))?;
        let mut bh = [0u8; 4];
        io(r.read_exact(&mut bh))?;
        let last = bh[0] & 0x80 != 0;
        let ty = bh[0] & 0x7F;
        let len = (u64::from(bh[1]) << 16) | (u64::from(bh[2]) << 8) | u64::from(bh[3]);
        let data = pos + 4;
        if data + len > total {
            return Err("FLAC metadata block extends past the end of the file".to_string());
        }
        // 1 = padding, 4 = Vorbis comment, 6 = picture: these may change with the tags.
        if !matches!(ty, 1 | 4 | 6) {
            h.update([ty]);
            feed_u64(h, len);
            feed_range(r, data, len, h)?;
        }
        pos = data + len;
        if last {
            break;
        }
    }
    h.update(b"frames");
    feed_range(r, pos, total - pos, h)
}

fn hash_ogg<R: Read + Seek>(r: &mut R, h: &mut Sha256) -> Result<(), String> {
    let total = len_of(r)?;
    io(r.seek(SeekFrom::Start(0)))?;
    let mut pos = 0u64;
    let mut serial: Option<u32> = None;
    let mut packet: Vec<u8> = Vec::new();
    let mut packet_no = 0usize;
    let mut tail_open = false;
    while pos < total {
        io(r.seek(SeekFrom::Start(pos)))?;
        let mut ph = [0u8; 27];
        io(r.read_exact(&mut ph))?;
        if &ph[..4] != b"OggS" || ph[4] != 0 {
            return Err("bad Ogg page header".to_string());
        }
        let ser = u32::from_le_bytes([ph[14], ph[15], ph[16], ph[17]]);
        let bos = ph[5] & 0x02 != 0;
        match serial {
            None => serial = Some(ser),
            Some(s) if s != ser || bos => {
                return Err("multiplexed or chained Ogg streams are not supported".to_string())
            }
            Some(_) => {}
        }
        let nseg = usize::from(ph[26]);
        let mut lacing = vec![0u8; nseg];
        io(r.read_exact(&mut lacing))?;
        for lace in lacing {
            let mut seg = vec![0u8; usize::from(lace)];
            io(r.read_exact(&mut seg))?;
            packet.extend_from_slice(&seg);
            if lace < 255 {
                finish_packet(&mut packet, packet_no, h)?;
                packet_no += 1;
                tail_open = false;
            } else {
                tail_open = true;
            }
        }
        pos = io(r.stream_position())?;
    }
    if tail_open || !packet.is_empty() {
        return Err("Ogg stream ends inside a packet".to_string());
    }
    if packet_no < 3 {
        return Err("Ogg Vorbis needs three header packets".to_string());
    }
    Ok(())
}

fn finish_packet(packet: &mut Vec<u8>, no: usize, h: &mut Sha256) -> Result<(), String> {
    if no == 0 && !packet.starts_with(b"\x01vorbis") {
        return Err("not an Ogg Vorbis stream".to_string());
    }
    // Packet 1 is the comment header: it changes with the tags.
    if no != 1 {
        feed_u64(h, no.min(3) as u64);
        feed_u64(h, packet.len() as u64);
        h.update(&packet[..]);
    }
    packet.clear();
    Ok(())
}

/// A top-level MP4 atom.
struct Atom {
    ty: [u8; 4],
    /// Start of the payload.
    data: u64,
    /// End of the atom.
    end: u64,
}

fn read_atoms<R: Read + Seek>(r: &mut R, start: u64, end: u64) -> Result<Vec<Atom>, String> {
    let mut out = Vec::new();
    let mut pos = start;
    while pos < end {
        if pos + 8 > end {
            return Err("truncated MP4 atom header".to_string());
        }
        io(r.seek(SeekFrom::Start(pos)))?;
        let mut hd = [0u8; 8];
        io(r.read_exact(&mut hd))?;
        let size32 = u32::from_be_bytes([hd[0], hd[1], hd[2], hd[3]]);
        let ty = [hd[4], hd[5], hd[6], hd[7]];
        let (hdr, size) = match size32 {
            0 => (8u64, end - pos),
            1 => {
                let mut ext = [0u8; 8];
                io(r.read_exact(&mut ext))?;
                (16u64, u64::from_be_bytes(ext))
            }
            n => (8u64, u64::from(n)),
        };
        if size < hdr || pos + size > end {
            return Err(format!(
                "MP4 atom {:?} has an invalid size",
                String::from_utf8_lossy(&ty)
            ));
        }
        out.push(Atom {
            ty,
            data: pos + hdr,
            end: pos + size,
        });
        pos += size;
    }
    Ok(out)
}

fn hash_mp4<R: Read + Seek>(r: &mut R, h: &mut Sha256) -> Result<(), String> {
    let total = len_of(r)?;
    let atoms = read_atoms(r, 0, total)?;
    let mdats: Vec<(u64, u64)> = atoms
        .iter()
        .filter(|a| &a.ty == b"mdat")
        .map(|a| (a.data, a.end))
        .collect();
    if mdats.is_empty() {
        return Err("MP4 has no mdat atom".to_string());
    }
    let mut offsets: Vec<u64> = Vec::new();
    let mut saw_moov = false;
    for a in &atoms {
        match &a.ty {
            b"free" | b"skip" | b"wide" => {}
            b"mdat" => {
                h.update(b"mdat");
                feed_u64(h, a.end - a.data);
                feed_range(r, a.data, a.end - a.data, h)?;
            }
            b"moov" => {
                saw_moov = true;
                let len = a.end - a.data;
                if len > 512 * 1024 * 1024 {
                    return Err("moov atom is unreasonably large".to_string());
                }
                io(r.seek(SeekFrom::Start(a.data)))?;
                let mut buf = vec![0u8; usize::try_from(len).map_err(|e| e.to_string())?];
                io(r.read_exact(&mut buf))?;
                h.update(b"moov");
                walk_moov(&buf, h, &mut offsets)?;
            }
            other => {
                h.update(other);
                feed_u64(h, a.end - a.data);
                feed_range(r, a.data, a.end - a.data, h)?;
            }
        }
    }
    if !saw_moov {
        return Err("MP4 has no moov atom".to_string());
    }
    h.update(b"offsets");
    for off in offsets {
        let Some((i, (start, _))) = mdats
            .iter()
            .enumerate()
            .find(|(_, (s, e))| off >= *s && off < *e)
        else {
            return Err("a chunk offset points outside every mdat atom".to_string());
        };
        feed_u64(h, i as u64);
        feed_u64(h, off - start);
    }
    Ok(())
}

const CONTAINERS: [&[u8; 4]; 5] = [b"trak", b"mdia", b"minf", b"stbl", b"edts"];

fn walk_moov(data: &[u8], h: &mut Sha256, offsets: &mut Vec<u64>) -> Result<(), String> {
    let mut pos = 0usize;
    while pos < data.len() {
        if pos + 8 > data.len() {
            return Err("truncated atom inside moov".to_string());
        }
        let size32 = u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]);
        let ty = [data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]];
        let (hdr, size) = match size32 {
            0 => (8usize, data.len() - pos),
            1 => {
                if pos + 16 > data.len() {
                    return Err("truncated atom inside moov".to_string());
                }
                let mut e = [0u8; 8];
                e.copy_from_slice(&data[pos + 8..pos + 16]);
                (
                    16usize,
                    usize::try_from(u64::from_be_bytes(e)).map_err(|e| e.to_string())?,
                )
            }
            n => (8usize, n as usize),
        };
        if size < hdr || pos + size > data.len() {
            return Err("invalid atom size inside moov".to_string());
        }
        let payload = &data[pos + hdr..pos + size];
        match &ty {
            // `udta` holds `meta/ilst`: the tags.
            b"udta" => {}
            b"stco" | b"co64" => {
                let wide = &ty == b"co64";
                if payload.len() < 8 {
                    return Err("truncated chunk offset table".to_string());
                }
                let n =
                    u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]) as usize;
                let w = if wide { 8 } else { 4 };
                if payload.len() < 8 + n * w {
                    return Err("truncated chunk offset table".to_string());
                }
                h.update(ty);
                feed_u64(h, n as u64);
                for i in 0..n {
                    let o = 8 + i * w;
                    let v = if wide {
                        let mut e = [0u8; 8];
                        e.copy_from_slice(&payload[o..o + 8]);
                        u64::from_be_bytes(e)
                    } else {
                        u64::from(u32::from_be_bytes([
                            payload[o],
                            payload[o + 1],
                            payload[o + 2],
                            payload[o + 3],
                        ]))
                    };
                    offsets.push(v);
                }
            }
            t if CONTAINERS.contains(&t) => {
                h.update(ty);
                h.update(b"{");
                walk_moov(payload, h, offsets)?;
                h.update(b"}");
            }
            _ => {
                h.update(ty);
                feed_u64(h, payload.len() as u64);
                h.update(payload);
            }
        }
        pos += size;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mp3_like(tag: &[u8], v1: bool) -> Vec<u8> {
        let mut v = tag.to_vec();
        v.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        v.extend((0..600u32).map(|i| (i % 251) as u8));
        if v1 {
            v.extend_from_slice(b"TAG");
            v.extend(std::iter::repeat_n(b'x', 125));
        }
        v
    }

    fn id3(size: usize) -> Vec<u8> {
        let mut v = b"ID3\x03\x00\x00".to_vec();
        v.extend_from_slice(&[
            ((size >> 21) & 0x7F) as u8,
            ((size >> 14) & 0x7F) as u8,
            ((size >> 7) & 0x7F) as u8,
            (size & 0x7F) as u8,
        ]);
        v.extend(std::iter::repeat_n(0u8, size));
        v
    }

    fn hash_bytes(b: &[u8]) -> Result<(Container, Hash), String> {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("x.bin");
        std::fs::write(&p, b).unwrap();
        payload_hash(&p)
    }

    #[test]
    fn mp3_ignores_both_tags() {
        let bare = hash_bytes(&mp3_like(&[], false)).unwrap();
        assert_eq!(bare.0, Container::Mp3);
        assert_eq!(bare, hash_bytes(&mp3_like(&id3(10), true)).unwrap());
        assert_eq!(bare, hash_bytes(&mp3_like(&id3(3000), false)).unwrap());
        // A changed audio byte changes the hash.
        let mut m = mp3_like(&id3(10), true);
        m[300] ^= 1;
        assert_ne!(bare.1, hash_bytes(&m).unwrap().1);
    }

    #[test]
    fn rejects_unknown_and_truncated() {
        assert!(hash_bytes(b"hello world, not audio").is_err());
        assert!(hash_bytes(b"").is_err());
        // WAV chunk longer than the file.
        let mut w = b"RIFF\x20\x00\x00\x00WAVEdata\xff\x00\x00\x00".to_vec();
        w.extend_from_slice(&[0; 8]);
        assert!(hash_bytes(&w).is_err());
    }

    #[test]
    fn wav_ignores_id3_chunk() {
        let fmt = [
            b"fmt ".as_slice(),
            &16u32.to_le_bytes(),
            &[1, 0, 1, 0, 0x44, 0xAC, 0, 0, 0x88, 0x58, 1, 0, 2, 0, 16, 0],
        ]
        .concat();
        let data = [b"data".as_slice(), &4u32.to_le_bytes(), &[1, 2, 3, 4]].concat();
        let id3c = [b"id3 ".as_slice(), &5u32.to_le_bytes(), &[9, 9, 9, 9, 9, 0]].concat();
        let mk = |chunks: &[&[u8]]| {
            let body: Vec<u8> = [b"WAVE".as_slice()]
                .into_iter()
                .chain(chunks.iter().copied())
                .flatten()
                .copied()
                .collect();
            [
                b"RIFF".as_slice(),
                &(body.len() as u32).to_le_bytes(),
                &body,
            ]
            .concat()
        };
        let plain = hash_bytes(&mk(&[&fmt, &data])).unwrap();
        assert_eq!(plain.0, Container::Wav);
        assert_eq!(plain, hash_bytes(&mk(&[&fmt, &data, &id3c])).unwrap());
        assert_eq!(plain, hash_bytes(&mk(&[&fmt, &id3c, &data])).unwrap());
        let other = [b"data".as_slice(), &4u32.to_le_bytes(), &[1, 2, 3, 5]].concat();
        assert_ne!(plain.1, hash_bytes(&mk(&[&fmt, &other])).unwrap().1);
    }
}
