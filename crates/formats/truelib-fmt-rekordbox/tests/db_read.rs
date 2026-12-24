//! rekordbox master.db reader: synthetic SQLCipher / plain fixtures built from
//! `tests/fixtures/synthetic/rekordbox-db/master.sql`, plus synthetic ANLZ files.
#![allow(unsafe_code)] // SQLITE_FCNTL_RESERVE_BYTES in the fixture builder

use std::path::{Path, PathBuf};

use rusqlite::Connection;
use serde_json::{json, Value};
use tempfile::TempDir;
use truelib_core::model::{CueKind, Library, Node, Rgb};
use truelib_core::{Format, Location, ReadOptions, TruelibError, WriteMode, WriteOptions};
use truelib_fmt_rekordbox::db::anlz::{self, BeatEntry, CueEntry};
use truelib_fmt_rekordbox::formats;

fn db_format() -> Box<dyn Format> {
    formats()
        .into_iter()
        .find(|f| f.id().as_str() == "rekordbox-db")
        .expect("rekordbox-db is registered")
}

fn sql() -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/fixtures/synthetic/rekordbox-db/master.sql");
    std::fs::read_to_string(p).expect("fixture SQL readable")
}

/// Plain SQLite with an 80-byte reserve per page, as SQLCipher files look once decrypted.
fn build_plain(path: &Path, extra_sql: &str) {
    let c = Connection::open(path).unwrap();
    c.pragma_update(None, "page_size", 4096).unwrap();
    c.execute_batch("CREATE TABLE _t(a);").unwrap();
    let mut n: std::os::raw::c_int = 80;
    // SQLITE_FCNTL_RESERVE_BYTES = 38
    let rc = unsafe {
        rusqlite::ffi::sqlite3_file_control(
            c.handle(),
            c"main".as_ptr(),
            38,
            (&mut n as *mut i32).cast(),
        )
    };
    assert_eq!(rc, 0);
    c.execute_batch("VACUUM;").unwrap();
    c.execute_batch("DROP TABLE _t;").unwrap();
    c.execute_batch(&sql()).unwrap();
    c.execute_batch(extra_sql).unwrap();
    c.close().map_err(|(_, e)| e).unwrap();
}

struct Fx {
    dir: TempDir,
    db: PathBuf,
}

impl Fx {
    /// `encrypted`: SQLCipher 4 with rekordbox's passphrase; otherwise plain SQLite.
    fn new(encrypted: bool) -> Fx {
        Fx::with(encrypted, "", true)
    }

    fn with(encrypted: bool, extra_sql: &str, with_anlz: bool) -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir
            .path()
            .join(if encrypted { "plain.tmp" } else { "master.db" });
        build_plain(&plain, extra_sql);
        let db = dir.path().join("master.db");
        if encrypted {
            rb_exp::sqlcipher::encrypt_database(
                &plain,
                &db,
                rb_exp::sqlcipher::REKORDBOX_PASSPHRASE,
                [7u8; 16],
            )
            .unwrap();
            std::fs::remove_file(&plain).unwrap();
        }
        if with_anlz {
            let p = dir
                .path()
                .join("share/PIONEER/USBANLZ/001/abcd/ANLZ0000.DAT");
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, track100_anlz()).unwrap();
        }
        Fx { dir, db }
    }

    fn read(&self) -> Library {
        self.read_with(&ReadOptions::default())
    }

    fn read_with(&self, opts: &ReadOptions) -> Library {
        db_format()
            .read(&Location::file(&self.db), opts)
            .expect("read succeeds")
    }
}

/// 8 beats at 128 BPM from 1000 ms, then 8 beats at 130 BPM.
fn track100_anlz() -> Vec<u8> {
    let mut beats = Vec::new();
    let mut t = 1000.0_f64;
    for i in 0..16u16 {
        let tempo = if i < 8 { 12800 } else { 13000 };
        beats.push(BeatEntry {
            beat: i % 4 + 1,
            tempo,
            time_ms: t.round() as u32,
        });
        t += 60_000.0 / (f64::from(tempo) / 100.0);
    }
    anlz::build(&beats, &[])
}

fn warnings(lib: &Library) -> Vec<String> {
    lib.extras
        .get("rekordbox-db.read_warnings")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn snapshot_of_synthetic_fixture() {
    let fx = Fx::new(true);
    let lib = fx.read();
    let mut v = serde_json::to_value(&lib).unwrap();
    v["source"]["read_at"] = Value::Null;
    v["source"]["path"] = Value::Null;
    // Host-specific rendering of the path; the original string is kept in the snapshot.
    for t in v["tracks"].as_array_mut().unwrap() {
        t["location"]["path"] = Value::Null;
    }
    insta::assert_json_snapshot!("synthetic_fixture", v);
}

#[test]
fn encrypted_and_plain_read_the_same() {
    let a = Fx::new(true).read();
    let b = Fx::new(false).read();
    let strip = |l: &Library| {
        let mut v = serde_json::to_value(l).unwrap();
        v["source"] = Value::Null;
        v
    };
    assert_eq!(strip(&a), strip(&b));
}

#[test]
fn track_fields_are_mapped() {
    let lib = Fx::new(true).read();
    assert_eq!(
        lib.tracks.len(),
        2,
        "deleted and streaming rows are skipped"
    );
    let t = &lib.tracks[0];
    assert_eq!(t.tags.title.as_deref(), Some("Alpha"));
    assert_eq!(t.tags.artist.as_deref(), Some("The Artist"));
    assert_eq!(t.tags.album.as_deref(), Some("First Album"));
    assert_eq!(t.tags.album_artist.as_deref(), Some("Album Artist"));
    assert_eq!(t.tags.genre.as_deref(), Some("House"));
    assert_eq!(t.tags.label.as_deref(), Some("Some Label"));
    assert_eq!(t.tags.remixer.as_deref(), Some("Remix Guy"));
    assert_eq!(t.tags.composer.as_deref(), Some("Composer Ü"));
    assert_eq!(t.tags.comment.as_deref(), Some("Peak time"));
    assert_eq!(t.tags.year, Some(2020));
    assert_eq!(t.tags.track_no, Some(3));
    assert_eq!(t.bpm, Some(128.0));
    assert_eq!(t.rating, Some(4));
    assert_eq!(t.play_count, Some(7));
    assert_eq!(t.key.map(|k| k.to_camelot()).as_deref(), Some("8A"));
    assert_eq!(t.color.as_ref().map(|c| c.rgb), Some(Rgb(0xFF, 0x00, 0x00)));
    assert_eq!(
        t.color.as_ref().and_then(|c| c.name.as_deref()),
        Some("Red")
    );
    assert_eq!(t.file.duration_ms.map(|m| m.0), Some(240_000.0));
    assert_eq!(t.file.bitrate, Some(320));
    assert_eq!(t.file.sample_rate, Some(44100));
    assert_eq!(t.file.size, Some(9_600_000));
    assert_eq!(t.location.original, "C:/Music/Alpha.mp3");
    assert_eq!(
        t.source_ids.values().next().map(String::as_str),
        Some("100")
    );
    assert!(t.date_added.is_some());
    // Unmapped columns survive in extras.
    let cols = &t.extras["rekordbox-db.columns"];
    assert_eq!(cols["UUID"], json!("uuid-100"));
    assert_eq!(cols["FileType"], json!(1));
    assert_eq!(lib.source.app_version.as_deref(), Some("6.0.0"));

    let u = &lib.tracks[1];
    assert_eq!(u.tags.title.as_deref(), Some("Ünï Beta ☃"));
    assert_eq!(u.bpm, None);
    assert_eq!(u.color, None);
    assert!(u.grid.is_none() && u.cues.is_empty());
}

#[test]
fn cues_are_mapped() {
    let lib = Fx::new(true).read();
    let t = &lib.tracks[0];
    let cues = &t.cues;
    assert_eq!(
        cues.len(),
        5,
        "unknown kind 99 and the deleted row are not cues"
    );
    // Sorted by position: memory 1000.25 (CueMicrosec), A 2000, loop E 4000-6000, active loop, P.
    let mem = &cues[0];
    assert_eq!((mem.kind, mem.slot), (CueKind::Cue, None));
    assert!(
        (mem.start.0 - 1000.25).abs() < 1e-9,
        "uses CueMicrosec when consistent"
    );
    assert_eq!(mem.name.as_deref(), Some("Intro"));
    assert_eq!(
        mem.color,
        Some(Rgb(0xFF, 0x00, 0x00)),
        "memory colour 1 = red"
    );
    let a = &cues[1];
    assert_eq!(a.slot, Some(0));
    assert_eq!(a.start.0, 2000.0);
    assert_eq!(a.color, Some(Rgb(230, 40, 40)), "ColorTableIndex 42 = 0x2a");
    let e = &cues[2];
    assert_eq!((e.kind, e.slot), (CueKind::Loop, Some(4)));
    assert_eq!((e.start.0, e.end.map(|m| m.0)), (4000.0, Some(6000.0)));
    assert!(!e.active_loop);
    let active = &cues[3];
    assert_eq!((active.kind, active.slot), (CueKind::Loop, None));
    assert!(active.active_loop);
    assert_eq!(
        active.color,
        Some(Rgb(0xFF, 0xFF, 0x00)),
        "memory colour 3 = yellow"
    );
    assert_eq!(cues[4].slot, Some(15), "kind 17 = hot cue P");
    let unmapped = t.extras["rekordbox-db.unmapped_cues"].as_array().unwrap();
    assert_eq!(unmapped.len(), 1);
    assert_eq!(unmapped[0]["Kind"], json!(99));
}

#[test]
fn beat_grid_comes_from_anlz() {
    let lib = Fx::new(true).read();
    let g = lib.tracks[0].grid.as_ref().expect("grid");
    assert_eq!(g.markers.len(), 2, "tempo change = second marker");
    assert_eq!(
        (
            g.markers[0].pos.0,
            g.markers[0].bpm,
            g.markers[0].beat_in_bar
        ),
        (1000.0, 128.0, 1)
    );
    assert_eq!((g.markers[1].bpm, g.markers[1].beat_in_bar), (130.0, 1));
    assert!((g.markers[1].pos.0 - (1000.0 + 8.0 * 468.75)).abs() <= 1.0);
    // The second track has no analysis path.
    assert!(lib.tracks[1].grid.is_none());
}

#[test]
fn missing_anlz_is_a_warning_not_an_error() {
    let fx = Fx::with(true, "", false);
    let lib = fx.read();
    assert_eq!(lib.tracks.len(), 2);
    assert!(lib.tracks[0].grid.is_none());
    let w = warnings(&lib).join("\n");
    assert!(w.contains("no readable analysis file"), "{w}");
    assert!(w.contains("audio files not found"), "{w}");
}

#[test]
fn pcob_cues_are_the_fallback_when_the_database_has_none() {
    let fx = Fx::with(false, "", true);
    // Give track 101 an analysis file with PCOB cues and remove nothing else.
    let rel = "share/PIONEER/USBANLZ/002/ef01/ANLZ0000.DAT";
    let p = fx.dir.path().join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(
        &p,
        anlz::build(
            &[
                BeatEntry {
                    beat: 1,
                    tempo: 12000,
                    time_ms: 250,
                },
                BeatEntry {
                    beat: 2,
                    tempo: 12000,
                    time_ms: 750,
                },
            ],
            &[
                CueEntry {
                    hot_cue: 0,
                    is_loop: false,
                    start_ms: 3000,
                    end_ms: None,
                },
                CueEntry {
                    hot_cue: 2,
                    is_loop: true,
                    start_ms: 5000,
                    end_ms: Some(7000),
                },
            ],
        ),
    )
    .unwrap();
    let c = Connection::open(&fx.db).unwrap();
    c.execute(
        "UPDATE djmdContent SET AnalysisDataPath = '/PIONEER/USBANLZ/002/ef01/ANLZ0000.DAT' WHERE ID = '101'",
        [],
    )
    .unwrap();
    drop(c);
    let lib = fx.read();
    let t = &lib.tracks[1];
    assert_eq!(t.cues.len(), 2);
    assert_eq!((t.cues[0].slot, t.cues[0].start.0), (None, 3000.0));
    assert_eq!((t.cues[1].kind, t.cues[1].slot), (CueKind::Loop, Some(1)));
    assert_eq!(t.cues[1].end.map(|m| m.0), Some(7000.0));
    assert_eq!(t.grid.as_ref().unwrap().markers[0].bpm, 120.0);
}

#[test]
fn playlists_tree_order_and_entries() {
    let lib = Fx::new(true).read();
    let names: Vec<&str> = lib.playlists.iter().map(Node::name).collect();
    assert_eq!(
        names,
        ["Sets", "Top ☆ 40", "House", "Tagged", "Empty"],
        "deleted playlist skipped, Seq order"
    );
    let Node::Folder {
        children,
        source_ids,
        ..
    } = &lib.playlists[0]
    else {
        panic!("Sets is a folder")
    };
    assert_eq!(source_ids.values().next().map(String::as_str), Some("1"));
    let warm = &children[0];
    assert_eq!(warm.name(), "Warm-up");
    // TrackNo order, duplicate kept, deleted entry dropped.
    let ids: Vec<u32> = warm.track_ids().iter().map(|t| t.0).collect();
    assert_eq!(ids, [0, 1, 0]);
    assert!(
        warm.extras().get("rekordbox-db.columns").is_some(),
        "ImagePath kept"
    );
    // Entry for the deleted track is skipped; the other stays.
    assert_eq!(lib.playlists[1].track_ids().len(), 1);
    assert!(lib.playlists[4].track_ids().is_empty());
    assert!(warnings(&lib)
        .iter()
        .any(|w| w.contains("missing or deleted")));
    assert!(lib.validate().is_empty(), "{:?}", lib.validate());
}

#[test]
fn smart_playlists_keep_native_rules_and_materialize() {
    let lib = Fx::new(true).read();
    let Node::Smart {
        rules,
        materialized,
        ..
    } = &lib.playlists[2]
    else {
        panic!("House is smart")
    };
    assert!(rules
        .native
        .as_ref()
        .unwrap()
        .1
        .contains("PropertyName=\"genre\""));
    let rs = rules.canonical.as_ref().expect("genre rule is translated");
    assert!(rs.match_all);
    assert_eq!(materialized.iter().map(|t| t.0).collect::<Vec<_>>(), [0]);
    let Node::Smart {
        rules,
        materialized,
        extras,
        ..
    } = &lib.playlists[3]
    else {
        panic!("Tagged is smart")
    };
    assert!(rules.canonical.is_none(), "myTag is not translated");
    assert!(rules.native.is_some());
    assert!(materialized.is_empty());
    assert!(extras.contains_key("rekordbox-db.smart_note"));
}

#[test]
fn read_options_filter_and_unreferenced() {
    let fx = Fx::new(false);
    let lib = fx.read_with(&ReadOptions {
        playlists_filter: vec!["Sets/Warm-up".into()],
        ..ReadOptions::default()
    });
    assert_eq!(lib.playlists.len(), 1);
    assert_eq!(lib.playlists[0].name(), "Sets");
    let lib = fx.read_with(&ReadOptions {
        playlists_filter: vec!["Empty".into()],
        include_unreferenced_tracks: false,
        ..ReadOptions::default()
    });
    assert!(lib.tracks.is_empty());
    assert!(lib.validate().is_empty());
}

#[test]
fn reading_never_modifies_the_original() {
    for enc in [true, false] {
        let fx = Fx::new(enc);
        let before = std::fs::read(&fx.db).unwrap();
        let _ = fx.read();
        assert_eq!(std::fs::read(&fx.db).unwrap(), before);
        let leftovers: Vec<_> = std::fs::read_dir(fx.dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            leftovers.iter().all(|n| n == "master.db" || n == "share"),
            "{leftovers:?}"
        );
    }
}

#[test]
fn directory_location_and_errors() {
    let fx = Fx::new(true);
    let lib = db_format()
        .read(&Location::directory(fx.dir.path()), &ReadOptions::default())
        .unwrap();
    assert_eq!(lib.tracks.len(), 2);

    let missing = db_format().read(
        &Location::file(fx.dir.path().join("nope.db")),
        &ReadOptions::default(),
    );
    assert!(matches!(missing, Err(TruelibError::NotFound(_))));

    let junk = fx.dir.path().join("junk.db");
    std::fs::write(&junk, vec![0x42u8; 8192]).unwrap();
    assert!(matches!(
        db_format().read(&Location::file(&junk), &ReadOptions::default()),
        Err(TruelibError::Sqlite(_))
    ));

    let other = fx.dir.path().join("other.db");
    let c = Connection::open(&other).unwrap();
    c.execute_batch("CREATE TABLE x(a);").unwrap();
    drop(c);
    assert!(matches!(
        db_format().read(&Location::file(&other), &ReadOptions::default()),
        Err(TruelibError::Sqlite(_))
    ));
}

#[test]
fn empty_library_reads() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("master.db");
    let c = Connection::open(&db).unwrap();
    c.execute_batch("CREATE TABLE djmdContent(ID TEXT, FolderPath TEXT);")
        .unwrap();
    drop(c);
    let lib = db_format()
        .read(&Location::file(&db), &ReadOptions::default())
        .unwrap();
    assert!(lib.tracks.is_empty() && lib.playlists.is_empty());
}

#[test]
fn capabilities_and_experimental_refusal() {
    let f = db_format();
    let caps = f.capabilities();
    assert!(caps.read && caps.write && caps.requires_app_closed);
    assert!(caps.smart_playlists && caps.folders);
    let fx = Fx::new(true);
    let r = f.write(
        &Library::default(),
        &Location::file(&fx.db),
        &WriteOptions {
            mode: WriteMode::Upsert,
            ..WriteOptions::default()
        },
    );
    // Writing needs `experimental`; details in tests/db_write.rs.
    assert!(matches!(r, Err(TruelibError::Other(_))));
}

// ---- write-ahead log (T16b) ------------------------------------------------------------

const WAL_SALTS: [u8; 8] = [1, 2, 3, 4, 5, 6, 7, 8];
const WAL_PAGE: usize = 4096;
const WAL_FRAME: usize = 24 + WAL_PAGE;
const WAL_SQL: &str = "INSERT INTO djmdContent (ID, FolderPath, FileNameL, Title, FileType, UUID, \
    rb_local_deleted) VALUES ('200', 'C:/Music/WalOnly.mp3', 'WalOnly.mp3', 'Only In The WAL', \
    1, 'uuid-200', 0);";

/// Hand-built `-wal` for the encrypted fixture: one committed transaction that adds the row
/// of [`WAL_SQL`]. Frame payloads are the encrypted pages of the edited database (same salt,
/// so the per-page HMAC matches); frame header = page number, commit size, salts, checksum.
fn wal_bytes(fx: &Fx) -> Vec<u8> {
    use rb_exp::sqlcipher::{decrypt_database_with_wal, encrypt_database, REKORDBOX_PASSPHRASE};
    let d = fx.dir.path();
    let (p1, p2, e2) = (d.join("v1.plain"), d.join("v2.plain"), d.join("v2.enc"));
    decrypt_database_with_wal(&fx.db, None, &p1, REKORDBOX_PASSPHRASE).unwrap();
    std::fs::copy(&p1, &p2).unwrap();
    let c = Connection::open(&p2).unwrap();
    c.execute_batch(WAL_SQL).unwrap();
    c.close().map_err(|(_, e)| e).unwrap();
    encrypt_database(&p2, &e2, REKORDBOX_PASSPHRASE, [7u8; 16]).unwrap();
    let (v1, v2, enc2) = (
        std::fs::read(&p1).unwrap(),
        std::fs::read(&p2).unwrap(),
        std::fs::read(&e2).unwrap(),
    );
    for p in [&p1, &p2, &e2] {
        std::fs::remove_file(p).unwrap();
    }
    let pages = v2.len() / WAL_PAGE;
    let range = |p: usize| (p - 1) * WAL_PAGE..p * WAL_PAGE;
    let changed: Vec<usize> = (1..=pages)
        .filter(|&p| v1.get(range(p)) != Some(&v2[range(p)]))
        .collect();
    assert!(changed.len() >= 2, "a row insert touches several pages");
    let mut wal = Vec::new();
    wal.extend_from_slice(&0x377f_0682u32.to_be_bytes());
    wal.extend_from_slice(&3_007_000u32.to_be_bytes());
    wal.extend_from_slice(&(WAL_PAGE as u32).to_be_bytes());
    wal.extend_from_slice(&0u32.to_be_bytes());
    wal.extend_from_slice(&WAL_SALTS);
    wal.extend_from_slice(&[0u8; 8]);
    for (i, &p) in changed.iter().enumerate() {
        let commit = if i + 1 == changed.len() {
            pages as u32
        } else {
            0
        };
        wal.extend_from_slice(&(p as u32).to_be_bytes());
        wal.extend_from_slice(&commit.to_be_bytes());
        wal.extend_from_slice(&WAL_SALTS);
        wal.extend_from_slice(&[0u8; 8]);
        wal.extend_from_slice(&enc2[range(p)]);
    }
    wal
}

fn wal_path(fx: &Fx) -> PathBuf {
    PathBuf::from(format!("{}-wal", fx.db.display()))
}

#[test]
fn row_that_exists_only_in_the_wal_is_read() {
    let fx = Fx::with(true, "", false);
    let before = std::fs::read(&fx.db).unwrap();
    assert!(!fx
        .read()
        .tracks
        .iter()
        .any(|t| t.tags.title.as_deref() == Some("Only In The WAL")));
    let wal = wal_bytes(&fx);
    std::fs::write(wal_path(&fx), &wal).unwrap();

    let lib = fx.read();
    assert!(
        lib.tracks
            .iter()
            .any(|t| t.tags.title.as_deref() == Some("Only In The WAL")),
        "committed WAL frames must be visible"
    );
    assert_eq!(lib.tracks.len(), 3);
    assert!(
        warnings(&lib)
            .iter()
            .all(|w| !w.to_lowercase().contains("wal")),
        "a non-empty WAL is no longer a warning: {:?}",
        warnings(&lib)
    );
    // Read only: neither file was touched.
    assert_eq!(std::fs::read(&fx.db).unwrap(), before);
    assert_eq!(std::fs::read(wal_path(&fx)).unwrap(), wal);
}

#[test]
fn uncommitted_wal_tail_is_ignored() {
    let fx = Fx::with(true, "", false);
    let mut wal = wal_bytes(&fx);
    // Drop the commit frame: the transaction never committed.
    wal.truncate(wal.len() - WAL_FRAME);
    std::fs::write(wal_path(&fx), &wal).unwrap();
    assert_eq!(fx.read().tracks.len(), 2);
}

#[test]
fn damaged_wal_is_a_clear_error() {
    let fx = Fx::with(true, "", false);
    let mut wal = wal_bytes(&fx);
    wal[32 + 24 + 100] ^= 0xFF; // flip a byte in the first frame; a later frame commits
    std::fs::write(wal_path(&fx), &wal).unwrap();
    let err = db_format()
        .read(&Location::file(&fx.db), &ReadOptions::default())
        .expect_err("a damaged WAL must not be read half-way");
    let m = err.to_string();
    assert!(m.contains("damaged"), "{m}");
    assert!(
        m.to_lowercase().contains("close"),
        "tells the user to close rekordbox: {m}"
    );

    // Not a WAL at all.
    std::fs::write(wal_path(&fx), vec![0xABu8; 4096]).unwrap();
    let m = db_format()
        .read(&Location::file(&fx.db), &ReadOptions::default())
        .expect_err("garbage -wal")
        .to_string();
    assert!(m.to_lowercase().contains("close"), "{m}");
}
