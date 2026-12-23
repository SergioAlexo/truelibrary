mod common;

use common::*;
use truelib_core::{Format, Location, ReadOptions, TruelibError, WriteOptions};
use truelib_fmt_serato::Serato;
use truelib_model::{CueKind, Library, Ms, Node, Rgb, TrackId};

// ---------------------------------------------------------------- synthetic fixture

/// The layout of the committed fixture `tests/fixtures/synthetic/serato/_Serato_`.
fn fixture_layout() -> Layout<'static> {
    let one = TrackSpec::new("Music/House/Track One.mp3")
        .text(b"tsng", "Track One")
        .text(b"tart", "Ärtist & Co")
        .text(b"talb", "Álbum")
        .text(b"tgen", "House")
        .text(b"tbpm", "124.00")
        .text(b"tkey", "Am")
        .text(b"tcom", "synthetic fixture")
        .text(b"tlbl", "Label")
        .text(b"tgrp", "Group")
        .text(b"tcmp", "Composer")
        .text(b"ttyr", "2019")
        .text(b"tlen", "05:30.12")
        .text(b"tbit", "320.0kbps")
        .text(b"tsmp", "44.1k")
        .text(b"ttyp", "mp3")
        .text(b"tsiz", "7.31 MB")
        .num(b"uadd", 1_554_715_326)
        .num(b"ulbl", 0xFF33_99FF)
        .num(b"ufsb", 7_664_000)
        .flag(b"bmis", false)
        .raw(b"zzzz", &[1, 2, 3]);
    let two = TrackSpec::new("Music/Ünïcødé/東京の夜.flac")
        .text(b"tsng", "夜")
        .text(b"tart", "Dj Ünï");
    let three = TrackSpec::new("Music/Techno/Three.m4a").text(b"tsng", "Three");
    let four = TrackSpec::new("Music/Four.wav");
    Layout {
        tracks: vec![one, two, three, four],
        crates: vec![
            (
                "Warmup",
                vec!["Music/House/Track One.mp3", "Music/Ünïcødé/東京の夜.flac"],
            ),
            ("House", vec!["Music/House/Track One.mp3"]),
            (
                "House%%Deep",
                vec!["Music/Ünïcødé/東京の夜.flac", "Music/Techno/Three.m4a"],
            ),
            (
                "House%%Deep%%Dark",
                vec![
                    "Music/Techno/Three.m4a",
                    "Music/Techno/Three.m4a",
                    "Music/Orphan.mp3",
                ],
            ),
            ("Empty", vec![]),
            ("Parent", vec!["Music/Four.wav"]),
            (
                "Parent%%Child",
                vec!["Music/Four.wav", "Music/House/Track One.mp3"],
            ),
            ("Folder only%%Inside", vec!["Music/Four.wav"]),
        ],
        neworder: vec!["Warmup", "House", "House%%Deep", "Parent", "Parent%%Child"],
        smart: vec![("Hot BPM", smart_crate_bytes())],
    }
}

/// `cargo test -p truelib-fmt-serato --test read -- --ignored regenerate_fixture`
#[test]
#[ignore = "regenerates the committed synthetic fixture"]
fn regenerate_fixture() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/fixtures/synthetic/serato/_Serato_");
    let _ = std::fs::remove_dir_all(&dir);
    write_serato(&dir, &fixture_layout());
}

fn fixture() -> tempfile::TempDir {
    truelib_core::test_support::fixture_copy("synthetic/serato")
}

fn normalized(lib: &Library, root: &std::path::Path) -> serde_json::Value {
    let mut lib = lib.clone();
    for t in &mut lib.tracks {
        let rel = t
            .location
            .path
            .strip_prefix(root)
            .expect("under root")
            .to_path_buf();
        t.location.path = rel.to_string_lossy().replace('\\', "/").into();
    }
    lib.source.path = None;
    lib.source.read_at = None;
    serde_json::to_value(&lib).unwrap()
}

#[test]
fn snapshot_of_the_synthetic_library() {
    let fx = fixture();
    let lib = read(fx.path(), &fx.path().join("_Serato_"));
    insta::assert_json_snapshot!("synthetic_library", normalized(&lib, fx.path()));
}

#[test]
fn field_mapping() {
    let fx = fixture();
    let lib = read(fx.path(), &fx.path().join("_Serato_"));
    assert!(lib.validate().is_empty(), "{:?}", lib.validate());
    let t = &lib.tracks[0];
    assert_eq!(t.tags.title.as_deref(), Some("Track One"));
    assert_eq!(t.tags.artist.as_deref(), Some("Ärtist & Co"));
    assert_eq!(t.tags.year, Some(2019));
    assert_eq!(t.tags.composer.as_deref(), Some("Composer"));
    assert_eq!(t.bpm, Some(124.0));
    assert_eq!(t.key.unwrap().to_musical_sharp(), "Am");
    assert_eq!(t.file.duration_ms, Some(Ms(330_120.0)));
    assert_eq!(t.file.bitrate, Some(320));
    assert_eq!(t.file.sample_rate, Some(44_100));
    assert_eq!(t.date_added.unwrap().timestamp(), 1_554_715_326);
    assert_eq!(t.color.as_ref().unwrap().rgb, Rgb(0x33, 0x99, 0xFF));
    assert_eq!(t.location.original, "Music/House/Track One.mp3");
    // Unmapped fields are preserved for write-back.
    let un = t.extras["serato.otrk_unmapped"].as_array().unwrap();
    let tags: Vec<_> = un.iter().map(|v| v["tag"].as_str().unwrap()).collect();
    assert_eq!(tags, ["tsiz", "ufsb", "bmis", "zzzz"]);
    assert_eq!(
        lib.extras["serato.db_version"],
        "2.0/Serato Scratch LIVE Database"
    );
    // The orphan track (only in a crate) is added with a bare path.
    let orphan = lib
        .tracks
        .iter()
        .find(|t| t.location.original == "Music/Orphan.mp3")
        .unwrap();
    assert!(orphan.tags.title.is_none());
    assert_eq!(lib.tracks.len(), 5);
    assert_eq!(lib.source.format.as_ref().unwrap().as_str(), "serato");
}

fn names(nodes: &[Node]) -> Vec<String> {
    nodes.iter().map(|n| n.name().to_string()).collect()
}

#[test]
fn crate_tree_order_and_folders() {
    let fx = fixture();
    let lib = read(fx.path(), &fx.path().join("_Serato_"));
    // neworder.pref first, then the rest alphabetically.
    assert_eq!(
        names(&lib.playlists),
        [
            "Warmup",
            "House",
            "Parent",
            "Empty",
            "Folder only",
            "Hot BPM"
        ]
    );
    let Node::Folder { children, .. } = &lib.playlists[1] else {
        panic!("House should be a folder: {:?}", lib.playlists[1]);
    };
    // House has own tracks AND children: own tracks become a child playlist first.
    assert_eq!(names(children), ["House", "Deep"]);
    assert_eq!(
        children[0].track_ids(),
        &[lib
            .tracks
            .iter()
            .position(|t| t.tags.title.as_deref() == Some("Track One"))
            .map(|i| TrackId(i as u32))
            .unwrap()]
    );
    let Node::Folder { children: deep, .. } = &children[1] else {
        panic!("Deep should be a folder");
    };
    assert_eq!(names(deep), ["Deep", "Dark"]);
    // Duplicate entries kept, entries without a database row still resolve.
    assert_eq!(deep[1].track_ids().len(), 3);
    // Folder that exists only through its children.
    let Node::Folder { children: fo, .. } = &lib.playlists[4] else {
        panic!("folder expected");
    };
    assert_eq!(names(fo), ["Inside"]);
    // Empty crate.
    assert!(matches!(&lib.playlists[3], Node::Playlist { entries, .. } if entries.is_empty()));
    // Smart crate: native data only, no canonical rules, no materialised tracks.
    let Node::Smart {
        rules,
        materialized,
        ..
    } = &lib.playlists[5]
    else {
        panic!("smart expected");
    };
    assert!(rules.canonical.is_none() && materialized.is_empty());
    assert_eq!(rules.native.as_ref().unwrap().0.as_str(), "serato");
}

#[test]
fn read_options() {
    let fx = fixture();
    let dir = fx.path().join("_Serato_");
    let lib = read_with(
        fx.path(),
        &dir,
        &ReadOptions {
            playlists_filter: vec!["Warmup".into()],
            include_unreferenced_tracks: false,
            ..ReadOptions::default()
        },
    );
    assert_eq!(names(&lib.playlists), ["Warmup"]);
    assert_eq!(lib.tracks.len(), 2);
    assert!(lib.validate().is_empty());
}

#[test]
fn location_kinds() {
    let fx = fixture();
    let s = Serato::with_drive_root(fx.path());
    let dir = fx.path().join("_Serato_");
    for loc in [
        Location::directory(&dir),
        Location::directory(fx.path()),
        Location::drive(fx.path()),
        Location::file(dir.join("database V2")),
    ] {
        assert_eq!(
            s.read(&loc, &ReadOptions::default()).unwrap().tracks.len(),
            5,
            "{loc:?}"
        );
    }
    let empty = tempfile::tempdir().unwrap();
    assert!(matches!(
        s.read(&Location::directory(empty.path()), &ReadOptions::default()),
        Err(TruelibError::NotFound(_))
    ));
    // `_Serato_` without a database.
    let d = empty.path().join("_Serato_");
    std::fs::create_dir_all(&d).unwrap();
    assert!(matches!(
        s.read(&Location::directory(&d), &ReadOptions::default()),
        Err(TruelibError::NotFound(_))
    ));
}

#[test]
fn write_is_not_implemented_and_caps_say_so() {
    let s = Serato::default();
    assert!(s.capabilities().read && !s.capabilities().write);
    assert!(s.capabilities().write_modes.is_empty());
    let r = s.write(
        &Library::default(),
        &Location::directory("x"),
        &WriteOptions::default(),
    );
    assert!(matches!(r, Err(TruelibError::Other(m)) if m.contains("T20")));
    assert!(s
        .files_touched(&Library::default(), &Location::directory("x"))
        .is_empty());
    assert_eq!(truelib_fmt_serato::formats().len(), 1);
    assert_eq!(s.id().as_str(), "serato");
}

#[test]
fn truncated_and_garbage_files_never_fail_the_library() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("_Serato_");
    write_serato(&dir, &fixture_layout());
    let db = std::fs::read(dir.join("database V2")).unwrap();
    std::fs::write(dir.join("database V2"), &db[..db.len() - 40]).unwrap();
    std::fs::write(dir.join("Subcrates").join("Warmup.crate"), b"junk").unwrap();
    std::fs::write(dir.join("SmartCrates").join("Hot BPM.scrate"), b"").unwrap();
    let lib = read(tmp.path(), &dir);
    assert!(!lib.tracks.is_empty());
    assert!(lib.extras["serato.read_warnings"].as_array().unwrap().len() >= 2);
    // Pure garbage database still yields an (empty) library.
    std::fs::write(dir.join("database V2"), [0xFFu8; 5]).unwrap();
    let lib = read(tmp.path(), &dir);
    assert!(lib.extras.contains_key("serato.read_warnings"));
}

#[test]
fn empty_library() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("_Serato_");
    write_serato(&dir, &Layout::default());
    let lib = read(tmp.path(), &dir);
    assert!(lib.tracks.is_empty() && lib.playlists.is_empty());
}

#[test]
fn long_names_and_unicode_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("_Serato_");
    let long = "x".repeat(300);
    let path = format!("Music/{long}.mp3");
    write_serato(
        &dir,
        &Layout {
            tracks: vec![TrackSpec::new(&path)
                .text(b"tsng", &long)
                .text(b"tart", "🎧 日本")],
            crates: vec![("🎧%%日本", vec![&path])],
            ..Layout::default()
        },
    );
    let lib = read(tmp.path(), &dir);
    assert_eq!(lib.tracks[0].tags.title.as_deref(), Some(long.as_str()));
    assert_eq!(names(&lib.playlists), ["🎧"]);
}

// ---------------------------------------------------------------- merged drives

#[test]
fn merged_drive_libraries() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home/_Serato_");
    let usb = tmp.path().join("usb/_Serato_");
    write_serato(
        &home,
        &Layout {
            tracks: vec![TrackSpec::new("Music/a.mp3").text(b"tsng", "A")],
            crates: vec![("Mix", vec!["Music/a.mp3"])],
            ..Layout::default()
        },
    );
    write_serato(
        &usb,
        &Layout {
            tracks: vec![TrackSpec::new("Gig/b.mp3").text(b"tsng", "B")],
            crates: vec![("Mix", vec!["Gig/b.mp3"]), ("Gig", vec!["Gig/b.mp3"])],
            ..Layout::default()
        },
    );
    // Without a drive-root override each `_Serato_` resolves against its own drive root,
    // which for temp dirs is the filesystem root; just check the merge mechanics there.
    let s = Serato::default();
    let lib = s
        .read_merged(
            &Location::directory(&home),
            std::slice::from_ref(&usb),
            &ReadOptions::default(),
        )
        .unwrap();
    assert_eq!(lib.tracks.len(), 2);
    assert_eq!(names(&lib.playlists), ["Mix", "Gig"]);
    let mix = lib.playlists.iter().find(|n| n.name() == "Mix").unwrap();
    assert_eq!(
        mix.track_ids().len(),
        2,
        "same crate on two drives is merged"
    );
}

// ---------------------------------------------------------------- per-file tags

struct Env {
    tmp: tempfile::TempDir,
}

impl Env {
    fn dir(&self) -> std::path::PathBuf {
        self.tmp.path().join("_Serato_")
    }
    fn music(&self, name: &str) -> std::path::PathBuf {
        self.tmp.path().join("Music").join(name)
    }
    fn read(&self) -> Library {
        read(self.tmp.path(), &self.dir())
    }
}

fn env_with(files: &[(&str, &str)]) -> Env {
    // (fixture audio file, name under Music/)
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join("Music")).unwrap();
    let mut tracks = Vec::new();
    for (src, name) in files {
        std::fs::copy(audio(src), tmp.path().join("Music").join(name)).unwrap();
        tracks.push(TrackSpec::new(&format!("Music/{name}")).text(b"tsng", name));
    }
    write_serato(
        &tmp.path().join("_Serato_"),
        &Layout {
            tracks,
            ..Layout::default()
        },
    );
    Env { tmp }
}

fn check_full_tags(t: &truelib_model::Track) {
    // Cues: hot cue slots 0 and 3, loop slot 1.
    let cue0 = t
        .cues
        .iter()
        .find(|c| c.kind == CueKind::Cue && c.slot == Some(0))
        .unwrap();
    assert!(cue0.start.approx_eq(Ms(1500.0), 0.001));
    assert_eq!(cue0.name.as_deref(), Some("Intro"));
    assert_eq!(cue0.color, Some(Rgb(0xCC, 0, 0)));
    let cue3 = t.cues.iter().find(|c| c.slot == Some(3)).unwrap();
    assert!(cue3.name.is_none());
    let l = t.cues.iter().find(|c| c.kind == CueKind::Loop).unwrap();
    assert!(l.start.approx_eq(Ms(8000.0), 0.001) && l.end.unwrap().approx_eq(Ms(12_000.0), 0.001));
    assert!(l.locked && l.slot == Some(1));
    assert_eq!(t.cues.len(), 3);
    // Track colour from Markers2 (the database row has none).
    assert_eq!(t.color.as_ref().unwrap().rgb, Rgb(0x33, 0x99, 0xFF));
    assert_eq!(t.extras["serato.bpmlock"], true);
    assert_eq!(t.extras["serato.markers2_unknown"][0]["name"], "FLIP");
    // Grid: markers at 0.5 s (bpm 120), 4.5 s (bpm 120), 14.5 s (150).
    let g = t.grid.as_ref().unwrap();
    assert_eq!(g.markers.len(), 3);
    assert!((g.markers[0].bpm - 120.0).abs() < 1e-6);
    assert!(g.markers[0].pos.approx_eq(Ms(500.0), 0.001));
    assert!(
        (g.markers[1].bpm - 96.0).abs() < 1e-6,
        "{}",
        g.markers[1].bpm
    );
    assert!((g.markers[2].bpm - 150.0).abs() < 1e-6);
    // Bar phase accumulates: 8 beats -> still a downbeat, +16 -> still a downbeat.
    assert!(g.markers.iter().all(|m| m.beat_in_bar == 1));
    // BPM: the database had none, Autotags supplies it.
    assert_eq!(t.bpm, Some(120.0));
    assert_eq!(t.extras["serato.autotags"]["gain_db"], -2.5);
}

#[test]
fn id3_tags_in_mp3_aiff_wav() {
    let env = env_with(&[
        ("click_lame_cbr.mp3", "a.mp3"),
        ("click.aiff", "b.aiff"),
        ("click.wav", "c.wav"),
    ]);
    for name in ["a.mp3", "b.aiff", "c.wav"] {
        embed_id3(
            &env.music(name),
            &[
                ("Serato Markers2", sample_markers2().encode()),
                ("Serato BeatGrid", sample_beatgrid().encode()),
                ("Serato Autotags", sample_autotags().encode()),
                ("Serato Overview", vec![1, 5, 0, 0]),
            ],
        );
    }
    let lib = env.read();
    assert_eq!(lib.tracks.len(), 3);
    for t in &lib.tracks {
        check_full_tags(t);
    }
    assert!(
        !lib.extras.contains_key("serato.read_warnings"),
        "{:?}",
        lib.extras
    );
}

#[test]
fn vorbis_comments_in_flac() {
    let env = env_with(&[("click.flac", "a.flac")]);
    embed_vorbis(
        &env.music("a.flac"),
        &[
            (
                "SERATO_MARKERS_V2",
                "Serato Markers2",
                sample_markers2().encode(),
            ),
            (
                "SERATO_BEATGRID",
                "Serato BeatGrid",
                sample_beatgrid().encode(),
            ),
            (
                "SERATO_AUTOTAGS",
                "Serato Autotags",
                sample_autotags().encode(),
            ),
        ],
    );
    check_full_tags(&env.read().tracks[0]);
}

#[test]
fn freeform_atoms_in_m4a() {
    let env = env_with(&[("click.m4a", "a.m4a")]);
    embed_mp4(
        &env.music("a.m4a"),
        &[
            ("markersv2", sample_markers2().encode()),
            ("beatgrid", sample_beatgrid().encode()),
            ("autotags", sample_autotags().encode()),
        ],
    );
    check_full_tags(&env.read().tracks[0]);
}

#[test]
fn legacy_markers_only_when_markers2_is_absent() {
    use truelib_fmt_serato::geob::{LegacyEntry, LegacyMarkers};
    let legacy = LegacyMarkers {
        entries: vec![LegacyEntry {
            start_ms: Some(2000),
            end_ms: None,
            color: Rgb(0xCC, 0x44, 0),
            kind: 1,
            locked: false,
        }],
        track_color: None,
    }
    .encode();
    let env = env_with(&[
        ("click_lame_cbr.mp3", "a.mp3"),
        ("click_lame_vbr.mp3", "b.mp3"),
    ]);
    embed_id3(&env.music("a.mp3"), &[("Serato Markers_", legacy.clone())]);
    embed_id3(
        &env.music("b.mp3"),
        &[
            ("Serato Markers_", legacy),
            ("Serato Markers2", sample_markers2().encode()),
        ],
    );
    let lib = env.read();
    assert_eq!(lib.tracks[0].cues.len(), 1);
    assert!(lib.tracks[0].cues[0].start.approx_eq(Ms(2000.0), 0.001));
    assert_eq!(
        lib.tracks[0].extras["serato.cues_from_legacy_markers"],
        true
    );
    assert_eq!(lib.tracks[1].cues.len(), 3, "Markers2 wins over Markers_");
}

#[test]
fn corrupt_tags_are_warnings_not_errors() {
    let env = env_with(&[("click_lame_cbr.mp3", "a.mp3")]);
    embed_id3(
        &env.music("a.mp3"),
        &[
            ("Serato Markers2", vec![1, 1, b'!', b'!', b'!', b'!']),
            ("Serato BeatGrid", vec![1, 0, 0, 0, 0, 9]),
            ("Serato Autotags", vec![9]),
        ],
    );
    let lib = env.read();
    assert!(lib.tracks[0].cues.is_empty() && lib.tracks[0].grid.is_none());
    assert_eq!(
        lib.extras["serato.read_warnings"].as_array().unwrap().len(),
        3
    );
}

#[test]
fn files_without_serato_tags_and_missing_files() {
    let env = env_with(&[("click.wav", "plain.wav")]);
    // Add a database row whose audio is missing.
    write_serato(
        &env.dir(),
        &Layout {
            tracks: vec![
                TrackSpec::new("Music/plain.wav"),
                TrackSpec::new("Music/gone.mp3"),
            ],
            ..Layout::default()
        },
    );
    let lib = env.read();
    assert_eq!(lib.tracks.len(), 2);
    assert!(lib
        .tracks
        .iter()
        .all(|t| t.cues.is_empty() && t.grid.is_none()));
    let w = lib.extras["serato.read_warnings"].to_string();
    assert!(w.contains("1 audio file(s) not found"), "{w}");
}

#[test]
fn reading_never_modifies_audio_or_serato_files() {
    let env = env_with(&[
        ("click_lame_cbr.mp3", "a.mp3"),
        ("click.flac", "b.flac"),
        ("click.m4a", "c.m4a"),
    ]);
    embed_id3(
        &env.music("a.mp3"),
        &[("Serato Markers2", sample_markers2().encode())],
    );
    embed_vorbis(
        &env.music("b.flac"),
        &[(
            "SERATO_MARKERS_V2",
            "Serato Markers2",
            sample_markers2().encode(),
        )],
    );
    embed_mp4(
        &env.music("c.m4a"),
        &[("markersv2", sample_markers2().encode())],
    );
    let snapshot = |root: &std::path::Path| {
        let mut v = Vec::new();
        fn walk(
            d: &std::path::Path,
            v: &mut Vec<(std::path::PathBuf, Vec<u8>, std::time::SystemTime)>,
        ) {
            let mut entries: Vec<_> = std::fs::read_dir(d).unwrap().flatten().collect();
            entries.sort_by_key(|e| e.path());
            for e in entries {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, v);
                } else {
                    let m = e.metadata().unwrap().modified().unwrap();
                    v.push((p.clone(), std::fs::read(&p).unwrap(), m));
                }
            }
        }
        walk(root, &mut v);
        v
    };
    let before = snapshot(env.tmp.path());
    let lib = env.read();
    assert_eq!(lib.tracks.len(), 3);
    assert_eq!(before, snapshot(env.tmp.path()));
}

#[test]
fn whole_fixture_is_deterministic() {
    let fx = fixture();
    let a = read(fx.path(), &fx.path().join("_Serato_"));
    let b = read(fx.path(), &fx.path().join("_Serato_"));
    let strip = |mut l: Library| {
        l.source.read_at = None;
        l
    };
    assert_eq!(strip(a), strip(b));
}
