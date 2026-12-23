//! End-to-end tests: spawn the built `truelib` binary against synthetic fixtures copied into
//! temp dirs. Backups go to a temp dir (`TRUELIB_BACKUP_DIR`) and the process list is faked
//! (`TRUELIB_FAKE_PROCESSES`), so nothing depends on or touches the machine's real DJ setup.

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use predicates::prelude::*;
use tempfile::TempDir;
use truelib_core::test_support::fixture_copy;
use truelib_paths::{rekordbox, CanonicalPath};

/// A scratch world: resolved rekordbox fixture, audio dir, backup dir, output dir.
struct World {
    _audio: TempDir,
    _fixture: TempDir,
    work: TempDir,
    audio_path: PathBuf,
    xml: PathBuf,
}

impl World {
    fn new() -> World {
        let audio = fixture_copy("audio");
        let fixture = fixture_copy("synthetic/rekordbox-xml");
        let xml = fixture.path().join("rekordbox.xml");
        let cp = CanonicalPath::from_path(audio.path()).expect("absolute temp dir");
        let url = rekordbox::encode(&cp);
        let url_path = url
            .strip_prefix("file://localhost")
            .expect("localhost URL")
            .to_string();
        let text = fs::read_to_string(&xml).expect("fixture readable");
        fs::write(&xml, text.replace("{{FIXTURE_AUDIO_URL}}", &url_path)).expect("write fixture");
        World {
            audio_path: audio.path().to_path_buf(),
            _audio: audio,
            _fixture: fixture,
            work: tempfile::tempdir().expect("tempdir"),
            xml,
        }
    }

    fn backups(&self) -> PathBuf {
        self.work.path().join("backups")
    }

    fn out(&self, name: &str) -> PathBuf {
        self.work.path().join(name)
    }

    fn cmd(&self) -> Command {
        let mut c = Command::cargo_bin("truelib").expect("binary built");
        c.env("TRUELIB_BACKUP_DIR", self.backups())
            .env("TRUELIB_FAKE_PROCESSES", "")
            .env("NO_COLOR", "1");
        c
    }

    fn from(&self) -> String {
        format!("rekordbox-xml={}", self.xml.display())
    }
}

fn to(fmt: &str, p: &Path) -> String {
    format!("{fmt}={}", p.display())
}

fn stdout_json(mut cmd: Command) -> serde_json::Value {
    let out = cmd.output().expect("run");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("stdout is JSON")
}

#[test]
fn formats_lists_every_registered_format() {
    let w = World::new();
    w.cmd()
        .arg("formats")
        .assert()
        .success()
        .stdout(predicate::str::contains("rekordbox-xml"))
        .stdout(predicate::str::contains("traktor"))
        .stdout(predicate::str::contains("m3u"));
    let v = stdout_json({
        let mut c = w.cmd();
        c.args(["--json", "formats"]);
        c
    });
    let ids: Vec<&str> = v
        .as_array()
        .expect("array")
        .iter()
        .map(|f| f["id"].as_str().expect("id"))
        .collect();
    for id in [
        "rekordbox-xml",
        "traktor",
        "virtualdj",
        "mixxx",
        "engine",
        "m3u",
        "pls",
    ] {
        assert!(ids.contains(&id), "{id} missing from {ids:?}");
    }
}

#[test]
fn help_snapshots() {
    let w = World::new();
    for args in [
        vec!["--help"],
        vec!["convert", "--help"],
        vec!["backup", "--help"],
    ] {
        let out = w.cmd().args(&args).output().expect("run");
        assert!(out.status.success());
        let name = format!("help_{}", args.join("_").replace('-', ""));
        insta::assert_snapshot!(name, String::from_utf8(out.stdout).expect("utf8"));
    }
}

#[test]
fn unknown_format_is_exit_1_with_hint() {
    let w = World::new();
    w.cmd()
        .args(["validate", "--from", "nope=x"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("unknown format"))
        .stderr(predicate::str::contains("rekordbox-xml"));
}

#[test]
fn inspect_and_validate() {
    let w = World::new();
    w.cmd()
        .args(["inspect", "--from", &w.from()])
        .assert()
        .success()
        .stdout(predicate::str::contains("tracks:     3"))
        .stdout(predicate::str::contains("Playlist B"));
    w.cmd()
        .args(["inspect", "--from", &w.from(), "--track", "tokyo"])
        .assert()
        .success();
    let v = stdout_json({
        let mut c = w.cmd();
        c.args(["--json", "inspect", "--from", &w.from()]);
        c
    });
    assert_eq!(v["tracks"].as_array().expect("tracks").len(), 3);
    w.cmd()
        .args(["validate", "--from", &w.from()])
        .assert()
        .success()
        .stdout(predicate::str::contains("OK"));
}

#[test]
fn convert_dry_run_writes_nothing() {
    let w = World::new();
    let target = w.out("collection.nml");
    w.cmd()
        .args([
            "convert",
            "--from",
            &w.from(),
            "--to",
            &to("traktor", &target),
            "--dry-run",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("Dry run"))
        .stdout(predicate::str::contains("Losses"));
    assert!(!target.exists());
    assert!(!w.backups().exists(), "a dry run takes no backup");
}

#[test]
fn convert_real_run_writes_verifies_and_reports() {
    let w = World::new();
    let target = w.out("collection.nml");
    let report = w.out("report.json");
    w.cmd()
        .args([
            "convert",
            "--from",
            &w.from(),
            "--to",
            &to("traktor", &target),
            "--report",
            report.to_str().expect("utf8"),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("Verified"))
        .stdout(predicate::str::contains("truelib backup restore"));
    assert!(target.is_file());
    let r: serde_json::Value =
        serde_json::from_slice(&fs::read(&report).expect("report")).expect("json");
    assert_eq!(r["source"], "rekordbox-xml");
    assert_eq!(r["targets"][0]["format"], "traktor");
    // The result reads back.
    w.cmd()
        .args(["validate", "--from", &to("traktor", &target)])
        .assert()
        .success();
}

#[test]
fn map_path_rewrites_track_paths() {
    let w = World::new();
    let other = w.out("music-elsewhere");
    fs::create_dir_all(&other).expect("mkdir");
    let target = w.out("out.m3u8");
    w.cmd()
        .args([
            "convert",
            "--from",
            &w.from(),
            "--to",
            &to("m3u", &target),
            "--playlist",
            "Playlist B",
            "--format-option",
            "absolute_paths=true",
            "--map-path",
            &format!("{}={}", w.audio_path.display(), other.display()),
        ])
        .assert()
        .success();
    let text = fs::read_to_string(&target).expect("m3u written");
    let other_name = other
        .file_name()
        .expect("name")
        .to_string_lossy()
        .into_owned();
    assert!(text.contains(&other_name), "{text}");
    let audio_name = w
        .audio_path
        .file_name()
        .expect("name")
        .to_string_lossy()
        .into_owned();
    assert!(!text.contains(&audio_name), "{text}");
}

#[test]
fn bad_map_path_and_fit_are_errors() {
    let w = World::new();
    let target = w.out("c.nml");
    for extra in [["--map-path", "no-equals"], ["--fit", "bogus=1"]] {
        w.cmd()
            .args([
                "convert",
                "--from",
                &w.from(),
                "--to",
                &to("traktor", &target),
                "--dry-run",
            ])
            .args(extra)
            .assert()
            .code(1);
    }
}

#[test]
fn strict_exits_2_when_data_is_lost() {
    let w = World::new();
    let target = w.out("collection.nml");
    w.cmd()
        .args([
            "convert",
            "--from",
            &w.from(),
            "--to",
            &to("traktor", &target),
            "--dry-run",
            "--strict",
        ])
        .assert()
        .code(2);
    // Same conversion without --strict is fine.
    w.cmd()
        .args([
            "convert",
            "--from",
            &w.from(),
            "--to",
            &to("traktor", &target),
            "--dry-run",
        ])
        .assert()
        .code(0);
}

#[test]
fn backup_list_and_restore_round_trip() {
    let w = World::new();
    let target = w.out("collection.nml");
    fs::write(&target, "ORIGINAL").expect("seed");
    w.cmd()
        .args([
            "convert",
            "--from",
            &w.from(),
            "--to",
            &to("traktor", &target),
        ])
        .assert()
        .success();
    assert_ne!(fs::read_to_string(&target).expect("read"), "ORIGINAL");

    let list = stdout_json({
        let mut c = w.cmd();
        c.args(["--json", "backup", "list"]);
        c
    });
    let id = list[0]["id"].as_str().expect("backup id").to_string();
    w.cmd()
        .args(["backup", "list"])
        .assert()
        .success()
        .stdout(predicate::str::contains(&id));

    // Not interactive, no --yes: never prompt, exit 4, nothing changed.
    w.cmd()
        .args(["backup", "restore", &id])
        .assert()
        .code(4)
        .stderr(predicate::str::contains("--yes"));
    assert_ne!(fs::read_to_string(&target).expect("read"), "ORIGINAL");

    w.cmd()
        .args(["backup", "restore", &id, "--yes"])
        .assert()
        .success();
    assert_eq!(fs::read_to_string(&target).expect("read"), "ORIGINAL");

    w.cmd()
        .args(["backup", "restore", "does-not-exist", "--yes"])
        .assert()
        .code(1);
}

fn first_process_name(w: &World, fmt: &str) -> String {
    let v = stdout_json({
        let mut c = w.cmd();
        c.args(["--json", "formats"]);
        c
    });
    v.as_array()
        .expect("array")
        .iter()
        .find(|f| f["id"] == fmt)
        .and_then(|f| f["capabilities"]["process_names"][0].as_str())
        .unwrap_or_else(|| panic!("{fmt} declares no process names"))
        .to_string()
}

#[test]
fn running_app_is_exit_3_unless_forced() {
    let w = World::new();
    let proc = first_process_name(&w, "traktor");
    let target = w.out("collection.nml");
    w.cmd()
        .env("TRUELIB_FAKE_PROCESSES", &proc)
        .args([
            "convert",
            "--from",
            &w.from(),
            "--to",
            &to("traktor", &target),
        ])
        .assert()
        .code(3)
        .stderr(predicate::str::contains("running"));
    assert!(!target.exists());
    w.cmd()
        .env("TRUELIB_FAKE_PROCESSES", &proc)
        .args([
            "convert",
            "--from",
            &w.from(),
            "--to",
            &to("traktor", &target),
            "--force",
        ])
        .assert()
        .success();
    // Restoring checks the app too.
    let id = stdout_json({
        let mut c = w.cmd();
        c.args(["--json", "backup", "list"]);
        c
    })[0]["id"]
        .as_str()
        .expect("id")
        .to_string();
    w.cmd()
        .env("TRUELIB_FAKE_PROCESSES", &proc)
        .args(["backup", "restore", &id, "--yes"])
        .assert()
        .code(3);
}

#[test]
fn audio_file_writers_need_yes_and_never_prompt_when_not_interactive() {
    let w = World::new();
    let v = stdout_json({
        let mut c = w.cmd();
        c.args(["--json", "formats"]);
        c
    });
    let Some(f) = v.as_array().expect("array").iter().find(|f| {
        f["capabilities"]["writes_audio_files"] == true && f["capabilities"]["write"] == true
    }) else {
        // No audio-file writer registered yet (serato lands with T15).
        return;
    };
    let id = f["id"].as_str().expect("id");
    let target = w.out("target");
    w.cmd()
        .args([
            "convert",
            "--experimental",
            "--from",
            &w.from(),
            "--to",
            &to(id, &target),
        ])
        .assert()
        .code(4)
        .stderr(predicate::str::contains("--yes"));
}

#[test]
fn matrix_markdown_matches_docs_capabilities() {
    let w = World::new();
    let out = w
        .cmd()
        .args(["matrix", "--markdown"])
        .output()
        .expect("run");
    assert!(out.status.success());
    let generated = String::from_utf8(out.stdout).expect("utf8");
    let doc = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/CAPABILITIES.md");
    if std::env::var_os("TRUELIB_BLESS").is_some() {
        fs::write(&doc, &generated).expect("write docs/CAPABILITIES.md");
    }
    let committed = fs::read_to_string(&doc).expect("docs/CAPABILITIES.md exists");
    // `--all-features` builds enable the experimental djay reader, which changes the matrix;
    // the committed document describes the default build.
    let formats = stdout_json({
        let mut c = w.cmd();
        c.args(["--json", "formats"]);
        c
    });
    let djay_readable = formats
        .as_array()
        .expect("array")
        .iter()
        .any(|f| f["id"] == "djay" && f["capabilities"]["read"] == true);
    if djay_readable {
        eprintln!("skipping the CAPABILITIES.md comparison: experimental features enabled");
        return;
    }
    assert_eq!(
        committed.replace("\r\n", "\n"),
        generated,
        "docs/CAPABILITIES.md is stale; regenerate with TRUELIB_BLESS=1 cargo test -p truelib-cli matrix_markdown"
    );
    assert!(generated.contains("✅") && generated.contains("⚠️"));
}

#[test]
fn matrix_json_and_text() {
    let w = World::new();
    let v = stdout_json({
        let mut c = w.cmd();
        c.args(["--json", "matrix"]);
        c
    });
    assert!(v
        .as_array()
        .expect("pairs")
        .iter()
        .any(|p| p["status"] == "lossy"));
    w.cmd()
        .arg("matrix")
        .assert()
        .success()
        .stdout(predicate::str::contains("lossy"));
}

#[test]
fn writer_notes_are_printed_and_in_json() {
    let w = World::new();
    let target = w.out("djuced.xml");
    w.cmd()
        .args([
            "convert",
            "--experimental",
            "--from",
            &w.from(),
            "--to",
            &to("djuced", &target),
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("note: "))
        .stdout(predicate::str::contains("Verified"));
    let target = w.out("djuced2.xml");
    let v = stdout_json({
        let mut c = w.cmd();
        c.args([
            "--json",
            "convert",
            "--experimental",
            "--from",
            &w.from(),
            "--to",
            &to("djuced", &target),
        ]);
        c
    });
    let notes = v["targets"][0]["notes"].as_array().expect("notes array");
    assert!(!notes.is_empty(), "{v}");
}

#[test]
fn non_ascii_m3u_is_written_as_m3u8_and_verifies() {
    let w = World::new();
    // The fixture's titles are non-ASCII, so the m3u writer must switch to .m3u8.
    let target = w.out("out.m3u");
    w.cmd()
        .args([
            "convert",
            "--from",
            &w.from(),
            "--to",
            &to("m3u", &target),
            "--playlist",
            "Playlist B",
            "--format-option",
            "absolute_paths=true",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("Verified"));
    assert!(!target.exists());
    assert!(w.out("out.m3u8").is_file());
}

#[test]
fn experimental_writers_need_the_flag_but_reads_are_never_gated() {
    let w = World::new();
    let db = w.out("mixxxdb.sqlite");
    let base = |w: &World| {
        let mut c = w.cmd();
        c.args(["convert", "--from", &w.from(), "--to", &to("mixxx", &db)]);
        c
    };
    // Refused without the flag: exit 4, names the flag, nothing written.
    base(&w)
        .assert()
        .code(4)
        .stderr(predicate::str::contains("--experimental"));
    assert!(!db.exists());
    // Accepted with it.
    base(&w).arg("--experimental").assert().success();
    assert!(db.is_file());
    // Reading the same format needs no flag.
    w.cmd()
        .args(["validate", "--from", &to("mixxx", &db)])
        .assert()
        .success();
    // Un-gated writers stay un-gated.
    let nml = w.out("c.nml");
    w.cmd()
        .args(["convert", "--from", &w.from(), "--to", &to("traktor", &nml)])
        .assert()
        .success();
}

#[test]
fn formats_marks_experimental_writers() {
    let w = World::new();
    let v = stdout_json({
        let mut c = w.cmd();
        c.args(["formats", "--json"]);
        c
    });
    let flag = |id: &str| {
        v.as_array()
            .expect("array")
            .iter()
            .find(|f| f["id"] == id)
            .map(|f| f["experimental"].as_bool().unwrap_or(false))
    };
    assert_eq!(flag("mixxx"), Some(true));
    assert_eq!(flag("traktor"), Some(false));
    assert_eq!(flag("rekordbox-xml"), Some(false));
}
