//! The N x N matrix: see the crate docs. Regenerate `tests/matrix/RESULTS.md` with
//! `TRUELIB_BLESS=1 cargo test -p truelib-matrix-tests`.

use std::path::Path;
use std::sync::Mutex;

use truelib_matrix_tests::results::{failures, render, PairResult};
use truelib_matrix_tests::{registry, run_cli_pair, run_lib_pair, DESTS, SOURCES};

/// Causes of the known failures (keys of the last column of [`KNOWN_FAILURES`]); each is a
/// Request in `docs/plan/STATUS.md` (T26a hand-off) and appears in RESULTS.md.
const CAUSES: &[(&str, &str)] = &[];

/// `(from, to, stage, cause)`: failing stages that are real defects. The test asserts this is
/// *exactly* the set of current failures, so a new failure and a silent fix both fail the
/// test (then update this list and regenerate RESULTS.md with `TRUELIB_BLESS=1`).
const KNOWN_FAILURES: &[(&str, &str, &str, &str)] = &[];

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

/// Several playlists into ONE m3u file are refused by the writer (merging would change the
/// library silently and could not be verified): the CLI exits 1 with a clear message and
/// writes nothing.
#[test]
fn several_playlists_into_one_m3u_file_are_refused_with_a_clear_error() {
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
    let stderr = String::from_utf8_lossy(&res.stderr);
    let stdout = String::from_utf8_lossy(&res.stdout);
    assert_eq!(res.status.code(), Some(1), "{stdout}{stderr}");
    assert!(
        format!("{stdout}{stderr}").contains("single file"),
        "{stdout}{stderr}"
    );
    assert!(!target.exists());
}
