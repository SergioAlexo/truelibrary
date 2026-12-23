//! The supported djay route: `Djay.write` produces a rekordbox XML file that the
//! `rekordbox-xml` reader reads back (djay itself cannot be read back through this route).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use proptest::prelude::*;
use truelib_core::model::arb::arb_library;
use truelib_core::model::{BeatGrid, Cue, CueKind, Library, Ms, Node, Track};
use truelib_core::test_support::library_diffs_under;
use truelib_core::{Format, Location, LossKind, ReadOptions, WriteMode, WriteOptions, WriteReport};
use truelib_fmt_djay::{Djay, CAPABILITIES, IMPORT_INSTRUCTIONS};
use truelib_transform::{fit, satisfies, FitPolicy};

fn xml_reader() -> Box<dyn Format> {
    truelib_fmt_rekordbox::xml::formats()
        .into_iter()
        .find(|f| f.id().as_str() == "rekordbox-xml")
        .expect("rekordbox-xml is registered")
}

fn read_back(path: &Path) -> Library {
    xml_reader()
        .read(&Location::file(path), &ReadOptions::default())
        .expect("rekordbox-xml reads the djay output")
}

fn write_djay(lib: &Library, path: &Path) -> WriteReport {
    Djay.write(lib, &Location::file(path), &WriteOptions::default())
        .expect("djay write")
}

fn track(name: &str) -> Track {
    let mut t = Track::default();
    t.tags.title = Some(name.to_owned());
    t.location.path = PathBuf::from(format!("/music/{name}.mp3"));
    t
}

/// A small deterministic library: 10 hot cues on one track, a pad loop, a grid, a nested
/// playlist tree and unicode names.
fn sample() -> Library {
    let mut lib = Library::default();
    let mut a = track("Café Nuit — Ünï");
    for i in (0..11u8).filter(|i| *i != 3) {
        let mut c = Cue::new(CueKind::Cue, Ms(1000.0 * f64::from(i + 1)));
        c.slot = Some(i);
        c.name = Some(format!("cue {i}"));
        a.cues.push(c);
    }
    let mut lp = Cue::new(CueKind::Loop, Ms(30_000.0));
    lp.end = Some(Ms(34_000.0));
    lp.slot = Some(3);
    a.cues.push(lp);
    a.bpm = Some(124.0);
    a.grid = Some(BeatGrid::constant(Ms(250.0), 124.0, 1));
    let b = track("Second");
    let ia = lib.add_track(a);
    let ib = lib.add_track(b);
    lib.playlists = vec![Node::folder(
        "Gigs",
        vec![Node::folder(
            "Friday",
            vec![Node::playlist("Warm-up", vec![ib, ia, ib])],
        )],
    )];
    lib
}

#[test]
fn writes_what_djay_imports_and_reports_the_rest() {
    let caps = &CAPABILITIES;
    let (fitted, _) = fit(&sample(), caps, &FitPolicy::default());
    assert!(satisfies(&fitted, caps));

    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("for-djay.xml");
    let report = write_djay(&fitted, &path);
    assert_eq!(report.files_written, vec![path.clone()]);
    assert_eq!(report.tracks_written, 2);
    assert_eq!(report.notes[0], IMPORT_INSTRUCTIONS);
    assert!(
        report.notes.iter().all(|n| !n.contains("Preferences")),
        "rekordbox import notes must not leak: {:?}",
        report.notes
    );

    let back = read_back(&path);
    assert!(library_diffs_under(caps, &fitted, &back).is_empty());
    let t = &back.tracks[0];
    let hot: Vec<_> = t.cues.iter().filter(|c| c.slot.is_some()).collect();
    assert!(hot.len() <= 8, "hot cues <= 8, got {}", hot.len());
    assert!(t.cues.iter().any(Cue::is_loop), "pad loop survives");
    assert!(t.grid.is_none(), "no grid");
    // Folders are flattened; order and duplicates are kept.
    let flat = back.all_playlists_flat();
    assert_eq!(flat.len(), 1);
    assert_eq!(flat[0].1.track_ids().len(), 3);
    assert_eq!(flat[0].1.track_ids()[0], flat[0].1.track_ids()[2]);
}

#[test]
fn unfitted_grid_is_stripped_and_reported() {
    let lib = sample();
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("for-djay.xml");
    let report = write_djay(&lib, &path);
    assert!(report
        .losses
        .iter()
        .any(|l| matches!(&l.kind, LossKind::FieldUnsupported(f) if f == "grid")));
    assert!(read_back(&path).tracks.iter().all(|t| t.grid.is_none()));
    let text = std::fs::read_to_string(&path).expect("xml");
    assert!(!text.contains("<TEMPO"), "grid must not be written");
}

#[test]
fn output_snapshot() {
    let (fitted, _) = fit(&sample(), &CAPABILITIES, &FitPolicy::default());
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("for-djay.xml");
    write_djay(&fitted, &path);
    let text = std::fs::read_to_string(&path).expect("xml");
    insta::assert_snapshot!("djay_xml_output", text.replace("\r\n", "\n"));
}

#[test]
fn dry_run_writes_nothing_but_still_explains() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("for-djay.xml");
    let report = Djay
        .write(
            &sample(),
            &Location::file(&path),
            &WriteOptions {
                dry_run: true,
                ..WriteOptions::default()
            },
        )
        .expect("dry run");
    assert!(!path.exists());
    assert_eq!(report.notes[0], IMPORT_INSTRUCTIONS);
}

#[test]
fn refuses_djay_library_locations_and_leaves_them_alone() {
    let dir = tempfile::tempdir().expect("tempdir");
    let lib = sample();
    let opts = WriteOptions::default();

    // A directory that already holds a MediaLibrary.db.
    let db = dir.path().join("MediaLibrary.db");
    std::fs::write(&db, b"SQLite format 3\0 pretend").expect("write");
    let before = std::fs::read(&db).expect("read");
    let target = dir.path().join("out.xml");
    let e = Djay
        .write(&lib, &Location::file(&target), &opts)
        .unwrap_err();
    assert!(e.to_string().contains("djay: refusing"), "{e}");
    assert!(!target.exists());

    // djay's own files by name, in any case, plus a WAL sidecar and the analysis files.
    for name in [
        "MediaLibrary.db",
        "medialibrary.DB",
        "MediaLibrary.db-wal",
        "x.djayMetadata",
    ] {
        let sub = tempfile::tempdir().expect("tempdir");
        let p = sub.path().join(name);
        let e = Djay.write(&lib, &Location::file(&p), &opts).unwrap_err();
        assert!(e.to_string().starts_with("djay: "), "{name}: {e}");
        assert!(!p.exists());
    }
    assert_eq!(std::fs::read(&db).expect("read"), before);
}

#[test]
fn refuses_non_create_modes() {
    for mode in [WriteMode::Upsert, WriteMode::Replace] {
        let dir = tempfile::tempdir().expect("tempdir");
        let p = dir.path().join("out.xml");
        let e = Djay
            .write(
                &sample(),
                &Location::file(&p),
                &WriteOptions {
                    mode,
                    ..WriteOptions::default()
                },
            )
            .unwrap_err();
        assert!(e.to_string().contains("--mode create"), "{e}");
        assert!(!p.exists());
    }
}

#[test]
fn edge_cases_empty_and_cue_less() {
    let dir = tempfile::tempdir().expect("tempdir");
    let p = dir.path().join("empty.xml");
    write_djay(&Library::default(), &p);
    let back = read_back(&p);
    assert!(back.tracks.is_empty() && back.playlists.is_empty());

    let mut lib = Library::default();
    let long = "x".repeat(600);
    let id = lib.add_track(track(&long));
    lib.playlists = vec![Node::playlist("Only", vec![id])];
    let p2 = dir.path().join("long.xml");
    write_djay(&lib, &p2);
    let back = read_back(&p2);
    assert_eq!(back.tracks[0].tags.title.as_deref(), Some(long.as_str()));
    assert!(back.tracks[0].cues.is_empty());
}

#[test]
fn files_touched_is_the_xml_only() {
    let loc = Location::file("/tmp/for-djay.xml");
    assert_eq!(
        Djay.files_touched(&Library::default(), &loc),
        vec![PathBuf::from("/tmp/for-djay.xml")]
    );
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn fitted_library_round_trips_through_the_xml_route(lib in arb_library(5)) {
        let paths: HashSet<_> = lib.tracks.iter().map(|t| t.location.path.clone()).collect();
        prop_assume!(paths.len() == lib.tracks.len());
        let caps = &CAPABILITIES;
        let (fitted, _) = fit(&lib, caps, &FitPolicy::default());
        prop_assert!(satisfies(&fitted, caps));

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.xml");
        let report = Djay
            .write(&fitted, &Location::file(&path), &WriteOptions::default())
            .unwrap();
        let real: Vec<_> = report
            .losses
            .iter()
            .filter(|l| !matches!(&l.kind, LossKind::FieldUnsupported(f) if f == "timing"))
            .collect();
        prop_assert!(real.is_empty(), "unexpected losses: {real:?}");

        let back = xml_reader()
            .read(&Location::file(&path), &ReadOptions::default())
            .unwrap();
        let diffs = library_diffs_under(caps, &fitted, &back);
        prop_assert!(diffs.is_empty(), "{}", diffs.join("\n"));
        for t in &back.tracks {
            prop_assert!(t.grid.is_none());
            prop_assert!(t.cues.iter().filter(|c| c.slot.is_some()).count() <= 8);
        }
    }
}
