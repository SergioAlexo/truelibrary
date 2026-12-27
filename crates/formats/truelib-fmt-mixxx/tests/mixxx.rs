mod common;

use common::{dump, fixture, read, write};
use truelib_core::test_support::assert_library_eq_under;
use truelib_core::{
    CuePolicy, Format, Location, ReadOptions, TruelibError, WriteMode, WriteOptions,
};
use truelib_fmt_mixxx::Mixxx;
use truelib_model::{
    BeatGrid, Cue, CueKind, FormatId, Key, Library, Ms, Node, Rgb, Track, TrackColor, TrackId,
};
use truelib_transform::{fit, FitPolicy};

fn caps() -> &'static truelib_core::Capabilities {
    Box::leak(Box::new(Mixxx)).capabilities()
}

fn fitted(lib: &Library) -> Library {
    let mut f = fit(lib, caps(), &FitPolicy::default()).0;
    // Mixxx stores no bar phase (reported as a loss by the writer).
    for t in &mut f.tracks {
        if let Some(g) = &mut t.grid {
            for m in &mut g.markers {
                m.beat_in_bar = 1;
            }
        }
    }
    f
}

fn track(name: &str) -> Track {
    let mut t = Track::default();
    t.location.path = format!("/music/{name}.mp3").into();
    t.location.original = t.location.path.to_string_lossy().into_owned();
    t.tags.title = Some(name.into());
    t
}

// ---------- reading ----------

#[test]
fn snapshot_read_fixture() {
    let (_d, path) = fixture();
    let mut lib = read(&path);
    lib.source.path = None;
    insta::assert_json_snapshot!(lib);
}

#[test]
fn read_maps_fields() {
    let (_d, path) = fixture();
    let lib = read(&path);
    assert_eq!(lib.tracks.len(), 3, "deleted track skipped");
    let t = &lib.tracks[0];
    assert_eq!(t.tags.title.as_deref(), Some("One"));
    assert_eq!(t.tags.year, Some(2019));
    assert_eq!(t.tags.track_no, Some(3));
    assert_eq!(t.rating, Some(4));
    assert_eq!(t.play_count, Some(12));
    assert_eq!(t.key, Key::parse("Am").ok());
    assert_eq!(t.color.as_ref().map(|c| c.rgb), Some(Rgb(255, 0, 0)));
    assert_eq!(
        t.source_ids.get(&FormatId::MIXXX).map(String::as_str),
        Some("1")
    );
    let g = t.grid.as_ref().expect("grid");
    assert_eq!(g.markers.len(), 1);
    assert!((g.markers[0].bpm - 126.0).abs() < 1e-9);
    assert!(
        (g.markers[0].pos.0 - 500.0).abs() < 0.01,
        "22050 frames @44.1k"
    );

    // cues: main cue, 2 hot cues, hot loop, memory loop; types 3/8, the start-only intro and
    // the end-only outro in extras.
    assert_eq!(t.cues.len(), 5);
    let drop = t.cues.iter().find(|c| c.slot == Some(0)).expect("slot 0");
    assert_eq!(drop.name.as_deref(), Some("Drop"));
    assert!((drop.start.0 - 5000.0).abs() < 0.01, "441000 samples = 5 s");
    let hot_loop = t.cues.iter().find(|c| c.slot == Some(5)).expect("loop");
    assert!(hot_loop.is_loop());
    assert!((hot_loop.end.expect("end").0 - hot_loop.start.0 - 4000.0).abs() < 0.01);
    assert_eq!(t.extras["mixxx.raw_cues"].as_array().map(Vec::len), Some(4));
    let t2 = &lib.tracks[1];
    assert!(t2.cues.iter().any(|c| c.kind == CueKind::Intro));
    assert!(t2.cues.iter().any(|c| c.kind == CueKind::Outro));

    // BeatMap-1.0 -> grid of one segment at 120 BPM, first beat 100 ms.
    let g2 = lib.tracks[1].grid.as_ref().expect("beatmap grid");
    assert!((g2.markers[0].bpm - 120.0).abs() < 0.01);
    assert!((g2.markers[0].pos.0 - 100.0).abs() < 0.01);
    assert_eq!(lib.tracks[1].tags.title.as_deref(), Some("Tōkyō"));
    assert_eq!(
        lib.tracks[1].bpm,
        None.or(Some(120.0))
            .filter(|_| false)
            .or(g2.markers.first().map(|m| m.bpm))
    );

    // playlists: hidden ones skipped, crates read with a flag, entries keep duplicates.
    let names: Vec<_> = lib.playlists.iter().map(Node::name).collect();
    assert_eq!(names, ["Warmup", "Empty", "Peak Time", "Crate 2"]);
    assert_eq!(
        lib.playlists[0].track_ids().len(),
        3,
        "deleted track dropped"
    );
    assert_eq!(lib.playlists[2].extras()["mixxx.kind"], "crate");
}

#[test]
fn read_filters() {
    let (_d, path) = fixture();
    let opts = ReadOptions {
        playlists_filter: vec!["Warmup".into()],
        include_unreferenced_tracks: false,
        ..ReadOptions::default()
    };
    let lib = Mixxx.read(&Location::file(&path), &opts).expect("read");
    assert_eq!(lib.playlists.len(), 1);
    assert_eq!(lib.tracks.len(), 2);
    assert_eq!(lib.playlists[0].track_ids().len(), 3);
    assert!(lib.validate().is_empty());
}

#[test]
fn read_never_modifies_the_database() {
    let (_d, path) = fixture();
    let before = std::fs::read(&path).expect("read bytes");
    let _ = read(&path);
    assert_eq!(std::fs::read(&path).expect("read bytes"), before);
    assert!(!path.with_extension("sqlite-wal").exists());
}

#[test]
fn read_errors() {
    let dir = tempfile::tempdir().expect("tmp");
    let missing = Mixxx.read(
        &Location::file(dir.path().join("nope")),
        &ReadOptions::default(),
    );
    assert!(matches!(missing, Err(TruelibError::NotFound(_))));
    let bogus = dir.path().join("bogus.sqlite");
    rusqlite::Connection::open(&bogus)
        .expect("open")
        .execute_batch("CREATE TABLE x (a)")
        .expect("ddl");
    let err = Mixxx.read(&Location::file(&bogus), &ReadOptions::default());
    assert!(matches!(err, Err(TruelibError::Parse { .. })), "{err:?}");
}

// ---------- round trips ----------

#[test]
fn round_trip_fixture_through_create() {
    let (dir, path) = fixture();
    let src = fitted(&read(&path));
    let out = dir.path().join("new.sqlite");
    let rep = write(&src, &out, WriteMode::Create);
    assert_eq!(rep.tracks_written, 3);
    let back = read(&out);
    assert_library_eq_under(caps(), &src, &back);
    // Same-format extras survive Create.
    assert_eq!(
        back.tracks[0].extras["mixxx.replaygain"],
        src.tracks[0].extras["mixxx.replaygain"]
    );
    assert_eq!(
        back.tracks[0].extras["mixxx.raw_cues"],
        src.tracks[0].extras["mixxx.raw_cues"]
    );
}

#[test]
fn empty_library_and_no_playlists() {
    let dir = tempfile::tempdir().expect("tmp");
    let out = dir.path().join("empty.sqlite");
    write(&Library::default(), &out, WriteMode::Create);
    let back = read(&out);
    assert!(back.tracks.is_empty() && back.playlists.is_empty());
    assert_eq!(back.extras["mixxx.db_version"], 40);
    assert_eq!(
        dump(&out, "SELECT name, value FROM settings ORDER BY name"),
        [
            "Text(\"mixxx.schema.last_used_version\")|Text(\"40\")|",
            "Text(\"mixxx.schema.min_compatible_version\")|Text(\"3\")|",
            "Text(\"mixxx.schema.version\")|Text(\"40\")|",
        ]
    );
    // Leaves no temp files behind.
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .expect("ls")
        .map(|e| e.expect("e").file_name())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
}

#[test]
fn edge_cases_round_trip() {
    let mut lib = Library::default();
    let mut a = track("ünï — 東京 #1 100% & co");
    a.tags.title = Some("L".repeat(500));
    a.tags.artist = Some("Ärtist 'quoted' \"dq\" ; DROP TABLE library;--".into());
    let id_a = lib.add_track(a);
    let id_b = lib.add_track(track("plain"));
    lib.add_track(track("no-cues-no-grid"));
    lib.tracks[1].grid = Some(BeatGrid::constant(Ms(250.0), 128.0, 1));
    lib.tracks[1].cues.push(Cue {
        slot: Some(35),
        name: Some("last slot".into()),
        color: Some(Rgb(1, 2, 3)),
        ..Cue::new(CueKind::Cue, Ms(1234.567))
    });
    lib.tracks[1].color = Some(TrackColor {
        rgb: Rgb(0, 0, 0),
        name: None,
    });
    lib.playlists = vec![
        Node::playlist("dups", vec![id_a, id_b, id_a, id_a]),
        Node::playlist("dups", vec![id_b]),
        Node::playlist("empty", vec![]),
        Node::folder("F", vec![Node::playlist("inner", vec![id_a])]),
    ];
    let lib = fitted(&lib);
    let dir = tempfile::tempdir().expect("tmp");
    let out = dir.path().join("m.sqlite");
    write(&lib, &out, WriteMode::Create);
    let back = read(&out);
    assert_library_eq_under(caps(), &lib, &back);
    let names: Vec<_> = back.playlists.iter().map(Node::name).collect();
    assert_eq!(names, ["dups", "dups", "empty", "F / inner"]);
    assert_eq!(
        back.tracks[1].color.as_ref().map(|c| c.rgb),
        Some(Rgb(0, 0, 0))
    );
}

#[test]
fn crates_round_trip_with_flag() {
    let mut lib = Library::default();
    let a = lib.add_track(track("a"));
    let b = lib.add_track(track("b"));
    let mut c = Node::playlist("My crate", vec![a, b, a]);
    c.extras_mut().insert("mixxx.kind".into(), "crate".into());
    lib.playlists = vec![Node::playlist("pl", vec![b]), c];
    let dir = tempfile::tempdir().expect("tmp");
    let out = dir.path().join("m.sqlite");
    let rep = write(&lib, &out, WriteMode::Create);
    assert!(
        rep.losses.iter().any(|l| l.detail.contains("once")),
        "dup in crate reported"
    );
    let back = read(&out);
    assert_eq!(back.playlists[1].extras()["mixxx.kind"], "crate");
    assert_eq!(back.playlists[1].track_ids().len(), 2);
    assert_eq!(back.playlists[0].track_ids().len(), 1);
}

mod prop {
    use super::*;
    use proptest::prelude::*;
    use std::collections::HashSet;
    use truelib_model::arb::arb_library;

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(48))]
        #[test]
        fn fit_write_read_equal(lib in arb_library(5)) {
            let mut seen = HashSet::new();
            prop_assume!(lib.tracks.iter().all(|t| seen.insert(t.location.path.to_string_lossy().to_lowercase())));
            let lib = fitted(&lib);
            let dir = tempfile::tempdir().unwrap();
            let out = dir.path().join("m.sqlite");
            write(&lib, &out, WriteMode::Create);
            let back = read(&out);
            let diffs = truelib_core::library_diffs_under(caps(), &lib, &back);
            prop_assert!(diffs.is_empty(), "{diffs:#?}");
        }
    }
}

// ---------- upsert ----------

#[test]
fn upsert_preserves_unrelated_content() {
    let (_d, path) = fixture();
    let tables = [
        "SELECT * FROM settings ORDER BY name",
        "SELECT * FROM track_analysis_extra",
        "SELECT * FROM Playlists WHERE hidden != 0 ORDER BY id",
        "SELECT * FROM PlaylistTracks WHERE playlist_id IN (2,4) ORDER BY id",
        "SELECT * FROM track_locations WHERE id IN (3,4) ORDER BY id",
        "SELECT * FROM library WHERE id IN (3,4) ORDER BY id",
        "SELECT * FROM cues WHERE track_id = 3 ORDER BY id",
        "SELECT * FROM cues WHERE type IN (3,6,7,8) ORDER BY id",
        "SELECT id, x_custom, replaygain, keys, key_id, composer FROM library WHERE id IN (1,2) ORDER BY id",
        "SELECT * FROM crates WHERE id = 2",
    ];
    let before: Vec<_> = tables.iter().map(|q| dump(&path, q)).collect();

    // Change track 1 (existing) and add a new one; leave the rest out of the library.
    let mut lib = read(&path);
    lib.tracks[0].rating = Some(1);
    lib.tracks[0].tags.title = Some("Renamed".into());
    lib.tracks[0].cues.retain(|c| c.slot != Some(3));
    let new = lib.add_track(track("brand-new"));
    lib.playlists
        .push(Node::playlist("New list", vec![new, TrackId(0)]));
    let rep = write(&lib, &path, WriteMode::Upsert);
    assert_eq!(rep.tracks_written, 4);

    let after: Vec<_> = tables.iter().map(|q| dump(&path, q)).collect();
    assert_eq!(before, after);

    let back = read(&path);
    assert_eq!(back.tracks.len(), 4);
    assert_eq!(back.tracks[0].tags.title.as_deref(), Some("Renamed"));
    assert_eq!(back.tracks[0].rating, Some(1));
    assert_eq!(back.tracks[0].cues.len(), 4);
    assert_eq!(
        back.tracks[0].extras["mixxx.raw_cues"]
            .as_array()
            .map(Vec::len),
        Some(4)
    );
    assert!(back
        .playlists
        .iter()
        .any(|n| n.name() == "New list" && n.track_ids().len() == 2));
    // Unrelated visible playlists untouched (they were in the model, so rewritten equal).
    assert_eq!(back.playlists[0].name(), "Warmup");
    assert_eq!(back.playlists[0].track_ids().len(), 3);
}

/// Every table, row by row.
fn dump_all(path: &std::path::Path) -> Vec<(String, Vec<String>)> {
    let tables = dump(
        path,
        "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name",
    );
    let name = |t: &String| t.replace("Text(\"", "").replace("\")|", "");
    tables
        .iter()
        .map(name)
        .map(|t| (t.clone(), dump(path, &format!("SELECT * FROM \"{t}\""))))
        .collect()
}

#[test]
fn writing_back_what_was_read_changes_nothing() {
    for mode in [WriteMode::Upsert, WriteMode::Replace] {
        let (_d, path) = fixture();
        // A track without a tempo gets the one of its grid; not what this test is about.
        rusqlite::Connection::open(&path)
            .expect("open")
            .execute("UPDATE library SET bpm = 120 WHERE id = 2", [])
            .expect("update");
        let before = dump_all(&path);
        write(&read(&path), &path, mode);
        assert_eq!(before, dump_all(&path), "{mode:?}");
    }
}

#[test]
fn fitting_keeps_main_cue_and_saved_loops() {
    let (_d, path) = fixture();
    let before = dump(&path, "SELECT * FROM cues WHERE track_id = 1 ORDER BY id");
    // As the pipeline does for cues that are already in the target.
    let policy = FitPolicy {
        promote_memory_cues: false,
        ..FitPolicy::default()
    };
    let lib = fit(&read(&path), caps(), &policy).0;
    write(&lib, &path, WriteMode::Upsert);
    assert_eq!(
        before,
        dump(&path, "SELECT * FROM cues WHERE track_id = 1 ORDER BY id")
    );
}

#[test]
fn second_run_changes_nothing() {
    let mut lib = Library::default();
    let mut a = track("Artist - One");
    a.key = Key::parse("D#m").ok();
    a.tags.year = Some(2001);
    a.file.duration_ms = Some(Ms(123_456.7));
    a.grid = Some(BeatGrid::constant(Ms(123.456), 127.97, 1));
    a.cues = vec![
        Cue::new(CueKind::Cue, Ms(1234.567)),
        Cue {
            slot: Some(2),
            ..Cue::new(CueKind::Cue, Ms(77.7))
        },
    ];
    let a = lib.add_track(a);
    let b = lib.add_track(track("brand-new"));
    lib.playlists = vec![
        Node::playlist("Warmup", vec![b, a, b]),
        Node::playlist("New", vec![a]),
    ];
    for mode in [WriteMode::Upsert, WriteMode::Replace] {
        let (_d, path) = fixture();
        write(&lib, &path, mode);
        let (once, bytes) = (dump_all(&path), std::fs::read(&path).expect("bytes"));
        write(&lib, &path, mode);
        assert_eq!(once, dump_all(&path), "{mode:?}");
        assert_eq!(bytes, std::fs::read(&path).expect("bytes"), "{mode:?}");
        assert_eq!(
            dump(&path, "PRAGMA integrity_check"),
            ["Text(\"ok\")|"],
            "{mode:?}"
        );
    }
}

#[test]
fn changed_playlist_keeps_dates_and_hidden_entries() {
    let (_d, path) = fixture();
    let mut lib = read(&path);
    lib.playlists = vec![Node::playlist("Warmup", vec![TrackId(0), TrackId(1)])];
    write(&lib, &path, WriteMode::Upsert);
    // Track 4 is hidden in Mixxx: the reader never reported it, so it is not dropped.
    assert_eq!(
        dump(
            &path,
            "SELECT track_id, position, pl_datetime_added FROM PlaylistTracks \
             WHERE playlist_id = 1 ORDER BY position"
        ),
        [
            "Integer(1)|Integer(1)|Text(\"2020-01-01 00:00:02\")|",
            "Integer(2)|Integer(2)|Text(\"2020-01-01 00:00:01\")|",
            "Integer(4)|Integer(3)|Text(\"2020-01-01 00:00:04\")|",
        ]
    );
}

#[test]
fn decomposed_path_matches_the_existing_track() {
    let (_d, path) = fixture();
    rusqlite::Connection::open(&path)
        .expect("open")
        .execute(
            "UPDATE track_locations SET location = ?1 WHERE id = 3",
            ["/music/Майлав.wav".replace('й', "и\u{306}")],
        )
        .expect("update");
    let before = dump_all(&path);
    let rep = write(&read(&path), &path, WriteMode::Upsert);
    assert_eq!(rep.tracks_written, 3);
    assert_eq!(read(&path).tracks.len(), 3);
    let locations = |d: &[(String, Vec<String>)]| {
        d.iter()
            .find(|(t, _)| t == "track_locations")
            .map(|(_, r)| r.clone())
    };
    assert_eq!(locations(&before), locations(&dump_all(&path)));
}

#[test]
fn changed_key_updates_text_id_and_blob() {
    let (_d, path) = fixture();
    let mut lib = read(&path);
    lib.tracks[0].key = Key::parse("G#m").ok();
    write(&lib, &path, WriteMode::Upsert);
    assert_eq!(
        dump(
            &path,
            "SELECT key, key_id, hex(keys) FROM library WHERE id = 1"
        ),
        ["Text(\"Abm\")|Integer(21)|Text(\"0815120341626D2001\")|"]
    );
}

#[test]
fn upsert_omits_nothing_for_tracks_not_in_source() {
    let (_d, path) = fixture();
    let mut lib = Library::default();
    let t = lib.add_track(track("only-new"));
    lib.playlists.push(Node::playlist("p", vec![t]));
    write(&lib, &path, WriteMode::Upsert);
    let back = read(&path);
    assert_eq!(back.tracks.len(), 4, "existing tracks kept in Upsert");
    assert!(back.playlists.iter().any(|n| n.name() == "Warmup"));
}

#[test]
fn replace_prunes_tracks_and_playlists() {
    let (_d, path) = fixture();
    let mut lib = Library::default();
    let t = lib.add_track(track("only-new"));
    lib.playlists.push(Node::playlist("p", vec![t]));
    write(&lib, &path, WriteMode::Replace);
    let back = read(&path);
    assert_eq!(back.tracks.len(), 1);
    let names: Vec<_> = back.playlists.iter().map(Node::name).collect();
    assert_eq!(names, ["p"]);
    // Hidden (auto DJ / history) playlists are never touched, tracks are soft-deleted.
    assert_eq!(
        dump(&path, "SELECT id FROM Playlists WHERE hidden != 0").len(),
        2
    );
    assert_eq!(
        dump(&path, "SELECT id FROM library WHERE mixxx_deleted = 1").len(),
        4
    );
}

#[test]
fn cue_policies() {
    let (_d, path) = fixture();
    let mut lib = read(&path);
    lib.tracks[0].cues = vec![
        Cue {
            slot: Some(0),
            name: Some("new0".into()),
            ..Cue::new(CueKind::Cue, Ms(1000.0))
        },
        Cue {
            slot: Some(9),
            name: Some("new9".into()),
            ..Cue::new(CueKind::Cue, Ms(2000.0))
        },
    ];
    let run = |policy: CuePolicy| {
        let (_d, p) = fixture();
        Mixxx
            .write(
                &lib,
                &Location::file(&p),
                &WriteOptions {
                    mode: WriteMode::Upsert,
                    cue_policy: policy,
                    ..WriteOptions::default()
                },
            )
            .expect("write");
        dump(
            &p,
            "SELECT type, hotcue, label FROM cues WHERE track_id = 1 ORDER BY type, hotcue",
        )
    };
    let skip = run(CuePolicy::Skip);
    assert_eq!(skip.len(), 9, "untouched: {skip:?}");
    let fill = run(CuePolicy::FillEmpty);
    assert!(fill.iter().any(|r| r.contains("new9")) && !fill.iter().any(|r| r.contains("new0")));
    let over = run(CuePolicy::Overwrite);
    assert!(over.iter().any(|r| r.contains("new0")) && over.iter().any(|r| r.contains("new9")));
    // beat, N60dB, start-only intro and end-only outro rows survive Overwrite
    assert_eq!(over.len(), 6, "{over:?}");
}

#[test]
fn fill_empty_keeps_hot_cues_and_hot_loops_apart() {
    let (_d, path) = fixture();
    let mut lib = read(&path);
    // Slot 0 holds a hot cue and slot 5 a loop: neither may get a second entry.
    lib.tracks[0].cues = vec![
        Cue {
            slot: Some(0),
            end: Some(Ms(3000.0)),
            ..Cue::new(CueKind::Loop, Ms(1000.0))
        },
        Cue {
            slot: Some(5),
            ..Cue::new(CueKind::Cue, Ms(2000.0))
        },
    ];
    let before = dump(&path, "SELECT * FROM cues ORDER BY id");
    Mixxx
        .write(
            &lib,
            &Location::file(&path),
            &WriteOptions {
                mode: WriteMode::Upsert,
                cue_policy: CuePolicy::FillEmpty,
                ..WriteOptions::default()
            },
        )
        .expect("write");
    assert_eq!(before, dump(&path, "SELECT * FROM cues ORDER BY id"));
}

#[test]
fn memory_cues_and_loops_survive_as_hot_cues() {
    let mut t = track("brand-new");
    t.cues = vec![
        Cue {
            slot: Some(0),
            ..Cue::new(CueKind::Cue, Ms(500.0))
        },
        Cue::new(CueKind::Cue, Ms(1000.0)),
        Cue::new(CueKind::Cue, Ms(2000.0)),
        Cue {
            end: Some(Ms(4000.0)),
            ..Cue::new(CueKind::Loop, Ms(3000.0))
        },
    ];
    let mut lib = Library::default();
    lib.add_track(t);
    let (_d, path) = fixture();
    write(&fitted(&lib), &path, WriteMode::Upsert);
    let rows = |sql: &str| dump(&path, sql);
    let of_new = "(SELECT MAX(id) FROM library)";
    // Type, slot, position, length: hot cue A, main cue, then B and C.
    assert_eq!(
        rows(&format!(
            "SELECT type, hotcue, position, length, color FROM cues WHERE track_id = {of_new} \
             ORDER BY position"
        )),
        [
            "Integer(1)|Integer(0)|Integer(44100)|Integer(0)|Integer(16744448)|",
            "Integer(2)|Integer(-1)|Integer(88200)|Integer(0)|Integer(16744448)|",
            "Integer(1)|Integer(1)|Integer(176400)|Integer(0)|Integer(16744448)|",
            "Integer(4)|Integer(2)|Integer(264600)|Integer(88200)|Integer(16744448)|",
        ]
    );
    // Mixxx keeps the main cue in the library row too.
    assert_eq!(
        rows(&format!("SELECT cuepoint FROM library WHERE id = {of_new}")),
        ["Integer(88200)|"]
    );
}

/// In a file tagged by LAME, Mixxx counts from one MP3 frame later than rekordbox does.
#[test]
fn positions_in_lame_files_are_one_frame_earlier() {
    let audio = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/fixtures/audio/click_lame_cbr.mp3");
    let dir = tempfile::tempdir().expect("tmp");
    let file = dir.path().join("click.mp3");
    // The fixture was tagged by FFmpeg, which gives no offset: turn it into LAME's own tag.
    let mut bytes = std::fs::read(audio).expect("audio");
    let tag = bytes
        .windows(4)
        .position(|w| w == b"Lavf")
        .expect("encoder tag");
    bytes[tag..tag + 4].copy_from_slice(b"LAME");
    std::fs::write(&file, bytes).expect("copy");
    let mut t = Track::default();
    t.location.path = file;
    t.file.sample_rate = Some(44_100);
    // The anchor falls before the start of the file for Mixxx: it moves on by one bar.
    t.grid = Some(BeatGrid::constant(Ms(10.0), 120.0, 1));
    t.cues = vec![
        Cue {
            slot: Some(0),
            ..Cue::new(CueKind::Cue, Ms(1000.0))
        },
        Cue {
            slot: Some(1),
            ..Cue::new(CueKind::Cue, Ms(5.0))
        },
    ];
    let mut lib = Library::default();
    lib.add_track(t);
    let (_d, path) = fixture();
    write(&lib, &path, WriteMode::Upsert);
    assert_eq!(
        dump(
            &path,
            "SELECT position FROM cues WHERE track_id = (SELECT MAX(id) FROM library) \
             ORDER BY hotcue"
        ),
        [
            format!("Integer({})|", (44_100 - 1152) * 2),
            "Integer(0)|".to_string()
        ]
    );
    let back = read(&path);
    let back = back.tracks.last().expect("track");
    assert!((back.cues[0].start.0 - 1000.0).abs() < 0.05);
    let grid = back.grid.as_ref().expect("grid").markers[0];
    assert!((grid.pos.0 - 2010.0).abs() < 0.05, "{grid:?}");
}

/// The canonical path is composed (NFC), but the file's name on disk may not be.
#[test]
fn files_with_decomposed_names_are_found() {
    let audio = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/fixtures/audio/click_lame_cbr.mp3");
    let dir = tempfile::tempdir().expect("tmp");
    let name = "Майлав.mp3".replace('й', "и\u{306}");
    let mut bytes = std::fs::read(audio).expect("audio");
    let tag = bytes
        .windows(4)
        .position(|w| w == b"Lavf")
        .expect("encoder tag");
    bytes[tag..tag + 4].copy_from_slice(b"LAME");
    std::fs::write(dir.path().join(&name), bytes).expect("copy");
    let composed = truelib_paths::CanonicalPath::from_path(&dir.path().join(&name)).expect("path");

    let mut t = Track::default();
    // What readers do with a stored path.
    t.location.path = composed.to_disk_path();
    t.file.sample_rate = Some(44_100);
    t.cues = vec![Cue {
        slot: Some(0),
        ..Cue::new(CueKind::Cue, Ms(1000.0))
    }];
    let mut lib = Library::default();
    lib.add_track(t);
    let (_d, path) = fixture();
    write(&lib, &path, WriteMode::Upsert);
    // One frame earlier: the file was found and probed.
    assert_eq!(
        dump(
            &path,
            "SELECT position FROM cues WHERE track_id = (SELECT MAX(id) FROM library)"
        ),
        [format!("Integer({})|", (44_100 - 1152) * 2)]
    );
    let back = read(&path);
    let back = back.tracks.last().expect("track");
    assert!(back.location.path.is_file(), "{:?}", back.location.path);
    assert!((back.cues[0].start.0 - 1000.0).abs() < 0.05);
    // Mixxx opens the file by the stored string.
    let stored: (String, String, String) = rusqlite::Connection::open(&path)
        .expect("open")
        .query_row(
            "SELECT location, filename, directory FROM track_locations ORDER BY id DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .expect("row");
    assert!(std::path::Path::new(&stored.0).is_file(), "{stored:?}");
    assert_eq!(stored.0, format!("{}/{}", stored.2, stored.1));
}

#[test]
fn unsupported_versions_are_refused() {
    for v in ["12", "99", "bogus"] {
        let (_d, path) = fixture();
        rusqlite::Connection::open(&path)
            .expect("open")
            .execute(
                "UPDATE settings SET value = ?1 WHERE name = 'mixxx.schema.version'",
                [v],
            )
            .expect("update");
        let before = std::fs::read(&path).expect("bytes");
        let err = Mixxx
            .write(
                &Library::default(),
                &Location::file(&path),
                &WriteOptions {
                    mode: WriteMode::Upsert,
                    ..WriteOptions::default()
                },
            )
            .expect_err("must refuse");
        assert!(
            matches!(err, TruelibError::UnsupportedVersion { .. }),
            "{err:?}"
        );
        assert_eq!(std::fs::read(&path).expect("bytes"), before);
        // reading is best effort
        let _ = read(&path);
    }
}

#[test]
fn upsert_into_missing_file_is_not_found() {
    let dir = tempfile::tempdir().expect("tmp");
    let err = Mixxx
        .write(
            &Library::default(),
            &Location::file(dir.path().join("none.sqlite")),
            &WriteOptions {
                mode: WriteMode::Upsert,
                ..WriteOptions::default()
            },
        )
        .expect_err("fail");
    assert!(matches!(err, TruelibError::NotFound(_)));
}

#[test]
fn dry_run_changes_nothing() {
    let (dir, path) = fixture();
    let before = std::fs::read(&path).expect("bytes");
    let mut lib = read(&path);
    lib.tracks[0].rating = Some(0);
    for mode in [WriteMode::Upsert, WriteMode::Replace] {
        let rep = Mixxx
            .write(
                &lib,
                &Location::file(&path),
                &WriteOptions {
                    mode,
                    dry_run: true,
                    ..WriteOptions::default()
                },
            )
            .expect("dry");
        assert!(rep.files_written.is_empty());
    }
    assert_eq!(std::fs::read(&path).expect("bytes"), before);
    let new = dir.path().join("new.sqlite");
    Mixxx
        .write(
            &lib,
            &Location::file(&new),
            &WriteOptions {
                dry_run: true,
                ..WriteOptions::default()
            },
        )
        .expect("dry create");
    assert!(!new.exists());
}

#[test]
fn writer_reports_losses_for_unstorable_data() {
    let mut lib = Library::default();
    let mut t = track("x");
    t.cues = vec![
        Cue::new(CueKind::FadeIn, Ms(1.0)),
        Cue::new(CueKind::Cue, Ms(10.0)),
        Cue::new(CueKind::Cue, Ms(20.0)),
        Cue {
            slot: Some(40),
            ..Cue::new(CueKind::Cue, Ms(30.0))
        },
    ];
    t.grid = Some(BeatGrid::constant(Ms(100.0), 120.0, 3));
    lib.add_track(t);
    lib.playlists.push(Node::folder(
        "F",
        vec![Node::playlist("p", vec![TrackId(0)])],
    ));
    let dir = tempfile::tempdir().expect("tmp");
    let rep = write(&lib, &dir.path().join("m.sqlite"), WriteMode::Create);
    let kinds: Vec<_> = rep.losses.iter().map(|l| format!("{:?}", l.kind)).collect();
    for want in [
        "CueKindConverted",
        "MemoryCueDropped",
        "HotCueDropped",
        "beat position",
        "playlist folders",
    ] {
        assert!(
            kinds.iter().any(|k| k.contains(want)),
            "{want} in {kinds:?}"
        );
    }
    assert!(!rep.notes.is_empty());
}

#[test]
fn tempo_changes_are_written_beat_by_beat() {
    use truelib_model::GridMarker;
    let mut lib = Library::default();
    let mut t = track("x");
    t.file.duration_ms = Some(Ms(60_000.0));
    let grid = BeatGrid {
        markers: vec![
            GridMarker::new(Ms(30.0), 128.0, 1),
            GridMarker::new(Ms(30_030.0), 97.0, 1),
        ],
    };
    t.grid = Some(grid.clone());
    lib.add_track(t);
    let dir = tempfile::tempdir().expect("tmp");
    let out = dir.path().join("m.sqlite");
    let rep = write(&fitted(&lib), &out, WriteMode::Create);
    assert!(
        !rep.losses
            .iter()
            .any(|l| format!("{:?}", l.kind).contains("Grid")),
        "{:?}",
        rep.losses
    );
    let back = read(&out);
    let got = back.tracks[0].grid.as_ref().expect("grid");
    assert!(
        grid.same_beats(got, Ms(60_000.0), 0.05),
        "{:?}",
        got.markers
    );
    // Writing the same again changes nothing.
    let q = "SELECT hex(beats), beats_version FROM library";
    let before = dump(&out, q);
    write(&fitted(&lib), &out, WriteMode::Upsert);
    assert_eq!(dump(&out, q), before);
    // A constant grid replaces the beat list.
    lib.tracks[0].grid = Some(BeatGrid::constant(Ms(30.0), 128.0, 1));
    write(&fitted(&lib), &out, WriteMode::Upsert);
    let got = read(&out).tracks[0].grid.clone().expect("grid");
    assert_eq!(got.markers.len(), 1, "{got:?}");
}

#[test]
fn format_surface() {
    let f = truelib_fmt_mixxx::formats();
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].id(), FormatId::MIXXX);
    let c = f[0].capabilities();
    assert!(c.requires_app_closed && !c.folders && c.hot_cues == 36);
    assert!(c.process_names.contains(&"mixxx.exe"));
    let _ = f[0].detect(); // existence checks only
    let (_d, path) = fixture();
    let touched = f[0].files_touched(&Library::default(), &Location::file(&path));
    assert_eq!(touched[0], path);
}

#[test]
fn track_color_and_key_written() {
    let mut lib = Library::default();
    let mut t = track("k");
    t.key = Key::parse("C#m").ok();
    t.color = Some(TrackColor {
        rgb: Rgb(10, 20, 30),
        name: Some("x".into()),
    });
    lib.add_track(t);
    let dir = tempfile::tempdir().expect("tmp");
    let out = dir.path().join("m.sqlite");
    write(&lib, &out, WriteMode::Create);
    assert_eq!(
        dump(&out, "SELECT key, key_id, color FROM library"),
        ["Text(\"Dbm\")|Integer(14)|Integer(660510)|"]
    );
    assert_eq!(
        dump(&out, "SELECT keys_version, hex(keys) FROM library"),
        ["Text(\"KeyMap-1.0\")|Text(\"080E120344626D2001\")|"]
    );
    let _ = FormatId::MIXXX;
}

#[test]
fn create_never_replaces_an_existing_database() {
    let (_dir, path) = fixture();
    let before = std::fs::read(&path).expect("bytes");
    let lib = read(&path);
    for dry_run in [false, true] {
        let err = Mixxx
            .write(
                &lib,
                &Location::file(&path),
                &WriteOptions {
                    dry_run,
                    ..WriteOptions::default()
                },
            )
            .expect_err("Create over an existing database must be refused");
        assert!(err.to_string().contains("already exists"), "{err}");
    }
    assert_eq!(std::fs::read(&path).expect("bytes"), before);
}
