//! Library-level tests of the Serato writer (database V2, crates, audio tags together).
//! Everything happens in temp directories; the committed fixtures are only ever copied.

mod common;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use common::*;
use truelib_core::test_support::{assert_library_eq_under, fixture_copy};
use truelib_core::{
    CuePolicy, Format, Location, LossKind, ReadOptions, TruelibError, WriteMode, WriteOptions,
    WriteReport,
};
use truelib_fmt_serato::audio::payload::payload_hash;
use truelib_fmt_serato::db::{parse_crate, parse_database};
use truelib_fmt_serato::geob::{BeatGridTag, Marker2Entry, Markers2};
use truelib_fmt_serato::tags::read_raw_tags;
use truelib_fmt_serato::Serato;
use truelib_model::{
    BeatGrid, Cue, CueKind, GridMarker, Key, Library, Ms, Node, Rgb, Track, TrackColor,
};

/// A temp "drive" with a `Music` folder holding copies of the audio fixtures.
struct World {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    serato: PathBuf,
}

impl World {
    fn new() -> World {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("drive");
        fs::create_dir_all(root.join("Music")).unwrap();
        let serato = root.join("_Serato_");
        World {
            _tmp: tmp,
            root,
            serato,
        }
    }

    /// Copies a committed audio fixture to `Music/<as_name>`.
    fn audio(&self, fixture: &str, as_name: &str) -> PathBuf {
        let (_k, src) = audio_copy(fixture);
        let dst = self.root.join("Music").join(as_name);
        fs::copy(src, &dst).unwrap();
        dst
    }

    fn fmt(&self) -> Serato {
        Serato::with_drive_root(&self.root)
    }

    fn loc(&self) -> Location {
        Location::directory(&self.serato)
    }

    fn read(&self) -> Library {
        self.fmt()
            .read(&self.loc(), &ReadOptions::default())
            .expect("read back")
    }
}

fn track(path: &Path, title: &str) -> Track {
    let mut t = Track::default();
    t.location.path = path.to_path_buf();
    t.tags.title = Some(title.to_string());
    t.tags.artist = Some("Ärtist".to_string());
    t
}

fn cue(slot: u8, ms: f64, name: &str, color: Rgb) -> Cue {
    let mut c = Cue::new(CueKind::Cue, Ms(ms));
    c.slot = Some(slot);
    c.name = (!name.is_empty()).then(|| name.to_string());
    c.color = Some(color);
    c
}

fn grid3() -> BeatGrid {
    BeatGrid {
        markers: vec![
            GridMarker::new(Ms(500.0), 120.0, 1),
            GridMarker::new(Ms(4500.0), 96.0, 1),
            GridMarker::new(Ms(14_500.0), 150.0, 1),
        ],
    }
}

fn rich_library(w: &World) -> Library {
    let mut lib = Library::default();
    let mut a = track(&w.audio("click_lame_cbr.mp3", "one.mp3"), "One");
    a.bpm = Some(120.0);
    a.key = Some(Key::parse("Am").unwrap());
    a.color = Some(TrackColor {
        rgb: Rgb(0x33, 0x99, 0xFF),
        name: None,
    });
    a.grid = Some(grid3());
    a.cues = vec![
        cue(0, 1000.0, "Intro", Rgb(0xCC, 0, 0)),
        cue(2, 30_000.0, "", Rgb(0, 0xCC, 0xCC)),
        {
            let mut l = Cue::new(CueKind::Loop, Ms(8000.0));
            l.end = Some(Ms(12_000.0));
            l.slot = Some(1);
            l.locked = true;
            l.name = Some("Loop A".into());
            l.color = Some(Rgb(0x27, 0xAA, 0xE1));
            l
        },
    ];
    let mut b = track(&w.audio("click.flac", "two.flac"), "Zwei 日本");
    b.cues = vec![cue(0, 2500.0, "Drop", Rgb(0xCC, 0x88, 0))];
    let mut c = track(&w.audio("click.m4a", "three.m4a"), "Three");
    c.color = Some(TrackColor {
        rgb: Rgb(1, 2, 3),
        name: None,
    });
    let mut d = track(&w.audio("click.wav", "four.wav"), "Four");
    d.bpm = Some(128.0);
    d.grid = Some(BeatGrid {
        markers: vec![GridMarker::new(Ms(1000.0), 128.0, 1)],
    });
    let ids: Vec<_> = [a, b, c, d].into_iter().map(|t| lib.add_track(t)).collect();
    lib.playlists = vec![
        Node::folder(
            "House",
            vec![
                Node::playlist("Deep", vec![ids[0], ids[1]]),
                Node::playlist("Tech", vec![ids[2]]),
            ],
        ),
        Node::playlist("Warmup", vec![ids[0], ids[3], ids[0]]),
    ];
    lib
}

fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                let rel = p
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.insert(rel, fs::read(&p).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out);
    out
}

/// Human-readable difference between two databases (for assertion messages).
fn db_diff(old: &[u8], new: &[u8]) -> String {
    let (a, b) = (parse_database(old), parse_database(new));
    let mut out = String::new();
    for (x, y) in a.tracks.iter().zip(&b.tracks) {
        if x.fields != y.fields {
            for (fx, fy) in x.fields.iter().zip(&y.fields) {
                if fx != fy {
                    out.push_str(&format!("{}: {:?} -> {:?}\n", x.path, fx, fy));
                }
            }
            if x.fields.len() != y.fields.len() {
                out.push_str(&format!(
                    "{}: {} -> {} fields\n",
                    x.path,
                    x.fields.len(),
                    y.fields.len()
                ));
            }
        }
    }
    out
}

fn upsert() -> WriteOptions {
    WriteOptions {
        mode: WriteMode::Upsert,
        ..WriteOptions::default()
    }
}

fn kinds(r: &WriteReport) -> Vec<&LossKind> {
    r.losses.iter().map(|l| &l.kind).collect()
}

// ------------------------------------------------------------------------------------

#[test]
fn create_then_read_round_trips_the_library() {
    let w = World::new();
    let lib = rich_library(&w);
    let hashes: Vec<_> = lib
        .tracks
        .iter()
        .map(|t| payload_hash(&t.location.path).unwrap().1)
        .collect();
    let rep = w
        .fmt()
        .write(&lib, &w.loc(), &WriteOptions::default())
        .unwrap();
    assert!(rep.losses.is_empty(), "{:?}", rep.losses);
    assert_eq!(rep.tracks_written, 4);
    assert_eq!(rep.playlists_written, 3);
    // Every audio file that carries data was rewritten, with an intact audio payload.
    assert!(rep.files_written.iter().any(|p| p.ends_with("one.mp3")));
    for (t, h) in lib.tracks.iter().zip(&hashes) {
        assert_eq!(&payload_hash(&t.location.path).unwrap().1, h);
    }
    let back = w.read();
    assert_library_eq_under(w.fmt().capabilities(), &lib, &back);
    // Database and crates are in the documented places.
    let names: Vec<String> = snapshot(&w.serato).into_keys().collect();
    assert!(names.contains(&"database V2".to_string()), "{names:?}");
    assert!(names.contains(&"Subcrates/House%%Deep.crate".to_string()));
    assert!(names.contains(&"Subcrates/Warmup.crate".to_string()));
    assert!(names.contains(&"neworder.pref".to_string()));
    // The database carries the version header and the model's text fields.
    let db = parse_database(&fs::read(w.serato.join("database V2")).unwrap());
    assert_eq!(
        db.version.as_deref(),
        Some("2.0/Serato Scratch LIVE Database")
    );
    assert_eq!(db.tracks.len(), 4);
    assert!(db.warnings.is_empty());
    let first = &db.tracks[0];
    assert_eq!(first.path, back.tracks[0].location.original);
    assert_eq!(first.field("tbpm").unwrap().text(), "120.00");
}

#[test]
fn second_write_of_the_same_library_changes_nothing() {
    let w = World::new();
    let lib = rich_library(&w);
    w.fmt()
        .write(&lib, &w.loc(), &WriteOptions::default())
        .unwrap();
    let audio_before: Vec<_> = lib
        .tracks
        .iter()
        .map(|t| fs::read(&t.location.path).unwrap())
        .collect();
    let files_before = snapshot(&w.serato);
    let back = w.read();
    let rep = w.fmt().write(&back, &w.loc(), &upsert()).unwrap();
    assert!(rep.files_written.is_empty(), "{:?}", rep.files_written);
    if snapshot(&w.serato) != files_before {
        panic!(
            "{}",
            db_diff(
                &files_before["database V2"],
                &fs::read(w.serato.join("database V2")).unwrap()
            )
        );
    }
    for (t, b) in lib.tracks.iter().zip(&audio_before) {
        assert_eq!(&fs::read(&t.location.path).unwrap(), b, "audio untouched");
    }
}

#[test]
fn create_refuses_to_overwrite_an_existing_library() {
    let w = World::new();
    let lib = rich_library(&w);
    w.fmt()
        .write(&lib, &w.loc(), &WriteOptions::default())
        .unwrap();
    let before = snapshot(&w.root);
    let e = w
        .fmt()
        .write(&lib, &w.loc(), &WriteOptions::default())
        .unwrap_err();
    assert!(matches!(e, TruelibError::Other(_)), "{e}");
    assert_eq!(snapshot(&w.root), before);
}

#[test]
fn unsupported_database_version_is_refused_without_touching_anything() {
    let w = World::new();
    let lib = rich_library(&w);
    fs::create_dir_all(&w.serato).unwrap();
    fs::write(
        w.serato.join("database V2"),
        database_bytes("3.0/Some Future Database", &[]),
    )
    .unwrap();
    let before = snapshot(&w.root);
    let e = w.fmt().write(&lib, &w.loc(), &upsert()).unwrap_err();
    assert!(matches!(e, TruelibError::UnsupportedVersion { .. }), "{e}");
    assert_eq!(
        snapshot(&w.root),
        before,
        "audio and database must be untouched"
    );
}

#[test]
fn truncated_database_is_refused() {
    let w = World::new();
    let lib = rich_library(&w);
    fs::create_dir_all(&w.serato).unwrap();
    let mut bytes = database_bytes(
        "2.0/Serato Scratch LIVE Database",
        &[TrackSpec::new("drive/Music/x.mp3")],
    );
    bytes.truncate(bytes.len() - 3);
    fs::write(w.serato.join("database V2"), bytes).unwrap();
    let before = snapshot(&w.root);
    assert!(w.fmt().write(&lib, &w.loc(), &upsert()).is_err());
    assert_eq!(snapshot(&w.root), before);
}

#[test]
fn dry_run_writes_nothing() {
    let w = World::new();
    let lib = rich_library(&w);
    let before = snapshot(&w.root);
    let rep = w
        .fmt()
        .write(
            &lib,
            &w.loc(),
            &WriteOptions {
                dry_run: true,
                ..WriteOptions::default()
            },
        )
        .unwrap();
    assert!(!rep.files_written.is_empty());
    assert_eq!(snapshot(&w.root), before);
    assert!(!w.serato.exists());
}

// ------------------------------------------------------------------------ upsert

struct Fx {
    _ser: tempfile::TempDir,
    root_dir: tempfile::TempDir,
    dir: PathBuf,
    fmt: Serato,
    lib: Library,
}

fn fixture_world() -> Fx {
    let ser = fixture_copy("synthetic/serato/_Serato_");
    let root_dir = tempfile::tempdir().unwrap();
    // The fixture's tracks are not on disk; only the new ones below will be.
    fs::create_dir_all(root_dir.path().join("Music")).unwrap();
    let fmt = Serato::with_drive_root(root_dir.path());
    let lib = fmt
        .read(&Location::directory(ser.path()), &ReadOptions::default())
        .unwrap();
    let dir = ser.path().to_path_buf();
    Fx {
        _ser: ser,
        root_dir,
        dir,
        fmt,
        lib,
    }
}

#[test]
fn upsert_of_the_unchanged_fixture_only_adds_what_was_missing() {
    let fx = fixture_world();
    let (dir, fmt, lib) = (fx.dir.clone(), fx.fmt.clone(), fx.lib.clone());
    let before = snapshot(&dir);
    let rep = fmt
        .write(&lib, &Location::directory(&dir), &upsert())
        .unwrap();
    let after = snapshot(&dir);
    for (name, bytes) in &before {
        if name == "database V2" {
            continue;
        }
        assert_eq!(
            after.get(name),
            Some(bytes),
            "{name} must be byte-identical"
        );
    }
    assert_eq!(after.len(), before.len(), "no new files");
    // The crate "House%%Deep%%Dark" lists a track the database lacks: it is appended after
    // every existing byte of the database, nothing else changes.
    let old = &before["database V2"];
    let new = &after["database V2"];
    assert!(
        new.starts_with(old),
        "existing entries must stay byte-identical:\n{}",
        db_diff(old, new)
    );
    let added = parse_database(&new[old.len()..]);
    assert_eq!(added.tracks.len(), 1, "{:?}", added.warnings);
    assert_eq!(added.tracks[0].path, "Music/Orphan.mp3");
    assert!(rep.files_written.len() == 1);
    // And now it is stable.
    let again = fmt
        .write(&lib, &Location::directory(&dir), &upsert())
        .unwrap();
    assert!(again.files_written.is_empty(), "{:?}", again.files_written);
    assert_eq!(snapshot(&dir), after);
}

#[test]
fn upsert_adds_tracks_and_crates_and_preserves_the_rest() {
    let fx = fixture_world();
    let (dir, fmt, mut lib) = (fx.dir.clone(), fx.fmt.clone(), fx.lib.clone());
    // First settle the orphan entry so the baseline is stable.
    fmt.write(&lib, &Location::directory(&dir), &upsert())
        .unwrap();
    let before = snapshot(&dir);

    // A new track with a real audio file under the fmt's drive root.
    let root = fx.root_dir.path().to_path_buf();
    let (_k, src) = audio_copy("click_lame_vbr.mp3");
    let new_path = root.join("Music").join("Fresh.mp3");
    fs::copy(&src, &new_path).unwrap();
    let mut t = track(&new_path, "Fresh");
    t.cues = vec![cue(0, 1234.0, "Start", Rgb(0xCC, 0, 0))];
    let id = lib.add_track(t);
    lib.playlists.push(Node::playlist("Fresh crate", vec![id]));

    let rep = fmt
        .write(&lib, &Location::directory(&dir), &upsert())
        .unwrap();
    // The fixture's own tracks have no audio on disk; nothing else may be lost.
    assert!(
        rep.losses
            .iter()
            .all(|l| matches!(&l.kind, LossKind::TrackSkipped(m) if m == "audio file not found")),
        "{:?}",
        rep.losses
    );
    let after = snapshot(&dir);

    // Every pre-existing otrk is byte-identical (including the unknown `zzzz` field).
    let old = parse_database(&before["database V2"]);
    let new_db = &after["database V2"];
    for t in &old.tracks {
        let mut inner = Vec::new();
        for (tag, data) in &t.fields {
            let b = tag.as_bytes();
            truelib_fmt_serato::tlv::write_field(&mut inner, &[b[0], b[1], b[2], b[3]], data);
        }
        let mut raw = Vec::new();
        truelib_fmt_serato::tlv::write_field(&mut raw, b"otrk", &inner);
        assert!(
            new_db.windows(raw.len()).any(|w| w == raw.as_slice()),
            "otrk for {} changed",
            t.path
        );
    }
    let nd = parse_database(new_db);
    assert_eq!(nd.tracks.len(), old.tracks.len() + 1);
    assert_eq!(nd.tracks.last().unwrap().path, "Music/Fresh.mp3");
    // Existing crates are untouched, the new one exists and is listed in neworder.pref.
    for (name, bytes) in &before {
        if name.starts_with("Subcrates/") || name.starts_with("SmartCrates/") {
            assert_eq!(after.get(name), Some(bytes), "{name}");
        }
    }
    let fresh = parse_crate(&after["Subcrates/Fresh crate.crate"]);
    assert_eq!(fresh.paths, vec!["Music/Fresh.mp3"]);
    let pref = String::from_utf8(after["neworder.pref"].clone()).unwrap();
    let old_pref = String::from_utf8(before["neworder.pref"].clone()).unwrap();
    for line in old_pref.lines() {
        assert!(pref.contains(line), "lost {line:?}");
    }
    assert!(pref.contains("[crate]Fresh crate"), "{pref}");
    // The tag landed in the audio file.
    let m = Markers2::decode(
        read_raw_tags(&new_path)
            .unwrap()
            .markers2
            .as_deref()
            .unwrap(),
    )
    .unwrap();
    assert!(matches!(
        &m.entries[0],
        Marker2Entry::Cue {
            index: 0,
            pos_ms: 1234,
            ..
        }
    ));
}

#[test]
fn replace_mode_removes_crates_and_tracks_that_are_not_in_the_library() {
    let w = World::new();
    let lib = rich_library(&w);
    w.fmt()
        .write(&lib, &w.loc(), &WriteOptions::default())
        .unwrap();
    // A foreign crate and a foreign track appear (as if added by Serato itself).
    std::fs::write(
        w.serato.join("Subcrates").join("Old.crate"),
        crate_bytes(&["drive/Music/old.mp3"]),
    )
    .unwrap();
    let mut db = fs::read(w.serato.join("database V2")).unwrap();
    let mut inner = Vec::new();
    truelib_fmt_serato::tlv::write_field(
        &mut inner,
        b"pfil",
        &truelib_fmt_serato::tlv::encode_utf16be("Music/old.mp3"),
    );
    truelib_fmt_serato::tlv::write_field(&mut db, b"otrk", &inner);
    fs::write(w.serato.join("database V2"), &db).unwrap();

    // Upsert keeps both.
    w.fmt().write(&lib, &w.loc(), &upsert()).unwrap();
    assert!(w.serato.join("Subcrates/Old.crate").exists());
    assert_eq!(
        parse_database(&fs::read(w.serato.join("database V2")).unwrap())
            .tracks
            .len(),
        5
    );

    // Replace removes them.
    let rep = w
        .fmt()
        .write(
            &lib,
            &w.loc(),
            &WriteOptions {
                mode: WriteMode::Replace,
                ..WriteOptions::default()
            },
        )
        .unwrap();
    assert!(!w.serato.join("Subcrates/Old.crate").exists());
    assert_eq!(
        parse_database(&fs::read(w.serato.join("database V2")).unwrap())
            .tracks
            .len(),
        4
    );
    assert!(rep.notes.iter().any(|n| n.contains("Old.crate")));
    assert!(!fs::read_to_string(w.serato.join("neworder.pref"))
        .unwrap()
        .contains("Old"));
    assert_library_eq_under(w.fmt().capabilities(), &lib, &w.read());
}

// --------------------------------------------------------------- cue policy

/// One track with Serato tags already in its file, and a database that lists it.
fn world_with_tagged_track() -> (World, Library, PathBuf) {
    let w = World::new();
    let p = w.audio("click_lame_cbr.mp3", "tagged.mp3");
    embed_id3(
        &p,
        &[
            ("Serato Markers2", sample_markers2().encode()),
            ("Serato BeatGrid", sample_beatgrid().encode()),
            ("Serato Overview", vec![1, 2, 3, 4, 5]),
            ("Serato Autotags", sample_autotags().encode()),
        ],
    );
    fs::create_dir_all(&w.serato).unwrap();
    fs::write(
        w.serato.join("database V2"),
        database_bytes(
            "2.0/Serato Scratch LIVE Database",
            &[TrackSpec::new(&rel(&w, &p)).text(b"tsng", "Tagged")],
        ),
    )
    .unwrap();
    let mut lib = Library::default();
    let mut t = track(&p, "Tagged");
    t.cues = vec![cue(0, 4321.0, "New", Rgb(0, 0, 0xCC))];
    lib.add_track(t);
    (w, lib, p)
}

fn rel(w: &World, p: &Path) -> String {
    p.strip_prefix(&w.root)
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/")
}

fn markers_of(p: &Path) -> Markers2 {
    Markers2::decode(read_raw_tags(p).unwrap().markers2.as_deref().unwrap()).unwrap()
}

#[test]
fn cue_policies() {
    for (policy, expect_new) in [
        (CuePolicy::Overwrite, true),
        (CuePolicy::FillEmpty, false),
        (CuePolicy::Skip, false),
    ] {
        let (w, lib, p) = world_with_tagged_track();
        let before_audio = payload_hash(&p).unwrap().1;
        let rep = w
            .fmt()
            .write(
                &lib,
                &w.loc(),
                &WriteOptions {
                    mode: WriteMode::Upsert,
                    cue_policy: policy,
                    ..WriteOptions::default()
                },
            )
            .unwrap();
        assert!(rep.losses.is_empty(), "{policy:?}: {:?}", rep.losses);
        assert_eq!(payload_hash(&p).unwrap().1, before_audio);
        let m = markers_of(&p);
        let cues: Vec<_> = m
            .entries
            .iter()
            .filter(|e| matches!(e, Marker2Entry::Cue { .. } | Marker2Entry::Loop { .. }))
            .collect();
        if expect_new {
            assert_eq!(cues.len(), 1, "{policy:?}: {m:?}");
            assert!(matches!(
                cues[0],
                Marker2Entry::Cue { index: 0, pos_ms: 4321, name, .. } if name == "New"
            ));
        } else {
            assert_eq!(m, sample_markers2(), "{policy:?}: cues must be untouched");
        }
        // Whatever the policy: unknown Markers2 entries, the colour, the other Serato tags
        // and the grid (the model has none) survive.
        assert!(m
            .entries
            .iter()
            .any(|e| matches!(e, Marker2Entry::Unknown { name, .. } if name == "FLIP")));
        assert!(m
            .entries
            .iter()
            .any(|e| matches!(e, Marker2Entry::Color(_))));
        let raw = read_raw_tags(&p).unwrap();
        assert_eq!(raw.beatgrid, Some(sample_beatgrid().encode()));
        assert_eq!(raw.autotags, Some(sample_autotags().encode()));
        let overview = fs::read(&p).unwrap();
        assert!(
            overview.windows(15).any(|x| x == b"Serato Overview"),
            "Serato Overview frame lost"
        );
    }
}

#[test]
fn fill_empty_writes_into_a_file_without_cues() {
    let w = World::new();
    let p = w.audio("click.flac", "bare.flac");
    fs::create_dir_all(&w.serato).unwrap();
    fs::write(
        w.serato.join("database V2"),
        database_bytes(
            "2.0/Serato Scratch LIVE Database",
            &[TrackSpec::new(&rel(&w, &p))],
        ),
    )
    .unwrap();
    let mut lib = Library::default();
    let mut t = track(&p, "Bare");
    t.cues = vec![cue(1, 999.0, "A", Rgb(0xCC, 0, 0))];
    lib.add_track(t);
    w.fmt()
        .write(
            &lib,
            &w.loc(),
            &WriteOptions {
                mode: WriteMode::Upsert,
                cue_policy: CuePolicy::FillEmpty,
                ..WriteOptions::default()
            },
        )
        .unwrap();
    assert!(matches!(
        &markers_of(&p).entries[0],
        Marker2Entry::Cue {
            index: 1,
            pos_ms: 999,
            ..
        }
    ));
}

#[test]
fn grid_is_written_as_terminal_marker_for_constant_and_segments_for_variable() {
    let w = World::new();
    let lib = rich_library(&w);
    w.fmt()
        .write(&lib, &w.loc(), &WriteOptions::default())
        .unwrap();
    let g = BeatGridTag::decode(
        read_raw_tags(&lib.tracks[3].location.path)
            .unwrap()
            .beatgrid
            .as_deref()
            .unwrap(),
    )
    .unwrap();
    assert!(g.segments.is_empty());
    assert_eq!(g.terminal, Some((1.0, 128.0)));
    let g = BeatGridTag::decode(
        read_raw_tags(&lib.tracks[0].location.path)
            .unwrap()
            .beatgrid
            .as_deref()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(g.segments.len(), 2);
    assert_eq!(g.segments[0].beats_to_next, 8);
    assert_eq!(g.segments[1].beats_to_next, 16);
    assert_eq!(g.terminal, Some((14.5, 150.0)));
}

#[test]
fn unwritable_things_become_losses() {
    let w = World::new();
    let p = w.audio("click_lame_cbr.mp3", "loss.mp3");
    let mut t = track(&p, "Loss");
    let mut memory = Cue::new(CueKind::Cue, Ms(100.0));
    memory.slot = None;
    let mut intro = Cue::new(CueKind::Intro, Ms(200.0));
    intro.end = Some(Ms(900.0));
    let mut endless_loop = Cue::new(CueKind::Loop, Ms(300.0));
    endless_loop.slot = Some(4);
    t.cues = vec![
        memory,
        intro,
        endless_loop,
        cue(9, 400.0, "", Rgb(0, 0, 0)),
        cue(0, 500.0, "ok", Rgb(0xCC, 0, 0)),
        cue(0, 600.0, "dup", Rgb(0xCC, 0, 0)),
    ];
    t.grid = Some(BeatGrid {
        markers: vec![GridMarker::new(Ms(100.0), 120.0, 3)],
    });
    let mut lib = Library::default();
    let id = lib.add_track(t);
    lib.playlists = vec![Node::playlist("a/b:c", vec![id])];
    let rep = w
        .fmt()
        .write(&lib, &w.loc(), &WriteOptions::default())
        .unwrap();
    let k = kinds(&rep);
    assert!(k.contains(&&LossKind::MemoryCueDropped));
    assert!(k.contains(&&LossKind::LoopDropped));
    assert!(k.contains(&&LossKind::HotCueDropped));
    assert!(k.contains(&&LossKind::GridSimplified));
    assert!(k
        .iter()
        .any(|k| matches!(k, LossKind::FieldUnsupported(s) if s.contains("Intro"))));
    assert!(k
        .iter()
        .any(|k| matches!(k, LossKind::FieldUnsupported(s) if s == "crate name")));
    // The one good cue made it; the crate file name is safe.
    let m = markers_of(&p);
    assert_eq!(
        m.entries
            .iter()
            .filter(|e| matches!(e, Marker2Entry::Cue { .. }))
            .count(),
        1
    );
    assert!(w.serato.join("Subcrates/a_b_c.crate").exists());
}

#[test]
fn a_bad_audio_file_costs_only_that_file() {
    let w = World::new();
    let good = w.audio("click_lame_cbr.mp3", "good.mp3");
    let bad = w.root.join("Music").join("bad.mp3");
    fs::write(&bad, b"definitely not an mp3").unwrap();
    let gone = w.root.join("Music").join("gone.mp3");
    let mut lib = Library::default();
    let mut ids = Vec::new();
    for (p, n) in [(&good, "good"), (&bad, "bad"), (&gone, "gone")] {
        let mut t = track(p, n);
        t.cues = vec![cue(0, 1000.0, "", Rgb(0xCC, 0, 0))];
        ids.push(lib.add_track(t));
    }
    lib.playlists = vec![Node::playlist("All", ids.clone())];
    let rep = w
        .fmt()
        .write(&lib, &w.loc(), &WriteOptions::default())
        .unwrap();
    assert_eq!(fs::read(&bad).unwrap(), b"definitely not an mp3");
    assert_eq!(
        rep.losses
            .iter()
            .filter(|l| matches!(l.kind, LossKind::TrackSkipped(_)))
            .count(),
        2,
        "{:?}",
        rep.losses
    );
    // The good file and the whole database are written regardless.
    assert!(read_raw_tags(&good).unwrap().markers2.is_some());
    let db = parse_database(&fs::read(w.serato.join("database V2")).unwrap());
    assert_eq!(db.tracks.len(), 3);
    let leftovers: Vec<_> = fs::read_dir(w.root.join("Music"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains("truelib"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
}

#[test]
fn standard_tags_only_with_the_option() {
    for on in [false, true] {
        let w = World::new();
        let p = w.audio("click_lame_cbr.mp3", "std.mp3");
        let mut t = track(&p, "Std");
        t.bpm = Some(126.0);
        t.key = Some(Key::parse("Gm").unwrap());
        t.cues = vec![cue(0, 1000.0, "", Rgb(0xCC, 0, 0))];
        let mut lib = Library::default();
        lib.add_track(t);
        let mut o = WriteOptions::default();
        if on {
            o.format_options
                .insert("write_standard_tags".into(), "true".into());
        }
        w.fmt().write(&lib, &w.loc(), &o).unwrap();
        let bytes = fs::read(&p).unwrap();
        let has = |needle: &[u8]| bytes.windows(needle.len()).any(|x| x == needle);
        assert_eq!(has(b"TBPM"), on, "TBPM with option={on}");
        assert_eq!(has(b"TKEY"), on, "TKEY with option={on}");
    }
}

#[test]
fn tracks_on_another_drive_go_to_that_drives_serato_folder() {
    let w = World::new();
    let other = tempfile::tempdir().unwrap();
    let other_root = other.path().join("usb");
    fs::create_dir_all(other_root.join("DJ")).unwrap();
    let (_k, src) = audio_copy("click.wav");
    let on_usb = other_root.join("DJ").join("usb.wav");
    fs::copy(&src, &on_usb).unwrap();
    let local = w.audio("click_lame_vbr.mp3", "local.mp3");
    let mut lib = Library::default();
    let a = lib.add_track(track(&local, "Local"));
    let mut tb = track(&on_usb, "Usb");
    tb.cues = vec![cue(0, 700.0, "", Rgb(0xCC, 0, 0))];
    let b = lib.add_track(tb);
    lib.playlists = vec![Node::playlist("Mixed", vec![a, b])];
    let usb_serato = other_root.join("_Serato_");
    let fmt = w.fmt().with_extra_drive(&other_root, &usb_serato);
    fmt.write(&lib, &w.loc(), &WriteOptions::default()).unwrap();

    let home = parse_database(&fs::read(w.serato.join("database V2")).unwrap());
    let usb = parse_database(&fs::read(usb_serato.join("database V2")).unwrap());
    assert_eq!(usb.version.as_deref(), home.version.as_deref());
    assert_eq!(home.tracks.len(), 1);
    assert_eq!(home.tracks[0].path, "Music/local.mp3");
    assert_eq!(usb.tracks.len(), 1);
    assert_eq!(usb.tracks[0].path, "DJ/usb.wav");
    let c_home = parse_crate(&fs::read(w.serato.join("Subcrates/Mixed.crate")).unwrap());
    let c_usb = parse_crate(&fs::read(usb_serato.join("Subcrates/Mixed.crate")).unwrap());
    assert_eq!(c_home.paths, vec!["Music/local.mp3"]);
    assert_eq!(c_usb.paths, vec!["DJ/usb.wav"]);
    // The USB track's cues are in its own file.
    assert!(read_raw_tags(&on_usb).unwrap().markers2.is_some());
    // Reading both folders back merges them.
    let back = fmt
        .read_merged(
            &w.loc(),
            std::slice::from_ref(&usb_serato),
            &ReadOptions::default(),
        )
        .unwrap();
    assert_eq!(back.tracks.len(), 2);
}

#[test]
fn path_map_redirects_where_files_are_looked_up() {
    let w = World::new();
    let real = w.audio("click_lame_cbr.mp3", "mapped.mp3");
    let fake_root = w.root.join("elsewhere");
    let mut t = track(&fake_root.join("Music").join("mapped.mp3"), "Mapped");
    t.cues = vec![cue(0, 1500.0, "", Rgb(0xCC, 0, 0))];
    let mut lib = Library::default();
    lib.add_track(t);
    let o = WriteOptions {
        path_map: vec![(
            fake_root.to_string_lossy().into_owned(),
            w.root.to_string_lossy().into_owned(),
        )],
        ..WriteOptions::default()
    };
    w.fmt().write(&lib, &w.loc(), &o).unwrap();
    let db = parse_database(&fs::read(w.serato.join("database V2")).unwrap());
    assert_eq!(db.tracks[0].path, "Music/mapped.mp3");
    assert!(read_raw_tags(&real).unwrap().markers2.is_some());
}

#[test]
fn files_touched_lists_audio_with_data_and_existing_serato_files() {
    let w = World::new();
    let lib = rich_library(&w);
    w.fmt()
        .write(&lib, &w.loc(), &WriteOptions::default())
        .unwrap();
    let touched = w.fmt().files_touched(&lib, &w.loc());
    for t in &lib.tracks {
        assert!(touched.contains(&t.location.path), "{:?}", t.location.path);
    }
    assert!(touched.iter().any(|p| p.ends_with("database V2")));
    assert!(touched.iter().any(|p| p.ends_with("Warmup.crate")));
    assert!(touched.iter().any(|p| p.ends_with("neworder.pref")));
}

#[test]
fn files_changed_lists_exactly_what_write_changes() {
    let w = World::new();
    let mut lib = rich_library(&w);
    let opts = |mode| WriteOptions {
        mode,
        ..WriteOptions::default()
    };
    let changed = |lib: &Library, o: &WriteOptions| {
        let mut v = w.fmt().files_changed(lib, &w.loc(), o).unwrap();
        v.sort();
        v
    };
    let written = |lib: &Library, o: &WriteOptions| {
        let mut v = w.fmt().write(lib, &w.loc(), o).unwrap().files_written;
        v.sort();
        v
    };

    // First write: new Serato files are listed too, so that a restore can remove them.
    let create = opts(WriteMode::Create);
    let plan = changed(&lib, &create);
    assert!(
        !w.serato.join("database V2").exists(),
        "planning must not write"
    );
    assert!(plan.iter().any(|p| p.ends_with("database V2")));
    assert_eq!(plan, written(&lib, &create));

    // Nothing to do: nothing to back up.
    let upsert = opts(WriteMode::Upsert);
    assert_eq!(changed(&lib, &upsert), Vec::<std::path::PathBuf>::new());

    // One more cue: that audio file only, not the other tracks or crates.
    let file = lib.tracks[0].location.path.clone();
    lib.tracks[0]
        .cues
        .push(cue(7, 2500.0, "new", Rgb(0xCC, 0, 0)));
    assert_eq!(changed(&lib, &upsert), vec![file.clone()]);
    assert_eq!(written(&lib, &upsert), vec![file]);

    // Standard tags are opt-in, but when they are on, the files they change are listed.
    let mut std_tags = opts(WriteMode::Upsert);
    std_tags
        .format_options
        .insert("write_standard_tags".into(), "true".into());
    lib.tracks[0].bpm = Some(99.0);
    let plan = changed(&lib, &std_tags);
    assert!(plan.contains(&lib.tracks[0].location.path), "{plan:?}");
    assert_eq!(plan, written(&lib, &std_tags));

    // Replace deletes crates that are not in the library; those are listed as well.
    lib.playlists.clear();
    let replace = opts(WriteMode::Replace);
    let plan = changed(&lib, &replace);
    assert!(plan.iter().any(|p| p.ends_with("Warmup.crate")), "{plan:?}");
    w.fmt().write(&lib, &w.loc(), &replace).unwrap();
    for p in plan
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "crate"))
    {
        assert!(!p.exists(), "{p:?}");
    }
}

#[test]
fn smart_crate_native_bytes_are_kept_and_other_smart_crates_materialized() {
    let w = World::new();
    let a = w.audio("click_lame_cbr.mp3", "s.mp3");
    let mut lib = Library::default();
    let id = lib.add_track(track(&a, "S"));
    let native = smart_crate_bytes();
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&native);
    lib.playlists = vec![
        Node::smart(
            "Hot",
            truelib_model::SmartRules {
                canonical: None,
                native: Some((truelib_model::FormatId::SERATO, b64)),
            },
            vec![],
        ),
        Node::smart(
            "Other app",
            truelib_model::SmartRules {
                canonical: None,
                native: Some((truelib_model::FormatId::TRAKTOR, "x".into())),
            },
            vec![id],
        ),
    ];
    let rep = w
        .fmt()
        .write(&lib, &w.loc(), &WriteOptions::default())
        .unwrap();
    assert_eq!(
        fs::read(w.serato.join("SmartCrates/Hot.scrate")).unwrap(),
        native
    );
    assert!(kinds(&rep).contains(&&LossKind::SmartPlaylistMaterialized));
    let c = parse_crate(&fs::read(w.serato.join("Subcrates/Other app.crate")).unwrap());
    assert_eq!(c.paths.len(), 1);
}
