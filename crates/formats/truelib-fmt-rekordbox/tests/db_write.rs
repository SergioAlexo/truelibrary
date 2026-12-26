//! rekordbox master.db writer (T21, experimental): synthetic fixtures only, always on temp
//! copies. Plain SQLite copies are used for most tests (fast); one test runs the whole path
//! through SQLCipher.
#![allow(unsafe_code)] // SQLITE_FCNTL_RESERVE_BYTES in the fixture builder

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rusqlite::types::Value as Sql;
use rusqlite::Connection;
use tempfile::TempDir;
use truelib_core::model::{Cue, CueKind, Library, Ms, Node, Rgb, Track};
use truelib_core::{
    CuePolicy, Format, Location, LossKind, ReadOptions, TruelibError, WriteMode, WriteOptions,
    WriteReport,
};
use truelib_fmt_rekordbox::formats;
use truelib_paths::CanonicalPath;

fn db_format() -> Box<dyn Format> {
    formats()
        .into_iter()
        .find(|f| f.id().as_str() == "rekordbox-db")
        .expect("rekordbox-db is registered")
}

fn fixture_sql(name: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/fixtures/synthetic/rekordbox-db")
        .join(name);
    std::fs::read_to_string(p).expect("fixture SQL readable")
}

/// Plain SQLite with an 80-byte reserve per page, as SQLCipher files look once decrypted.
fn build_plain(path: &Path, sql: &[String]) {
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
    for s in sql {
        c.execute_batch(s).unwrap();
    }
    c.close().map_err(|(_, e)| e).unwrap();
}

struct Fx {
    dir: TempDir,
    db: PathBuf,
    encrypted: bool,
}

impl Fx {
    /// master.sql + master-sync.sql, plain SQLite.
    fn new() -> Fx {
        Fx::with(false, true, "")
    }

    fn with(encrypted: bool, sync: bool, extra_sql: &str) -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let mut sql = vec![fixture_sql("master.sql")];
        if sync {
            sql.push(fixture_sql("master-sync.sql"));
        }
        sql.push(extra_sql.to_string());
        let db = dir.path().join("master.db");
        if encrypted {
            let plain = dir.path().join("plain.tmp");
            build_plain(&plain, &sql);
            rb_exp::sqlcipher::encrypt_database(
                &plain,
                &db,
                rb_exp::sqlcipher::REKORDBOX_PASSPHRASE,
                [9u8; 16],
            )
            .unwrap();
            std::fs::remove_file(&plain).unwrap();
        } else {
            build_plain(&db, &sql);
        }
        Fx { dir, db, encrypted }
    }

    fn loc(&self) -> Location {
        Location::file(&self.db)
    }

    fn read(&self) -> Library {
        db_format()
            .read(&self.loc(), &ReadOptions::default())
            .expect("read succeeds")
    }

    fn write(&self, lib: &Library, mode: WriteMode, policy: CuePolicy) -> WriteReport {
        self.try_write(lib, mode, policy).expect("write succeeds")
    }

    fn try_write(
        &self,
        lib: &Library,
        mode: WriteMode,
        policy: CuePolicy,
    ) -> Result<WriteReport, TruelibError> {
        db_format().write(&lib.clone(), &self.loc(), &opts(mode, policy))
    }

    /// Runs `f` on a plain view of the database.
    fn sql<T>(&self, f: impl FnOnce(&Connection) -> T) -> T {
        if self.encrypted {
            rb_exp::rekordbox::with_plain_db(&self.db, |c| Ok(f(c))).unwrap()
        } else {
            let copy = self.dir.path().join("view.db");
            std::fs::copy(&self.db, &copy).unwrap();
            let c = Connection::open(&copy).unwrap();
            let out = f(&c);
            drop(c);
            std::fs::remove_file(&copy).unwrap();
            out
        }
    }

    /// Every row of every table, as sorted strings.
    fn dump(&self) -> BTreeMap<String, Vec<String>> {
        self.sql(|c| {
            let tables: Vec<String> = c
                .prepare("SELECT name FROM sqlite_master WHERE type='table' ORDER BY name")
                .unwrap()
                .query_map([], |r| r.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect();
            let mut out = BTreeMap::new();
            for t in tables {
                let mut st = c.prepare(&format!("SELECT * FROM \"{t}\"")).unwrap();
                let n = st.column_count();
                let mut rows: Vec<String> = st
                    .query_map([], |r| {
                        Ok((0..n)
                            .map(|i| format!("{:?}", r.get::<_, Sql>(i).unwrap()))
                            .collect::<Vec<_>>()
                            .join("|"))
                    })
                    .unwrap()
                    .map(Result::unwrap)
                    .collect();
                rows.sort();
                out.insert(t, rows);
            }
            out
        })
    }

    fn count(&self, sql: &str) -> i64 {
        self.sql(|c| c.query_row(sql, [], |r| r.get(0)).unwrap())
    }

    fn leftovers(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }
}

fn opts(mode: WriteMode, policy: CuePolicy) -> WriteOptions {
    WriteOptions {
        mode,
        cue_policy: policy,
        experimental: true,
        format_options: [(
            "rekordbox-db.now".to_string(),
            "2030-01-02 03:04:05.678 +00:00".to_string(),
        )]
        .into_iter()
        .collect(),
        ..WriteOptions::default()
    }
}

fn track(path: &str, title: &str) -> Track {
    let mut t = Track::default();
    t.location.path = PathBuf::from(path);
    t.tags.title = Some(title.into());
    t
}

fn find<'a>(lib: &'a Library, path: &str) -> &'a Track {
    // The reader normalises `C:/x` to `C:\x`, which only Windows' `Path` treats as equal.
    let want = CanonicalPath::parse(path).unwrap().to_path_buf();
    lib.tracks
        .iter()
        .find(|t| t.location.path == want)
        .unwrap_or_else(|| panic!("track {path} not found"))
}

fn names(nodes: &[Node]) -> Vec<String> {
    nodes.iter().map(|n| n.name().to_string()).collect()
}

fn cue_at(ms: f64, slot: Option<u8>) -> Cue {
    let mut c = Cue::new(CueKind::Cue, Ms(ms));
    c.slot = slot;
    c
}

// ---------------------------------------------------------------------------------------

#[test]
fn capabilities() {
    let f = db_format();
    let c = f.capabilities();
    assert!(c.read && c.write && c.requires_app_closed);
    assert!(c.supports_write_mode(WriteMode::Upsert) && c.supports_write_mode(WriteMode::Replace));
    assert!(!c.supports_write_mode(WriteMode::Create));
}

#[test]
fn refuses_without_experimental_flag_and_leaves_the_file_alone() {
    let fx = Fx::new();
    let before = std::fs::read(&fx.db).unwrap();
    let mut o = opts(WriteMode::Upsert, CuePolicy::Overwrite);
    o.experimental = false;
    let r = db_format().write(&fx.read(), &fx.loc(), &o);
    let Err(TruelibError::Other(m)) = r else {
        panic!("expected a refusal")
    };
    assert!(
        m.contains("--experimental") && m.contains("rekordbox-xml"),
        "{m}"
    );
    assert_eq!(std::fs::read(&fx.db).unwrap(), before);
    assert_eq!(fx.leftovers(), ["master.db"]);
}

#[test]
fn refuses_create_mode() {
    let fx = Fx::new();
    let r = fx.try_write(&Library::default(), WriteMode::Create, CuePolicy::Overwrite);
    assert!(matches!(r, Err(TruelibError::Other(_))));
}

#[test]
fn refuses_unknown_versions_and_missing_version() {
    for (sql, found) in [
        ("UPDATE djmdProperty SET DBVersion = '5.9.1';", "5.9.1"),
        ("UPDATE djmdProperty SET DBVersion = '8.0.0';", "8.0.0"),
        ("DELETE FROM djmdProperty;", "unknown"),
    ] {
        let fx = Fx::with(false, true, sql);
        let before = std::fs::read(&fx.db).unwrap();
        let r = fx.try_write(&fx.read(), WriteMode::Upsert, CuePolicy::Overwrite);
        match r {
            Err(TruelibError::UnsupportedVersion { found: f, .. }) => {
                assert!(f.contains(found), "{f}")
            }
            other => panic!("expected UnsupportedVersion for {found}, got {other:?}"),
        }
        assert_eq!(std::fs::read(&fx.db).unwrap(), before);
    }
}

#[test]
fn accepts_version_7() {
    let fx = Fx::with(false, true, "UPDATE djmdProperty SET DBVersion = '7.0.3';");
    fx.write(&fx.read(), WriteMode::Upsert, CuePolicy::Overwrite);
}

#[test]
fn refuses_when_a_wal_file_has_content() {
    let fx = Fx::new();
    std::fs::write(format!("{}-wal", fx.db.display()), b"pending").unwrap();
    let before = std::fs::read(&fx.db).unwrap();
    let r = fx.try_write(&fx.read(), WriteMode::Upsert, CuePolicy::Overwrite);
    assert!(matches!(r, Err(TruelibError::Other(m)) if m.contains("did not shut down")));
    assert_eq!(std::fs::read(&fx.db).unwrap(), before);
    // An empty -wal is fine.
    std::fs::write(format!("{}-wal", fx.db.display()), b"").unwrap();
    fx.write(&fx.read(), WriteMode::Upsert, CuePolicy::Overwrite);
}

#[test]
fn dry_run_changes_nothing() {
    let fx = Fx::new();
    let before = std::fs::read(&fx.db).unwrap();
    let mut lib = fx.read();
    lib.add_track(track("C:/Music/New.mp3", "New"));
    let mut o = opts(WriteMode::Upsert, CuePolicy::Overwrite);
    o.dry_run = true;
    let r = db_format().write(&lib, &fx.loc(), &o).unwrap();
    assert_eq!(r.tracks_written, 1);
    assert!(r.files_written.is_empty());
    assert_eq!(std::fs::read(&fx.db).unwrap(), before);
    assert_eq!(fx.leftovers(), ["master.db"]);
}

#[test]
fn rewriting_what_was_read_changes_nothing() {
    let fx = Fx::new();
    let before = fx.dump();
    let lib = fx.read();
    let r = fx.write(&lib, WriteMode::Upsert, CuePolicy::Overwrite);
    assert_eq!(r.tracks_written, 0, "{r:?}");
    assert_eq!(r.playlists_written, 0, "{r:?}");
    assert_eq!(
        fx.dump(),
        before,
        "an unchanged library must not touch any row"
    );
    assert_eq!(fx.leftovers(), ["master.db"]);
}

#[test]
fn new_track_gets_rows_lookups_cues_and_bookkeeping() {
    let fx = Fx::new();
    let mut lib = fx.read();
    let mut t = track("C:/Music/Ünï New ☃.mp3", "New ☃ Track");
    t.tags.artist = Some("The Artist".into()); // existing a1
    t.tags.album = Some("Brand New Album".into());
    t.tags.album_artist = Some("Brand New Artist".into());
    t.tags.genre = Some("Drum & Bass".into());
    t.tags.label = Some("Some Label".into()); // existing l1
    t.tags.year = Some(2024);
    t.bpm = Some(174.0);
    t.rating = Some(3);
    t.key = truelib_core::model::Key::parse("Cm").ok();
    t.file.duration_ms = Some(Ms(200_400.0));
    t.file.size = Some(1234);
    t.file.sample_rate = Some(44100);
    t.file.bitrate = Some(256);
    let mut hot = cue_at(1500.0, Some(0));
    hot.name = Some("Drop".into());
    hot.color = Some(Rgb(230, 40, 40));
    let mut lp = Cue::new(CueKind::Loop, Ms(4000.0));
    lp.end = Some(Ms(6000.0));
    lp.slot = Some(4);
    let mut mem = cue_at(500.0, None);
    mem.color = Some(Rgb(0xFF, 0xFF, 0x00)); // yellow, TRACK_COLORS[3]
    mem.name = Some("Start".into());
    t.cues = vec![mem, hot, lp];
    let id = lib.add_track(t);
    let mut dup = Node::playlist("Fresh", vec![id, id]);
    dup.name_mut().push('!');
    lib.playlists.push(Node::folder("New Folder", vec![dup]));
    let r = fx.write(&lib, WriteMode::Upsert, CuePolicy::Overwrite);
    assert_eq!(r.tracks_written, 1, "{r:?}");
    assert_eq!(r.playlists_written, 1, "{r:?}");
    assert!(r.files_written.contains(&fx.db));

    let back = fx.read();
    assert_eq!(back.tracks.len(), 3);
    let n = find(&back, "C:/Music/Ünï New ☃.mp3");
    assert_eq!(n.tags.title.as_deref(), Some("New ☃ Track"));
    assert_eq!(n.tags.artist.as_deref(), Some("The Artist"));
    assert_eq!(n.tags.album.as_deref(), Some("Brand New Album"));
    assert_eq!(n.tags.album_artist.as_deref(), Some("Brand New Artist"));
    assert_eq!(n.tags.genre.as_deref(), Some("Drum & Bass"));
    assert_eq!(n.tags.label.as_deref(), Some("Some Label"));
    assert_eq!(n.tags.year, Some(2024));
    assert_eq!(n.bpm, Some(174.0));
    assert_eq!(n.rating, Some(3));
    assert_eq!(n.key.map(|k| k.to_camelot()).as_deref(), Some("5A"));
    assert_eq!(n.file.duration_ms.map(|m| m.0), Some(200_000.0));
    assert_eq!(n.cues.len(), 3);
    let hot = n.cues.iter().find(|c| c.slot == Some(0)).unwrap();
    assert_eq!(hot.start.0, 1500.0);
    assert_eq!(hot.name.as_deref(), Some("Drop"));
    assert_eq!(hot.color, Some(Rgb(230, 40, 40)));
    let lp = n.cues.iter().find(|c| c.slot == Some(4)).unwrap();
    assert_eq!((lp.start.0, lp.end.map(|m| m.0)), (4000.0, Some(6000.0)));
    assert_eq!(lp.kind, CueKind::Loop);
    let mem = n.cues.iter().find(|c| c.slot.is_none()).unwrap();
    assert_eq!(mem.color, Some(Rgb(0xFF, 0xFF, 0x00)));
    assert_eq!(mem.name.as_deref(), Some("Start"));
    assert_eq!(
        names(&back.playlists),
        ["Sets", "Top ☆ 40", "House", "Tagged", "Empty", "New Folder"]
    );
    let Node::Folder { children, .. } = back.playlists.last().unwrap() else {
        panic!("folder")
    };
    assert_eq!(names(children), ["Fresh!"]);
    assert_eq!(
        children[0].track_ids().len(),
        2,
        "duplicate entries are kept"
    );

    // Lookups are reused, not duplicated; new ones are created once.
    assert_eq!(
        fx.count("SELECT COUNT(*) FROM djmdArtist WHERE Name='The Artist'"),
        1
    );
    assert_eq!(
        fx.count("SELECT COUNT(*) FROM djmdLabel WHERE Name='Some Label'"),
        1
    );
    assert_eq!(
        fx.count("SELECT COUNT(*) FROM djmdGenre WHERE Name='Drum & Bass'"),
        1
    );
    assert_eq!(
        fx.count("SELECT COUNT(*) FROM djmdKey WHERE ScaleName='Cm'"),
        1
    );

    // Bookkeeping: every new row has a UUID, status 0, a distinct USN above the old counter,
    // and the counter equals the highest USN handed out.
    let max_usn = fx.count(
        "SELECT MAX(m) FROM (SELECT MAX(rb_local_usn) m FROM djmdContent UNION ALL SELECT MAX(rb_local_usn) FROM djmdCue \
         UNION ALL SELECT MAX(rb_local_usn) FROM djmdPlaylist UNION ALL SELECT MAX(rb_local_usn) FROM djmdSongPlaylist \
         UNION ALL SELECT MAX(rb_local_usn) FROM djmdArtist UNION ALL SELECT MAX(rb_local_usn) FROM djmdAlbum \
         UNION ALL SELECT MAX(rb_local_usn) FROM djmdGenre UNION ALL SELECT MAX(rb_local_usn) FROM djmdKey)",
    );
    assert_eq!(
        fx.count("SELECT int_1 FROM agentRegistry WHERE registry_id='localUpdateCount'"),
        max_usn
    );
    assert!(max_usn > 100);
    assert_eq!(
        fx.count("SELECT int_1 FROM agentRegistry WHERE registry_id='other'"),
        7
    );
    let new_rows = fx.count("SELECT COUNT(*) FROM djmdContent WHERE rb_local_usn > 100");
    assert_eq!(new_rows, 1);
    assert_eq!(
        fx.count("SELECT COUNT(*) FROM djmdContent WHERE rb_local_usn > 100 AND UUID IS NOT NULL AND UUID <> '' AND rb_data_status=0 AND rb_local_data_status=0 AND COALESCE(rb_local_deleted,0)=0 AND created_at = '2030-01-02 03:04:05.678 +00:00' AND updated_at = created_at AND usn IS NULL"),
        1
    );
    for table in [
        "djmdCue",
        "djmdPlaylist",
        "djmdSongPlaylist",
        "djmdArtist",
        "djmdAlbum",
        "djmdGenre",
        "djmdKey",
    ] {
        assert_eq!(
            fx.count(&format!("SELECT COUNT(*) FROM {table} WHERE rb_local_usn > 100 AND (UUID IS NULL OR UUID = '')")),
            0,
            "{table}"
        );
        assert_eq!(
            fx.count(&format!("SELECT COUNT(*) FROM (SELECT rb_local_usn FROM {table} WHERE rb_local_usn > 100 GROUP BY rb_local_usn HAVING COUNT(*) > 1)")),
            0,
            "{table}: USNs are distinct"
        );
    }
    // Cue rows point at the content row and carry its UUID.
    assert_eq!(
        fx.count("SELECT COUNT(*) FROM djmdCue c JOIN djmdContent t ON t.ID=c.ContentID WHERE c.rb_local_usn > 100 AND c.ContentUUID = t.UUID"),
        3
    );
    // Folder and playlist structure.
    assert_eq!(
        fx.count("SELECT COUNT(*) FROM djmdPlaylist f JOIN djmdPlaylist p ON p.ParentID = f.ID WHERE f.Name='New Folder' AND f.Attribute=1 AND f.ParentID='root' AND p.Name='Fresh!' AND p.Attribute=0"),
        1
    );
    assert_eq!(fx.count("SELECT COUNT(*) FROM djmdSongPlaylist s JOIN djmdPlaylist p ON p.ID=s.PlaylistID WHERE p.Name='Fresh!' AND s.TrackNo IN (1,2)"), 2);
}

#[test]
fn unrelated_rows_are_untouched() {
    let fx = Fx::new();
    let before = fx.dump();
    let mut lib = Library::default();
    let id = lib.add_track(track("C:/Music/Only.mp3", "Only"));
    lib.playlists.push(Node::playlist("Only list", vec![id]));
    fx.write(&lib, WriteMode::Upsert, CuePolicy::Overwrite);
    let after = fx.dump();
    for (table, rows) in &before {
        if table == "agentRegistry" {
            continue; // the USN counter moves
        }
        for r in rows {
            assert!(
                after[table].contains(r),
                "row of {table} changed or disappeared: {r}"
            );
        }
    }
    assert_eq!(after["djmdFoo"], before["djmdFoo"]);
    assert_eq!(after["djmdContent"].len(), before["djmdContent"].len() + 1);
}

#[test]
fn existing_track_is_matched_by_path_and_only_changed_fields_are_touched() {
    let fx = Fx::new();
    let mut lib = fx.read();
    let alpha = lib
        .tracks
        .iter()
        .position(|t| t.location.original == "C:/Music/Alpha.mp3")
        .unwrap();
    lib.tracks[alpha].tags.title = Some("Alpha (edit)".into());
    lib.tracks[alpha].tags.genre = Some("Techno".into()); // existing g2
    lib.tracks[alpha].rating = Some(5);
    lib.tracks[alpha].bpm = Some(140.0); // analysed track: BPM stays
    let r = fx.write(&lib, WriteMode::Upsert, CuePolicy::Skip);
    assert_eq!(r.tracks_written, 1, "{r:?}");
    let back = fx.read();
    let a = find(&back, "C:/Music/Alpha.mp3");
    assert_eq!(a.tags.title.as_deref(), Some("Alpha (edit)"));
    assert_eq!(a.tags.genre.as_deref(), Some("Techno"));
    assert_eq!(a.rating, Some(5));
    assert_eq!(
        a.bpm,
        Some(128.0),
        "BPM of analysed tracks belongs to the ANLZ grid"
    );
    assert_eq!(
        fx.count("SELECT COUNT(*) FROM djmdContent"),
        4,
        "no new row"
    );
    assert_eq!(
        fx.count("SELECT COUNT(*) FROM djmdGenre"),
        2,
        "genre reused"
    );
    assert_eq!(
        fx.count("SELECT rb_local_usn FROM djmdContent WHERE ID='100'"),
        101
    );
    assert_eq!(
        fx.count("SELECT COUNT(*) FROM djmdContent WHERE ID='101' AND rb_local_usn IS NULL"),
        1
    );
    // Unknown column survives.
    assert_eq!(
        fx.count(
            "SELECT COUNT(*) FROM djmdContent WHERE ID='100' AND UUID='uuid-100' AND FileType=1"
        ),
        1
    );
}

#[test]
fn cue_policies() {
    let base = |fx: &Fx| {
        let mut lib = fx.read();
        let i = lib
            .tracks
            .iter()
            .position(|t| t.location.original == "C:/Music/Alpha.mp3")
            .unwrap();
        lib.tracks[i].cues = vec![
            cue_at(1234.0, Some(0)),   // A: exists (c2 at 2000)
            cue_at(30_000.0, Some(1)), // B: free
            cue_at(40_000.0, None),    // memory
        ];
        (lib, i)
    };
    let live = |fx: &Fx| {
        fx.count(
            "SELECT COUNT(*) FROM djmdCue WHERE ContentID='100' AND COALESCE(rb_local_deleted,0)=0",
        )
    };

    // Skip: nothing changes.
    let fx = Fx::new();
    let before = fx.dump();
    let (lib, _) = base(&fx);
    fx.write(&lib, WriteMode::Upsert, CuePolicy::Skip);
    assert_eq!(fx.dump()["djmdCue"], before["djmdCue"]);

    // FillEmpty: B is added, A is kept, memory cues exist already so none are added.
    let fx = Fx::new();
    let (lib, _) = base(&fx);
    let n = live(&fx);
    fx.write(&lib, WriteMode::Upsert, CuePolicy::FillEmpty);
    assert_eq!(live(&fx), n + 1);
    let back = fx.read();
    let a = find(&back, "C:/Music/Alpha.mp3");
    assert!(
        a.cues
            .iter()
            .any(|c| c.slot == Some(0) && c.start.0 == 2000.0),
        "A kept"
    );
    assert!(
        a.cues
            .iter()
            .any(|c| c.slot == Some(1) && c.start.0 == 30_000.0),
        "B added"
    );
    assert!(!a.cues.iter().any(|c| c.start.0 == 40_000.0));

    // Overwrite: mapped cues replaced (soft-deleted, not removed), the unknown kind 99 stays.
    let fx = Fx::new();
    let (lib, _) = base(&fx);
    fx.write(&lib, WriteMode::Upsert, CuePolicy::Overwrite);
    let back = fx.read();
    let a = find(&back, "C:/Music/Alpha.mp3");
    assert_eq!(a.cues.len(), 3);
    assert!(a
        .cues
        .iter()
        .any(|c| c.slot == Some(0) && c.start.0 == 1234.0));
    assert_eq!(fx.count("SELECT COUNT(*) FROM djmdCue WHERE ID IN ('c1','c2','c3','c4','c7') AND rb_local_deleted=1"), 5);
    assert_eq!(
        fx.count("SELECT COUNT(*) FROM djmdCue WHERE ID='c5' AND COALESCE(rb_local_deleted,0)=0"),
        1
    );
    assert_eq!(fx.count("SELECT COUNT(*) FROM djmdCue"), 7 + 3);
    assert_eq!(
        a.extras
            .get("rekordbox-db.unmapped_cues")
            .map(|v| v.as_array().map(Vec::len)),
        Some(Some(1))
    );

    // A source track without cues does not wipe the target's cues.
    let fx = Fx::new();
    let (mut lib, i) = base(&fx);
    lib.tracks[i].cues.clear();
    fx.write(&lib, WriteMode::Upsert, CuePolicy::Overwrite);
    assert_eq!(fx.read().tracks[i].cues.len(), 5);
}

#[test]
fn upsert_playlists_only_adds_and_replace_replaces() {
    let fx = Fx::new();
    let mut lib = fx.read();
    let id = lib.add_track(track("C:/Music/Extra.mp3", "Extra"));
    // "Warm-up" lives in folder "Sets": append Extra.
    let Node::Folder { children, .. } = &mut lib.playlists[0] else {
        panic!()
    };
    let Node::Playlist { entries, .. } = &mut children[0] else {
        panic!()
    };
    entries.clear();
    entries.push(id);
    fx.write(&lib, WriteMode::Upsert, CuePolicy::Skip);
    assert_eq!(
        fx.count("SELECT COUNT(*) FROM djmdSongPlaylist WHERE PlaylistID='2' AND COALESCE(rb_local_deleted,0)=0"),
        4,
        "3 old entries kept + Extra"
    );
    assert_eq!(fx.count("SELECT MAX(TrackNo) FROM djmdSongPlaylist WHERE PlaylistID='2' AND COALESCE(rb_local_deleted,0)=0"), 4);
    // Second run adds nothing.
    let before = fx.dump();
    fx.write(&lib, WriteMode::Upsert, CuePolicy::Skip);
    assert_eq!(fx.dump(), before);

    // Replace: exactly the model's entries; other playlists/tracks are soft-deleted.
    fx.write(&lib, WriteMode::Replace, CuePolicy::Skip);
    let back = fx.read();
    let Node::Folder { children, .. } = &back.playlists[0] else {
        panic!()
    };
    assert_eq!(children[0].track_ids().len(), 1);
}

#[test]
fn replace_soft_deletes_what_the_source_lacks() {
    let fx = Fx::new();
    let mut lib = fx.read();
    // Keep only Alpha and the folder "Sets".
    let keep = lib
        .tracks
        .iter()
        .position(|t| t.location.original == "C:/Music/Alpha.mp3")
        .unwrap();
    let alpha = lib.tracks.swap_remove(keep);
    lib.tracks.clear();
    let mut lib2 = Library::default();
    let aid = lib2.add_track(alpha);
    lib2.playlists = vec![Node::folder(
        "Sets",
        vec![Node::playlist("Warm-up", vec![aid])],
    )];
    let rows_before = fx.dump();
    fx.write(&lib2, WriteMode::Replace, CuePolicy::Overwrite);

    let back = fx.read();
    assert_eq!(back.tracks.len(), 1);
    assert_eq!(names(&back.playlists), ["Sets"]);
    // Nothing was physically removed.
    let after = fx.dump();
    for t in ["djmdContent", "djmdCue", "djmdPlaylist", "djmdSongPlaylist"] {
        assert!(after[t].len() >= rows_before[t].len(), "{t}");
    }
    assert_eq!(
        fx.count("SELECT rb_local_deleted FROM djmdContent WHERE ID='101'"),
        1
    );
    assert_eq!(
        fx.count("SELECT rb_local_deleted FROM djmdPlaylist WHERE ID='3'"),
        1
    );
    assert_eq!(
        fx.count("SELECT rb_local_deleted FROM djmdPlaylist WHERE ID='4'"),
        1
    );
    // The deleted row of a track that had no usable path (streaming) stays as it was.
    assert_eq!(
        fx.count("SELECT COUNT(*) FROM djmdContent WHERE ID='103' AND rb_local_deleted=0"),
        1
    );
}

#[test]
fn smart_playlists_native_and_materialised() {
    let fx = Fx::new();
    let mut lib = fx.read();
    // Native (read from rekordbox): written as Attribute 4 with the new playlist id.
    let smart = lib
        .playlists
        .iter()
        .find(|n| n.name() == "House")
        .unwrap()
        .clone();
    let mut copy = smart.clone();
    *copy.name_mut() = "House copy".into();
    lib.playlists.push(copy);
    // Foreign smart list (no rekordbox rules): materialised as a plain playlist.
    let first = lib.tracks[0].id;
    let foreign = Node::smart(
        "Foreign",
        truelib_core::model::SmartRules {
            canonical: None,
            native: Some((truelib_core::model::FormatId::TRAKTOR, "<x/>".into())),
        },
        vec![first],
    );
    lib.playlists.push(foreign);
    let r = fx.write(&lib, WriteMode::Upsert, CuePolicy::Skip);
    assert!(r
        .losses
        .iter()
        .any(|l| l.kind == LossKind::SmartPlaylistMaterialized
            && l.playlist.as_deref() == Some("Foreign")));
    assert_eq!(fx.count("SELECT COUNT(*) FROM djmdPlaylist WHERE Name='House copy' AND Attribute=4 AND SmartList LIKE '%Id=\"' || ID || '\"%'"), 1);
    assert_eq!(fx.count("SELECT COUNT(*) FROM djmdPlaylist WHERE Name='Foreign' AND Attribute=0 AND SmartList IS NULL"), 1);
    let back = fx.read();
    assert!(matches!(
        back.playlists.iter().find(|n| n.name() == "House copy"),
        Some(Node::Smart { .. })
    ));
}

#[test]
fn losses_are_reported() {
    let fx = Fx::new();
    let mut lib = Library::default();
    let mut t = track("C:/Music/Loss.mp3", "Loss");
    t.tags.grouping = Some("g".into());
    t.cues = vec![
        cue_at(1000.0, Some(1)),
        cue_at(2000.0, Some(1)),  // same slot
        cue_at(3000.0, Some(40)), // no such slot
        {
            let mut c = cue_at(4000.0, Some(2));
            c.color = Some(Rgb(1, 2, 3));
            c
        },
        {
            let mut c = cue_at(5000.0, None);
            c.kind = CueKind::FadeIn;
            c
        },
    ];
    t.grid = Some(truelib_core::model::BeatGrid {
        markers: vec![truelib_core::model::GridMarker::new(Ms(0.0), 128.0, 1)],
    });
    t.color = Some(truelib_core::model::TrackColor {
        rgb: Rgb(10, 10, 10),
        name: None,
    });
    lib.add_track(t);
    lib.add_track(track("C:/Music/x.ogg", "Ogg"));
    lib.add_track(track("relative/path.mp3", "Relative"));
    let r = fx.write(&lib, WriteMode::Upsert, CuePolicy::Overwrite);
    let kinds: Vec<&LossKind> = r.losses.iter().map(|l| &l.kind).collect();
    assert_eq!(
        kinds
            .iter()
            .filter(|k| **k == &LossKind::HotCueDropped)
            .count(),
        2
    );
    assert!(kinds.contains(&&LossKind::ColorApproximated));
    assert!(kinds
        .iter()
        .any(|k| matches!(k, LossKind::CueKindConverted(_))));
    assert!(kinds
        .iter()
        .any(|k| matches!(k, LossKind::FieldUnsupported(f) if f == "grouping")));
    assert!(kinds
        .iter()
        .any(|k| matches!(k, LossKind::FieldUnsupported(f) if f == "beat grid")));
    assert_eq!(
        kinds
            .iter()
            .filter(|k| matches!(k, LossKind::TrackSkipped(_)))
            .count(),
        2
    );
    let back = fx.read();
    assert_eq!(back.tracks.len(), 3, "2 old + the mp3");
    assert_eq!(find(&back, "C:/Music/Loss.mp3").cues.len(), 3);
}

#[test]
fn required_unknown_column_aborts_without_touching_the_file() {
    let fx = Fx::with(
        false,
        true,
        "DROP TABLE djmdGenre; CREATE TABLE djmdGenre(ID TEXT PRIMARY KEY, Name TEXT, Mystery TEXT NOT NULL, rb_local_deleted INTEGER DEFAULT 0, UUID TEXT, usn INTEGER, rb_local_usn INTEGER, created_at TEXT, updated_at TEXT);",
    );
    let before = std::fs::read(&fx.db).unwrap();
    let mut lib = Library::default();
    let mut t = track("C:/Music/G.mp3", "G");
    t.tags.genre = Some("Brand new genre".into());
    lib.add_track(t);
    let r = fx.try_write(&lib, WriteMode::Upsert, CuePolicy::Overwrite);
    assert!(matches!(r, Err(TruelibError::Other(m)) if m.contains("Mystery")));
    assert_eq!(std::fs::read(&fx.db).unwrap(), before);
    assert_eq!(fx.leftovers(), ["master.db"]);
}

#[test]
fn counter_missing_is_refused_when_usn_columns_exist() {
    let fx = Fx::with(
        false,
        true,
        "DELETE FROM agentRegistry WHERE registry_id='localUpdateCount';",
    );
    let before = std::fs::read(&fx.db).unwrap();
    let r = fx.try_write(&fx.read(), WriteMode::Upsert, CuePolicy::Overwrite);
    assert!(matches!(r, Err(TruelibError::Other(m)) if m.contains("localUpdateCount")));
    assert_eq!(std::fs::read(&fx.db).unwrap(), before);
}

#[test]
fn works_on_a_schema_without_sync_columns() {
    let fx = Fx::with(false, false, "");
    let mut lib = fx.read();
    lib.add_track(track("C:/Music/Plain.flac", "Plain"));
    fx.write(&lib, WriteMode::Upsert, CuePolicy::Overwrite);
    assert_eq!(fx.read().tracks.len(), 3);
}

#[test]
fn encrypted_database_round_trip() {
    let fx = Fx::with(true, true, "");
    let mut lib = fx.read();
    let mut t = track("C:/Music/Enc ☃.mp3", "Enc");
    t.cues = vec![cue_at(1000.0, Some(0))];
    let id = lib.add_track(t);
    lib.playlists.push(Node::playlist("Enc list", vec![id]));
    let r = fx.write(&lib, WriteMode::Upsert, CuePolicy::Overwrite);
    assert_eq!(r.tracks_written, 1);
    // Still SQLCipher, not plain SQLite, and the leftovers are gone.
    let head = std::fs::read(&fx.db).unwrap();
    assert_ne!(&head[..16], b"SQLite format 3\0");
    assert_eq!(head.len() % 4096, 0);
    assert_eq!(fx.leftovers(), ["master.db"]);
    // The original salt is kept.
    assert_eq!(&head[..16], &[9u8; 16]);
    let back = fx.read();
    assert_eq!(back.tracks.len(), 3);
    assert_eq!(find(&back, "C:/Music/Enc ☃.mp3").cues.len(), 1);
    assert!(names(&back.playlists).contains(&"Enc list".to_string()));
}

#[test]
fn empty_library_upsert_is_a_no_op() {
    let fx = Fx::new();
    let before = fx.dump();
    let r = fx.write(&Library::default(), WriteMode::Upsert, CuePolicy::Overwrite);
    assert_eq!((r.tracks_written, r.playlists_written), (0, 0));
    assert_eq!(fx.dump(), before);
}

#[test]
fn very_long_and_unicode_names() {
    let fx = Fx::new();
    let mut lib = Library::default();
    let long = "Ж".repeat(600);
    let mut t = track("C:/Müsic/日本語/très long.mp3", &long);
    t.tags.artist = Some("Ça va ☃".into());
    t.cues = vec![{
        let mut c = cue_at(10.0, Some(0));
        c.name = Some("名前".repeat(100));
        c
    }];
    lib.add_track(t);
    fx.write(&lib, WriteMode::Upsert, CuePolicy::Overwrite);
    let back = fx.read();
    let n = find(&back, "C:/Müsic/日本語/très long.mp3");
    assert_eq!(n.tags.title.as_deref(), Some(long.as_str()));
    assert_eq!(n.cues[0].name.as_deref().map(str::len), Some(600));
}

#[test]
fn still_refuses_to_write_next_to_a_wal_with_committed_frames() {
    // T16b: reads replay the WAL, writes must not (rekordbox may still be running).
    let fx = Fx::with(true, true, "");
    let mut wal = Vec::new();
    wal.extend_from_slice(&0x377f_0682u32.to_be_bytes());
    wal.extend_from_slice(&3_007_000u32.to_be_bytes());
    wal.extend_from_slice(&4096u32.to_be_bytes());
    wal.extend_from_slice(&[0u8; 20]); // header with no frames: valid but non-empty
    std::fs::write(format!("{}-wal", fx.db.display()), &wal).unwrap();
    let before = std::fs::read(&fx.db).unwrap();
    let r = fx.try_write(&fx.read(), WriteMode::Upsert, CuePolicy::Overwrite);
    assert!(matches!(r, Err(TruelibError::Other(m)) if m.contains("Close rekordbox")));
    assert_eq!(std::fs::read(&fx.db).unwrap(), before);
}
