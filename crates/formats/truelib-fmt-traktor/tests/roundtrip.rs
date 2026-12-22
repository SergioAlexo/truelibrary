//! Round-trip and property tests.

mod common;

use common::{env, read, write};
use proptest::prelude::*;
use truelib_core::model::arb::arb_library;
use truelib_core::model::{
    BeatGrid, Cue, CueKind, Library, Ms, Node, Rgb, Track, TrackColor, TrackId,
};
use truelib_core::test_support::assert_library_eq_under;
use truelib_core::{WriteMode, WriteOptions};
use truelib_fmt_traktor::CAPABILITIES;
use truelib_transform::{fit, satisfies, FitPolicy};

#[test]
fn fixture_round_trips_through_create() {
    let e = env();
    let lib = read(&e.nml);
    let out = e.tmp.path().join("out").join("collection.nml");
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    let report = write(&lib, &out, WriteMode::Create);
    assert_eq!(report.tracks_written, 3);
    assert_eq!(report.playlists_written, 2);
    assert!(report.losses.is_empty(), "{:?}", report.losses);
    let back = read(&out);
    assert_library_eq_under(&CAPABILITIES, &lib, &back);
    assert_eq!(
        back.extras["traktor.nml_attrs"],
        lib.extras["traktor.nml_attrs"]
    );
    // Native attributes survive a Create from the model (FLAGS, COVERARTID, ...).
    let mut extras = back.tracks[0].extras.clone();
    // The display KEY is written when the key is new to the entry.
    extras
        .get_mut("traktor.attrs")
        .and_then(|a| a.get_mut("INFO"))
        .and_then(|a| a.as_array_mut())
        .unwrap()
        .retain(|p| p[0] != "KEY");
    assert_eq!(extras, lib.tracks[0].extras);
    // And the output is deterministic.
    let again = e.tmp.path().join("out").join("again.nml");
    write(&back, &again, WriteMode::Create);
    assert_eq!(common::first_diff(&out, &again), None);
}

#[test]
fn create_from_scratch_is_minimal_and_valid() {
    let e = env();
    let out = e.tmp.path().join("empty.nml");
    let report = write(&Library::default(), &out, WriteMode::Create);
    assert_eq!(report.tracks_written, 0);
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(text.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"no\" ?>"));
    assert!(text.contains("<NML VERSION=\"19\">"));
    assert!(text.contains("<COLLECTION ENTRIES=\"0\">"));
    let back = read(&out);
    assert!(back.tracks.is_empty() && back.playlists.is_empty());
}

#[test]
fn track_without_cues_grid_and_long_unicode_names() {
    let e = env();
    let mut lib = Library::default();
    let mut t = Track::default();
    t.location.path = e.tmp.path().join("ünïcødé — test").join("long.mp3");
    let long = "ÄÖ ".repeat(5000);
    t.tags.title = Some(long.clone());
    t.tags.artist = Some("Ωmega & <Friends> \"q\" 'a'".into());
    lib.add_track(t);
    lib.playlists
        .push(Node::playlist(long.clone(), vec![TrackId(0), TrackId(0)]));
    let out = e.tmp.path().join("u.nml");
    write(&lib, &out, WriteMode::Create);
    let back = read(&out);
    assert_library_eq_under(&CAPABILITIES, &lib, &back);
    assert_eq!(back.tracks[0].tags.title.as_deref(), Some(long.as_str()));
    assert_eq!(back.playlists[0].track_ids().len(), 2);
    assert!(back.tracks[0].cues.is_empty() && back.tracks[0].grid.is_none());
}

#[test]
fn every_key_maps_to_its_index() {
    let e = env();
    let mut lib = Library::default();
    for (i, k) in truelib_core::model::Key::all().enumerate() {
        let mut t = Track::default();
        t.location.path = e.tmp.path().join(format!("k{i}.mp3"));
        t.key = Some(k);
        lib.add_track(t);
    }
    let out = e.tmp.path().join("keys.nml");
    write(&lib, &out, WriteMode::Create);
    let text = std::fs::read_to_string(&out).unwrap();
    // C major is 0, B major 11, C minor 12, B minor 23.
    for v in 0..24 {
        assert!(
            text.contains(&format!("<MUSICAL_KEY VALUE=\"{v}\">")),
            "{v}"
        );
    }
    assert_library_eq_under(&CAPABILITIES, &lib, &read(&out));
}

#[test]
fn colours_snap_to_the_palette_and_report_it() {
    let e = env();
    let mut t = Track::default();
    t.location.path = e.tmp.path().join("c.mp3");
    t.color = Some(TrackColor {
        rgb: Rgb(250, 10, 10),
        name: None,
    });
    let mut lib = Library::default();
    lib.add_track(t);
    let out = e.tmp.path().join("c.nml");
    let rep = write(&lib, &out, WriteMode::Create);
    assert!(rep
        .losses
        .iter()
        .any(|l| l.kind == truelib_core::LossKind::ColorApproximated));
    assert_eq!(
        read(&out).tracks[0].color.as_ref().map(|c| c.rgb),
        Some(truelib_fmt_traktor::TRACK_COLORS[0])
    );
}

#[test]
fn dry_run_writes_nothing() {
    let e = env();
    let lib = read(&e.nml);
    let out = e.tmp.path().join("dry.nml");
    let opts = WriteOptions {
        dry_run: true,
        ..WriteOptions::default()
    };
    let rep = truelib_core::Format::write(
        &truelib_fmt_traktor::Traktor,
        &lib,
        &truelib_core::Location::file(&out),
        &opts,
    )
    .unwrap();
    assert!(!out.exists());
    assert!(rep.files_written.is_empty());
    assert_eq!(rep.tracks_written, 3);
}

/// What Traktor's single tempo per track does to a fitted library: the grid marker is a
/// downbeat and the track BPM is the grid BPM. (truelib-transform leaves both alone; see the
/// request in STATUS.md.)
fn normalise(lib: &mut Library) {
    for t in &mut lib.tracks {
        if let Some((anchor, bpm, _)) = t.grid.as_ref().and_then(BeatGrid::anchor_bpm) {
            t.grid = Some(BeatGrid::constant(anchor, bpm, 1));
            t.bpm = Some(bpm);
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn arbitrary_libraries_round_trip(lib in arb_library(6)) {
        let paths: std::collections::HashSet<_> = lib
            .tracks
            .iter()
            .map(|t| t.location.path.to_string_lossy().to_lowercase())
            .collect();
        prop_assume!(paths.len() == lib.tracks.len());
        let (mut fitted, _) = fit(&lib, &CAPABILITIES, &FitPolicy::default());
        normalise(&mut fitted);
        prop_assert!(satisfies(&fitted, &CAPABILITIES));
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("collection.nml");
        let rep = write(&fitted, &out, WriteMode::Create);
        prop_assert!(
            rep.losses.iter().all(|l| l.kind == truelib_core::LossKind::ColorApproximated),
            "{:?}", rep.losses
        );
        let back = read(&out);
        prop_assert!(back.validate().is_empty(), "{:?}", back.validate());
        assert_library_eq_under(&CAPABILITIES, &fitted, &back);
        // Writing what was read changes nothing.
        let out2 = tmp.path().join("again.nml");
        write(&back, &out2, WriteMode::Create);
        prop_assert_eq!(common::first_diff(&out, &out2), None);
    }

    #[test]
    fn arbitrary_libraries_upsert_into_an_existing_collection(lib in arb_library(5)) {
        let paths: std::collections::HashSet<_> = lib
            .tracks
            .iter()
            .map(|t| t.location.path.to_string_lossy().to_lowercase())
            .collect();
        prop_assume!(paths.len() == lib.tracks.len());
        let (mut fitted, _) = fit(&lib, &CAPABILITIES, &FitPolicy::default());
        normalise(&mut fitted);
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("collection.nml");
        write(&fitted, &out, WriteMode::Create);
        // Upserting the same library again is a no-op byte for byte.
        let before = std::fs::read(&out).unwrap();
        write(&fitted, &out, WriteMode::Upsert);
        prop_assert_eq!(before, std::fs::read(&out).unwrap());
    }
}

#[test]
fn unsupported_kinds_and_slots_are_reported_not_silent() {
    let e = env();
    let mut t = Track::default();
    t.location.path = e.tmp.path().join("k.mp3");
    t.cues.push(Cue::new(CueKind::Intro, Ms(10.0)));
    let mut hot = Cue::new(CueKind::Cue, Ms(20.0));
    hot.slot = Some(9);
    t.cues.push(hot);
    let mut lib = Library::default();
    lib.add_track(t);
    let out = e.tmp.path().join("k.nml");
    let rep = write(&lib, &out, WriteMode::Create);
    assert_eq!(rep.losses.len(), 2, "{:?}", rep.losses);
    let back = read(&out);
    assert_eq!(back.tracks[0].cues.len(), 1);
    assert_eq!(back.tracks[0].cues[0].slot, None);
}
