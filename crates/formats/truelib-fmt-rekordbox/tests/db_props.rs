//! Property test for the master.db writer: any library, fitted to rekordbox-db's
//! capabilities, written with Replace into a synthetic database and read back, matches.
#![allow(unsafe_code)] // SQLITE_FCNTL_RESERVE_BYTES in the fixture builder

use std::collections::HashSet;
use std::path::Path;

use proptest::prelude::*;
use rusqlite::Connection;
use truelib_core::model::arb::arb_library;
use truelib_core::model::{Library, Node};
use truelib_core::test_support::library_diffs_under;
use truelib_core::{CuePolicy, Format, Location, ReadOptions, WriteMode, WriteOptions};
use truelib_fmt_rekordbox::common::TRACK_COLORS;
use truelib_fmt_rekordbox::formats;
use truelib_transform::{fit, satisfies, FitPolicy};

fn db_format() -> Box<dyn Format> {
    formats()
        .into_iter()
        .find(|f| f.id().as_str() == "rekordbox-db")
        .expect("rekordbox-db is registered")
}

fn build(path: &Path) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/fixtures/synthetic/rekordbox-db");
    let c = Connection::open(path).unwrap();
    c.pragma_update(None, "page_size", 4096).unwrap();
    c.execute_batch("CREATE TABLE _t(a);").unwrap();
    let mut n: std::os::raw::c_int = 80;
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
    for f in ["master.sql", "master-sync.sql"] {
        c.execute_batch(&std::fs::read_to_string(dir.join(f)).unwrap())
            .unwrap();
    }
    c.close().map_err(|(_, e)| e).unwrap();
}

/// Playlist names must be unique per parent and non-empty: the writer matches by name.
fn names_ok(nodes: &[Node]) -> bool {
    let mut seen = HashSet::new();
    nodes.iter().all(|n| {
        let ok = !n.name().is_empty() && seen.insert(n.name().to_string());
        ok && match n {
            Node::Folder { children, .. } => names_ok(children),
            _ => true,
        }
    })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn fitted_library_survives_replace_and_read(lib in arb_library(4)) {
        let paths: HashSet<_> = lib.tracks.iter().map(|t| t.location.path.clone()).collect();
        prop_assume!(paths.len() == lib.tracks.len());
        prop_assume!(names_ok(&lib.playlists));
        let fmt = db_format();
        let caps = fmt.capabilities();
        let (mut fitted, _) = fit(&lib, caps, &FitPolicy::default());
        prop_assert!(satisfies(&fitted, caps));
        // Smart lists without rekordbox's own rules are written as plain playlists (reported
        // as SmartPlaylistMaterialized), so that is what must come back.
        materialize_foreign(&mut fitted.playlists);
        // Memory cues only have rekordbox's 8 track colours (`djmdCue.Color`); others are
        // dropped with a ColorApproximated loss.
        for t in &mut fitted.tracks {
            // `BPM` is stored x100 as an integer.
            t.bpm = t.bpm.map(|b| (b * 100.0).round() / 100.0);
            for c in t.cues.iter_mut().filter(|c| c.slot.is_none()) {
                if c.color.is_some_and(|rgb| !TRACK_COLORS.contains(&rgb)) {
                    c.color = None;
                }
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("master.db");
        build(&db);
        let opts = WriteOptions {
            mode: WriteMode::Replace,
            cue_policy: CuePolicy::Overwrite,
            experimental: true,
            ..WriteOptions::default()
        };
        let loc = Location::file(&db);
        fmt.write(&fitted, &loc, &opts).unwrap();
        let back = fmt.read(&loc, &ReadOptions::default()).unwrap();
        let diffs = library_diffs_under(caps, &fitted, &back);
        prop_assert!(diffs.is_empty(), "{}", diffs.join("\n"));

        // Writing the same library again changes nothing.
        let before = std::fs::read(&db).unwrap();
        let again = fmt.write(&back_as_input(&fitted), &loc, &opts).unwrap();
        prop_assert_eq!(again.tracks_written, 0, "{:?}", again);
        prop_assert_eq!(std::fs::read(&db).unwrap().len(), before.len());
    }
}

fn back_as_input(l: &Library) -> Library {
    l.clone()
}

fn materialize_foreign(nodes: &mut [Node]) {
    for n in nodes {
        match n {
            Node::Folder { children, .. } => materialize_foreign(children),
            Node::Smart {
                name,
                rules,
                materialized,
                source_ids,
                extras,
            } => {
                let native = rules.native.as_ref().is_some_and(|(f, x)| {
                    f.as_str() == "rekordbox-db"
                        && truelib_fmt_rekordbox::db::smart::parse(x).is_ok()
                });
                if !native {
                    let mut p = Node::playlist(name.clone(), materialized.clone());
                    *p.source_ids_mut() = source_ids.clone();
                    *p.extras_mut() = extras.clone();
                    *n = p;
                }
            }
            Node::Playlist { .. } => {}
        }
    }
}
