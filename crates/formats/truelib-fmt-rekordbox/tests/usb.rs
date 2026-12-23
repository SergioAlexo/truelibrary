//! rekordbox USB export: write to a temp "drive", read back, safety refusals.
//! Only temp directories are used; no real drive or rekordbox folder is touched.

use std::path::Path;

use truelib_core::model::{BeatGrid, Cue, CueKind, Library, Ms, Node, Rgb, Track, TrackId};
use truelib_core::test_support::library_diffs_under;
use truelib_core::{
    Format, Location, LossKind, ReadOptions, TruelibError, WriteMode, WriteOptions,
};
use truelib_fmt_rekordbox::usb::RekordboxUsb;

fn opts(mode: WriteMode) -> WriteOptions {
    let mut o = WriteOptions {
        mode,
        ..WriteOptions::default()
    };
    o.format_options.insert("onelibrary".into(), "false".into());
    o
}

fn track(path: &Path, title: &str) -> Track {
    let mut t = Track::default();
    t.location.path = path.to_path_buf();
    t.tags.title = Some(title.into());
    t.tags.artist = Some("Zoë Artist".into());
    t.tags.album = Some("Album".into());
    t.tags.genre = Some("House".into());
    t.bpm = Some(120.0);
    t.rating = Some(3);
    t.play_count = Some(2);
    t.grid = Some(BeatGrid::constant(Ms(500.0), 120.0, 1));
    let mut a = Cue::new(CueKind::Cue, Ms(1000.0));
    a.slot = Some(0);
    a.name = Some("Start".into());
    a.color = Some(Rgb(230, 40, 40));
    let mut b = Cue::new(CueKind::Loop, Ms(2000.0));
    b.end = Some(Ms(4000.0));
    b.slot = Some(3);
    let m = Cue::new(CueKind::Cue, Ms(3000.0));
    let mut l = Cue::new(CueKind::Loop, Ms(6000.0));
    l.end = Some(Ms(8000.0));
    l.active_loop = true;
    t.cues = vec![a, b, m, l];
    t
}

fn library(audio: &Path) -> Library {
    let mut lib = Library::default();
    let a = lib.add_track(track(&audio.join("click_lame_cbr.mp3"), "One"));
    let mut t2 = track(&audio.join("click.wav"), "Two");
    t2.cues.clear();
    t2.grid = None;
    let b = lib.add_track(t2);
    lib.playlists = vec![
        Node::folder("Gigs", vec![Node::playlist("Friday", vec![a, b, a])]),
        Node::playlist("Warm-up", vec![b]),
    ];
    lib
}

fn fmt() -> RekordboxUsb {
    RekordboxUsb
}

#[test]
fn write_then_read_round_trip() {
    let audio = truelib_core::test_support::fixture_copy("audio");
    let drive = tempfile::tempdir().unwrap();
    let lib = library(audio.path());
    let loc = Location::directory(drive.path());
    let report = fmt().write(&lib, &loc, &opts(WriteMode::Create)).unwrap();
    assert_eq!(report.tracks_written, 2, "{report:?}");
    assert!(drive.path().join("PIONEER/rekordbox/export.pdb").is_file());
    assert!(report.notes.iter().any(|n| n.starts_with("verified")));

    // Audio ended up on the stick, source untouched.
    assert!(audio.path().join("click.wav").is_file());

    let back = fmt().read(&loc, &ReadOptions::default()).unwrap();
    assert_eq!(back.tracks.len(), 2);
    let t = back
        .tracks
        .iter()
        .find(|t| t.tags.title.as_deref() == Some("One"))
        .unwrap();
    assert_eq!(t.tags.artist.as_deref(), Some("Zoë Artist"));
    assert_eq!(t.bpm, Some(120.0));
    assert_eq!(t.rating, Some(3));
    assert!(
        t.location.path.starts_with(drive.path()),
        "{:?}",
        t.location.path
    );
    let g = t.grid.as_ref().expect("grid generated");
    assert!(g.markers[0].pos.approx_eq(Ms(500.0), 1.5), "{g:?}");
    let hot: Vec<_> = t.cues.iter().filter_map(|c| c.slot).collect();
    assert!(hot.contains(&0) && hot.contains(&3), "{:?}", t.cues);
    let a = t.cues.iter().find(|c| c.slot == Some(0)).unwrap();
    assert_eq!(a.name.as_deref(), Some("Start"));
    assert_eq!(a.color, Some(Rgb(230, 40, 40)));
    assert!(t.cues.iter().any(|c| c.active_loop && c.slot.is_none()));

    // Playlists: folder with a list (duplicate kept), and a top-level list.
    assert_eq!(back.playlists.len(), 2);
    match &back.playlists[0] {
        Node::Folder { name, children, .. } => {
            assert_eq!(name, "Gigs");
            assert_eq!(children[0].track_ids().len(), 3);
        }
        other => panic!("{other:?}"),
    }
    // Equal under caps once read back (paths differ: compare via titles).
    let mut expect = lib.clone();
    for (e, b) in expect.tracks.iter_mut().zip(back.tracks.iter()) {
        let _ = b;
        e.location.path = back
            .tracks
            .iter()
            .find(|x| x.tags.title == e.tags.title)
            .unwrap()
            .location
            .path
            .clone();
    }
    let diffs = library_diffs_under(fmt().capabilities(), &expect, &back);
    // Memory-cue loop colour etc. are not set; only the track-level duration may differ.
    assert!(diffs.is_empty(), "{}", diffs.join("\n"));
}

#[test]
fn create_refuses_existing_and_upsert_adds() {
    let audio = truelib_core::test_support::fixture_copy("audio");
    let drive = tempfile::tempdir().unwrap();
    let lib = library(audio.path());
    let loc = Location::directory(drive.path());
    fmt().write(&lib, &loc, &opts(WriteMode::Create)).unwrap();
    let err = fmt()
        .write(&lib, &loc, &opts(WriteMode::Create))
        .unwrap_err();
    assert!(err.to_string().contains("already holds"), "{err}");

    let mut more = Library::default();
    let id = more.add_track(track(&audio.path().join("click.flac"), "Three"));
    more.playlists = vec![Node::playlist("Extra", vec![id])];
    fmt().write(&more, &loc, &opts(WriteMode::Upsert)).unwrap();
    let back = fmt().read(&loc, &ReadOptions::default()).unwrap();
    assert_eq!(back.tracks.len(), 3);
    let names: Vec<_> = back
        .playlists
        .iter()
        .map(|n| n.name().to_string())
        .collect();
    assert_eq!(names, ["Gigs", "Warm-up", "Extra"]);
}

#[test]
fn unplaylisted_track_is_reported() {
    let audio = truelib_core::test_support::fixture_copy("audio");
    let drive = tempfile::tempdir().unwrap();
    let mut lib = library(audio.path());
    let id = lib.add_track(track(&audio.path().join("click.aiff"), "Loose"));
    let r = fmt()
        .write(
            &lib,
            &Location::directory(drive.path()),
            &opts(WriteMode::Create),
        )
        .unwrap();
    assert!(r
        .losses
        .iter()
        .any(|l| l.track == Some(id) && matches!(l.kind, LossKind::TrackSkipped(_))));
    let _: TrackId = id;
}

#[test]
fn dry_run_writes_nothing() {
    let audio = truelib_core::test_support::fixture_copy("audio");
    let drive = tempfile::tempdir().unwrap();
    let lib = library(audio.path());
    let mut o = opts(WriteMode::Create);
    o.dry_run = true;
    fmt()
        .write(&lib, &Location::directory(drive.path()), &o)
        .unwrap();
    assert_eq!(std::fs::read_dir(drive.path()).unwrap().count(), 0);
}

#[test]
fn refuses_unsafe_targets() {
    let lib = Library::default();
    for p in [
        std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .unwrap(),
        std::env::var("SystemRoot").unwrap_or_else(|_| "/etc".into()),
        "relative/dir".into(),
        "Z:\\definitely\\missing".into(),
    ] {
        let r = fmt().write(&lib, &Location::directory(&p), &opts(WriteMode::Create));
        assert!(matches!(r, Err(TruelibError::Other(_))), "{p}: {r:?}");
    }
    // rekordbox's own folder
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("master.db"), b"x").unwrap();
    let r = fmt().write(
        &lib,
        &Location::directory(d.path()),
        &opts(WriteMode::Create),
    );
    assert!(r.unwrap_err().to_string().contains("rekordbox's own"));
}

#[test]
fn read_errors_and_empty() {
    let d = tempfile::tempdir().unwrap();
    let r = fmt().read(&Location::directory(d.path()), &ReadOptions::default());
    assert!(matches!(r, Err(TruelibError::NotFound(_))));
    std::fs::create_dir_all(d.path().join("PIONEER/rekordbox")).unwrap();
    std::fs::write(d.path().join("PIONEER/rekordbox/export.pdb"), b"garbage").unwrap();
    let r = fmt().read(&Location::directory(d.path()), &ReadOptions::default());
    assert!(matches!(r, Err(TruelibError::Parse { .. })));
}

#[test]
fn upsert_keeps_audio_on_stick_intact() {
    let audio = truelib_core::test_support::fixture_copy("audio");
    let drive = tempfile::tempdir().unwrap();
    let lib = library(audio.path());
    let loc = Location::directory(drive.path());
    fmt().write(&lib, &loc, &opts(WriteMode::Create)).unwrap();
    let before = fmt().read(&loc, &ReadOptions::default()).unwrap();
    let sizes = |l: &Library| -> Vec<u64> {
        l.tracks
            .iter()
            .map(|t| std::fs::metadata(&t.location.path).unwrap().len())
            .collect()
    };
    let s0 = sizes(&before);
    assert!(s0.iter().all(|s| *s > 0));
    let mut more = Library::default();
    let id = more.add_track(track(&audio.path().join("click.flac"), "Three"));
    more.playlists = vec![Node::playlist("Extra", vec![id])];
    fmt().write(&more, &loc, &opts(WriteMode::Upsert)).unwrap();
    let after = fmt().read(&loc, &ReadOptions::default()).unwrap();
    let s1 = sizes(&after);
    assert_eq!(&s1[..2], &s0[..]);
}
