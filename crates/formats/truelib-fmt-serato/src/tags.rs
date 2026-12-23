//! Reading the raw Serato tag payloads out of an audio file (read only).
//!
//! * MP3 / AIFF / WAV: ID3v2 `GEOB` frames, identified by their description.
//! * FLAC / Ogg Vorbis: Vorbis comments `SERATO_*` holding base64 of a wrapped payload.
//! * MP4 / M4A: freeform atoms `----:com.serato.dj:<name>` holding base64.
//!
//! The file is opened read-only and never modified.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use lofty::config::ParseOptions;
use lofty::file::{AudioFile, FileType};
use lofty::id3::v2::{Frame, GeneralEncapsulatedObject, Id3v2Tag};
use lofty::mp4::{AtomData, AtomIdent};
use lofty::ogg::tag::VorbisComments;
use lofty::probe::Probe;

use crate::geob::{decode_serato_base64, unwrap_container};

/// The payloads found in one file, as GEOB bodies.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawTags {
    /// `Serato Markers2`.
    pub markers2: Option<Vec<u8>>,
    /// `Serato Markers_` (legacy).
    pub markers_legacy: Option<Vec<u8>>,
    /// `Serato BeatGrid`.
    pub beatgrid: Option<Vec<u8>>,
    /// `Serato Autotags`.
    pub autotags: Option<Vec<u8>>,
}

impl RawTags {
    /// `true` if no Serato tag was found.
    pub fn is_empty(&self) -> bool {
        *self == RawTags::default()
    }

    fn set(&mut self, which: Kind, data: Vec<u8>) {
        let slot = match which {
            Kind::Markers2 => &mut self.markers2,
            Kind::MarkersLegacy => &mut self.markers_legacy,
            Kind::BeatGrid => &mut self.beatgrid,
            Kind::Autotags => &mut self.autotags,
        };
        if slot.is_none() {
            *slot = Some(data);
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Markers2,
    MarkersLegacy,
    BeatGrid,
    Autotags,
}

/// ID3 `GEOB` descriptions.
const GEOB_NAMES: [(&str, Kind); 4] = [
    ("Serato Markers2", Kind::Markers2),
    ("Serato Markers_", Kind::MarkersLegacy),
    ("Serato BeatGrid", Kind::BeatGrid),
    ("Serato Autotags", Kind::Autotags),
];

/// Vorbis comment keys.
const VORBIS_NAMES: [(&str, Kind); 4] = [
    ("SERATO_MARKERS_V2", Kind::Markers2),
    ("SERATO_MARKERS", Kind::MarkersLegacy),
    ("SERATO_BEATGRID", Kind::BeatGrid),
    ("SERATO_AUTOTAGS", Kind::Autotags),
];

/// MP4 freeform atom names (after `com.serato.dj`).
const MP4_NAMES: [(&str, Kind); 4] = [
    ("markersv2", Kind::Markers2),
    ("markers", Kind::MarkersLegacy),
    ("beatgrid", Kind::BeatGrid),
    ("autotags", Kind::Autotags),
];

fn from_id3(tag: &Id3v2Tag, out: &mut RawTags) {
    for frame in tag.iter() {
        let Frame::Binary(b) = frame else { continue };
        if b.id().as_str() != "GEOB" {
            continue;
        }
        let Ok(geob) = GeneralEncapsulatedObject::parse(
            &b.data,
            lofty::config::ParsingMode::Relaxed,
            b.flags(),
        ) else {
            continue;
        };
        let Some(desc) = geob.descriptor.as_deref() else {
            continue;
        };
        if let Some((_, kind)) = GEOB_NAMES.iter().find(|(n, _)| *n == desc) {
            out.set(*kind, geob.data);
        }
    }
}

fn from_vorbis(vc: &VorbisComments, out: &mut RawTags) {
    for (key, kind) in VORBIS_NAMES {
        if let Some(v) = vc.get(key) {
            if let Ok(bytes) = decode_serato_base64(v.as_bytes()) {
                out.set(kind, unwrap_container(&bytes));
            }
        }
    }
}

fn from_ilst(ilst: &lofty::mp4::Ilst, out: &mut RawTags) {
    for (name, kind) in MP4_NAMES {
        let ident = AtomIdent::Freeform {
            mean: "com.serato.dj".into(),
            name: name.into(),
        };
        let Some(atom) = ilst.get(&ident) else {
            continue;
        };
        for d in atom.data() {
            let bytes: Vec<u8> = match d {
                AtomData::UTF8(s) | AtomData::UTF16(s) => s.as_bytes().to_vec(),
                AtomData::Unknown { data, .. } => data.clone(),
                _ => continue,
            };
            if let Ok(decoded) = decode_serato_base64(&bytes) {
                out.set(kind, unwrap_container(&decoded));
                break;
            }
        }
    }
}

/// Reads the Serato payloads of the audio file at `path`.
///
/// # Errors
/// A message when the file cannot be opened or parsed.
pub fn read_raw_tags(path: &Path) -> Result<RawTags, String> {
    let probe = Probe::open(path).map_err(|e| e.to_string())?;
    let file_type = probe
        .guess_file_type()
        .map_err(|e| e.to_string())?
        .file_type();
    let open = || {
        File::open(path)
            .map(BufReader::new)
            .map_err(|e| e.to_string())
    };
    let opts = ParseOptions::new();
    let mut out = RawTags::default();
    let es = |e: lofty::error::FileParseError| e.to_string();
    match file_type {
        Some(FileType::Mpeg) => {
            let f = lofty::mpeg::MpegFile::read_from(&mut open()?, opts).map_err(es)?;
            if let Some(t) = f.id3v2() {
                from_id3(t, &mut out);
            }
        }
        Some(FileType::Aiff) => {
            let f = lofty::iff::aiff::AiffFile::read_from(&mut open()?, opts).map_err(es)?;
            if let Some(t) = f.id3v2() {
                from_id3(t, &mut out);
            }
        }
        Some(FileType::Wav) => {
            let f = lofty::iff::wav::WavFile::read_from(&mut open()?, opts).map_err(es)?;
            if let Some(t) = f.id3v2() {
                from_id3(t, &mut out);
            }
        }
        Some(FileType::Flac) => {
            let f = lofty::flac::FlacFile::read_from(&mut open()?, opts).map_err(es)?;
            if let Some(t) = f.id3v2() {
                from_id3(t, &mut out);
            }
            if let Some(v) = f.vorbis_comments() {
                from_vorbis(v, &mut out);
            }
        }
        Some(FileType::Vorbis) => {
            let f = lofty::ogg::VorbisFile::read_from(&mut open()?, opts).map_err(es)?;
            from_vorbis(f.vorbis_comments(), &mut out);
        }
        Some(FileType::Mp4) => {
            let f = lofty::mp4::Mp4File::read_from(&mut open()?, opts).map_err(es)?;
            if let Some(i) = f.ilst() {
                from_ilst(i, &mut out);
            }
        }
        _ => {}
    }
    Ok(out)
}
