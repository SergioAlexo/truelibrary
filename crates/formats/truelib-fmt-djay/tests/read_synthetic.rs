//! Reads a synthetic `MediaLibrary.db` built in a temp dir from TSAF records shaped like the
//! publicly documented ones (see docs/formats/djay.md). Needs `--features djay-experimental`.
#![cfg(feature = "djay-experimental")]

use std::path::Path;

use truelib_core::model::{CueKind, FormatId, Ms, Node};
use truelib_core::{Format, Location, ReadOptions};
use truelib_fmt_djay::tsaf::{self, tag, Document, Object, Value};
use truelib_fmt_djay::Djay;

const K1: &str = "0123456789abcdef0123456789abcdef";
const K2: &str = "fedcba9876543210fedcba9876543210";
const K3: &str = "00000000000000000000000000000003";

fn blob(root: Object) -> Vec<u8> {
    tsaf::serialize(&Document {
        version: (3, 3),
        root: Value::Object(root),
    })
    .expect("serialize")
}

fn title_id(key: &str, title: &str, artist: &str, dur: f64) -> Object {
    Object::new("ADCMediaItemTitleID")
        .with("uuid", Value::str(key))
        .with("title", Value::str(title))
        .with("artist", Value::str(artist))
        .with(
            "duration",
            Value::F64 {
                tag: tag::F64,
                value: dur,
            },
        )
}

fn cue(time: f32, end: f32, number: u32, comment: Option<&str>) -> Value {
    let mut o = Object::new("ADCCuePoint")
        .with("time", Value::F32(time))
        .with("endTime", Value::F32(end));
    if let Some(c) = comment {
        o = o.with("comment", Value::str(c));
    }
    Value::Object(o.with("number", Value::int(number)))
}

fn location(key: &str, uris: &[&str]) -> Object {
    Object::new("ADCMediaItemLocation")
        .with("uuid", Value::str(key))
        .with(
            "sourceURIs",
            Value::Array {
                tag: tag::SET,
                items: uris.iter().map(|u| Value::Url((*u).to_owned())).collect(),
            },
        )
}

fn build_db(dir: &Path) -> std::path::PathBuf {
    let path = dir.join("MediaLibrary.db");
    let conn = rusqlite::Connection::open(&path).expect("open");
    conn.execute_batch(
        "CREATE TABLE database2 (rowid INTEGER PRIMARY KEY, collection CHAR NOT NULL, \
         key CHAR NOT NULL, data BLOB, metadata BLOB);
         CREATE UNIQUE INDEX true_key ON database2 (collection, key);",
    )
    .expect("schema");
    let put = |c: &str, k: &str, data: Vec<u8>| {
        conn.execute(
            "INSERT INTO database2 (collection, key, data, metadata) VALUES (?1, ?2, ?3, NULL)",
            rusqlite::params![c, k, data],
        )
        .expect("insert");
    };

    put(
        "mediaItemTitleIDs",
        K1,
        blob(title_id(K1, "Café Nuit", "Ünïcode Artist", 301.5)),
    );
    put(
        "mediaItemTitleIDs",
        K2,
        blob(title_id(K2, "Second", "B", 200.0)),
    );
    put(
        "mediaItemTitleIDs",
        K3,
        blob(title_id(K3, "Streamed", "C", 180.0)),
    );
    put(
        "localMediaItemLocations",
        K1,
        blob(location(
            K1,
            &["file:///Users/dj/Music/Caf%C3%A9%20Nuit.mp3"],
        )),
    );
    put(
        "localMediaItemLocations",
        K2,
        blob(location(K2, &["file:///D:%5CMusic%5CSecond.flac"])),
    );
    put(
        "globalMediaItemLocations",
        K3,
        blob(location(K3, &["beatport:track:123", "spotify:track:abc"])),
    );
    put(
        "mediaItemAnalyzedData",
        K1,
        blob(
            Object::new("ADCMediaItemAnalyzedData")
                .with("uuid", Value::str(K1))
                .with("bpm", Value::F32(124.0))
                .with("keySignatureIndex", Value::int(21))
                .with("isStraightGrid", Value::Marker(tag::ONE)),
        ),
    );
    let title = title_id(K1, "Café Nuit", "Ünïcode Artist", 301.5);
    put(
        "mediaItemUserData",
        K1,
        blob(
            Object::new("ADCMediaItemUserData")
                .with("uuid", Value::str(K1))
                .with(
                    "userChangedCloudKeys",
                    Value::Array {
                        tag: tag::ARRAY_B,
                        items: vec![Value::str("cuePoints"), Value::str("playCount")],
                    },
                )
                .with(
                    "titleIDs",
                    Value::Array {
                        tag: tag::ARRAY_B,
                        items: vec![Value::Object(title)],
                    },
                )
                .with(
                    "cuePoints",
                    Value::array(vec![
                        cue(0.5, -1.0, 1, Some("Intro")),
                        cue(60.25, 75.5, 5, None),
                        cue(10.0, -1.0, 0, None), // start point, not a pad
                    ]),
                )
                .with(
                    "beatGridEdits",
                    Value::Object(
                        Object::new("ADCBeatGridEdits")
                            .with("firstDownbeatPosition", Value::F32(0.25))
                            .with("nrOfBeatShift", Value::Marker(tag::ZERO))
                            .with("fractionalBeatShift", Value::F32(0.0)),
                    ),
                )
                .with("playCount", Value::int(7))
                .with("colorIndex", Value::int(3)),
        ),
    );
    put(
        "mediaItemPlaylists",
        "mediaItemPlaylist-root",
        blob(
            Object::new("ADCMediaItemPlaylist")
                .with("uuid", Value::str("mediaItemPlaylist-root"))
                .with("name", Value::str("Playlists"))
                .with(
                    "childUUIDs",
                    Value::array(vec![Value::str("pl-folder"), Value::str("pl-b")]),
                ),
        ),
    );
    put(
        "mediaItemPlaylists",
        "pl-folder",
        blob(
            Object::new("ADCMediaItemPlaylist")
                .with("uuid", Value::str("pl-folder"))
                .with("name", Value::str("Gigs"))
                .with("childUUIDs", Value::array(vec![Value::str("pl-a")])),
        ),
    );
    put(
        "mediaItemPlaylists",
        "pl-a",
        blob(
            Object::new("ADCMediaItemPlaylist")
                .with("uuid", Value::str("pl-a"))
                .with("name", Value::str("Friday"))
                .with(
                    "itemUUIDs",
                    Value::array(vec![Value::str(K2), Value::str(K1), Value::str(K2)]),
                ),
        ),
    );
    put(
        "mediaItemPlaylists",
        "pl-b",
        blob(
            Object::new("ADCMediaItemPlaylist")
                .with("uuid", Value::str("pl-b"))
                .with("name", Value::str("Empty")),
        ),
    );
    // A keyed-archive record and a corrupt TSAF record: skipped with warnings.
    put("mediaItemUserData", K2, b"bplist00garbage".to_vec());
    put(
        "mediaItemAnalyzedData",
        K2,
        b"TSAF\x03\x00\x03\x00".to_vec(),
    );
    // Unrelated collection: ignored.
    put(
        "contentPacks",
        "looper-pack-x",
        blob(Object::new("ADCLooperPack")),
    );
    path
}

#[test]
fn reads_synthetic_library() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = build_db(dir.path());
    let lib = Djay
        .read(&Location::file(&db), &ReadOptions::default())
        .expect("read");

    assert_eq!(lib.source.format, Some(FormatId::DJAY));
    assert_eq!(lib.tracks.len(), 3);
    // Tracks are ordered by djay key: K3, K1, K2.
    let t1 = &lib.tracks[1];
    assert_eq!(t1.tags.title.as_deref(), Some("Café Nuit"));
    assert_eq!(
        t1.location.path,
        std::path::PathBuf::from("/Users/dj/Music/Café Nuit.mp3")
    );
    assert_eq!(t1.bpm, Some(124.0));
    assert_eq!(t1.play_count, Some(7));
    assert_eq!(t1.cues.len(), 2);
    assert_eq!(t1.cues[0].slot, Some(0));
    assert_eq!(t1.cues[0].name.as_deref(), Some("Intro"));
    assert_eq!(t1.cues[1].kind, CueKind::Loop);
    assert_eq!(t1.cues[1].slot, Some(4));
    assert!(t1.cues[1].end.expect("end").approx_eq(Ms(75_500.0), 0.01));
    assert_eq!(t1.extras["djay.non_pad_cue_points"][0]["number"], 0);
    let grid = t1.grid.as_ref().expect("grid");
    assert!(grid.markers[0].pos.approx_eq(Ms(250.0), 0.01));
    assert_eq!(t1.extras["djay.key_signature_index"], 21.0);

    let t2 = &lib.tracks[2];
    assert_eq!(t2.tags.title.as_deref(), Some("Second"));
    assert_eq!(
        t2.location.path,
        std::path::PathBuf::from("D:\\Music\\Second.flac")
    );

    let streamed = &lib.tracks[0];
    assert_eq!(streamed.location.path, std::path::PathBuf::new());
    assert_eq!(streamed.location.original, "beatport:track:123");

    // Root children order: folder "Gigs" (with "Friday"), then "Empty".
    assert_eq!(lib.playlists.len(), 2);
    match &lib.playlists[0] {
        Node::Folder { name, children, .. } => {
            assert_eq!(name, "Gigs");
            assert_eq!(children[0].name(), "Friday");
            assert_eq!(
                children[0].track_ids(),
                &[t2.id, t1.id, t2.id],
                "order and duplicates kept"
            );
        }
        other => panic!("expected folder, got {other:?}"),
    }
    assert_eq!(lib.playlists[1].name(), "Empty");

    let warnings = lib.extras["djay.read_warnings"]
        .as_array()
        .expect("warnings");
    assert_eq!(warnings.len(), 3, "{warnings:?}");
    assert!(warnings[2]
        .as_str()
        .expect("str")
        .contains("2 audio file(s) not found"));
    assert!(lib.validate().is_empty(), "{:?}", lib.validate());

    // Snapshot everything except the run-dependent source info.
    let mut snap = lib.clone();
    snap.source.read_at = None;
    snap.source.path = None;
    insta::assert_json_snapshot!("synthetic_library", snap);
}

#[test]
fn reads_directory_location_and_never_modifies_db() {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = build_db(dir.path());
    let before = std::fs::read(&db).expect("read db");
    let lib = Djay
        .read(&Location::directory(dir.path()), &ReadOptions::default())
        .expect("read");
    assert_eq!(lib.tracks.len(), 3);
    assert_eq!(std::fs::read(&db).expect("read db"), before);
    assert!(!dir.path().join("MediaLibrary.db-wal").exists());
}

#[test]
fn missing_db_is_not_found() {
    let dir = tempfile::tempdir().expect("tempdir");
    let e = Djay
        .read(&Location::directory(dir.path()), &ReadOptions::default())
        .unwrap_err();
    assert!(e.to_string().contains("not found"), "{e}");
}

#[test]
fn empty_library() {
    let dir = tempfile::tempdir().expect("tempdir");
    let conn = rusqlite::Connection::open(dir.path().join("MediaLibrary.db")).expect("open");
    conn.execute_batch(
        "CREATE TABLE database2 (rowid INTEGER PRIMARY KEY, collection CHAR NOT NULL, \
         key CHAR NOT NULL, data BLOB, metadata BLOB);",
    )
    .expect("schema");
    drop(conn);
    let lib = Djay
        .read(&Location::directory(dir.path()), &ReadOptions::default())
        .expect("read");
    assert!(lib.tracks.is_empty());
    assert!(lib.playlists.is_empty());
}

fn single_track_db(dir: &Path, url: &str) -> std::path::PathBuf {
    let path = dir.join("MediaLibrary.db");
    let conn = rusqlite::Connection::open(&path).expect("open");
    conn.execute_batch(
        "CREATE TABLE database2 (rowid INTEGER PRIMARY KEY, collection CHAR NOT NULL, \
         key CHAR NOT NULL, data BLOB, metadata BLOB);",
    )
    .expect("schema");
    let put = |c: &str, data: Vec<u8>| {
        conn.execute(
            "INSERT INTO database2 (collection, key, data, metadata) VALUES (?1, ?2, ?3, NULL)",
            rusqlite::params![c, K1, data],
        )
        .expect("insert");
    };
    put("localMediaItemLocations", blob(location(K1, &[url])));
    put(
        "mediaItemUserData",
        blob(
            Object::new("ADCMediaItemUserData")
                .with("uuid", Value::str(K1))
                .with("cuePoints", Value::array(vec![cue(12.5, -1.0, 1, None)])),
        ),
    );
    path
}

#[test]
fn existing_audio_is_probed_and_gapless_frame_keeps_seconds() {
    // The djay timing entries are Gapless until T26 calibrates them, so a probed MP3 keeps
    // its stored seconds; the point of this test is that the file is found and probed
    // (no "not found" warning) and the URL decodes through truelib_paths.
    let audio = truelib_core::test_support::fixture_copy("audio/click_lame_cbr.mp3");
    let mp3 = audio.path().join("click_lame_cbr.mp3");
    let cp = truelib_paths::CanonicalPath::from_path(&mp3).expect("absolute");
    let url = truelib_paths::file_url::encode(&cp, truelib_paths::FileUrlHost::Empty);
    let dir = tempfile::tempdir().expect("tempdir");
    let db = single_track_db(dir.path(), &url);
    let lib = Djay
        .read(&Location::file(&db), &ReadOptions::default())
        .expect("read");
    let t = &lib.tracks[0];
    assert_eq!(t.location.path, mp3);
    assert_eq!(t.cues.len(), 1);
    assert!(t.cues[0].start.approx_eq(Ms(12_500.0), 0.01));
    assert!(
        !lib.extras.contains_key("djay.read_warnings"),
        "{:?}",
        lib.extras
    );
}

#[test]
fn windows_backslash_urls_decode_to_drive_paths() {
    for (url, want) in [
        (
            "file:///D:%5CNP3%5CVoodoo_People.mp3",
            "D:\\NP3\\Voodoo_People.mp3",
        ),
        ("file:///C:/Users/me/a%20b.flac", "C:\\Users\\me\\a b.flac"),
    ] {
        let p = truelib_fmt_djay::reader::file_uri_to_path(url).expect("decodes");
        assert_eq!(p.to_string_lossy().replace('/', "\\"), want, "{url}");
    }
    assert!(truelib_fmt_djay::reader::file_uri_to_path("spotify:track:36BMQ").is_none());
    assert!(truelib_fmt_djay::reader::file_uri_to_path("file://").is_none());
}
