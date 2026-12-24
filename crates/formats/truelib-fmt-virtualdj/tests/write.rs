mod common;

use truelib_core::test_support::assert_library_eq_under;
use truelib_core::{CuePolicy, Format, Location, LossKind, ReadOptions, WriteMode, WriteOptions};
use truelib_fmt_virtualdj::VirtualDj;
use truelib_model::{BeatGrid, Cue, CueKind, Library, Ms, Node, Rgb, Track, TrackColor};

fn caps() -> &'static truelib_core::Capabilities {
    // The trait method needs an instance; the value is `'static`.
    VirtualDj.capabilities()
}

fn create(lib: &Library, dir: &std::path::Path) -> truelib_core::WriteReport {
    VirtualDj
        .write(
            lib,
            &Location::file(dir.join("database.xml")),
            &WriteOptions::default(),
        )
        .expect("write")
}

#[test]
fn round_trip_of_the_synthetic_library() {
    let fx = common::fixture();
    let lib = common::read(&fx.loc());
    let out = tempfile::tempdir().unwrap();
    let report = create(&lib, out.path());
    assert_eq!(report.tracks_written, 3);
    assert_eq!(report.playlists_written, 2);
    let back = common::read(&Location::file(out.path().join("database.xml")));
    assert_library_eq_under(caps(), &lib, &back);
    // Everything the model has no field for is carried through `extras`.
    for (a, b) in lib.tracks.iter().zip(&back.tracks) {
        assert_eq!(
            a.extras.get("virtualdj.native"),
            b.extras.get("virtualdj.native")
        );
    }
    // A second generation is byte-identical (deterministic output).
    let again = tempfile::tempdir().unwrap();
    create(&back, again.path());
    assert_eq!(
        std::fs::read(out.path().join("database.xml")).unwrap(),
        std::fs::read(again.path().join("database.xml")).unwrap()
    );
    assert_eq!(
        std::fs::read(out.path().join("Folders/Playlist B.vdjfolder")).unwrap(),
        std::fs::read(again.path().join("Folders/Playlist B.vdjfolder")).unwrap()
    );
}

#[test]
fn dry_run_writes_nothing_and_lists_files() {
    let fx = common::fixture();
    let lib = common::read(&fx.loc());
    let out = tempfile::tempdir().unwrap();
    let opts = WriteOptions {
        dry_run: true,
        ..WriteOptions::default()
    };
    let loc = Location::file(out.path().join("database.xml"));
    let report = VirtualDj.write(&lib, &loc, &opts).unwrap();
    assert!(report.files_written.len() >= 3);
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);
    let touched = VirtualDj.files_touched(&lib, &loc);
    assert!(touched.contains(&out.path().join("database.xml")));
    assert!(touched.iter().any(|p| p.ends_with("Playlist B.vdjfolder")));
}

const RICH_DB: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<VirtualDJ_Database Version="8.5" Extra="keep">
 <FavoriteFolder Path="C:\Music" />
 <Song FilePath="/m/a.mp3" FileSize="10" Flag="9">
  <Tags Author="Old Artist" Title="Old Title" Genre="Techno" User1="mine" Flag="1" />
  <Infos SongLength="100.000000" PlayCount="1" Cover="x.jpg" FirstPlay="5" />
  <Comment>old comment</Comment>
  <Scan Version="801" Bpm="0.500000" AltBpm="0.25" Volume="0.9" Key="Am" Flag="32768" />
  <Poi Pos="0.500000" Type="beatgrid" />
  <Poi Name="Old" Pos="1.000000" Num="1" Type="cue" />
  <Poi Pos="30.000000" Type="remix" Name="keepme" />
  <Poi Pos="31.000000" Type="automix" Point="realStart" />
  <Link VirtualFolder="C:\Music" />
 </Song>
 <Song FilePath="/m/untouched.mp3" FileSize="20">
  <Tags Author="U" Title="Untouched" Weird="yes" />
  <Poi Name="Z" Pos="3.000000" Num="7" Type="cue" />
 </Song>
</VirtualDJ_Database>
"#;

fn track(path: &str) -> Track {
    let mut t = Track::default();
    t.location.path = path.into();
    t.location.original = path.into();
    t
}

#[test]
fn upsert_preserves_everything_it_was_not_asked_to_change() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("database.xml");
    std::fs::write(&db, RICH_DB).unwrap();
    std::fs::create_dir_all(dir.path().join("Folders")).unwrap();
    let other = dir.path().join("Folders/Other.vdjfolder");
    let other_text = "<VirtualFolder noDuplicates=\"yes\"><song path=\"/m/untouched.mp3\" idx=\"0\" /></VirtualFolder>";
    std::fs::write(&other, other_text).unwrap();

    let mut t = track("/m/a.mp3");
    t.tags.title = Some("New Title".into());
    t.rating = Some(4);
    t.bpm = Some(125.0);
    t.cues = vec![{
        let mut c = Cue::new(CueKind::Cue, Ms(2000.0));
        c.slot = Some(2);
        c
    }];
    let mut fresh = track("/m/new.mp3");
    fresh.tags.artist = Some("Fresh".into());
    let lib = Library {
        tracks: vec![
            Track {
                id: truelib_model::TrackId(0),
                ..t
            },
            Track {
                id: truelib_model::TrackId(1),
                ..fresh
            },
        ],
        playlists: vec![Node::playlist("New List", vec![truelib_model::TrackId(1)])],
        ..Library::default()
    };
    let opts = WriteOptions {
        mode: WriteMode::Upsert,
        ..WriteOptions::default()
    };
    VirtualDj.write(&lib, &Location::file(&db), &opts).unwrap();

    let text = std::fs::read_to_string(&db).unwrap();
    // Unknown attributes, elements and unrelated songs survive.
    for needle in [
        "Extra=\"keep\"",
        "<FavoriteFolder Path=\"C:\\Music\" />",
        "Flag=\"9\"",
        "User1=\"mine\"",
        "Cover=\"x.jpg\"",
        "AltBpm=\"0.25\"",
        "Type=\"remix\"",
        "Point=\"realStart\"",
        "<Link VirtualFolder",
        "Weird=\"yes\"",
        "Num=\"7\"",
        "Genre=\"Techno\"",
        "<Comment>old comment</Comment>",
    ] {
        assert!(text.contains(needle), "missing {needle} in\n{text}");
    }
    // Changed fields are updated; old cue replaced (Overwrite).
    assert!(text.contains("Title=\"New Title\""));
    assert!(text.contains("Stars=\"4\""));
    assert!(text.contains("Bpm=\"0.48\""));
    assert!(!text.contains("Name=\"Old\""));
    assert!(text.contains("Num=\"3\""));
    // Grid was not part of the track (None): untouched.
    assert!(text.contains("Pos=\"0.500000\" Type=\"beatgrid\""));
    // New song appended after the existing ones.
    assert!(text.find("/m/new.mp3").unwrap() > text.find("untouched.mp3").unwrap());
    // Playlist files not in the source are left alone.
    assert_eq!(std::fs::read_to_string(&other).unwrap(), other_text);
    assert!(dir.path().join("Folders/New List.vdjfolder").is_file());

    // A second identical upsert changes nothing.
    let before = std::fs::read(&db).unwrap();
    VirtualDj.write(&lib, &Location::file(&db), &opts).unwrap();
    assert_eq!(before, std::fs::read(&db).unwrap());
    // The merged result still reads cleanly.
    let back = VirtualDj
        .read(&Location::file(&db), &ReadOptions::default())
        .unwrap();
    assert_eq!(back.tracks.len(), 3);
    assert_eq!(back.tracks[0].rating, Some(4));
}

#[test]
fn cue_policies_on_existing_songs() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("database.xml");
    std::fs::write(&db, RICH_DB).unwrap();
    let mut t = track("/m/a.mp3");
    t.cues = vec![
        {
            let mut c = Cue::new(CueKind::Cue, Ms(9000.0));
            c.slot = Some(0);
            c
        },
        {
            let mut c = Cue::new(CueKind::Cue, Ms(8000.0));
            c.slot = Some(4);
            c
        },
    ];
    let lib = Library {
        tracks: vec![t],
        ..Library::default()
    };
    let run = |policy| {
        std::fs::write(&db, RICH_DB).unwrap();
        VirtualDj
            .write(
                &lib,
                &Location::file(&db),
                &WriteOptions {
                    mode: WriteMode::Upsert,
                    cue_policy: policy,
                    ..WriteOptions::default()
                },
            )
            .unwrap();
        std::fs::read_to_string(&db).unwrap()
    };
    let skip = run(CuePolicy::Skip);
    assert!(skip.contains("Name=\"Old\"") && !skip.contains("Num=\"5\""));
    let fill = run(CuePolicy::FillEmpty);
    assert!(fill.contains("Name=\"Old\"") && fill.contains("Num=\"5\""));
    assert!(!fill.contains("Pos=\"9.000000\""), "slot 0 is taken");
    let over = run(CuePolicy::Overwrite);
    assert!(!over.contains("Name=\"Old\"") && over.contains("Pos=\"9.000000\""));
}

#[test]
fn replace_removes_unlisted_songs_and_playlists() {
    let fx = common::fixture();
    let mut lib = common::read(&fx.loc());
    lib.tracks.truncate(1);
    lib.tracks[0].tags.title = Some("Changed".into());
    lib.playlists = vec![Node::playlist("Only", vec![truelib_model::TrackId(0)])];
    let opts = WriteOptions {
        mode: WriteMode::Replace,
        ..WriteOptions::default()
    };
    VirtualDj.write(&lib, &fx.loc(), &opts).unwrap();
    let back = common::read(&fx.loc());
    assert_eq!(back.tracks.len(), 1);
    assert_eq!(back.playlists.len(), 1);
    assert_eq!(back.playlists[0].name(), "Only");
    assert!(!fx.folders().join("Synthetic Folder").exists());
    assert!(!fx.folders().join("Playlist B.vdjfolder").exists());
}

#[test]
fn unknown_version_is_refused_for_writing() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("database.xml");
    std::fs::write(&db, "<VirtualDJ_Database Version=\"9.9\"/>").unwrap();
    let opts = WriteOptions {
        mode: WriteMode::Upsert,
        ..WriteOptions::default()
    };
    let err = VirtualDj
        .write(&Library::default(), &Location::file(&db), &opts)
        .unwrap_err();
    assert!(matches!(
        err,
        truelib_core::TruelibError::UnsupportedVersion { .. }
    ));
    // Reading is best effort.
    assert!(VirtualDj
        .read(&Location::file(&db), &ReadOptions::default())
        .is_ok());
    // A damaged file is not edited in place either.
    std::fs::write(
        &db,
        "<VirtualDJ_Database Version=\"8.0\"><Song FilePath=\"/a.mp3\"",
    )
    .unwrap();
    assert!(VirtualDj
        .write(&Library::default(), &Location::file(&db), &opts)
        .is_err());
}

#[test]
fn edge_cases_round_trip() {
    let mut a = track(if cfg!(windows) {
        "C:\\Music\\日本語 ünï & <tag> \"q\".mp3"
    } else {
        "/music/日本語 ünï & <tag> \"q\".mp3"
    });
    a.tags.title = Some("T".repeat(5000));
    a.tags.artist = Some("Ärtist & <b>\"x\"</b>\nline2".into());
    a.tags.comment = Some("  padded\n\ttext  ".into());
    let mut b = track(if cfg!(windows) {
        "C:\\Music\\plain.flac"
    } else {
        "/music/plain.flac"
    });
    b.id = truelib_model::TrackId(1);
    b.color = Some(TrackColor {
        rgb: Rgb(0, 0, 0),
        name: None,
    });
    let long_name = "N".repeat(300);
    let lib = Library {
        tracks: vec![a, b],
        playlists: vec![
            Node::folder("Empty folder", vec![]),
            Node::playlist("Empty", vec![]),
            Node::playlist(
                long_name.as_str(),
                vec![truelib_model::TrackId(1), truelib_model::TrackId(1)],
            ),
        ],
        ..Library::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let report = create(&lib, dir.path());
    assert!(
        report
            .losses
            .iter()
            .any(|l| l.kind == LossKind::NameTruncated),
        "long playlist name is reported"
    );
    let back = common::read(&Location::file(dir.path().join("database.xml")));
    assert_eq!(back.tracks.len(), 2);
    assert_eq!(back.tracks[0].tags.title, lib.tracks[0].tags.title);
    assert_eq!(back.tracks[0].tags.artist, lib.tracks[0].tags.artist);
    assert_eq!(back.tracks[0].tags.comment, lib.tracks[0].tags.comment);
    assert_eq!(back.tracks[1].color.as_ref().unwrap().rgb, Rgb(0, 0, 0));
    assert_eq!(back.playlists.len(), 3);
    assert!(back.playlists[0].is_folder());
    // Empty library.
    let empty = tempfile::tempdir().unwrap();
    create(&Library::default(), empty.path());
    let back = common::read(&Location::file(empty.path().join("database.xml")));
    assert!(back.tracks.is_empty() && back.playlists.is_empty());
}

#[test]
fn grid_is_flattened_with_a_loss_and_cues_survive_without_grid() {
    let mut t = track(if cfg!(windows) {
        "C:\\m\\x.mp3"
    } else {
        "/m/x.mp3"
    });
    t.bpm = Some(100.0);
    t.grid = Some(BeatGrid {
        markers: vec![
            truelib_model::GridMarker::new(Ms(100.0), 100.0, 1),
            truelib_model::GridMarker::new(Ms(2500.0), 120.0, 1),
        ],
    });
    let lib = Library {
        tracks: vec![t],
        ..Library::default()
    };
    let dir = tempfile::tempdir().unwrap();
    let report = create(&lib, dir.path());
    assert!(report
        .losses
        .iter()
        .any(|l| l.kind == LossKind::GridSimplified));
    let back = common::read(&Location::file(dir.path().join("database.xml")));
    assert_eq!(back.tracks[0].grid.as_ref().unwrap().markers.len(), 1);
}

#[test]
fn variable_grids_read_from_virtualdj_survive_an_unchanged_upsert() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("database.xml");
    let text = r#"<VirtualDJ_Database Version="8.0">
 <Song FilePath="/m/v.mp3">
  <Scan Version="801" Bpm="0.5" />
  <Poi Pos="0.5" Type="beatgrid" />
  <Poi Pos="20.5" Bpm="0.4" Type="beatgrid" />
 </Song>
</VirtualDJ_Database>"#;
    std::fs::write(&db, text).unwrap();
    let lib = VirtualDj
        .read(&Location::file(&db), &ReadOptions::default())
        .unwrap();
    assert_eq!(lib.tracks[0].grid.as_ref().unwrap().markers.len(), 2);
    let opts = WriteOptions {
        mode: WriteMode::Upsert,
        ..WriteOptions::default()
    };
    let report = VirtualDj.write(&lib, &Location::file(&db), &opts).unwrap();
    assert!(report
        .losses
        .iter()
        .all(|l| l.kind != LossKind::GridSimplified));
    let after = std::fs::read_to_string(&db).unwrap();
    assert!(after.contains("Bpm=\"0.4\""), "{after}");
}

#[test]
fn smart_folders_keep_their_native_text_and_others_are_materialized() {
    let fx = common::fixture();
    std::fs::write(
        fx.folders().join("Smart.vdjfilter"),
        "<VirtualFolder><filter>genre contains \"techno\"</filter></VirtualFolder>",
    )
    .unwrap();
    let lib = common::read(&fx.loc());
    let smart = lib.playlists.iter().find(|n| n.name() == "Smart").unwrap();
    let Node::Smart { rules, .. } = smart else {
        panic!("smart node");
    };
    assert!(rules.native.as_ref().unwrap().1.contains("techno"));
    let out = tempfile::tempdir().unwrap();
    create(&lib, out.path());
    assert_eq!(
        std::fs::read(fx.folders().join("Smart.vdjfilter")).unwrap(),
        std::fs::read(out.path().join("Folders/Smart.vdjfilter")).unwrap()
    );
    // A smart playlist from another app is written as a plain list, with a loss.
    let foreign = Library {
        tracks: lib.tracks.clone(),
        playlists: vec![Node::smart(
            "Foreign",
            truelib_model::SmartRules {
                canonical: None,
                native: Some((truelib_model::FormatId::TRAKTOR, "x".into())),
            },
            vec![truelib_model::TrackId(0)],
        )],
        ..Library::default()
    };
    let out2 = tempfile::tempdir().unwrap();
    let report = create(&foreign, out2.path());
    assert!(report
        .losses
        .iter()
        .any(|l| l.kind == LossKind::SmartPlaylistMaterialized));
    assert!(out2.path().join("Folders/Foreign.vdjfolder").is_file());
}

#[test]
fn detect_does_not_panic_and_capabilities_are_consistent() {
    let _ = VirtualDj.detect();
    let c = caps();
    assert!(c.read && c.write && c.requires_app_closed);
    assert!(c.supports_write_mode(WriteMode::Upsert));
    assert_eq!(VirtualDj.id().as_str(), "virtualdj");
    assert_eq!(truelib_fmt_virtualdj::formats().len(), 1);
}

#[test]
fn memory_cue_and_loop_colours_round_trip() {
    let fx = common::fixture();
    let mut lib = common::read(&fx.loc());
    let t = &mut lib.tracks[0];
    t.cues.clear();
    let mut c = Cue::new(CueKind::Cue, Ms(1000.0));
    c.color = Some(Rgb(230, 40, 40));
    t.cues.push(c);
    let mut l = Cue::new(CueKind::Loop, Ms(8000.0));
    l.end = Some(Ms(9000.0));
    l.color = Some(Rgb(165, 225, 22));
    t.cues.push(l);
    let out = tempfile::tempdir().unwrap();
    create(&lib, out.path());
    let back = common::read(&Location::file(out.path().join("database.xml")));
    let cues: Vec<_> = back
        .tracks
        .iter()
        .find(|b| b.location.path == lib.tracks[0].location.path)
        .unwrap()
        .cues
        .iter()
        .map(|c| (c.kind, c.color))
        .collect();
    assert_eq!(
        cues,
        vec![
            (CueKind::Cue, Some(Rgb(230, 40, 40))),
            (CueKind::Loop, Some(Rgb(165, 225, 22)))
        ]
    );
}
