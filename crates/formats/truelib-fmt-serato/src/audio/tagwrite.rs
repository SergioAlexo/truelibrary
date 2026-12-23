//! Writing the Serato tags (and optionally the standard BPM / key tags) into an audio file
//! with `lofty`, inside the audio-payload guard.
//!
//! Only the items named in a [`TagEdit`] are replaced. Every other frame / comment / atom
//! (Serato's own `Overview`, `Analysis`, `Offsets_`, `Autotags`, legacy `Markers_`, cover art,
//! titles, ...) is carried through by lofty. After saving, the work copy is re-read and
//! **every other item must compare equal to what was read before**; otherwise the file is
//! skipped (lofty could not preserve something losslessly) and left untouched.
//!
//! The tags are always read with lofty's `Strict` parsing mode: a tag that is not strictly
//! parseable might silently lose items on a rewrite, so such files are skipped.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use lofty::config::{ParseOptions, ParsingMode, WriteOptions};
use lofty::file::{AudioFile, FileType};
use lofty::id3::v2::{
    BinaryFrame, Frame, FrameId, GeneralEncapsulatedObject, Id3v2Tag, Id3v2Version,
    TextInformationFrame,
};
use lofty::mp4::{Atom, AtomData, AtomIdent, DataType, Ilst};
use lofty::ogg::tag::VorbisComments;
use lofty::ogg::OggPictureStorage;
use lofty::probe::Probe;
use lofty::tag::TagExt;
use lofty::TextEncoding;

use super::guard::{guarded_rewrite, GuardError};
use super::payload::{detect, Container};
use crate::geob::{decode_serato_base64, unwrap_container, wrap_container};

/// What to put into one file. `None` leaves the item exactly as it is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TagEdit {
    /// `Serato Markers2` GEOB body.
    pub markers2: Option<Vec<u8>>,
    /// `Serato BeatGrid` GEOB body.
    pub beatgrid: Option<Vec<u8>>,
    /// Standard BPM tag (`TBPM` / `BPM` / `tmpo`).
    pub bpm: Option<f64>,
    /// Standard initial-key tag (`TKEY` / `INITIALKEY` / `initialkey`).
    pub key: Option<String>,
}

impl TagEdit {
    /// `true` if nothing would change.
    pub fn is_empty(&self) -> bool {
        *self == TagEdit::default()
    }
}

/// The BPM text written to the standard tags: integer if it is one, else two decimals.
pub fn bpm_text(bpm: f64) -> String {
    if (bpm - bpm.round()).abs() < 0.005 {
        format!("{:.0}", bpm.round())
    } else {
        format!("{bpm:.2}")
    }
}

/// Writes `edit` into the file at `path` (guarded; see [`guarded_rewrite`]).
///
/// # Errors
/// [`GuardError`]; in every case the file at `path` is unchanged.
pub fn write_tags(path: &Path, edit: &TagEdit) -> Result<(), GuardError> {
    if edit.is_empty() {
        return Ok(());
    }
    guarded_rewrite(path, |work| apply(work, edit))
}

fn strict() -> ParseOptions {
    ParseOptions::new()
        .parsing_mode(ParsingMode::Strict)
        .read_properties(false)
}

fn reader(path: &Path) -> Result<BufReader<File>, String> {
    File::open(path)
        .map(BufReader::new)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Applies `edit` to `path` (the private work copy) and verifies the result.
pub fn apply(path: &Path, edit: &TagEdit) -> Result<(), String> {
    let ft = Probe::open(path)
        .map_err(|e| e.to_string())?
        .guess_file_type()
        .map_err(|e| e.to_string())?
        .file_type();
    let c = detect(path)?;
    match (ft, c) {
        (Some(FileType::Mpeg), Container::Mp3)
        | (Some(FileType::Aiff), Container::Aiff)
        | (Some(FileType::Wav), Container::Wav) => id3(path, ft, edit),
        (Some(FileType::Flac), Container::Flac) | (Some(FileType::Vorbis), Container::Ogg) => {
            vorbis(path, ft, edit)
        }
        (Some(FileType::Mp4), Container::Mp4) => mp4(path, edit),
        (other, c) => Err(format!(
            "unsupported or inconsistent container (lofty: {other:?}, detected: {c:?})"
        )),
    }
}

// ---------------------------------------------------------------------------------------
// ID3v2 (MP3 / AIFF / WAV)

const GEOB_MARKERS2: &str = "Serato Markers2";
const GEOB_BEATGRID: &str = "Serato BeatGrid";

fn read_id3(path: &Path, ft: Option<FileType>) -> Result<Option<Id3v2Tag>, String> {
    let mut r = reader(path)?;
    let es = |e: lofty::error::FileParseError| e.to_string();
    Ok(match ft {
        Some(FileType::Mpeg) => lofty::mpeg::MpegFile::read_from(&mut r, strict())
            .map_err(es)?
            .id3v2()
            .cloned(),
        Some(FileType::Aiff) => lofty::iff::aiff::AiffFile::read_from(&mut r, strict())
            .map_err(es)?
            .id3v2()
            .cloned(),
        Some(FileType::Wav) => lofty::iff::wav::WavFile::read_from(&mut r, strict())
            .map_err(es)?
            .id3v2()
            .cloned(),
        _ => return Err("not an ID3 container".to_string()),
    })
}

fn geob_desc(f: &Frame<'_>) -> Option<String> {
    let Frame::Binary(b) = f else { return None };
    if b.id().as_str() != "GEOB" {
        return None;
    }
    GeneralEncapsulatedObject::parse(&b.data, ParsingMode::Relaxed, b.flags())
        .ok()
        .and_then(|g| g.descriptor)
}

fn is_managed_id3(f: &Frame<'_>, e: &TagEdit) -> bool {
    if let Some(d) = geob_desc(f) {
        return (e.markers2.is_some() && d == GEOB_MARKERS2)
            || (e.beatgrid.is_some() && d == GEOB_BEATGRID);
    }
    let id = f.id().as_str();
    (e.bpm.is_some() && id == "TBPM") || (e.key.is_some() && id == "TKEY")
}

fn geob_frame(desc: &str, data: &[u8]) -> Result<Frame<'static>, String> {
    let g = GeneralEncapsulatedObject::new(
        TextEncoding::Latin1,
        Some("application/octet-stream".into()),
        None,
        Some(desc.into()),
        data.to_vec(),
    );
    let bytes = g
        .as_bytes(WriteOptions::default())
        .map_err(|e| e.to_string())?;
    Ok(Frame::Binary(BinaryFrame::new(
        FrameId::new("GEOB").map_err(|e| e.to_string())?,
        bytes,
    )))
}

fn text_frame(id: &'static str, value: &str) -> Result<Frame<'static>, String> {
    let enc = if value.is_ascii() {
        TextEncoding::Latin1
    } else {
        TextEncoding::UTF16
    };
    Ok(Frame::Text(TextInformationFrame::new(
        FrameId::new(id).map_err(|e| e.to_string())?,
        enc,
        value.to_string(),
    )))
}

fn id3(path: &Path, ft: Option<FileType>, e: &TagEdit) -> Result<(), String> {
    let mut tag = read_id3(path, ft)?.unwrap_or_default();
    if tag.original_version() == Id3v2Version::V2 {
        return Err("ID3v2.2 tags are not rewritten".to_string());
    }
    let v23 = tag.original_version() == Id3v2Version::V3;
    let others: Vec<Frame<'static>> = tag
        .iter()
        .filter(|f| !is_managed_id3(f, e))
        .cloned()
        .collect();
    tag.retain(|f| !is_managed_id3(f, e));
    let mut wanted: Vec<Frame<'static>> = Vec::new();
    if let Some(m) = &e.markers2 {
        wanted.push(geob_frame(GEOB_MARKERS2, m)?);
    }
    if let Some(g) = &e.beatgrid {
        wanted.push(geob_frame(GEOB_BEATGRID, g)?);
    }
    if let Some(b) = e.bpm {
        wanted.push(text_frame("TBPM", &bpm_text(b))?);
    }
    if let Some(k) = &e.key {
        wanted.push(text_frame("TKEY", k)?);
    }
    for f in &wanted {
        tag.insert(f.clone());
    }
    let mut wo = WriteOptions::default();
    if v23 {
        wo = wo.use_id3v23(true);
    }
    tag.save_to_path(path, wo).map_err(|e| e.to_string())?;

    // Verify against a fresh strict parse of the written copy.
    let after = read_id3(path, ft)?.ok_or("tag missing after writing")?;
    let after_others: Vec<&Frame<'static>> =
        after.iter().filter(|f| !is_managed_id3(f, e)).collect();
    if !same_multiset(&others, &after_others) {
        return Err("lofty could not preserve the other ID3 frames losslessly".to_string());
    }
    for w in &wanted {
        // Compare the decoded GEOB, not the framing bytes.
        let ok = match geob_desc(w) {
            Some(d) => after.iter().any(|f| {
                geob_desc(f).as_deref() == Some(d.as_str()) && geob_data(f) == geob_data(w)
            }),
            None => after
                .iter()
                .any(|f| f.id().as_str() == w.id().as_str() && frame_text(f) == frame_text(w)),
        };
        if !ok {
            return Err("written frame does not read back identically".to_string());
        }
    }
    Ok(())
}

fn geob_data(f: &Frame<'_>) -> Option<Vec<u8>> {
    let Frame::Binary(b) = f else { return None };
    GeneralEncapsulatedObject::parse(&b.data, ParsingMode::Relaxed, b.flags())
        .ok()
        .map(|g| g.data)
}

fn frame_text(f: &Frame<'_>) -> Option<String> {
    match f {
        Frame::Text(t) => Some(t.value.to_string()),
        _ => None,
    }
}

fn same_multiset(a: &[Frame<'static>], b: &[&Frame<'static>]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut used = vec![false; b.len()];
    'outer: for x in a {
        for (i, y) in b.iter().enumerate() {
            if !used[i] && x == *y {
                used[i] = true;
                continue 'outer;
            }
        }
        return false;
    }
    true
}

// ---------------------------------------------------------------------------------------
// Vorbis comments (FLAC / Ogg Vorbis)

const VC_MARKERS2: &str = "SERATO_MARKERS_V2";
const VC_BEATGRID: &str = "SERATO_BEATGRID";

fn read_vorbis(path: &Path, ft: Option<FileType>) -> Result<VorbisComments, String> {
    let mut r = reader(path)?;
    let es = |e: lofty::error::FileParseError| e.to_string();
    match ft {
        Some(FileType::Flac) => Ok(lofty::flac::FlacFile::read_from(&mut r, strict())
            .map_err(es)?
            .vorbis_comments()
            .cloned()
            .unwrap_or_default()),
        Some(FileType::Vorbis) => Ok(lofty::ogg::VorbisFile::read_from(&mut r, strict())
            .map_err(es)?
            .vorbis_comments()
            .clone()),
        _ => Err("not a Vorbis-comment container".to_string()),
    }
}

fn vc_managed(key: &str, e: &TagEdit) -> bool {
    let k = key.to_ascii_uppercase();
    (e.markers2.is_some() && k == VC_MARKERS2)
        || (e.beatgrid.is_some() && k == VC_BEATGRID)
        || (e.bpm.is_some() && k == "BPM")
        || (e.key.is_some() && k == "INITIALKEY")
}

fn vc_others(vc: &VorbisComments, e: &TagEdit) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = vc
        .items()
        .filter(|(k, _)| !vc_managed(k, e))
        .map(|(k, val)| (k.to_ascii_uppercase(), val.to_string()))
        .collect();
    v.sort();
    v
}

fn vc_pictures(vc: &VorbisComments) -> Vec<Vec<u8>> {
    vc.pictures()
        .iter()
        .map(|(p, _)| p.data().to_vec())
        .collect()
}

fn vorbis(path: &Path, ft: Option<FileType>, e: &TagEdit) -> Result<(), String> {
    let mut vc = read_vorbis(path, ft)?;
    let others = vc_others(&vc, e);
    let pictures = vc_pictures(&vc);
    let mut want: Vec<(&str, String)> = Vec::new();
    if let Some(m) = &e.markers2 {
        want.push((
            VC_MARKERS2,
            STANDARD.encode(wrap_container(GEOB_MARKERS2, m)),
        ));
    }
    if let Some(g) = &e.beatgrid {
        want.push((
            VC_BEATGRID,
            STANDARD.encode(wrap_container(GEOB_BEATGRID, g)),
        ));
    }
    if let Some(b) = e.bpm {
        want.push(("BPM", bpm_text(b)));
    }
    if let Some(k) = &e.key {
        want.push(("INITIALKEY", k.clone()));
    }
    for (k, v) in &want {
        // Remove every spelling of the key first (Vorbis keys are case-insensitive).
        let existing: Vec<String> = vc
            .items()
            .map(|(k, _)| k.to_string())
            .filter(|x| x.eq_ignore_ascii_case(k))
            .collect();
        for x in existing {
            let _ = vc.remove(&x).count();
        }
        vc.push((*k).to_string(), v.clone());
    }
    vc.save_to_path(path, WriteOptions::default())
        .map_err(|e| e.to_string())?;

    let after = read_vorbis(path, ft)?;
    if vc_others(&after, e) != others || vc_pictures(&after) != pictures {
        return Err("lofty could not preserve the other Vorbis comments losslessly".to_string());
    }
    for (k, v) in &want {
        let got = after.get(k);
        if got != Some(v.as_str()) {
            return Err(format!("{k} does not read back identically"));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// MP4 / M4A

fn serato_ident(name: &str) -> AtomIdent<'static> {
    AtomIdent::Freeform {
        mean: "com.serato.dj".into(),
        name: name.to_string().into(),
    }
}

fn key_ident() -> AtomIdent<'static> {
    AtomIdent::Freeform {
        mean: "com.apple.iTunes".into(),
        name: "initialkey".into(),
    }
}

fn tmpo_ident() -> AtomIdent<'static> {
    AtomIdent::Fourcc(*b"tmpo")
}

fn read_ilst(path: &Path) -> Result<Ilst, String> {
    let mut r = reader(path)?;
    Ok(lofty::mp4::Mp4File::read_from(&mut r, strict())
        .map_err(|e| e.to_string())?
        .ilst()
        .cloned()
        .unwrap_or_default())
}

fn managed_mp4(ident: &AtomIdent<'_>, e: &TagEdit) -> bool {
    (e.markers2.is_some() && *ident == serato_ident("markersv2"))
        || (e.beatgrid.is_some() && *ident == serato_ident("beatgrid"))
        || (e.bpm.is_some() && *ident == tmpo_ident())
        || (e.key.is_some() && *ident == key_ident())
}

/// `true` if the existing atom stores its payload in the wrapped (`mime\0\0desc\0`) form.
fn existing_is_wrapped(ilst: &Ilst, ident: &AtomIdent<'_>) -> bool {
    let Some(atom) = ilst.get(ident) else {
        return false;
    };
    atom.data().any(|d| {
        let bytes: Vec<u8> = match d {
            AtomData::UTF8(s) | AtomData::UTF16(s) => s.as_bytes().to_vec(),
            AtomData::Unknown { data, .. } => data.clone(),
            _ => return false,
        };
        decode_serato_base64(&bytes)
            .map(|b| b.starts_with(b"application/") && unwrap_container(&b) != b)
            .unwrap_or(false)
    })
}

fn mp4(path: &Path, e: &TagEdit) -> Result<(), String> {
    let mut ilst = read_ilst(path)?;
    let others: Vec<Atom<'static>> = (&ilst)
        .into_iter()
        .filter(|a| !managed_mp4(a.ident(), e))
        .cloned()
        .collect();
    let mut want: Vec<Atom<'static>> = Vec::new();
    let mut put = |name: &str, desc: &str, data: &[u8], ilst: &Ilst| {
        let ident = serato_ident(name);
        // New atoms store the bare payload; an existing atom's style is kept.
        let text = if existing_is_wrapped(ilst, &ident) {
            STANDARD.encode(wrap_container(desc, data))
        } else {
            STANDARD.encode(data)
        };
        want.push(Atom::new(ident, AtomData::UTF8(text)));
    };
    if let Some(m) = &e.markers2 {
        put("markersv2", GEOB_MARKERS2, m, &ilst);
    }
    if let Some(g) = &e.beatgrid {
        put("beatgrid", GEOB_BEATGRID, g, &ilst);
    }
    if let Some(b) = e.bpm {
        let v = u16::try_from(b.round() as i64).unwrap_or(0);
        want.push(Atom::new(
            tmpo_ident(),
            AtomData::Unknown {
                code: DataType::BeSignedInteger,
                data: v.to_be_bytes().to_vec(),
            },
        ));
    }
    if let Some(k) = &e.key {
        want.push(Atom::new(key_ident(), AtomData::UTF8(k.clone())));
    }
    ilst.retain(|a| !managed_mp4(a.ident(), e));
    for a in &want {
        ilst.insert(a.clone());
    }
    ilst.save_to_path(path, WriteOptions::default())
        .map_err(|e| e.to_string())?;

    let after = read_ilst(path)?;
    let after_others: Vec<Atom<'static>> = (&after)
        .into_iter()
        .filter(|a| !managed_mp4(a.ident(), e))
        .cloned()
        .collect();
    if after_others.len() != others.len() || !others.iter().all(|a| after_others.contains(a)) {
        return Err("lofty could not preserve the other MP4 atoms losslessly".to_string());
    }
    for w in &want {
        let Some(got) = after.get(w.ident()) else {
            return Err("written atom is missing after saving".to_string());
        };
        // `tmpo` is stored as a 16-bit integer and read back as an integer variant.
        if *w.ident() != tmpo_ident()
            && got.data().collect::<Vec<_>>() != w.data().collect::<Vec<_>>()
        {
            return Err("written atom does not read back identically".to_string());
        }
    }
    Ok(())
}
