//! The N x N matrix: see the crate docs. Regenerate `tests/matrix/RESULTS.md` with
//! `TRUELIB_BLESS=1 cargo test -p truelib-matrix-tests`.

use std::path::Path;
use std::sync::Mutex;

use truelib_matrix_tests::results::{failures, render, PairResult};
use truelib_matrix_tests::{registry, run_cli_pair, run_lib_pair, DESTS, SOURCES};

/// Causes of the known failures (keys of the last column of [`KNOWN_FAILURES`]); each is a
/// Request in `docs/plan/STATUS.md` (T26a hand-off) and appears in RESULTS.md.
const CAUSES: &[(&str, &str)] = &[
    (
        "dir-order",
        "CLI: writing several playlists to an m3u/pls/xspf directory exits 1. The pipeline's \
verification compares playlists in order, but a playlist directory is read back alphabetically \
(folders and playlists interleaved by name). Files are written correctly.",
    ),
    (
        "usb-paths",
        "CLI: writing rekordbox-usb always exits 1. The export copies audio to the stick, so \
every track path differs from the fitted library and verification reports every track missing.",
    ),
    (
        "serato-colour",
        "serato: cues written without a colour read back with the default #CC0000. `fit` leaves \
the colour unset, so the written and the intended library differ (virtualdj has cue colours; \
traktor has none, so only the pipeline, which compares under caps(D) alone, sees it).",
    ),
    (
        "foreign-smart",
        "`fit` keeps a smart playlist whose rules are native to another app (serato crate rules) \
when the target has smart playlists, but the target cannot write them and reads a plain/empty \
playlist back (STATUS open question 5).",
    ),
    (
        "vdj-drops-colour-and-smart",
        "virtualdj as target: memory cue / loop colours and foreign-native smart rules are not \
written back; the CLI additionally trips over alphabetical playlist order.",
    ),
    (
        "memcue-colour",
        "rekordbox-db writer does not store the colours of memory cues and loops (caps claim cue \
colours); lost on the second leg of the chain.",
    ),
    (
        "vdj-slash",
        "virtualdj writes a playlist named `Folder / Name` (fit flattening) to a file named with `_`, \
so the name changes on the way back.",
    ),
];

/// `(from, to, stage, cause)`: failing stages that are real defects. The test asserts this is
/// *exactly* the set of current failures, so a new failure and a silent fix both fail the
/// test (then update this list and regenerate RESULTS.md with `TRUELIB_BLESS=1`).
const KNOWN_FAILURES: &[(&str, &str, &str, &str)] = &[
    ("djuced", "m3u", "cli", "dir-order"),
    ("djuced", "pls", "cli", "dir-order"),
    ("djuced", "rekordbox-usb", "cli", "usb-paths"),
    ("djuced", "xspf", "cli", "dir-order"),
    ("itunes-xml", "m3u", "cli", "dir-order"),
    ("itunes-xml", "pls", "cli", "dir-order"),
    ("itunes-xml", "rekordbox-usb", "cli", "usb-paths"),
    ("itunes-xml", "xspf", "cli", "dir-order"),
    ("m3u", "rekordbox-usb", "cli", "usb-paths"),
    ("pls", "rekordbox-usb", "cli", "usb-paths"),
    ("rekordbox-db", "m3u", "cli", "dir-order"),
    ("rekordbox-db", "mixxx", "chain", "memcue-colour"),
    ("rekordbox-db", "pls", "cli", "dir-order"),
    ("rekordbox-db", "rekordbox-xml", "chain", "memcue-colour"),
    (
        "rekordbox-db",
        "virtualdj",
        "chain",
        "vdj-drops-colour-and-smart",
    ),
    (
        "rekordbox-db",
        "virtualdj",
        "cli",
        "vdj-drops-colour-and-smart",
    ),
    (
        "rekordbox-db",
        "virtualdj",
        "direct",
        "vdj-drops-colour-and-smart",
    ),
    ("rekordbox-db", "xspf", "cli", "dir-order"),
    ("rekordbox-xml", "m3u", "cli", "dir-order"),
    ("rekordbox-xml", "pls", "cli", "dir-order"),
    ("rekordbox-xml", "rekordbox-usb", "cli", "usb-paths"),
    ("rekordbox-xml", "xspf", "cli", "dir-order"),
    ("serato", "m3u", "cli", "dir-order"),
    ("serato", "pls", "cli", "dir-order"),
    ("serato", "rekordbox-db", "cli", "foreign-smart"),
    ("serato", "rekordbox-db", "direct", "foreign-smart"),
    ("serato", "virtualdj", "cli", "vdj-drops-colour-and-smart"),
    ("serato", "virtualdj", "direct", "foreign-smart"),
    ("serato", "xspf", "cli", "dir-order"),
    ("traktor", "m3u", "cli", "dir-order"),
    ("traktor", "pls", "cli", "dir-order"),
    ("traktor", "rekordbox-usb", "cli", "usb-paths"),
    ("traktor", "serato", "cli", "serato-colour"),
    ("traktor", "xspf", "cli", "dir-order"),
    ("virtualdj", "djay", "chain", "vdj-slash"),
    ("virtualdj", "djuced", "chain", "vdj-slash"),
    ("virtualdj", "m3u", "cli", "dir-order"),
    ("virtualdj", "mixxx", "chain", "vdj-slash"),
    ("virtualdj", "pls", "cli", "dir-order"),
    ("virtualdj", "rekordbox-usb", "cli", "usb-paths"),
    ("virtualdj", "serato", "chain", "serato-colour"),
    ("virtualdj", "serato", "cli", "serato-colour"),
    ("virtualdj", "serato", "direct", "serato-colour"),
    ("virtualdj", "xspf", "cli", "dir-order"),
    ("xspf", "rekordbox-usb", "cli", "usb-paths"),
];

#[test]
fn matrix_results_match_committed_file() {
    let reg = registry();
    let mut jobs: Vec<(&'static str, &'static str)> = Vec::new();
    for s in SOURCES {
        for d in DESTS {
            if s != d {
                jobs.push((s, d));
            }
        }
    }
    // Debug aid: `TRUELIB_MATRIX_PAIR=from,to` runs one pair and prints its result.
    let only = std::env::var("TRUELIB_MATRIX_PAIR").ok();
    if let Some(p) = &only {
        jobs.retain(|(s, d)| format!("{s},{d}") == *p);
    }
    let results: Mutex<Vec<PairResult>> = Mutex::new(Vec::new());
    let next = Mutex::new(0usize);
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(8));
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| loop {
                let i = {
                    let mut n = next.lock().unwrap();
                    let i = *n;
                    *n += 1;
                    i
                };
                let Some(&(s, d)) = jobs.get(i) else { break };
                let lib = run_lib_pair(&reg, s, d);
                let cli = run_cli_pair(s, d, lib.losses);
                results.lock().unwrap().push(PairResult { s, d, lib, cli });
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|r| (r.s, r.d));

    if only.is_some() {
        for r in &results {
            eprintln!("{} -> {}: {:#?} {:#?}", r.s, r.d, r.lib, r.cli);
        }
        return;
    }
    let doc = render(&results, KNOWN_FAILURES, CAUSES);
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/matrix/RESULTS.md");
    if std::env::var_os("TRUELIB_BLESS").is_some() {
        std::fs::write(&path, &doc).expect("write RESULTS.md");
    }

    let actual = failures(&results);
    let mut known: Vec<(String, String, String)> = KNOWN_FAILURES
        .iter()
        .map(|(s, d, st, _)| (s.to_string(), d.to_string(), st.to_string()))
        .collect();
    known.sort();
    assert_eq!(
        actual, known,
        "failing stages differ from KNOWN_FAILURES (new failure or silent fix); see RESULTS.md"
    );

    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    assert_eq!(
        committed.replace("\r\n", "\n"),
        doc,
        "tests/matrix/RESULTS.md is stale; regenerate with TRUELIB_BLESS=1 cargo test -p truelib-matrix-tests"
    );
}

/// Known defect (STATUS Request): several playlists into ONE m3u file. The writer merges them
/// (documented, `FieldUnsupported("multiple playlists in one file")`) but `fit` does not, so the
/// pipeline's verification fails and the CLI exits 1 although the file is written. When this is
/// fixed the assertion flips: update it to expect exit 2 (loss) and remove the Request.
#[test]
fn known_bug_several_playlists_into_one_m3u_file_fails_verification() {
    let src = truelib_matrix_tests::prepare_source("rekordbox-xml");
    let out = tempfile::tempdir().expect("tempdir");
    let backups = tempfile::tempdir().expect("tempdir");
    let target = out.path().join("all.m3u");
    let res = std::process::Command::new(truelib_matrix_tests::cli_binary())
        .env("TRUELIB_BACKUP_DIR", backups.path())
        .env("TRUELIB_FAKE_PROCESSES", "")
        .args(["convert", "--from"])
        .arg(format!("rekordbox-xml={}", src.loc.path.display()))
        .arg("--to")
        .arg(format!("m3u={}", target.display()))
        .output()
        .expect("spawn truelib");
    assert_eq!(
        res.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&res.stdout)
    );
    assert!(String::from_utf8_lossy(&res.stdout).contains("Verification found"));
}
