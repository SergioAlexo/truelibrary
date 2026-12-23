//! Panic-safety smoke test (T28): every registered reader, pointed at a damaged file under
//! each name a DJ app uses, must return `Ok` or `Err`, never panic. Covers the text and
//! SQLite readers that the per-parser tests of the format crates do not reach (XML with
//! absurd nesting, garbage SQLite files, empty and binary files).

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;

use truelib_core::{Location, ReadOptions, Registry};

fn registry() -> Registry {
    let mut r = Registry::new(Vec::new());
    r.extend(truelib_fmt_rekordbox::formats());
    r.extend(truelib_fmt_traktor::formats());
    r.extend(truelib_fmt_serato::formats());
    r.extend(truelib_fmt_virtualdj::formats());
    r.extend(truelib_fmt_mixxx::formats());
    r.extend(truelib_fmt_engine::formats());
    r.extend(truelib_fmt_playlists::formats());
    r.extend(truelib_fmt_djay::formats());
    r.extend(truelib_fmt_djuced::formats());
    r.extend(truelib_fmt_misc::formats());
    r
}

fn noise(seed: u64, n: usize) -> Vec<u8> {
    let mut s = seed | 1;
    (0..n)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s as u8
        })
        .collect()
}

fn payloads() -> Vec<(&'static str, Vec<u8>)> {
    let deep = |n: usize, tag: &str| format!("<{tag}>").repeat(n).into_bytes();
    let mut sqlite_head = b"SQLite format 3\0".to_vec();
    sqlite_head.extend(noise(3, 2000));
    vec![
        ("empty", Vec::new()),
        ("noise", noise(1, 3000)),
        ("sqlite header + noise", sqlite_head),
        ("xml prolog only", b"<?xml version=\"1.0\"?>".to_vec()),
        ("deeply nested xml (unclosed)", deep(100_000, "a")),
        (
            "deeply nested NML",
            [
                b"<?xml version=\"1.0\"?><NML VERSION=\"19\"><COLLECTION ENTRIES=\"1\">".to_vec(),
                deep(50_000, "ENTRY"),
            ]
            .concat(),
        ),
        (
            "deeply nested rekordbox",
            [
                b"<DJ_PLAYLISTS Version=\"1.0.0\"><COLLECTION Entries=\"1\">".to_vec(),
                deep(50_000, "TRACK"),
            ]
            .concat(),
        ),
        (
            "deeply nested database.xml",
            [
                b"<VirtualDJ_Database Version=\"8\">".to_vec(),
                deep(50_000, "Song"),
            ]
            .concat(),
        ),
        (
            "huge numbers",
            b"<DJ_PLAYLISTS><COLLECTION Entries=\"99999999999\"/></DJ_PLAYLISTS>".to_vec(),
        ),
        (
            "m3u junk",
            b"#EXTM3U\n#EXTINF:99999999999999999999,\n\xff\xfe\x00\n".to_vec(),
        ),
    ]
}

const NAMES: &[&str] = &[
    "collection.nml",
    "database.xml",
    "rekordbox.xml",
    "master.db",
    "m.db",
    "mixxxdb.sqlite",
    "MediaLibrary.db",
    "DJUCED.db",
    "export.pdb",
    "database V2",
    "list.m3u",
    "list.m3u8",
    "list.pls",
    "list.xspf",
    "Library.xml",
    "folder.vdjfolder",
];

#[test]
fn readers_never_panic_on_damaged_files() {
    let registry = registry();
    let dir = tempfile::tempdir().unwrap();
    let mut panics = Vec::new();
    for (what, bytes) in payloads() {
        for name in NAMES {
            let path = dir.path().join(name);
            std::fs::write(&path, &bytes).unwrap();
            for fmt in registry.iter() {
                for loc in [Location::file(&path), Location::directory(dir.path())] {
                    let r = catch_unwind(AssertUnwindSafe(|| {
                        let _ = fmt.read(&loc, &ReadOptions::default());
                    }));
                    if r.is_err() {
                        panics.push(format!("{} reading {name} ({what})", fmt.id()));
                    }
                }
            }
            remove(&path);
        }
    }
    assert!(
        panics.is_empty(),
        "readers panicked:\n{}",
        panics.join("\n")
    );
}

fn remove(p: &Path) {
    let _ = std::fs::remove_file(p);
}
