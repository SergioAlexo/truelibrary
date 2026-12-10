//! Hand-built audio byte fixtures (MP3 with Xing/LAME/VBRI headers, M4A boxes, WAV).
//! Shared by the integration tests through `mod fixtures;`.

#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// Kind of header in the first MP3 frame.
#[derive(Clone, Copy, PartialEq)]
pub enum Vbr {
    None,
    Xing,
    Info,
    Vbri,
}

pub struct Mp3Spec {
    pub id3v2_body: usize,
    pub id3v1: bool,
    /// 4-byte frame header used for every frame.
    pub header: [u8; 4],
    pub frame_len: usize,
    pub side_info: usize,
    pub vbr: Vbr,
    /// LAME version string (9 bytes), encoder delay, padding.
    pub lame: Option<(&'static [u8; 9], u32, u32)>,
    pub audio_frames: u32,
}

impl Mp3Spec {
    /// MPEG-1 Layer III, 128 kbit/s, 44.1 kHz, stereo: 417-byte frames.
    pub fn mpeg1() -> Mp3Spec {
        Mp3Spec {
            id3v2_body: 1000,
            id3v1: false,
            header: [0xFF, 0xFB, 0x90, 0x00],
            frame_len: 417,
            side_info: 32,
            vbr: Vbr::Info,
            lame: Some((b"LAME3.100", 576, 1234)),
            audio_frames: 100,
        }
    }

    /// MPEG-2 Layer III, 64 kbit/s, 22.05 kHz, mono: 208-byte frames.
    pub fn mpeg2_mono() -> Mp3Spec {
        Mp3Spec {
            header: [0xFF, 0xF3, 0x80, 0xC0],
            frame_len: 208,
            side_info: 9,
            ..Mp3Spec::mpeg1()
        }
    }
}

fn syncsafe(n: usize) -> [u8; 4] {
    [
        ((n >> 21) & 0x7F) as u8,
        ((n >> 14) & 0x7F) as u8,
        ((n >> 7) & 0x7F) as u8,
        (n & 0x7F) as u8,
    ]
}

pub fn build_mp3(s: &Mp3Spec) -> Vec<u8> {
    let mut out = Vec::new();
    if s.id3v2_body > 0 {
        out.extend_from_slice(b"ID3\x04\x00\x00");
        out.extend_from_slice(&syncsafe(s.id3v2_body));
        out.extend(std::iter::repeat_n(0u8, s.id3v2_body));
    }
    let audio_bytes = s.audio_frames as usize * s.frame_len;
    if s.vbr != Vbr::None {
        let mut f = vec![0u8; s.frame_len];
        f[..4].copy_from_slice(&s.header);
        match s.vbr {
            Vbr::Xing | Vbr::Info => {
                let mut p = 4 + s.side_info;
                f[p..p + 4].copy_from_slice(if s.vbr == Vbr::Xing { b"Xing" } else { b"Info" });
                f[p + 4..p + 8].copy_from_slice(&0x0Fu32.to_be_bytes());
                f[p + 8..p + 12].copy_from_slice(&s.audio_frames.to_be_bytes());
                f[p + 12..p + 16].copy_from_slice(&(audio_bytes as u32).to_be_bytes());
                p += 16 + 100 + 4; // TOC + quality
                if let Some((ver, delay, pad)) = s.lame {
                    f[p..p + 9].copy_from_slice(ver);
                    f[p + 21] = (delay >> 4) as u8;
                    f[p + 22] = (((delay & 0x0F) << 4) | (pad >> 8)) as u8;
                    f[p + 23] = (pad & 0xFF) as u8;
                }
            }
            Vbr::Vbri => {
                let p = 4 + 32;
                f[p..p + 4].copy_from_slice(b"VBRI");
                f[p + 4..p + 6].copy_from_slice(&1u16.to_be_bytes());
                f[p + 10..p + 14].copy_from_slice(&(audio_bytes as u32).to_be_bytes());
                f[p + 14..p + 18].copy_from_slice(&s.audio_frames.to_be_bytes());
            }
            Vbr::None => {}
        }
        out.extend_from_slice(&f);
    }
    for _ in 0..s.audio_frames {
        let mut f = vec![0u8; s.frame_len];
        f[..4].copy_from_slice(&s.header);
        out.extend_from_slice(&f);
    }
    if s.id3v1 {
        let mut t = vec![0u8; 128];
        t[..3].copy_from_slice(b"TAG");
        out.extend_from_slice(&t);
    }
    out
}

pub fn bx(typ: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut v = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
    v.extend_from_slice(typ);
    v.extend_from_slice(payload);
    v
}

fn cat(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}

/// `mvhd`/`mdhd` version 0 payload.
fn times(timescale: u32, duration: u32) -> Vec<u8> {
    let mut p = vec![0u8; 12];
    p.extend_from_slice(&timescale.to_be_bytes());
    p.extend_from_slice(&duration.to_be_bytes());
    p.resize(p.len() + 80, 0);
    p
}

pub struct M4aSpec {
    pub entry: [u8; 4],
    pub sample_rate: u32,
    pub channels: u16,
    pub media_samples: u32,
    /// `(segment duration in ms, media time in samples)`.
    pub edit: Option<(u32, i32)>,
    pub itunsmpb: Option<String>,
}

pub fn build_m4a(s: &M4aSpec) -> Vec<u8> {
    let mut stsd_entry = vec![0u8; 16];
    stsd_entry.extend_from_slice(&s.channels.to_be_bytes());
    stsd_entry.extend_from_slice(&16u16.to_be_bytes());
    stsd_entry.extend_from_slice(&[0u8; 4]);
    stsd_entry.extend_from_slice(&(s.sample_rate << 16).to_be_bytes());
    let stsd = cat(&[vec![0, 0, 0, 0, 0, 0, 0, 1], bx(&s.entry, &stsd_entry)]);
    let mut hdlr = vec![0u8; 8];
    hdlr.extend_from_slice(b"soun");
    hdlr.extend_from_slice(&[0u8; 13]);
    let mdia = cat(&[
        bx(b"mdhd", &times(s.sample_rate, s.media_samples)),
        bx(b"hdlr", &hdlr),
        bx(b"minf", &bx(b"stbl", &bx(b"stsd", &stsd))),
    ]);
    let mut trak = Vec::new();
    if let Some((seg, media)) = s.edit {
        let mut elst = vec![0u8, 0, 0, 0, 0, 0, 0, 2];
        // An empty edit first (media time -1) to check it is skipped.
        elst.extend_from_slice(&0u32.to_be_bytes());
        elst.extend_from_slice(&(-1i32).to_be_bytes());
        elst.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        elst.extend_from_slice(&seg.to_be_bytes());
        elst.extend_from_slice(&media.to_be_bytes());
        elst.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        trak.extend(bx(b"edts", &bx(b"elst", &elst)));
    }
    trak.extend(bx(b"mdia", &mdia));
    let mut moov = cat(&[bx(b"mvhd", &times(1000, 0)), bx(b"trak", &trak)]);
    if let Some(smpb) = &s.itunsmpb {
        let mut mean = vec![0u8; 4];
        mean.extend_from_slice(b"com.apple.iTunes");
        let mut name = vec![0u8; 4];
        name.extend_from_slice(b"iTunSMPB");
        let mut data = vec![0, 0, 0, 1, 0, 0, 0, 0];
        data.extend_from_slice(smpb.as_bytes());
        let item = cat(&[bx(b"mean", &mean), bx(b"name", &name), bx(b"data", &data)]);
        let ilst = bx(b"ilst", &bx(b"----", &item));
        let mut mhdlr = vec![0u8; 8];
        mhdlr.extend_from_slice(b"mdir");
        mhdlr.extend_from_slice(&[0u8; 13]);
        let meta = cat(&[vec![0u8; 4], bx(b"hdlr", &mhdlr), ilst]);
        moov.extend(bx(b"udta", &bx(b"meta", &meta)));
    }
    let mut ftyp = b"M4A ".to_vec();
    ftyp.extend_from_slice(&[0, 0, 0, 0]);
    ftyp.extend_from_slice(b"M4A isom");
    // mdat before moov to check the top-level walk skips it.
    cat(&[
        bx(b"ftyp", &ftyp),
        bx(b"mdat", &[0u8; 4096]),
        bx(b"moov", &moov),
    ])
}

/// 16-bit PCM WAV of silence.
pub fn build_wav(sample_rate: u32, channels: u16, frames: u32) -> Vec<u8> {
    let block = u32::from(channels) * 2;
    let data_len = frames * block;
    let mut v = b"RIFF".to_vec();
    v.extend_from_slice(&(36 + data_len).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&channels.to_le_bytes());
    v.extend_from_slice(&sample_rate.to_le_bytes());
    v.extend_from_slice(&(sample_rate * block).to_le_bytes());
    v.extend_from_slice(&(block as u16).to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&data_len.to_le_bytes());
    v.resize(v.len() + data_len as usize, 0);
    v
}

pub fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}
