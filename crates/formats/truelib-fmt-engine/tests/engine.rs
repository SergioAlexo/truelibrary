//! Fixture, round-trip, upsert and edge-case tests for the Engine format.
//!
//! No real Engine library is used: `make_fixture` builds a synthetic `Database2/m.db` with
//! plain SQL (independent of the crate's writer), including columns, tables and rows the
//! crate does not know about.

use rusqlite::{params, Connection};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use truelib_core::test_support::assert_library_eq_under;
use truelib_core::{
    CuePolicy, Format, Location, ReadOptions, TruelibError, WriteMode, WriteOptions,
};
use truelib_fmt_engine::blob::{self, BeatData, QuickCues, RawCue, RawLoop, RawMarker, TrackData};
use truelib_fmt_engine::{formats, Engine, CAPS};
use truelib_model::{
    BeatGrid, Cue, CueKind, FormatId, GridMarker, Key, Library, Ms, Node, Rgb, Track, TrackId,
};

const SR: f64 = 44100.0;

fn engine() -> Engine {
    Engine
}

const FIXTURE_DDL: &str = r#"
CREATE TABLE Information (id INTEGER PRIMARY KEY AUTOINCREMENT, uuid TEXT, schemaVersionMajor INTEGER, schemaVersionMinor INTEGER, schemaVersionPatch INTEGER, currentPlayedIndicator INTEGER);
CREATE TABLE Track (id INTEGER PRIMARY KEY AUTOINCREMENT, length INTEGER, bpm INTEGER, year INTEGER, path TEXT, filename TEXT, bitrate INTEGER, bpmAnalyzed REAL, albumArtId INTEGER NOT NULL DEFAULT 1, fileBytes INTEGER, title TEXT, artist TEXT, album TEXT, genre TEXT, comment TEXT, label TEXT, composer TEXT, remixer TEXT, "key" INTEGER, rating INTEGER, fileType TEXT, isAnalyzed NUMERIC, dateCreated INTEGER, dateAdded INTEGER, isBeatGridLocked NUMERIC, customCol TEXT, mustHave INTEGER NOT NULL);
CREATE TABLE PerformanceData (trackId INTEGER PRIMARY KEY, trackData BLOB, overviewWaveFormData BLOB, beatData BLOB, quickCues BLOB, loops BLOB, activeOnLoadLoops INTEGER);
CREATE TABLE Playlist (id INTEGER PRIMARY KEY AUTOINCREMENT, title TEXT, parentListId INTEGER, isPersisted NUMERIC, nextListId INTEGER, lastEditTime INTEGER, isExplicitlyExported NUMERIC);
CREATE TABLE PlaylistEntity (id INTEGER PRIMARY KEY AUTOINCREMENT, listId INTEGER, trackId INTEGER, databaseUuid TEXT, nextEntityId INTEGER, membershipReference INTEGER);
CREATE TABLE Custom (id INTEGER PRIMARY KEY, note TEXT);
"#;

fn marker(offset: f64, beat: i64, until: u32) -> RawMarker {
    RawMarker {
        offset,
        beat,
        until_next: until,
        unknown: 7,
    }
}

/// Builds `<root>/Engine Library/Database2/m.db` and returns the `Engine Library` folder.
fn make_fixture(root: &Path, schema_major: i64) -> PathBuf {
    let lib_dir = root.join("Engine Library");
    let db_dir = lib_dir.join("Database2");
    std::fs::create_dir_all(&db_dir).unwrap();
    let c = Connection::open(db_dir.join("m.db")).unwrap();
    c.execute_batch(FIXTURE_DDL).unwrap();
    c.execute(
        "INSERT INTO Information (uuid, schemaVersionMajor, schemaVersionMinor, schemaVersionPatch, currentPlayedIndicator) VALUES ('fixture-uuid', ?1, 20, 1, 0)",
        params![schema_major],
    )
    .unwrap();
    let track = |id: i64,
                 path: &str,
                 title: &str,
                 artist: &str,
                 key: i64,
                 rating: i64,
                 bpm: Option<f64>,
                 custom: &str| {
        c.execute(
            "INSERT INTO Track (id, length, bpm, year, path, filename, bpmAnalyzed, title, artist, \"key\", rating, fileType, isAnalyzed, dateCreated, dateAdded, customCol, mustHave) VALUES (?1, 200, ?2, 2020, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'mp3', 1, 1600000000, 1600000100, ?10, 5)",
            params![
                id,
                bpm.map(|b| b.round() as i64),
                path,
                path.rsplit('/').next().unwrap(),
                bpm,
                title,
                artist,
                key,
                rating,
                custom
            ],
        )
        .unwrap();
    };
    track(
        1,
        "../Music/alpha.mp3",
        "Alpha",
        "Artist A",
        0,
        80,
        Some(128.0),
        "keep-1",
    );
    track(
        2,
        "../Music/\u{fc}n\u{ef}/beta.flac",
        "Beta",
        "Artist \u{c9}",
        1,
        100,
        None,
        "keep-2",
    );
    track(
        3,
        "../Music/gamma.wav",
        "Gamma",
        "Artist G",
        23,
        0,
        None,
        "keep-3",
    );
    track(
        4,
        "../Music/orphan.mp3",
        "Orphan",
        "Nobody",
        5,
        20,
        None,
        "keep-4",
    );

    // Track 1: grid (Engine style: first marker at beat -4), two hot cues, a loop.
    let beat = SR * 60.0 / 128.0;
    let first = 10_000.0;
    let grid = vec![
        marker(first - 4.0 * beat, -4, 404),
        marker(first + 400.0 * beat, 400, 0),
    ];
    let bd = BeatData {
        sample_rate: SR,
        samples: SR * 200.0,
        flag: 1,
        default_grid: grid.clone(),
        adjusted_grid: grid,
    };
    let mut q = QuickCues {
        cues: vec![RawCue::unset(); 8],
        main: 0.0,
        main_overridden: false,
        default_main: 0.0,
    };
    q.cues[0] = RawCue {
        label: "Intro".into(),
        pos: SR,
        color: [255, 255, 0, 0],
    };
    q.cues[3] = RawCue {
        label: "Drop".into(),
        pos: 10.0 * SR,
        color: [255, 0, 128, 255],
    };
    let mut loops = vec![RawLoop::unset(); 8];
    loops[1] = RawLoop {
        label: "Loop".into(),
        start: 2.0 * SR,
        end: 4.0 * SR,
        start_set: true,
        end_set: true,
        color: [255, 1, 2, 3],
    };
    let td = |key: i32| {
        blob::encode_track_data(&TrackData {
            sample_rate: SR,
            samples: (SR * 200.0) as i64,
            loudness: 0.25,
            key,
        })
    };
    c.execute(
        "INSERT INTO PerformanceData (trackId, trackData, overviewWaveFormData, beatData, quickCues, loops, activeOnLoadLoops) VALUES (1, ?1, X'0102030405', ?2, ?3, ?4, 0)",
        params![
            td(0),
            blob::encode_beat_data(&bd),
            blob::encode_quick_cues(&q),
            blob::encode_loops(&loops)
        ],
    )
    .unwrap();
    c.execute(
        "INSERT INTO PerformanceData (trackId, trackData) VALUES (2, ?1)",
        params![td(1)],
    )
    .unwrap();

    // Playlists: Sets { Warmup, Peak }, Favourites, OrphanList; linked lists, ids not in order.
    let pl = |id: i64, title: &str, parent: i64, next: i64| {
        c.execute(
            "INSERT INTO Playlist (id, title, parentListId, isPersisted, nextListId, lastEditTime, isExplicitlyExported) VALUES (?1, ?2, ?3, 1, ?4, 1600000000, 0)",
            params![id, title, parent, next],
        )
        .unwrap();
    };
    pl(1, "Sets", 0, 4);
    pl(2, "Warmup", 1, 3);
    pl(3, "Peak", 1, 0);
    pl(4, "Favourites", 0, 5);
    pl(5, "OrphanList", 0, 0);
    let ent = |id: i64, list: i64, track: i64, next: i64| {
        c.execute(
            "INSERT INTO PlaylistEntity (id, listId, trackId, databaseUuid, nextEntityId, membershipReference) VALUES (?1, ?2, ?3, 'fixture-uuid', ?4, 0)",
            params![id, list, track, next],
        )
        .unwrap();
    };
    ent(1, 2, 1, 2);
    ent(2, 2, 2, 0);
    ent(3, 3, 2, 0);
    // Favourites: order 12 -> 10 -> 11 (tracks 3, 1, 1: a duplicate).
    ent(10, 4, 1, 11);
    ent(11, 4, 1, 0);
    ent(12, 4, 3, 10);
    c.execute("INSERT INTO Custom (id, note) VALUES (1, 'unrelated')", [])
        .unwrap();
    lib_dir
}

fn loc(lib_dir: &Path) -> Location {
    Location::directory(lib_dir)
}

fn db_path(lib_dir: &Path) -> PathBuf {
    lib_dir.join("Database2").join("m.db")
}

fn upsert() -> WriteOptions {
    WriteOptions {
        mode: WriteMode::Upsert,
        ..WriteOptions::default()
    }
}

fn read(lib_dir: &Path) -> Library {
    engine()
        .read(&loc(lib_dir), &ReadOptions::default())
        .expect("read")
}

/// Checks the linked-list invariants of playlists and entities.
fn assert_links_valid(lib_dir: &Path) {
    let c = Connection::open(db_path(lib_dir)).unwrap();
    let mut groups: BTreeMap<i64, Vec<(i64, i64)>> = BTreeMap::new();
    let mut s = c
        .prepare("SELECT id, parentListId, nextListId FROM Playlist")
        .unwrap();
    for r in s
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
    {
        let (id, parent, next): (i64, i64, i64) = r.unwrap();
        groups.entry(parent).or_default().push((id, next));
    }
    for (parent, items) in &groups {
        check_chain(items, &format!("playlist parent {parent}"));
    }
    let mut groups: BTreeMap<i64, Vec<(i64, i64)>> = BTreeMap::new();
    let mut s = c
        .prepare("SELECT id, listId, nextEntityId FROM PlaylistEntity")
        .unwrap();
    for r in s
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
    {
        let (id, list, next): (i64, i64, i64) = r.unwrap();
        groups.entry(list).or_default().push((id, next));
    }
    for (list, items) in &groups {
        check_chain(items, &format!("entities of list {list}"));
    }
}

/// Exactly one head, every `next` is 0 or a sibling, no sibling is pointed to twice, and the
/// chain from the head visits everything.
fn check_chain(items: &[(i64, i64)], what: &str) {
    let ids: BTreeSet<i64> = items.iter().map(|x| x.0).collect();
    let mut pointed = BTreeSet::new();
    for (_, next) in items {
        if *next != 0 {
            assert!(ids.contains(next), "{what}: dangling next {next}");
            assert!(pointed.insert(*next), "{what}: {next} pointed to twice");
        }
    }
    let heads: Vec<_> = ids.difference(&pointed).collect();
    assert_eq!(heads.len(), 1, "{what}: heads {heads:?}");
    let next: BTreeMap<i64, i64> = items.iter().copied().collect();
    let mut cur = *heads[0];
    let mut seen = 1;
    while next[&cur] != 0 {
        cur = next[&cur];
        seen += 1;
        assert!(seen <= items.len(), "{what}: cycle");
    }
    assert_eq!(seen, items.len(), "{what}: chain does not cover all rows");
}

/// JSON of a library with temp paths and the read timestamp redacted, for snapshots.
fn snapshot_json(lib: &Library, root: &Path) -> serde_json::Value {
    let mut lib = lib.clone();
    lib.source.read_at = None;
    lib.source.path = None;
    let mut v = serde_json::to_value(&lib).unwrap();
    let a = root.to_string_lossy().replace('\\', "/");
    fn walk(v: &mut serde_json::Value, root: &str) {
        match v {
            serde_json::Value::String(s) => {
                let n = s.replace('\\', "/");
                if n.contains(root) {
                    *s = n.replace(root, "<TMP>");
                }
            }
            serde_json::Value::Array(a) => a.iter_mut().for_each(|x| walk(x, root)),
            serde_json::Value::Object(o) => o.values_mut().for_each(|x| walk(x, root)),
            _ => {}
        }
    }
    walk(&mut v, &a);
    v
}

#[test]
fn formats_lists_engine() {
    let f = formats();
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].id(), FormatId::ENGINE);
    assert_eq!(f[0].display_name(), "Engine DJ");
    assert!(f[0].capabilities().requires_app_closed);
    // detect() only looks at the disk and never panics.
    let _ = f[0].detect();
}

#[test]
fn read_fixture_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let lib_dir = make_fixture(tmp.path(), 3);
    let lib = read(&lib_dir);
    assert!(lib.validate().is_empty(), "{:?}", lib.validate());
    insta::assert_json_snapshot!(snapshot_json(&lib, tmp.path()));
}

#[test]
fn read_fixture_values() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = read(&make_fixture(tmp.path(), 3));
    assert_eq!(lib.tracks.len(), 4);
    let a = &lib.tracks[0];
    assert_eq!(a.tags.title.as_deref(), Some("Alpha"));
    assert_eq!(a.key, Key::new(0, false));
    assert_eq!(a.rating, Some(4));
    assert_eq!(a.bpm, Some(128.0));
    // Grid: first beat 10000 samples in, 128 BPM, shifted past the -4 lead-in.
    let g = a.grid.as_ref().expect("grid");
    assert_eq!(g.markers.len(), 1);
    assert!(g.markers[0].pos.approx_eq(Ms(10_000.0 / 44.1), 0.001));
    assert!((g.markers[0].bpm - 128.0).abs() < 1e-6);
    assert_eq!(g.markers[0].beat_in_bar, 1);
    // Cues: two hot cues and one loop, ordered by slot.
    assert_eq!(a.cues.len(), 3);
    let intro = a
        .cues
        .iter()
        .find(|c| c.slot == Some(0) && !c.is_loop())
        .unwrap();
    assert_eq!(intro.name.as_deref(), Some("Intro"));
    assert_eq!(intro.color, Some(Rgb(255, 0, 0)));
    assert!(intro.start.approx_eq(Ms(1000.0), 0.001));
    let lp = a.cues.iter().find(|c| c.is_loop()).unwrap();
    assert_eq!(lp.slot, Some(1));
    assert_eq!(lp.end, Some(Ms(4000.0)));
    // Track 2 has no grid or cues; key 1 = A minor.
    assert_eq!(lib.tracks[1].key, Key::new(9, true));
    assert!(lib.tracks[1].grid.is_none() && lib.tracks[1].cues.is_empty());
    // Track 3 has no performance row at all; key 23 = D minor.
    assert_eq!(lib.tracks[2].key, Key::new(2, true));
    assert_eq!(
        lib.tracks[2].extras["engine.columns"]["customCol"],
        serde_json::json!("keep-3")
    );
    // Playlist tree and linked-list order.
    let names: Vec<&str> = lib.playlists.iter().map(Node::name).collect();
    assert_eq!(names, ["Sets", "Favourites", "OrphanList"]);
    let Node::Folder { children, .. } = &lib.playlists[0] else {
        panic!("Sets is a folder")
    };
    assert_eq!(
        children.iter().map(Node::name).collect::<Vec<_>>(),
        ["Warmup", "Peak"]
    );
    assert_eq!(children[0].track_ids(), [TrackId(0), TrackId(1)]);
    assert_eq!(
        lib.playlists[1].track_ids(),
        [TrackId(2), TrackId(0), TrackId(0)]
    );
    assert_eq!(
        lib.playlists[1].source_ids()[&FormatId::ENGINE],
        "4".to_string()
    );
}

#[test]
fn read_filters() {
    let tmp = tempfile::tempdir().unwrap();
    let lib_dir = make_fixture(tmp.path(), 3);
    let opts = ReadOptions {
        playlists_filter: vec!["Sets/Peak".into(), "Favourites".into()],
        include_unreferenced_tracks: false,
        ..ReadOptions::default()
    };
    let lib = engine().read(&loc(&lib_dir), &opts).unwrap();
    assert_eq!(lib.playlists.len(), 2);
    assert_eq!(lib.playlists[0].name(), "Sets");
    // Tracks 1, 2 (Peak) and 3 (Favourites) are used; the orphan is dropped.
    assert_eq!(lib.tracks.len(), 3);
    assert!(lib.validate().is_empty());
}

#[test]
fn round_trip_through_create() {
    let tmp = tempfile::tempdir().unwrap();
    let src = read(&make_fixture(tmp.path(), 3));
    let out = tmp.path().join("out").join("Engine Library");
    let report = engine()
        .write(&src, &Location::directory(&out), &WriteOptions::default())
        .expect("create");
    assert_eq!(report.tracks_written, 4);
    assert_eq!(report.playlists_written, 4);
    assert!(db_path(&out).is_file());
    assert_links_valid(&out);
    let back = read(&out);
    assert_library_eq_under(&CAPS, &src, &back);
    // Extras survive an engine -> engine copy.
    // Columns of the source schema that the new database lacks are simply not copied.
    assert_eq!(
        back.tracks[0].extras["engine.overview_waveform"],
        src.tracks[0].extras["engine.overview_waveform"]
    );
    // Creating again is refused (T28: Create never replaces a library) and leaves no temp files.
    engine()
        .write(&src, &Location::directory(&out), &WriteOptions::default())
        .unwrap_err();
    let names: Vec<_> = std::fs::read_dir(out.join("Database2"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, ["m.db"]);
}

fn extra_track(n: usize) -> Track {
    let mut t = Track::default();
    let p = if cfg!(windows) {
        format!("C:\\Music\\new {n}.mp3")
    } else {
        format!("/music/new {n}.mp3")
    };
    t.location.path = PathBuf::from(&p);
    t.location.original = p;
    t.tags.title = Some(format!("New {n}"));
    t.bpm = Some(124.5);
    t.key = Key::new(4, true);
    t.rating = Some(3);
    t.grid = Some(BeatGrid {
        markers: vec![
            GridMarker::new(Ms(500.0), 124.5, 2),
            GridMarker::new(Ms(500.0 + 32.0 * 60_000.0 / 124.5), 130.0, 2),
        ],
    });
    t.cues = vec![
        Cue {
            slot: Some(2),
            name: Some("Hook".into()),
            color: Some(Rgb(9, 8, 7)),
            ..Cue::new(CueKind::Cue, Ms(12_345.678))
        },
        Cue {
            slot: Some(0),
            end: Some(Ms(9000.5)),
            ..Cue::new(CueKind::Loop, Ms(8000.25))
        },
    ];
    t
}

/// The fixture library without the orphan track and the orphan playlist.
fn lib_without_orphans(lib_dir: &Path) -> Library {
    let mut lib = read(lib_dir);
    lib.tracks.pop();
    lib.playlists.pop();
    lib
}

fn rows_of(lib_dir: &Path, sql: &str) -> Vec<Vec<String>> {
    let c = Connection::open(db_path(lib_dir)).unwrap();
    let mut s = c.prepare(sql).unwrap();
    let n = s.column_count();
    s.query_map([], |r| {
        (0..n)
            .map(|i| {
                Ok(match r.get::<_, rusqlite::types::Value>(i)? {
                    rusqlite::types::Value::Null => "NULL".to_string(),
                    rusqlite::types::Value::Integer(i) => i.to_string(),
                    rusqlite::types::Value::Real(f) => f.to_string(),
                    rusqlite::types::Value::Text(t) => t,
                    rusqlite::types::Value::Blob(b) => format!("blob{}", b.len()),
                })
            })
            .collect()
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

#[test]
fn upsert_preserves_unrelated_content() {
    let tmp = tempfile::tempdir().unwrap();
    let lib_dir = make_fixture(tmp.path(), 3);
    let mut lib = lib_without_orphans(&lib_dir);
    let before_orphan = rows_of(&lib_dir, "SELECT * FROM Track WHERE id = 4");
    let before_blobs = rows_of(
        &lib_dir,
        "SELECT hex(beatData), hex(quickCues), hex(loops), hex(overviewWaveFormData) FROM PerformanceData WHERE trackId = 1",
    );

    // Change a rating, add a track and two playlists (one in an existing folder).
    lib.tracks[1].rating = Some(2);
    let new_id = lib.add_track(extra_track(1));
    if let Node::Folder { children, .. } = &mut lib.playlists[0] {
        children.push(Node::playlist("Closing", vec![new_id, TrackId(0)]));
    }
    lib.playlists.push(Node::playlist("Fresh", vec![new_id]));
    let report = engine().write(&lib, &loc(&lib_dir), &upsert()).unwrap();
    assert_eq!(report.tracks_written, 4);
    assert_links_valid(&lib_dir);

    // Unrelated rows, columns and tables are untouched.
    assert_eq!(
        rows_of(&lib_dir, "SELECT * FROM Track WHERE id = 4"),
        before_orphan
    );
    assert_eq!(
        rows_of(&lib_dir, "SELECT customCol FROM Track ORDER BY id")[..4],
        [["keep-1"], ["keep-2"], ["keep-3"], ["keep-4"]]
    );
    assert_eq!(
        rows_of(&lib_dir, "SELECT note FROM Custom"),
        [["unrelated"]]
    );
    assert_eq!(
        rows_of(
            &lib_dir,
            "SELECT count(*) FROM Playlist WHERE title = 'OrphanList'"
        ),
        [["1"]]
    );
    // Stored blobs equal to the model's data are not rewritten.
    assert_eq!(
        rows_of(
            &lib_dir,
            "SELECT hex(beatData), hex(quickCues), hex(loops), hex(overviewWaveFormData) FROM PerformanceData WHERE trackId = 1"
        ),
        before_blobs
    );
    // Row of track 2 was updated in place.
    assert_eq!(
        rows_of(&lib_dir, "SELECT rating FROM Track WHERE id = 2"),
        [["40"]]
    );
    // Not-null columns this crate has never heard of were filled for the new row.
    assert_eq!(
        rows_of(&lib_dir, "SELECT mustHave FROM Track WHERE id = 5"),
        [["0"]]
    );

    // Reading back sees the old tracks, the new one and the new playlists.
    let back = read(&lib_dir);
    assert_eq!(back.tracks.len(), 5);
    let names: Vec<&str> = back.playlists.iter().map(Node::name).collect();
    assert_eq!(names, ["Sets", "Favourites", "OrphanList", "Fresh"]);
    let new_back = back
        .tracks
        .iter()
        .find(|t| t.tags.title.as_deref() == Some("New 1"))
        .unwrap();
    let mut expected = lib.tracks[3].clone();
    expected.cues.sort_by_key(|c| c.slot);
    assert_eq!(new_back.cues.len(), 2);
    assert_eq!(new_back.key, expected.key);
    assert_eq!(new_back.grid.as_ref().unwrap().markers.len(), 2);

    // A second identical upsert changes nothing (idempotent, no duplicated rows).
    let snapshot = rows_of(&lib_dir, "SELECT * FROM PlaylistEntity ORDER BY id");
    let tracks = rows_of(&lib_dir, "SELECT count(*) FROM Track");
    engine().write(&back, &loc(&lib_dir), &upsert()).unwrap();
    assert_eq!(
        rows_of(&lib_dir, "SELECT * FROM PlaylistEntity ORDER BY id"),
        snapshot
    );
    assert_eq!(rows_of(&lib_dir, "SELECT count(*) FROM Track"), tracks);
    assert_links_valid(&lib_dir);
}

#[test]
fn upsert_cue_policies() {
    let tmp = tempfile::tempdir().unwrap();
    let lib_dir = make_fixture(tmp.path(), 3);
    let mut lib = lib_without_orphans(&lib_dir);
    // Replace track 1's cues with a single cue in slot 5.
    lib.tracks[0].cues = vec![Cue {
        slot: Some(5),
        ..Cue::new(CueKind::Cue, Ms(3000.0))
    }];

    // Skip: nothing changes.
    let skip = WriteOptions {
        cue_policy: CuePolicy::Skip,
        ..upsert()
    };
    engine().write(&lib, &loc(&lib_dir), &skip).unwrap();
    assert_eq!(read(&lib_dir).tracks[0].cues.len(), 3);

    // FillEmpty: slots 0 and 3 and the loop stay, slot 5 is added.
    let fill = WriteOptions {
        cue_policy: CuePolicy::FillEmpty,
        ..upsert()
    };
    engine().write(&lib, &loc(&lib_dir), &fill).unwrap();
    let slots: Vec<_> = read(&lib_dir).tracks[0]
        .cues
        .iter()
        .map(|c| (c.is_loop(), c.slot))
        .collect();
    assert_eq!(
        slots,
        [
            (false, Some(0)),
            (false, Some(3)),
            (false, Some(5)),
            (true, Some(1))
        ]
    );

    // Overwrite: only the new cue remains, and the main cue is kept.
    engine().write(&lib, &loc(&lib_dir), &upsert()).unwrap();
    let cues = read(&lib_dir).tracks[0].cues.clone();
    assert_eq!(cues.len(), 1);
    assert_eq!(cues[0].slot, Some(5));
    assert!(cues[0].start.approx_eq(Ms(3000.0), 0.001));
}

#[test]
fn replace_deletes_what_the_library_lacks() {
    let tmp = tempfile::tempdir().unwrap();
    let lib_dir = make_fixture(tmp.path(), 3);
    let lib = lib_without_orphans(&lib_dir);
    let opts = WriteOptions {
        mode: WriteMode::Replace,
        ..WriteOptions::default()
    };
    engine().write(&lib, &loc(&lib_dir), &opts).unwrap();
    assert_links_valid(&lib_dir);
    assert_eq!(rows_of(&lib_dir, "SELECT count(*) FROM Track"), [["3"]]);
    assert_eq!(
        rows_of(&lib_dir, "SELECT count(*) FROM PerformanceData"),
        [["2"]]
    );
    let back = read(&lib_dir);
    let names: Vec<&str> = back.playlists.iter().map(Node::name).collect();
    assert_eq!(names, ["Sets", "Favourites"]);
    assert_library_eq_under(&CAPS, &lib, &back);
    // Unknown tables are still not touched.
    assert_eq!(
        rows_of(&lib_dir, "SELECT note FROM Custom"),
        [["unrelated"]]
    );
}

#[test]
fn dry_run_changes_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let lib_dir = make_fixture(tmp.path(), 3);
    let before = std::fs::read(db_path(&lib_dir)).unwrap();
    let mut lib = read(&lib_dir);
    lib.add_track(extra_track(2));
    let opts = WriteOptions {
        dry_run: true,
        ..upsert()
    };
    let report = engine().write(&lib, &loc(&lib_dir), &opts).unwrap();
    assert_eq!(report.tracks_written, 5);
    assert!(report.files_written.is_empty());
    assert_eq!(std::fs::read(db_path(&lib_dir)).unwrap(), before);
    // Create dry run writes nothing either.
    let fresh = tmp.path().join("fresh").join("Engine Library");
    let opts = WriteOptions {
        dry_run: true,
        ..WriteOptions::default()
    };
    engine()
        .write(&lib, &Location::directory(&fresh), &opts)
        .unwrap();
    assert!(!fresh.exists());
}

#[test]
fn unknown_schema_is_read_but_never_written() {
    let tmp = tempfile::tempdir().unwrap();
    let lib_dir = make_fixture(tmp.path(), 9);
    let lib = read(&lib_dir);
    assert_eq!(lib.tracks.len(), 4);
    assert_eq!(lib.extras["engine.schema_version"], "9.20.1");
    let before = std::fs::read(db_path(&lib_dir)).unwrap();
    let err = engine().write(&lib, &loc(&lib_dir), &upsert()).unwrap_err();
    assert!(
        matches!(err, TruelibError::UnsupportedVersion { .. }),
        "{err}"
    );
    assert_eq!(std::fs::read(db_path(&lib_dir)).unwrap(), before);
}

#[test]
fn missing_database_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let l = Location::directory(tmp.path().join("Engine Library"));
    assert!(matches!(
        engine().read(&l, &ReadOptions::default()),
        Err(TruelibError::NotFound(_))
    ));
    assert!(matches!(
        engine().write(&Library::default(), &l, &upsert()),
        Err(TruelibError::NotFound(_))
    ));
}

#[test]
fn locations_are_resolved_flexibly() {
    let tmp = tempfile::tempdir().unwrap();
    let lib_dir = make_fixture(tmp.path(), 3);
    for l in [
        Location::directory(&lib_dir),
        Location::directory(tmp.path()),
        Location::drive(tmp.path()),
        Location::file(db_path(&lib_dir)),
    ] {
        assert_eq!(read_loc(&l).tracks.len(), 4, "{l:?}");
    }
    assert_eq!(
        engine().files_touched(&Library::default(), &loc(&lib_dir)),
        [db_path(&lib_dir)]
    );
}

fn read_loc(l: &Location) -> Library {
    engine().read(l, &ReadOptions::default()).unwrap()
}

#[test]
fn corrupt_blobs_and_rows_do_not_fail_the_library() {
    let tmp = tempfile::tempdir().unwrap();
    let lib_dir = make_fixture(tmp.path(), 3);
    {
        let c = Connection::open(db_path(&lib_dir)).unwrap();
        c.execute(
            "UPDATE PerformanceData SET beatData = X'DEADBEEF', quickCues = X'00', loops = X'FFFFFFFF0102' WHERE trackId = 1",
            [],
        )
        .unwrap();
        c.execute("UPDATE Track SET path = NULL WHERE id = 4", [])
            .unwrap();
        c.execute("UPDATE Track SET path = '' WHERE id = 3", [])
            .unwrap();
    }
    let lib = read(&lib_dir);
    assert_eq!(lib.tracks.len(), 2);
    assert!(lib.tracks[0].grid.is_none() && lib.tracks[0].cues.is_empty());
    let warnings = lib.extras["engine.read_warnings"].as_array().unwrap();
    assert!(warnings.len() >= 4, "{warnings:?}");
}

#[test]
fn edge_cases_round_trip() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("Engine Library");
    let l = Location::directory(&out);
    let w = |lib: &Library| {
        // Create refuses an existing library: start from a clean folder each time.
        let _ = std::fs::remove_dir_all(&out);
        engine().write(lib, &l, &WriteOptions::default()).unwrap();
        assert_links_valid(&out);
        read(&out)
    };

    // Empty library.
    let empty = w(&Library::default());
    assert!(empty.tracks.is_empty() && empty.playlists.is_empty());

    // Unicode, very long names, no cues/grid, duplicate entries, empty playlist, nesting.
    let mut lib = Library::default();
    let mut names = Vec::new();
    for (i, title) in [
        "\u{6771}\u{4eac}\u{306e}\u{591c} \u{1f3b5}",
        &"x".repeat(900),
        "Rock & Roll #1 100%",
    ]
    .iter()
    .enumerate()
    {
        let mut t = extra_track(i);
        t.tags.title = Some((*title).to_string());
        t.location.path = if cfg!(windows) {
            PathBuf::from(format!("C:\\M\u{fc}sic\\\u{6771}\u{4eac}\\t{i}.mp3"))
        } else {
            PathBuf::from(format!("/m\u{fc}sic/\u{6771}\u{4eac}/t{i}.mp3"))
        };
        if i == 2 {
            t.grid = None;
            t.cues.clear();
        }
        names.push(lib.add_track(t));
    }
    lib.playlists = vec![
        Node::folder(
            "\u{1f4c1} Folder",
            vec![
                Node::playlist("dups", vec![names[0], names[0], names[1]]),
                Node::folder("deep", vec![Node::playlist("empty", vec![])]),
            ],
        ),
        Node::playlist("long ".repeat(100), names.clone()),
    ];
    let back = w(&lib);
    assert_library_eq_under(&CAPS, &lib, &back);
    assert_eq!(
        back.tracks[1].tags.title.as_deref().map(str::len),
        Some(900)
    );

    // A cue name longer than 63 characters is shortened and reported.
    let mut long = lib.clone();
    long.tracks[0].cues[0].name = Some("n".repeat(100));
    let _ = std::fs::remove_dir_all(&out);
    let rep = engine().write(&long, &l, &WriteOptions::default()).unwrap();
    assert!(rep
        .losses
        .iter()
        .any(|x| x.kind == truelib_core::LossKind::NameTruncated));
    let back = read(&out);
    let name = back.tracks[0]
        .cues
        .iter()
        .find_map(|c| c.name.clone())
        .unwrap();
    assert_eq!(name.chars().count(), 63);
}

#[test]
fn unwritable_content_is_reported() {
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("Engine Library");
    let mut lib = Library::default();
    let mut t = extra_track(9);
    t.cues.push(Cue::new(CueKind::Cue, Ms(100.0))); // memory cue
    t.cues.push(Cue {
        slot: Some(9),
        ..Cue::new(CueKind::Cue, Ms(200.0))
    });
    t.cues.push(Cue::new(CueKind::FadeIn, Ms(300.0)));
    lib.add_track(t);
    let mut bad = Track::default();
    bad.location.path = PathBuf::from("relative/none.mp3");
    lib.add_track(bad);
    lib.playlists.push(Node::folder("empty folder", vec![]));
    let rep = engine()
        .write(&lib, &Location::directory(&out), &WriteOptions::default())
        .unwrap();
    let kinds: Vec<_> = rep.losses.iter().map(|l| format!("{:?}", l.kind)).collect();
    for needle in [
        "MemoryCueDropped",
        "HotCueDropped",
        "CueKindConverted",
        "TrackSkipped",
        "FieldUnsupported",
    ] {
        assert!(
            kinds.iter().any(|k| k.contains(needle)),
            "{needle} in {kinds:?}"
        );
    }
    assert_eq!(rep.tracks_written, 1);
}

#[test]
fn audio_timing_uses_the_file_when_present() {
    // click.wav is 44.1 kHz; with the file present the probe supplies the sample rate and a
    // track without performance data gets a consistent trackData on write.
    let tmp = tempfile::tempdir().unwrap();
    let music = tmp.path().join("Music");
    std::fs::create_dir_all(&music).unwrap();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures/audio/click.wav");
    std::fs::copy(src, music.join("click.wav")).unwrap();
    let out = tmp.path().join("Engine Library");
    let mut t = Track::default();
    t.location.path = music.join("click.wav");
    t.grid = Some(BeatGrid::constant(Ms(1000.0), 120.0, 1));
    t.cues = vec![Cue {
        slot: Some(0),
        ..Cue::new(CueKind::Cue, Ms(2000.0))
    }];
    let mut lib = Library::default();
    lib.add_track(t);
    engine()
        .write(&lib, &Location::directory(&out), &WriteOptions::default())
        .unwrap();
    let back = read(&out);
    assert_library_eq_under(&CAPS, &lib, &back);
    assert_eq!(
        back.tracks[0].extras["engine.sample_rate"],
        serde_json::json!(44100.0)
    );
    assert!(back.tracks[0].file.duration_ms.unwrap().0 > 15_000.0);
    assert!(!back.extras.contains_key("engine.read_warnings"));
}

mod props {
    use super::*;
    use proptest::prelude::*;
    use truelib_core::Capabilities;
    use truelib_model::arb::arb_library;
    use truelib_transform::{fit, FitPolicy};

    /// Paths unique per track, and no empty folders (Engine cannot store them).
    fn prepare(mut lib: Library) -> Library {
        for (i, t) in lib.tracks.iter_mut().enumerate() {
            let p = t.location.path.clone();
            let stem = p
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let ext = p
                .extension()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let fixed = p.with_file_name(format!("{stem}-{i}.{ext}"));
            t.location.original = fixed.to_string_lossy().into_owned();
            t.location.path = fixed;
        }
        fn prune(nodes: Vec<Node>) -> Vec<Node> {
            nodes
                .into_iter()
                .filter_map(|n| match n {
                    Node::Folder {
                        name,
                        children,
                        source_ids,
                        extras,
                    } => {
                        let children = prune(children);
                        (!children.is_empty()).then_some(Node::Folder {
                            name,
                            children,
                            source_ids,
                            extras,
                        })
                    }
                    other => Some(other),
                })
                .collect()
        }
        lib.playlists = prune(lib.playlists);
        lib
    }

    fn caps() -> &'static Capabilities {
        &CAPS
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(48))]

        #[test]
        fn fit_write_read_round_trips(lib in arb_library(5)) {
            let (fitted, _losses) = fit(&lib, caps(), &FitPolicy::default());
            let fitted = prepare(fitted);
            prop_assert!(fitted.validate().is_empty());
            let tmp = tempfile::tempdir().unwrap();
            let out = tmp.path().join("Engine Library");
            let rep = engine()
                .write(&fitted, &Location::directory(&out), &WriteOptions::default())
                .unwrap();
            prop_assert_eq!(rep.tracks_written, fitted.tracks.len());
            let back = read(&out);
            let diffs = truelib_core::library_diffs_under(caps(), &fitted, &back);
            prop_assert!(diffs.is_empty(), "{:#?}", diffs);
            assert_links_valid(&out);
            // Writing the read-back library again as an upsert is stable.
            engine().write(&back, &Location::directory(&out), &upsert()).unwrap();
            assert_links_valid(&out);
            let again = read(&out);
            let diffs = truelib_core::library_diffs_under(caps(), &fitted, &again);
            prop_assert!(diffs.is_empty(), "{:#?}", diffs);
        }
    }
}

#[test]
fn create_never_replaces_an_existing_library() {
    let tmp = tempfile::tempdir().unwrap();
    let lib_dir = make_fixture(tmp.path(), 3);
    let before = std::fs::read(db_path(&lib_dir)).unwrap();
    let lib = read(&lib_dir);
    for dry_run in [false, true] {
        let opts = WriteOptions {
            dry_run,
            ..WriteOptions::default()
        };
        let err = engine().write(&lib, &loc(&lib_dir), &opts).unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");
    }
    assert_eq!(std::fs::read(db_path(&lib_dir)).unwrap(), before);
}
