//! The audio-safety tests of T20: for every container the audio payload must be bit-identical
//! after the tags are written, unrelated tags must survive, and every failure mode must leave
//! the original file untouched. All files are temp copies of the committed synthetic audio.

mod common;

use std::fs;
use std::path::Path;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use common::*;
use lofty::config::{ParseOptions, WriteOptions};
use lofty::file::{AudioFile, FileType};
use lofty::id3::v2::{BinaryFrame, Frame, FrameId, GeneralEncapsulatedObject, Id3v2Tag};
use lofty::mp4::{Atom, AtomData, AtomIdent, Ilst};
use lofty::ogg::tag::VorbisComments;
use lofty::probe::Probe;
use lofty::tag::{Accessor, TagExt};
use lofty::TextEncoding;
use truelib_fmt_serato::audio::guard::{guarded_rewrite, GuardError};
use truelib_fmt_serato::audio::payload::{detect, payload_hash, Container};
use truelib_fmt_serato::audio::tagwrite::{write_tags, TagEdit};
use truelib_fmt_serato::geob::{wrap_container, Markers2};
use truelib_fmt_serato::tags::read_raw_tags;

const OVERVIEW: &[u8] = b"\x01\x05overview-blob-that-must-survive-byte-for-byte\x00\xff\x7f";

fn file_type(p: &Path) -> FileType {
    Probe::open(p)
        .unwrap()
        .guess_file_type()
        .unwrap()
        .file_type()
        .expect("known type")
}

/// Puts unrelated tags (title, Serato Overview, Serato Autotags) into the file.
fn seed(p: &Path) {
    let autotags = sample_autotags().encode();
    match file_type(p) {
        FileType::Mpeg | FileType::Aiff | FileType::Wav => {
            let mut tag = Id3v2Tag::new();
            tag.set_title("Seeded Title".to_string());
            tag.set_artist("Seeded Artist".to_string());
            for (desc, data) in [
                ("Serato Overview", OVERVIEW.to_vec()),
                ("Serato Autotags", autotags),
            ] {
                let g = GeneralEncapsulatedObject::new(
                    TextEncoding::Latin1,
                    Some("application/octet-stream".into()),
                    None,
                    Some(desc.into()),
                    data,
                );
                let bytes = g.as_bytes(WriteOptions::default()).unwrap();
                tag.insert(Frame::Binary(BinaryFrame::new(
                    FrameId::new("GEOB").unwrap(),
                    bytes,
                )));
            }
            tag.save_to_path(p, WriteOptions::default()).unwrap();
        }
        FileType::Flac | FileType::Vorbis => {
            let mut vc = VorbisComments::new();
            vc.set_title("Seeded Title".to_string());
            vc.set_artist("Seeded Artist".to_string());
            for (key, desc, data) in [
                ("SERATO_OVERVIEW", "Serato Overview", OVERVIEW.to_vec()),
                ("SERATO_AUTOTAGS", "Serato Autotags", autotags),
            ] {
                vc.push(
                    key.to_string(),
                    STANDARD.encode(wrap_container(desc, &data)),
                );
            }
            vc.save_to_path(p, WriteOptions::default()).unwrap();
        }
        FileType::Mp4 => {
            let mut ilst = Ilst::new();
            ilst.set_title("Seeded Title".to_string());
            ilst.set_artist("Seeded Artist".to_string());
            for (name, data) in [("overview", OVERVIEW.to_vec()), ("autotags", autotags)] {
                ilst.insert(Atom::new(
                    AtomIdent::Freeform {
                        mean: "com.serato.dj".into(),
                        name: name.to_string().into(),
                    },
                    AtomData::UTF8(STANDARD.encode(data)),
                ));
            }
            ilst.save_to_path(p, WriteOptions::default()).unwrap();
        }
        other => panic!("unexpected {other:?}"),
    }
}

/// Everything in the file's tags except what the writer manages, as comparable text.
fn unmanaged(p: &Path, managed: &[&str]) -> Vec<String> {
    let ft = file_type(p);
    let open = || std::io::BufReader::new(fs::File::open(p).unwrap());
    let mut out: Vec<String> = Vec::new();
    match ft {
        FileType::Mpeg | FileType::Aiff | FileType::Wav => {
            let tag = match ft {
                FileType::Mpeg => {
                    lofty::mpeg::MpegFile::read_from(&mut open(), ParseOptions::new())
                        .unwrap()
                        .id3v2()
                        .cloned()
                }
                FileType::Aiff => {
                    lofty::iff::aiff::AiffFile::read_from(&mut open(), ParseOptions::new())
                        .unwrap()
                        .id3v2()
                        .cloned()
                }
                _ => lofty::iff::wav::WavFile::read_from(&mut open(), ParseOptions::new())
                    .unwrap()
                    .id3v2()
                    .cloned(),
            };
            for f in &tag.expect("id3v2 tag") {
                let desc = match f {
                    Frame::Binary(b) if b.id().as_str() == "GEOB" => {
                        GeneralEncapsulatedObject::parse(
                            &b.data,
                            lofty::config::ParsingMode::Relaxed,
                            b.flags(),
                        )
                        .ok()
                        .and_then(|g| g.descriptor)
                        .unwrap_or_default()
                    }
                    _ => String::new(),
                };
                if managed.contains(&desc.as_str()) || managed.contains(&f.id().as_str()) {
                    continue;
                }
                out.push(format!("{desc}|{f:?}"));
            }
        }
        FileType::Flac | FileType::Vorbis => {
            let vc = if ft == FileType::Flac {
                lofty::flac::FlacFile::read_from(&mut open(), ParseOptions::new())
                    .unwrap()
                    .vorbis_comments()
                    .cloned()
                    .unwrap()
            } else {
                lofty::ogg::VorbisFile::read_from(&mut open(), ParseOptions::new())
                    .unwrap()
                    .vorbis_comments()
                    .clone()
            };
            for (k, v) in vc.items() {
                if !managed.iter().any(|m| m.eq_ignore_ascii_case(k)) {
                    out.push(format!("{k}={v}"));
                }
            }
        }
        FileType::Mp4 => {
            let ilst = lofty::mp4::Mp4File::read_from(&mut open(), ParseOptions::new())
                .unwrap()
                .ilst()
                .cloned()
                .unwrap();
            for a in &ilst {
                let id = format!("{:?}", a.ident());
                if !managed.iter().any(|m| id.contains(m)) {
                    out.push(format!("{id}={:?}", a.data().collect::<Vec<_>>()));
                }
            }
        }
        _ => unreachable!(),
    }
    out.sort();
    out
}

fn all_containers() -> Vec<(Option<tempfile::TempDir>, std::path::PathBuf)> {
    let mut v = Vec::new();
    for name in AUDIO_FIXTURES {
        let (d, p) = audio_copy(name);
        v.push((Some(d), p));
    }
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("synthetic.ogg");
    fs::write(&p, synthetic_ogg()).unwrap();
    v.push((Some(d), p));
    v
}

const MANAGED: &[&str] = &[
    "Serato Markers2",
    "Serato BeatGrid",
    "TBPM",
    "TKEY",
    "SERATO_MARKERS_V2",
    "SERATO_BEATGRID",
    "BPM",
    "INITIALKEY",
    "markersv2",
    "beatgrid",
    "tmpo",
    "116, 109, 112, 111",
    "initialkey",
];

#[test]
fn payload_is_identical_after_writing_for_every_container() {
    let mut containers = std::collections::BTreeSet::new();
    for (_keep, p) in all_containers() {
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        let (c0, pristine) = payload_hash(&p).unwrap_or_else(|e| panic!("{name}: {e}"));
        containers.insert(format!("{c0:?}"));
        assert_eq!(detect(&p).unwrap(), c0);

        seed(&p);
        let (_, seeded) = payload_hash(&p).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            pristine, seeded,
            "{name}: seeding unrelated tags must not change the hashed payload"
        );
        let before_unmanaged = unmanaged(&p, MANAGED);

        let edit = TagEdit {
            markers2: Some(sample_markers2().encode()),
            beatgrid: Some(sample_beatgrid().encode()),
            bpm: Some(123.5),
            key: Some("Am".to_string()),
        };
        write_tags(&p, &edit).unwrap_or_else(|e| panic!("{name}: {e}"));

        let (_, after) = payload_hash(&p).unwrap();
        assert_eq!(pristine, after, "{name}: audio payload changed");
        let raw = read_raw_tags(&p).unwrap();
        assert_eq!(raw.markers2.as_deref(), edit.markers2.as_deref(), "{name}");
        assert_eq!(raw.beatgrid.as_deref(), edit.beatgrid.as_deref(), "{name}");
        assert_eq!(
            raw.autotags.as_deref(),
            Some(sample_autotags().encode().as_slice()),
            "{name}: Autotags must survive byte-for-byte"
        );
        assert_eq!(
            unmanaged(&p, MANAGED),
            before_unmanaged,
            "{name}: unrelated tags changed"
        );
        let seeded_overview = unmanaged(&p, MANAGED)
            .iter()
            .any(|l| l.contains("verview") || l.contains("VERVIEW"));
        assert!(seeded_overview, "{name}: Serato Overview was lost");

        // Writing the same thing again keeps the payload and the tags.
        write_tags(&p, &edit).unwrap();
        assert_eq!(
            payload_hash(&p).unwrap().1,
            pristine,
            "{name}: second write"
        );
        assert_eq!(read_raw_tags(&p).unwrap().markers2, raw.markers2);

        // And a Markers2 from the file decodes to what was written.
        let m = Markers2::decode(raw.markers2.as_deref().unwrap()).unwrap();
        assert_eq!(m, sample_markers2());
    }
    // MP3, AIFF, WAV, FLAC, M4A and Ogg were all exercised.
    for want in ["Mp3", "Aiff", "Wav", "Flac", "Mp4", "Ogg"] {
        assert!(containers.contains(want), "container {want} not covered");
    }
}

#[test]
fn writing_replaces_existing_serato_tags_and_keeps_unknown_ones() {
    for (_keep, p) in all_containers() {
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        seed(&p);
        let first = TagEdit {
            markers2: Some(sample_markers2().encode()),
            ..TagEdit::default()
        };
        write_tags(&p, &first).unwrap();
        let second = TagEdit {
            markers2: Some(Markers2::default().encode()),
            ..TagEdit::default()
        };
        write_tags(&p, &second).unwrap();
        let raw = read_raw_tags(&p).unwrap();
        assert_eq!(
            Markers2::decode(raw.markers2.as_deref().unwrap()).unwrap(),
            Markers2::default(),
            "{name}"
        );
        assert!(raw.autotags.is_some(), "{name}");
    }
}

#[test]
fn failing_and_corrupting_writes_leave_every_container_untouched() {
    for (_keep, p) in all_containers() {
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        let dir = p.parent().unwrap().to_path_buf();
        let before = fs::read(&p).unwrap();
        let entries = |d: &Path| {
            let mut v: Vec<String> = fs::read_dir(d)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            v.sort();
            v
        };
        let listing = entries(&dir);

        // 1. The write dies halfway (truncated work copy, then an error).
        let e = guarded_rewrite(&p, |work| {
            let f = fs::OpenOptions::new().write(true).open(work).unwrap();
            f.set_len(f.metadata().unwrap().len() / 2).unwrap();
            Err("simulated disk failure".to_string())
        })
        .unwrap_err();
        assert!(matches!(e, GuardError::Edit(_)), "{name}: {e}");
        assert_eq!(fs::read(&p).unwrap(), before, "{name}: failed write");
        assert_eq!(entries(&dir), listing, "{name}: leftovers");

        // 2. The write "succeeds" but flipped an audio byte (middle of the file).
        let e = guarded_rewrite(&p, |work| {
            let mut v = fs::read(work).unwrap();
            let mid = v.len() / 2;
            v[mid] ^= 0x55;
            fs::write(work, v).map_err(|e| e.to_string())
        })
        .unwrap_err();
        assert!(matches!(e, GuardError::PayloadChanged), "{name}: {e}");
        assert_eq!(fs::read(&p).unwrap(), before, "{name}: corrupting write");
        assert_eq!(entries(&dir), listing, "{name}: leftovers");

        // 3. The write cuts off the end of the file.
        let e = guarded_rewrite(&p, |work| {
            let f = fs::OpenOptions::new().write(true).open(work).unwrap();
            f.set_len(f.metadata().unwrap().len() - 7).unwrap();
            Ok(())
        })
        .unwrap_err();
        assert!(
            matches!(e, GuardError::PayloadChanged | GuardError::Edit(_)),
            "{name}: {e}"
        );
        assert_eq!(fs::read(&p).unwrap(), before, "{name}: truncating write");
        assert_eq!(entries(&dir), listing, "{name}: leftovers");
    }
}

#[test]
fn files_that_cannot_be_hashed_are_never_touched() {
    let d = tempfile::tempdir().unwrap();
    let edit = TagEdit {
        markers2: Some(sample_markers2().encode()),
        ..TagEdit::default()
    };
    // Not audio at all, but named like it.
    let fake = d.path().join("fake.mp3");
    fs::write(&fake, b"this is not an mp3").unwrap();
    // A truncated FLAC and a WAV whose chunk overruns the file.
    let flac = d.path().join("cut.flac");
    fs::write(&flac, b"fLaC\x00\x00\x00\x22short").unwrap();
    let wav = d.path().join("cut.wav");
    fs::write(&wav, b"RIFF\x40\x00\x00\x00WAVEdata\xff\xff\x00\x00abc").unwrap();
    for p in [&fake, &flac, &wav] {
        let before = fs::read(p).unwrap();
        let e = write_tags(p, &edit).unwrap_err();
        assert!(
            matches!(e, GuardError::Unhashable(_)),
            "{}: {e}",
            p.display()
        );
        assert_eq!(fs::read(p).unwrap(), before);
    }
    // Missing file.
    assert!(write_tags(&d.path().join("missing.mp3"), &edit).is_err());
    // Read-only file.
    let (_k, ro) = audio_copy("click.wav");
    let mut perm = fs::metadata(&ro).unwrap().permissions();
    perm.set_readonly(true);
    fs::set_permissions(&ro, perm.clone()).unwrap();
    let before = fs::read(&ro).unwrap();
    let e = write_tags(&ro, &edit).unwrap_err();
    assert!(matches!(e, GuardError::Unhashable(_)), "{e}");
    assert_eq!(fs::read(&ro).unwrap(), before);
    #[allow(clippy::permissions_set_readonly_false)]
    {
        perm.set_readonly(false);
        fs::set_permissions(&ro, perm).unwrap();
    }
}

#[test]
fn ogg_and_m4a_hashes_ignore_tags_but_not_audio() {
    // Ogg: changing one audio packet byte changes the hash, changing the comment does not.
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("a.ogg");
    let ogg = synthetic_ogg();
    fs::write(&p, &ogg).unwrap();
    let (c, base) = payload_hash(&p).unwrap();
    assert_eq!(c, Container::Ogg);
    let mut bad = ogg.clone();
    let last = bad.len() - 5;
    bad[last] ^= 1;
    fs::write(&p, &bad).unwrap();
    assert_ne!(payload_hash(&p).unwrap().1, base);

    // M4A: the committed fixture, tags rewritten, hash equal; an mdat flip is detected.
    let (_k, m) = audio_copy("click.m4a");
    let (c, base) = payload_hash(&m).unwrap();
    assert_eq!(c, Container::Mp4);
    seed(&m);
    assert_eq!(payload_hash(&m).unwrap().1, base);
    let mut bytes = fs::read(&m).unwrap();
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0xFF;
    fs::write(&m, &bytes).unwrap();
    assert_ne!(payload_hash(&m).unwrap().1, base);
}
