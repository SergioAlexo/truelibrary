//! Test helpers: a writer for synthetic `_Serato_` folders (T20 will promote it) and tag
//! embedding into temp copies of the audio fixtures.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use lofty::config::WriteOptions;
use lofty::id3::v2::{BinaryFrame, Frame, FrameId, GeneralEncapsulatedObject, Id3v2Tag};
use lofty::tag::TagExt;
use lofty::TextEncoding;
use truelib_core::{Format, Location, ReadOptions};
use truelib_fmt_serato::geob::{wrap_container, Autotags, BeatGridTag, Markers2};
use truelib_fmt_serato::tlv::{encode_utf16be, write_field};
use truelib_fmt_serato::Serato;
use truelib_model::Library;

/// One `otrk` of a synthetic database.
pub struct TrackSpec {
    pub path: String,
    pub fields: Vec<([u8; 4], Vec<u8>)>,
}

impl TrackSpec {
    pub fn new(path: &str) -> TrackSpec {
        TrackSpec {
            path: path.to_string(),
            fields: Vec::new(),
        }
    }

    pub fn text(mut self, tag: &[u8; 4], v: &str) -> TrackSpec {
        self.fields.push((*tag, encode_utf16be(v)));
        self
    }

    pub fn num(mut self, tag: &[u8; 4], v: u32) -> TrackSpec {
        self.fields.push((*tag, v.to_be_bytes().to_vec()));
        self
    }

    pub fn flag(mut self, tag: &[u8; 4], v: bool) -> TrackSpec {
        self.fields.push((*tag, vec![u8::from(v)]));
        self
    }

    pub fn raw(mut self, tag: &[u8; 4], v: &[u8]) -> TrackSpec {
        self.fields.push((*tag, v.to_vec()));
        self
    }
}

pub fn database_bytes(version: &str, tracks: &[TrackSpec]) -> Vec<u8> {
    let mut out = Vec::new();
    write_field(&mut out, b"vrsn", &encode_utf16be(version));
    for t in tracks {
        let mut inner = Vec::new();
        write_field(&mut inner, b"pfil", &encode_utf16be(&t.path));
        for (tag, data) in &t.fields {
            write_field(&mut inner, tag, data);
        }
        write_field(&mut out, b"otrk", &inner);
    }
    out
}

pub fn crate_bytes(paths: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    write_field(
        &mut out,
        b"vrsn",
        &encode_utf16be("1.0/Serato ScratchLive Crate"),
    );
    let mut osrt = Vec::new();
    write_field(&mut osrt, b"tvcn", &encode_utf16be("track"));
    write_field(&mut osrt, b"brev", &[0]);
    write_field(&mut out, b"osrt", &osrt);
    for p in paths {
        let mut inner = Vec::new();
        write_field(&mut inner, b"ptrk", &encode_utf16be(p));
        write_field(&mut out, b"otrk", &inner);
    }
    out
}

/// Everything needed to lay out a `_Serato_` folder.
#[derive(Default)]
pub struct Layout<'a> {
    pub tracks: Vec<TrackSpec>,
    /// (crate name with `%%`, paths)
    pub crates: Vec<(&'a str, Vec<&'a str>)>,
    pub neworder: Vec<&'a str>,
    /// (name, raw .scrate bytes)
    pub smart: Vec<(&'a str, Vec<u8>)>,
}

pub fn write_serato(dir: &Path, l: &Layout) {
    std::fs::create_dir_all(dir.join("Subcrates")).unwrap();
    std::fs::create_dir_all(dir.join("SmartCrates")).unwrap();
    std::fs::write(
        dir.join("database V2"),
        database_bytes("2.0/Serato Scratch LIVE Database", &l.tracks),
    )
    .unwrap();
    for (name, paths) in &l.crates {
        std::fs::write(
            dir.join("Subcrates").join(format!("{name}.crate")),
            crate_bytes(paths),
        )
        .unwrap();
    }
    for (name, bytes) in &l.smart {
        std::fs::write(
            dir.join("SmartCrates").join(format!("{name}.scrate")),
            bytes,
        )
        .unwrap();
    }
    if !l.neworder.is_empty() {
        let mut s = String::from("[begin record]\n");
        for n in &l.neworder {
            s.push_str(&format!("[crate]{n}\n"));
        }
        s.push_str("[end record]\n");
        std::fs::write(dir.join("neworder.pref"), s).unwrap();
    }
}

pub fn smart_crate_bytes() -> Vec<u8> {
    let mut out = Vec::new();
    write_field(
        &mut out,
        b"vrsn",
        &encode_utf16be("1.0/Serato ScratchLive Smart Crate"),
    );
    let mut rule = Vec::new();
    write_field(&mut rule, b"trft", &[0, 0, 0, 1]);
    write_field(&mut rule, b"urpt", &[0, 0, 0, 2]);
    write_field(&mut out, b"rurt", &rule);
    out
}

/// Reads with the drive root pinned to `root`.
pub fn read(root: &Path, dir: &Path) -> Library {
    read_with(root, dir, &ReadOptions::default())
}

pub fn read_with(root: &Path, dir: &Path, o: &ReadOptions) -> Library {
    Serato::with_drive_root(root)
        .read(&Location::directory(dir), o)
        .expect("read")
}

pub fn audio(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/fixtures/audio")
        .join(name)
}

/// ID3 GEOB frames into an mp3 / aiff / wav file.
pub fn embed_id3(path: &Path, frames: &[(&str, Vec<u8>)]) {
    let mut tag = Id3v2Tag::new();
    for (desc, data) in frames {
        let g = GeneralEncapsulatedObject::new(
            TextEncoding::Latin1,
            Some("application/octet-stream".into()),
            None,
            Some((*desc).into()),
            data.clone(),
        );
        let bytes = g.as_bytes(WriteOptions::default()).unwrap();
        tag.insert(Frame::Binary(BinaryFrame::new(
            FrameId::new("GEOB").unwrap(),
            bytes,
        )));
    }
    tag.save_to_path(path, WriteOptions::default()).unwrap();
}

pub fn embed_vorbis(path: &Path, items: &[(&str, &str, Vec<u8>)]) {
    use base64::Engine;
    use lofty::ogg::tag::VorbisComments;
    let mut vc = VorbisComments::new();
    for (key, desc, data) in items {
        let wrapped = wrap_container(desc, data);
        vc.push(
            (*key).into(),
            base64::engine::general_purpose::STANDARD.encode(wrapped),
        );
    }
    vc.save_to_path(path, WriteOptions::default()).unwrap();
}

pub fn embed_mp4(path: &Path, items: &[(&str, Vec<u8>)]) {
    use base64::Engine;
    use lofty::mp4::{Atom, AtomData, AtomIdent, Ilst};
    let mut ilst = Ilst::new();
    for (name, data) in items {
        ilst.insert(Atom::new(
            AtomIdent::Freeform {
                mean: "com.serato.dj".into(),
                name: (*name).to_string().into(),
            },
            AtomData::UTF8(base64::engine::general_purpose::STANDARD.encode(data)),
        ));
    }
    ilst.save_to_path(path, WriteOptions::default()).unwrap();
}

/// A representative set of payloads.
pub fn sample_markers2() -> Markers2 {
    use truelib_fmt_serato::geob::Marker2Entry as E;
    use truelib_model::Rgb;
    Markers2 {
        entries: vec![
            E::Color(Rgb(0x33, 0x99, 0xFF)),
            E::BpmLock(true),
            E::Cue {
                index: 0,
                pos_ms: 1500,
                color: Rgb(0xCC, 0, 0),
                name: "Intro".into(),
            },
            E::Cue {
                index: 3,
                pos_ms: 30_250,
                color: Rgb(0, 0xCC, 0xCC),
                name: String::new(),
            },
            E::Loop {
                index: 1,
                start_ms: 8000,
                end_ms: 12_000,
                color: Rgb(0x27, 0xAA, 0xE1),
                locked: true,
                name: "Loop A".into(),
            },
            E::Unknown {
                name: "FLIP".into(),
                data: vec![0, 1, 2, 3],
            },
        ],
    }
}

pub fn sample_beatgrid() -> BeatGridTag {
    use truelib_fmt_serato::geob::GridSegment;
    BeatGridTag {
        segments: vec![
            GridSegment {
                pos_secs: 0.5,
                beats_to_next: 8,
            },
            GridSegment {
                pos_secs: 4.5,
                beats_to_next: 16,
            },
        ],
        terminal: Some((14.5, 150.0)),
        footer: 0,
    }
}

pub fn sample_autotags() -> Autotags {
    Autotags {
        bpm: 120.0,
        auto_gain: 1.234,
        gain_db: -2.5,
    }
}
