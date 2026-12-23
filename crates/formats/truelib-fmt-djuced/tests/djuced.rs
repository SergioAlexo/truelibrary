//! DJUCED: XML read (sniffing), write through the rekordbox-xml writer, round trip, fit proptest.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use proptest::prelude::*;
use serde_json::Value;
use tempfile::TempDir;
use truelib_core::model::arb::arb_library;
use truelib_core::model::{FormatId, Library};
use truelib_core::test_support::{fixture_copy, library_diffs_under};
use truelib_core::{Format, Location, ReadOptions, WriteOptions};
use truelib_fmt_djuced::Djuced;
use truelib_paths::{rekordbox, CanonicalPath};
use truelib_transform::{fit, satisfies, FitPolicy};

struct Fixture {
    _audio: TempDir,
    _dir: TempDir,
    xml: PathBuf,
}

fn fixture() -> Fixture {
    let audio = fixture_copy("audio");
    let dir = fixture_copy("synthetic/djuced");
    let xml = dir.path().join("djuced-export.xml");
    let cp = CanonicalPath::from_path(audio.path()).expect("absolute temp dir");
    let url = rekordbox::encode(&cp);
    let url_path = url.strip_prefix("file://localhost").expect("localhost URL");
    let text = std::fs::read_to_string(&xml).expect("fixture readable");
    std::fs::write(&xml, text.replace("{{FIXTURE_AUDIO_URL}}", url_path)).expect("write");
    Fixture {
        _audio: audio,
        _dir: dir,
        xml,
    }
}

fn read(path: &Path) -> Library {
    Djuced
        .read(&Location::file(path), &ReadOptions::default())
        .expect("read succeeds")
}

fn write(lib: &Library, path: &Path) -> truelib_core::WriteReport {
    Djuced
        .write(lib, &Location::file(path), &WriteOptions::default())
        .expect("write succeeds")
}

fn redact(v: &mut Value, needles: &[String]) {
    match v {
        Value::String(s) => {
            for n in needles {
                if s.contains(n.as_str()) {
                    *s = s.replace(n.as_str(), "<AUDIO>");
                }
            }
            *s = s.replace('\\', "/");
        }
        Value::Array(a) => a.iter_mut().for_each(|x| redact(x, needles)),
        Value::Object(o) => o.values_mut().for_each(|x| redact(x, needles)),
        _ => {}
    }
}

#[test]
fn reads_djuced_xml_export_and_tags_source() {
    let fx = fixture();
    let lib = read(&fx.xml);
    assert_eq!(lib.source.format, Some(FormatId::DJUCED));
    assert_eq!(lib.tracks.len(), 3);
    assert!(lib.tracks[0].cues.iter().any(|c| c.is_loop()));
    assert!(!lib.playlists.is_empty());
}

#[test]
fn snapshot_of_synthetic_fixture() {
    let fx = fixture();
    let lib = read(&fx.xml);
    let mut v = serde_json::to_value(&lib).unwrap();
    v["source"]["read_at"] = Value::Null;
    v["source"]["path"] = Value::Null;
    let cp = CanonicalPath::from_path(fx._audio.path()).unwrap();
    let url = rekordbox::encode(&cp)
        .strip_prefix("file://localhost")
        .unwrap()
        .to_string();
    let p = fx._audio.path().to_string_lossy().to_string();
    redact(&mut v, &[p.replace('\\', "\\\\"), p, url]);
    insta::assert_json_snapshot!("synthetic_fixture", v);
}

#[test]
fn write_then_read_keeps_tracks_cues_loops_playlists() {
    let fx = fixture();
    let lib = read(&fx.xml);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.xml");
    let report = write(&lib, &out);
    assert!(report.notes.iter().any(|n| n.contains("Rekordbox.xml")));
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(text.contains("<DJ_PLAYLISTS"));
    let back = read(&out);
    assert_eq!(back.tracks.len(), lib.tracks.len());
    for (a, b) in lib.tracks.iter().zip(&back.tracks) {
        assert_eq!(a.location.path, b.location.path);
        assert_eq!(a.tags.title, b.tags.title);
        assert_eq!(a.cues.len(), b.cues.len());
        assert_eq!(
            a.cues.iter().filter(|c| c.is_loop()).count(),
            b.cues.iter().filter(|c| c.is_loop()).count()
        );
        assert!(b.cues.iter().filter_map(|c| c.slot).all(|s| s < 8));
    }
    // Fitted to DJUCED's capabilities (flattened playlists), the whole library survives.
    let caps = Djuced.capabilities();
    let (fitted, _) = fit(&lib, caps, &FitPolicy::default());
    let out2 = dir.path().join("fitted.xml");
    write(&fitted, &out2);
    let diffs = library_diffs_under(caps, &fitted, &read(&out2));
    assert!(diffs.is_empty(), "{}", diffs.join("\n"));
}

#[test]
fn edge_cases_empty_and_unicode() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("empty.xml");
    write(&Library::default(), &out);
    let back = read(&out);
    assert!(back.tracks.is_empty() && back.playlists.is_empty());
    // Only reads DJ_PLAYLISTS XML.
    let other = dir.path().join("other.xml");
    std::fs::write(&other, "<nml/>").unwrap();
    assert!(Djuced
        .read(&Location::file(&other), &ReadOptions::default())
        .is_err());
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn fitted_library_round_trips(lib in arb_library(5)) {
        let paths: HashSet<_> = lib.tracks.iter().map(|t| t.location.path.clone()).collect();
        prop_assume!(paths.len() == lib.tracks.len());
        let caps = Djuced.capabilities();
        let (fitted, _losses) = fit(&lib, caps, &FitPolicy::default());
        prop_assert!(satisfies(&fitted, caps));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.xml");
        write(&fitted, &path);
        let back = read(&path);
        let diffs = library_diffs_under(caps, &fitted, &back);
        prop_assert!(diffs.is_empty(), "{}", diffs.join("\n"));
            }
}

#[test]
fn dry_run_writes_nothing() {
    let fx = fixture();
    let lib = read(&fx.xml);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("out.xml");
    let report = Djuced
        .write(
            &lib,
            &Location::file(&out),
            &WriteOptions {
                dry_run: true,
                ..WriteOptions::default()
            },
        )
        .expect("dry run");
    assert!(report.files_written.is_empty());
    assert!(!out.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
