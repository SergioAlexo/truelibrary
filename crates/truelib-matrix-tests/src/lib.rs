//! N x N cross-format matrix harness (the test is `tests/matrix.rs`).
//!
//! For every readable source format `S` with a synthetic fixture and every writable format
//! `D != S`: read `S`, `fit` to `D`, write `D` into a temp dir, read it back and compare
//! under `caps(D) ∩ caps(S)`; then the chain `S -> D -> S` and one run through the real
//! `truelib` binary. Everything works on temp copies of `tests/fixtures`.
//!
//! Owning task: T26 (see `docs/plan/tasks/`), part 2.

#![allow(clippy::too_many_lines)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use tempfile::TempDir;
use truelib_core::test_support::{fixture_copy, library_diffs_under};
use truelib_core::{
    Capabilities, Format, Location, ReadOptions, Registry, WriteMode, WriteOptions, WriteReport,
};
use truelib_model::Library;
use truelib_paths::{file_url, rekordbox, traktor, CanonicalPath, FileUrlHost};
use truelib_transform::{fit, FitPolicy};

pub mod results;

/// Source formats with a synthetic fixture, in grid order.
pub const SOURCES: &[&str] = &[
    "rekordbox-xml",
    "rekordbox-db",
    "traktor",
    "serato",
    "virtualdj",
    "djuced",
    "m3u",
    "pls",
    "xspf",
    "itunes-xml",
];

/// Every writable format, in grid order (experimental ones included).
pub const DESTS: &[&str] = &[
    "rekordbox-xml",
    "rekordbox-db",
    "rekordbox-usb",
    "traktor",
    "serato",
    "virtualdj",
    "engine",
    "mixxx",
    "djay",
    "djuced",
    "m3u",
    "pls",
    "xspf",
    "itunes-xml",
];

/// The registry the CLI builds.
pub fn registry() -> Registry {
    let mut v: Vec<Box<dyn Format>> = Vec::new();
    v.extend(truelib_fmt_rekordbox::formats());
    v.extend(truelib_fmt_traktor::formats());
    v.extend(truelib_fmt_serato::formats());
    v.extend(truelib_fmt_virtualdj::formats());
    v.extend(truelib_fmt_engine::formats());
    v.extend(truelib_fmt_mixxx::formats());
    v.extend(truelib_fmt_djay::formats());
    v.extend(truelib_fmt_djuced::formats());
    v.extend(truelib_fmt_playlists::formats());
    v.extend(truelib_fmt_misc::formats());
    Registry::new(v)
}

/// Outcome of one stage of one pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Passed.
    Pass,
    /// Failed with a reason (normalised: no temp paths).
    Fail(String),
    /// Not run, with the reason.
    Skip(String),
}

impl Outcome {
    /// `true` for `Fail`.
    pub fn is_fail(&self) -> bool {
        matches!(self, Outcome::Fail(_))
    }
}

/// A prepared source: temp dirs plus the location to read it from.
pub struct Source {
    /// Format ID.
    pub id: &'static str,
    /// Where to read from.
    pub loc: Location,
    /// Temp dir holding a copy of the audio corpus (placeholders point here).
    pub audio: TempDir,
    /// Temp dir holding the library files.
    pub lib_dir: TempDir,
}

fn replace_in(dir: &Path, repl: &[(&str, &str)]) {
    for e in std::fs::read_dir(dir).expect("read dir").flatten() {
        let p = e.path();
        if p.is_dir() {
            replace_in(&p, repl);
        } else if let Ok(text) = std::fs::read_to_string(&p) {
            let mut new = text.clone();
            for (from, to) in repl {
                new = new.replace(from, to);
            }
            if new != text {
                std::fs::write(&p, new).expect("write fixture copy");
            }
        }
    }
}

/// Copies the synthetic fixture of `id` and the audio corpus into temp dirs and resolves the
/// placeholders.
pub fn prepare_source(id: &'static str) -> Source {
    let audio = fixture_copy("audio");
    let fixture = format!("synthetic/{id}");
    let lib_dir = fixture_copy(&fixture);
    let a = CanonicalPath::from_path(audio.path()).expect("absolute temp dir");
    let native = a.as_str().to_string();
    let file_url_path = file_url::encode(&a, FileUrlHost::Empty)
        .strip_prefix("file://")
        .expect("file url")
        .to_string();
    let rb_url_path = rekordbox::encode(&a)
        .strip_prefix("file://localhost")
        .expect("localhost URL")
        .to_string();
    let probe = CanonicalPath::from_path(&audio.path().join("x.mp3")).expect("temp path");
    let nml = traktor::encode(&probe, traktor::MAC_SYSTEM_VOLUME).expect("encode temp path");
    let url = if id == "rekordbox-xml" || id == "djuced" {
        rb_url_path
    } else {
        file_url_path
    };
    replace_in(
        lib_dir.path(),
        &[
            ("{{FIXTURE_AUDIO_URL}}", &url),
            ("{{FIXTURE_AUDIO_NML_VOLUME}}", &nml.volume),
            ("{{FIXTURE_AUDIO_NML_DIR}}", &nml.dir),
            ("{{FIXTURE_AUDIO}}", &native),
        ],
    );
    let d = lib_dir.path();
    let loc = match id {
        "rekordbox-xml" => Location::file(d.join("rekordbox.xml")),
        "rekordbox-db" => {
            let db = d.join("master.db");
            build_rekordbox_db(&db, true);
            Location::file(db)
        }
        "traktor" => Location::file(d.join("collection.nml")),
        "serato" => Location::directory(d.join("_Serato_")),
        "virtualdj" => Location::file(d.join("database.xml")),
        "djuced" => Location::file(d.join("djuced-export.xml")),
        "m3u" => Location::file(d.join("playlist.m3u")),
        "pls" => Location::file(d.join("playlist.pls")),
        "xspf" => Location::file(d.join("playlist.xspf")),
        "itunes-xml" => Location::file(d.join("iTunes Library.xml")),
        other => panic!("no synthetic fixture for {other}"),
    };
    Source {
        id,
        loc,
        audio,
        lib_dir,
    }
}

fn fixture_sql(name: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/synthetic/rekordbox-db")
        .join(name);
    std::fs::read_to_string(p).expect("fixture SQL readable")
}

/// A plain-SQLite rekordbox `master.db` built from the synthetic SQL.
fn build_rekordbox_db(path: &Path, with_sync: bool) {
    let c = rusqlite::Connection::open(path).expect("open db");
    c.execute_batch(&fixture_sql("master.sql"))
        .expect("master.sql");
    if with_sync {
        c.execute_batch(&fixture_sql("master-sync.sql"))
            .expect("master-sync.sql");
    }
    c.close().map_err(|(_, e)| e).expect("close db");
}

/// Where and how to write format `id` inside `work`, or why it cannot be done with this
/// source.
pub struct Target {
    /// Location to write.
    pub loc: Location,
    /// Write options.
    pub opts: WriteOptions,
    /// CLI `--to` path argument.
    pub cli_path: PathBuf,
    /// Extra CLI flags.
    pub cli_args: Vec<String>,
}

/// Prepares the target location for `id` under `work` (must exist and be empty).
pub fn make_target(id: &str, work: &Path) -> Target {
    let mut opts = WriteOptions {
        experimental: true,
        ..WriteOptions::default()
    };
    let mut cli_args = Vec::new();
    let (loc, path) = match id {
        "rekordbox-xml" => file(work, "rekordbox.xml"),
        "traktor" => file(work, "collection.nml"),
        "virtualdj" => file(work, "database.xml"),
        "djuced" => file(work, "djuced-export.xml"),
        "djay" => file(work, "djay-import.xml"),
        // One file per playlist in a directory: a single file can only hold one playlist.
        "m3u" | "pls" | "xspf" => {
            let d = work.join("playlists");
            (Location::directory(&d), d)
        }
        "itunes-xml" => file(work, "iTunes Library.xml"),
        "mixxx" => file(work, "mixxxdb.sqlite"),
        "rekordbox-db" => {
            let db = work.join("master.db");
            build_rekordbox_db(&db, true);
            opts.mode = WriteMode::Replace;
            cli_args.extend(["--mode".to_string(), "replace".to_string()]);
            (Location::file(&db), db)
        }
        "serato" => {
            let d = work.join("_Serato_");
            cli_args.push("--yes".to_string());
            (Location::directory(&d), d)
        }
        "engine" => {
            let d = work.join("Engine Library");
            (Location::directory(&d), d)
        }
        "rekordbox-usb" => {
            let d = work.join("stick");
            std::fs::create_dir_all(&d).expect("mkdir stick");
            opts.format_options
                .insert("allow_fixed_drive".into(), "true".into());
            cli_args.extend([
                "--yes".to_string(),
                "--format-option".to_string(),
                "allow_fixed_drive=true".to_string(),
            ]);
            (Location::directory(&d), d)
        }
        other => panic!("unknown destination {other}"),
    };
    Target {
        loc,
        opts,
        cli_path: path,
        cli_args,
    }
}

fn file(work: &Path, name: &str) -> (Location, PathBuf) {
    let p = work.join(name);
    (Location::file(&p), p)
}

/// Reads `id` at `loc`.
pub fn read_lib(reg: &Registry, id: &str, loc: &Location) -> Result<Library, String> {
    let f = reg
        .get(id)
        .ok_or_else(|| format!("{id} is not registered"))?;
    f.read(loc, &ReadOptions::default())
        .map_err(|e| format!("read {id}: {e}"))
}

/// Writes `lib` as `id` to `t` and reads it back with the report's verify format (or the
/// format itself). Returns the library read back and the format whose capabilities describe it.
pub fn write_and_read_back(
    reg: &Registry,
    id: &str,
    lib: &Library,
    t: &Target,
) -> Result<(Library, WriteReport), String> {
    let f = reg.get(id).ok_or_else(|| format!("{id} not registered"))?;
    let report = f
        .write(lib, &t.loc, &t.opts)
        .map_err(|e| format!("write {id}: {e}"))?;
    let (reader, mut loc) = match &report.verify_format {
        Some(v) => (
            reg.get(v.as_str())
                .ok_or_else(|| format!("verify format {v} not registered"))?,
            t.loc.clone(),
        ),
        None => (f, t.loc.clone()),
    };
    if !loc.path.exists() {
        if let Some(p) = report.files_written.iter().find(|p| p.exists()) {
            loc.path = p.clone();
        }
    }
    let back = reader
        .read(&loc, &ReadOptions::default())
        .map_err(|e| format!("read back {id}: {e}"))?;
    Ok((back, report))
}

/// Writers that copy audio into their own layout (the USB export) change every track path.
/// Maps each expected track onto the read-back track with the same file name so the rest of
/// the comparison still runs; tracks without a counterpart keep their path (and are reported
/// missing).
fn remap_paths_by_file_name(id: &str, expected: &mut Library, back: &Library) {
    if id != "rekordbox-usb" {
        return;
    }
    for t in &mut expected.tracks {
        let name = t.location.path.file_name();
        if let Some(b) = back
            .tracks
            .iter()
            .find(|b| b.location.path.file_name() == name)
        {
            t.location.path = b.location.path.clone();
        }
    }
}

fn sort_nodes(nodes: &mut Vec<truelib_model::Node>, drop_empty_folders: bool) {
    use truelib_model::Node;
    for n in nodes.iter_mut() {
        if let Node::Folder { children, .. } = n {
            sort_nodes(children, drop_empty_folders);
        }
    }
    if drop_empty_folders {
        nodes.retain(|n| !matches!(n, Node::Folder { children, .. } if children.is_empty()));
    }
    nodes.sort_by_key(|n| (n.name().to_lowercase(), matches!(n, Node::Folder { .. })));
}

/// Sibling playlist order is not compared (VirtualDJ, playlist directories and the
/// rekordbox database list nodes alphabetically or by their own sequence): both sides are
/// sorted by name. Playlist directories also drop empty folders (docs/formats/playlists.md).
fn order_normalize(id: &str, lib: &mut Library) {
    sort_nodes(&mut lib.playlists, matches!(id, "m3u" | "pls" | "xspf"));
}

/// The fit policy the pipeline uses when writing `target` (it names the target format).
fn policy_for(target: &'static str) -> FitPolicy {
    FitPolicy {
        target: Some(truelib_model::FormatId::new(target)),
        ..FitPolicy::default()
    }
}

/// Result of the library-API stages of one pair.
#[derive(Debug, Clone)]
pub struct LibPair {
    /// `S -> fit(D) -> write D -> read D` compared under the capability intersection.
    pub direct: Outcome,
    /// `S -> D -> S` compared with `fit(S, caps(D))`.
    pub chain: Outcome,
    /// Number of losses `fit(S, caps(D))` reports.
    pub losses: usize,
}

fn normalize_full(text: &str, masks: &[(&Path, &str)]) -> String {
    let mut s = text.replace('\\', "/");
    for (p, name) in masks {
        let m = p.to_string_lossy().replace('\\', "/");
        s = s.replace(m.trim_end_matches('/'), name);
    }
    s
}

/// Masks temp paths and trims a failure text so it is stable between runs.
pub fn normalize(text: &str, masks: &[(&Path, &str)]) -> String {
    let mut s = text.replace('\\', "/");
    for (p, name) in masks {
        let m = p.to_string_lossy().replace('\\', "/");
        let m = m.trim_end_matches('/');
        if !m.is_empty() {
            s = s.replace(m, name);
        }
        if let Ok(c) = std::fs::canonicalize(p) {
            let m = c.to_string_lossy().replace('\\', "/");
            let m = m
                .trim_start_matches("//?/")
                .trim_end_matches('/')
                .to_string();
            if !m.is_empty() {
                s = s.replace(&m, name);
            }
        }
    }
    // Windows verbatim prefixes and temp dir names of other (unmasked) dirs.
    s = s.replace("//?/", "");
    let s: String = s.lines().collect::<Vec<_>>().join(" | ");
    if s.chars().count() > 260 {
        let cut: String = s.chars().take(260).collect();
        format!("{cut}…")
    } else {
        s
    }
}

fn diff_outcome(diffs: Vec<String>, masks: &[(&Path, &str)]) -> Outcome {
    if std::env::var_os("TRUELIB_MATRIX_VERBOSE").is_some() {
        for d in &diffs {
            eprintln!("  diff: {}", normalize_full(d, masks));
        }
    }
    if diffs.is_empty() {
        Outcome::Pass
    } else {
        let first = normalize(&diffs[0], masks);
        Outcome::Fail(format!("{} difference(s); first: {first}", diffs.len()))
    }
}

/// Why format `d` cannot be written from a source whose tracks do not point at real audio.
fn needs_audio(d: &str) -> bool {
    matches!(d, "serato" | "rekordbox-usb")
}

/// Runs the library-API stages for `s -> d`.
pub fn run_lib_pair(reg: &Registry, s: &'static str, d: &'static str) -> LibPair {
    let src_caps = reg
        .get(s)
        .expect("source registered")
        .capabilities()
        .clone();
    let dst_caps = reg.get(d).expect("dest registered").capabilities().clone();
    let src = prepare_source(s);
    let lib0 = match read_lib(reg, s, &src.loc) {
        Ok(l) => l,
        Err(e) => {
            let o = Outcome::Fail(normalize(&e, &[(src.lib_dir.path(), "{SRC}")]));
            return LibPair {
                direct: o.clone(),
                chain: o,
                losses: 0,
            };
        }
    };
    let (fitted, losses) = fit(&lib0, &dst_caps, &policy_for(d));
    let loss_count = losses.len();

    if needs_audio(d) && lib0.tracks.iter().any(|t| !t.location.path.is_file()) {
        let why = Outcome::Skip(format!(
            "{d} writer modifies/needs real audio files; {s} fixture tracks point at files that do not exist"
        ));
        return LibPair {
            direct: why.clone(),
            chain: why,
            losses: loss_count,
        };
    }

    let work = tempfile::tempdir().expect("tempdir");
    let target = make_target(d, work.path());
    let masks: Vec<(&Path, &str)> = vec![
        (src.audio.path(), "{AUDIO}"),
        (src.lib_dir.path(), "{SRC}"),
        (work.path(), "{OUT}"),
    ];
    let (back, _report) = match write_and_read_back(reg, d, &fitted, &target) {
        Ok(x) => x,
        Err(e) => {
            let o = Outcome::Fail(normalize(&e, &masks));
            return LibPair {
                direct: o.clone(),
                chain: Outcome::Skip("first leg failed".into()),
                losses: loss_count,
            };
        }
    };
    let inter = dst_caps.intersection(&src_caps);
    let mut expected = fitted.clone();
    remap_paths_by_file_name(d, &mut expected, &back);
    let mut back_sorted = back.clone();
    order_normalize(d, &mut expected);
    order_normalize(d, &mut back_sorted);
    let direct = diff_outcome(library_diffs_under(&inter, &expected, &back_sorted), &masks);

    // S -> D -> S
    let chain = chain_leg(reg, s, d, &lib0, &back, &dst_caps, &src_caps, &src);
    LibPair {
        direct,
        chain,
        losses: loss_count,
    }
}

#[allow(clippy::too_many_arguments)]
fn chain_leg(
    reg: &Registry,
    s: &'static str,
    d: &'static str,
    lib0: &Library,
    back_d: &Library,
    dst_caps: &Capabilities,
    src_caps: &Capabilities,
    src: &Source,
) -> Outcome {
    if needs_audio(s) && back_d.tracks.iter().any(|t| !t.location.path.is_file()) {
        return Outcome::Skip(format!(
            "{s} writer needs real audio files; the {s} fixture's tracks do not exist"
        ));
    }
    let (fitted_s, _) = fit(back_d, src_caps, &policy_for(s));
    let work = tempfile::tempdir().expect("tempdir");
    let target = make_target(s, work.path());
    let masks: Vec<(&Path, &str)> = vec![
        (src.audio.path(), "{AUDIO}"),
        (src.lib_dir.path(), "{SRC}"),
        (work.path(), "{OUT2}"),
    ];
    let (back_s, _) = match write_and_read_back(reg, s, &fitted_s, &target) {
        Ok(x) => x,
        Err(e) => return Outcome::Fail(normalize(&format!("second leg: {e}"), &masks)),
    };
    // What the chain should produce: the source fitted to D, then fitted to S again.
    let (mut via_d, _) = fit(lib0, dst_caps, &policy_for(d));
    order_normalize(d, &mut via_d);
    let (mut expected, _) = fit(&via_d, src_caps, &policy_for(s));
    remap_paths_by_file_name(s, &mut expected, &back_s);
    remap_paths_by_file_name(d, &mut expected, &back_s);
    let mut back_s = back_s;
    order_normalize(s, &mut expected);
    order_normalize(s, &mut back_s);
    let inter = dst_caps.intersection(src_caps);
    diff_outcome(library_diffs_under(&inter, &expected, &back_s), &masks)
}

// ---------------------------------------------------------------------------------- CLI

/// The built `truelib` binary (built on demand if it is not there yet).
pub fn cli_binary() -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let exe = std::env::current_exe().expect("current exe");
        let name = if cfg!(windows) {
            "truelib.exe"
        } else {
            "truelib"
        };
        // Cargo puts test executables in `<profile>/deps` or, since the newer build directory
        // layout, deeper under `<profile>/build`; the binary itself is always in `<profile>`.
        let find = || {
            exe.ancestors()
                .skip(1)
                .map(|dir| dir.join(name))
                .find(|p| p.is_file())
        };
        if find().is_none() {
            let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
            let st = Command::new(cargo)
                .args(["build", "-p", "truelib-cli", "--locked"])
                .status()
                .expect("run cargo build");
            assert!(st.success(), "cargo build -p truelib-cli failed");
        }
        find().unwrap_or_else(|| panic!("truelib binary not found above {}", exe.display()))
    })
}

/// Runs `truelib convert --strict --experimental` for `s -> d`.
pub fn run_cli_pair(s: &'static str, d: &'static str, expect_losses: usize) -> Outcome {
    let src = prepare_source(s);
    let work = tempfile::tempdir().expect("tempdir");
    let backups = tempfile::tempdir().expect("tempdir");
    let reg = registry();
    if needs_audio(d) {
        if let Ok(lib) = read_lib(&reg, s, &src.loc) {
            if lib.tracks.iter().any(|t| !t.location.path.is_file()) {
                return Outcome::Skip(format!(
                    "{d} writer needs real audio files; {s} fixture tracks point at files that do not exist"
                ));
            }
        }
    }
    let target = make_target(d, work.path());
    let masks: Vec<(&Path, &str)> = vec![
        (src.audio.path(), "{AUDIO}"),
        (src.lib_dir.path(), "{SRC}"),
        (work.path(), "{OUT}"),
    ];
    let out = Command::new(cli_binary())
        .env("TRUELIB_BACKUP_DIR", backups.path())
        .env("TRUELIB_FAKE_PROCESSES", "")
        .env("NO_COLOR", "1")
        .args(["convert", "--strict", "--experimental", "--from"])
        .arg(format!("{s}={}", src.loc.path.display()))
        .arg("--to")
        .arg(format!("{d}={}", target.cli_path.display()))
        .args(&target.cli_args)
        .output()
        .expect("spawn truelib");
    let code = out.status.code().unwrap_or(-1);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    if std::env::var_os("TRUELIB_MATRIX_VERBOSE").is_some() {
        eprintln!("--- cli {s} -> {d}: exit {code}\n{stdout}\n{stderr}");
    }
    match code {
        0 if expect_losses == 0 => Outcome::Pass,
        2 if expect_losses > 0 => Outcome::Pass,
        0 | 2 => Outcome::Fail(format!(
            "exit {code} but the library fit reports {expect_losses} loss(es)"
        )),
        _ => {
            let lines: Vec<&str> = stdout.lines().collect();
            let reason = match lines
                .iter()
                .position(|l| l.trim().starts_with("Verification found"))
            {
                Some(i) => format!(
                    "verification: {} | first: {}",
                    lines[i].trim(),
                    lines.get(i + 1).map_or("", |l| l.trim())
                ),
                None => stderr
                    .lines()
                    .map(str::trim)
                    .rfind(|l| l.starts_with("error:"))
                    .unwrap_or("no error line")
                    .to_string(),
            };
            Outcome::Fail(format!("exit {code}: {}", normalize(&reason, &masks)))
        }
    }
}
