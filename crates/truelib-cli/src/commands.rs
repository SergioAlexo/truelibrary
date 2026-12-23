//! The commands. Each returns the process exit code on success; errors map to exit codes in
//! `main` (see [`crate::exit_code`]).

use std::io::{IsTerminal, Write};
use std::path::PathBuf;

use anyhow::{anyhow, bail, Context, Result};
use serde::Serialize;
use truelib_core::{
    CuePolicy, Format, Location, ReadOptions, Registry, TruelibError, WriteMode, WriteOptions,
};
use truelib_model::{CueKind, Library, Node, Track};
use truelib_pipeline::{
    needs_confirmation, running_app, BackupStore, CancelToken, ConvertOutcome, ConvertRequest,
    Pipeline, ProcessLister, SystemProcessLister,
};
use truelib_transform::FitPolicy;

use crate::args::*;
use crate::locate::{build_registry, resolve, resolve_many};
use crate::matrix;
use crate::out::{Bar, Out};
use crate::render;

/// The user declined (or could not be asked): exit code 4.
#[derive(Debug)]
pub struct UserAbort(pub String);

impl std::fmt::Display for UserAbort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UserAbort {}

/// Runs the parsed command line.
pub fn run(cli: &Cli, out: &Out) -> Result<i32> {
    let registry = build_registry();
    match &cli.command {
        Command::Formats => formats(&registry, out),
        Command::Detect => detect(&registry, out),
        Command::Inspect(a) => inspect(&registry, a, out),
        Command::Convert(a) => convert(registry, a, out, false),
        Command::Sync(a) => convert(registry, a, out, true),
        Command::Matrix { markdown } => matrix_cmd(&registry, *markdown, out),
        Command::Backup(BackupCommand::List) => backup_list(out),
        Command::Backup(BackupCommand::Restore { id, force, yes }) => {
            backup_restore(&registry, id, *force, *yes, out)
        }
        Command::Validate(a) => validate(&registry, a, out),
    }
}

// ---------------------------------------------------------------------------------------
// Environment seams (also used by the tests)
// ---------------------------------------------------------------------------------------

/// Backup directory: `TRUELIB_BACKUP_DIR` if set (used by the tests so they never touch the
/// user's real backup store), else the per-user default.
fn backup_root() -> Result<PathBuf> {
    match std::env::var_os("TRUELIB_BACKUP_DIR") {
        Some(d) if !d.is_empty() => Ok(PathBuf::from(d)),
        _ => Ok(BackupStore::default_root()?),
    }
}

/// Process lister: `TRUELIB_FAKE_PROCESSES` (comma-separated names) replaces the real list;
/// a test hook for the app-running check.
struct EnvProcesses(Vec<String>);

impl ProcessLister for EnvProcesses {
    fn process_names(&self) -> Vec<String> {
        self.0.clone()
    }
}

fn process_lister() -> Box<dyn ProcessLister> {
    match std::env::var("TRUELIB_FAKE_PROCESSES") {
        Ok(v) => Box::new(EnvProcesses(
            v.split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
        )),
        Err(_) => Box::new(SystemProcessLister),
    }
}

fn interactive(out: &Out) -> bool {
    !out.json && std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

/// Asks a yes/no question on stderr; `false` unless the user types y/yes.
fn ask(question: &str) -> bool {
    eprint!("{question} [y/N] ");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line).is_err() {
        return false;
    }
    matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

// ---------------------------------------------------------------------------------------
// formats / detect / matrix
// ---------------------------------------------------------------------------------------

#[derive(Serialize)]
struct FormatInfo<'a> {
    id: String,
    display_name: &'a str,
    capabilities: &'a truelib_core::Capabilities,
}

fn formats(registry: &Registry, out: &Out) -> Result<i32> {
    if out.json {
        let v: Vec<FormatInfo> = registry
            .iter()
            .map(|f| FormatInfo {
                id: f.id().to_string(),
                display_name: f.display_name(),
                capabilities: f.capabilities(),
            })
            .collect();
        out.json(&v)?;
        return Ok(0);
    }
    out.info(render::formats_table(registry, out));
    Ok(0)
}

#[derive(Serialize)]
struct Detected {
    format: String,
    path: PathBuf,
    kind: truelib_core::LocationKind,
    label: Option<String>,
}

fn detect(registry: &Registry, out: &Out) -> Result<i32> {
    let found: Vec<Detected> = registry
        .detect_all()
        .into_iter()
        .map(|(id, l)| Detected {
            format: id.to_string(),
            path: l.path,
            kind: l.kind,
            label: l.label,
        })
        .collect();
    if out.json {
        out.json(&found)?;
        return Ok(0);
    }
    if found.is_empty() {
        out.info("No DJ libraries found in the default locations.");
        out.info("Pass an explicit path with --from <format>=<path>.");
    }
    for d in &found {
        let label = d
            .label
            .as_deref()
            .map(|l| format!("  ({l})"))
            .unwrap_or_default();
        println!("{:<14} {}{label}", d.format, d.path.display());
    }
    Ok(0)
}

fn matrix_cmd(registry: &Registry, markdown: bool, out: &Out) -> Result<i32> {
    if out.json {
        out.json(&matrix::pairs(registry))?;
    } else if markdown {
        print!("{}", matrix::markdown(registry));
    } else {
        print!("{}", matrix::text(registry, out.verbose));
    }
    Ok(0)
}

// ---------------------------------------------------------------------------------------
// inspect / validate
// ---------------------------------------------------------------------------------------

fn read_library(
    registry: &Registry,
    spec: &str,
    drive_dbs: bool,
) -> Result<(String, Location, Library)> {
    let (id, loc) = resolve(registry, spec)?;
    let format = registry
        .get(id.as_str())
        .ok_or_else(|| anyhow!("unknown format {id}"))?;
    if !format.capabilities().read {
        bail!("{id} cannot be read");
    }
    let opts = ReadOptions {
        include_drive_databases: drive_dbs,
        ..ReadOptions::default()
    };
    let lib = format
        .read(&loc, &opts)
        .with_context(|| format!("reading {id} from {}", loc.path.display()))?;
    Ok((id.to_string(), loc, lib))
}

fn track_matches(t: &Track, needle: &str) -> bool {
    let needle = needle.to_lowercase();
    [
        t.tags.artist.as_deref(),
        t.tags.title.as_deref(),
        t.tags.album.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|s| s.to_lowercase().contains(&needle))
        || t.location
            .path
            .to_string_lossy()
            .to_lowercase()
            .contains(&needle)
}

/// Counts for the `inspect` summary.
#[derive(Debug, Default, Serialize)]
pub struct Summary {
    /// Format ID.
    pub format: String,
    /// Library path.
    pub path: PathBuf,
    /// Number of tracks.
    pub tracks: usize,
    /// Tracks with at least one cue.
    pub tracks_with_cues: usize,
    /// Hot cues (including hot loops).
    pub hot_cues: usize,
    /// Memory cues (including memory loops).
    pub memory_cues: usize,
    /// Loops (hot or memory).
    pub loops: usize,
    /// Tracks with a beat grid.
    pub tracks_with_grid: usize,
    /// Playlists (static and smart).
    pub playlists: usize,
    /// Smart playlists among them.
    pub smart_playlists: usize,
    /// Folders.
    pub folders: usize,
}

fn summarize(format: &str, path: &std::path::Path, lib: &Library) -> Summary {
    let mut s = Summary {
        format: format.to_string(),
        path: path.to_path_buf(),
        tracks: lib.tracks.len(),
        ..Summary::default()
    };
    for t in &lib.tracks {
        if !t.cues.is_empty() {
            s.tracks_with_cues += 1;
        }
        if t.grid.is_some() {
            s.tracks_with_grid += 1;
        }
        for c in &t.cues {
            if c.slot.is_some() {
                s.hot_cues += 1;
            } else {
                s.memory_cues += 1;
            }
            if matches!(c.kind, CueKind::Loop) {
                s.loops += 1;
            }
        }
    }
    fn walk(nodes: &[Node], s: &mut Summary) {
        for n in nodes {
            match n {
                Node::Folder { children, .. } => {
                    s.folders += 1;
                    walk(children, s);
                }
                Node::Playlist { .. } => s.playlists += 1,
                Node::Smart { .. } => {
                    s.playlists += 1;
                    s.smart_playlists += 1;
                }
            }
        }
    }
    walk(&lib.playlists, &mut s);
    s
}

fn inspect(registry: &Registry, a: &InspectArgs, out: &Out) -> Result<i32> {
    let (fmt, loc, lib) = read_library(registry, &a.from, a.include_drive_databases)?;
    let matching: Option<Vec<&Track>> = a
        .track
        .as_ref()
        .map(|q| lib.tracks.iter().filter(|t| track_matches(t, q)).collect());
    if out.json {
        match &matching {
            Some(tracks) => out.json(&serde_json::json!({
                "format": fmt,
                "path": loc.path,
                "query": a.track,
                "tracks": tracks,
            }))?,
            None => out.json(&lib)?,
        }
        return Ok(0);
    }
    let s = summarize(&fmt, &loc.path, &lib);
    out.info(render::summary(&s, out));
    if !out.quiet && !lib.playlists.is_empty() {
        println!("\n{}", out.bold("Playlists"));
        print!("{}", render::playlist_tree(&lib));
    }
    if let Some(tracks) = matching {
        println!(
            "\n{} {} matching \"{}\"",
            out.bold("Tracks:"),
            tracks.len(),
            a.track.as_deref().unwrap_or("")
        );
        let limit = if out.verbose { usize::MAX } else { 50 };
        for t in tracks.iter().take(limit) {
            println!("{}", render::track_line(t));
        }
        if tracks.len() > limit {
            println!("  ... and {} more (use -v for all)", tracks.len() - limit);
        }
    }
    Ok(0)
}

fn validate(registry: &Registry, a: &ValidateArgs, out: &Out) -> Result<i32> {
    let (fmt, loc, lib) = read_library(registry, &a.from, a.include_drive_databases)?;
    let issues = lib.validate();
    let missing: Vec<&Track> = lib
        .tracks
        .iter()
        .filter(|t| !t.location.path.as_os_str().is_empty() && !t.location.path.exists())
        .collect();
    let s = summarize(&fmt, &loc.path, &lib);
    if out.json {
        out.json(&serde_json::json!({
            "ok": issues.is_empty(),
            "summary": s,
            "issues": issues,
            "missing_audio_files": missing.len(),
        }))?;
    } else {
        out.info(render::summary(&s, out));
        for i in &issues {
            println!("{} {i:?}", out.yellow("problem:"));
        }
        if !missing.is_empty() {
            out.warn(format!(
                "{} audio file(s) do not exist on this machine (use --map-path when converting)",
                missing.len()
            ));
        }
        if issues.is_empty() {
            out.info(out.green("OK: the library parses and is consistent."));
        }
    }
    Ok(if issues.is_empty() { 0 } else { 1 })
}

// ---------------------------------------------------------------------------------------
// convert / sync
// ---------------------------------------------------------------------------------------

/// Wraps a format so that reads ask for per-drive databases (`ReadOptions` is not part of
/// `ConvertRequest`).
struct WithDriveDbs(Box<dyn Format>);

impl Format for WithDriveDbs {
    fn id(&self) -> truelib_model::FormatId {
        self.0.id()
    }
    fn display_name(&self) -> &'static str {
        self.0.display_name()
    }
    fn capabilities(&self) -> &truelib_core::Capabilities {
        self.0.capabilities()
    }
    fn detect(&self) -> Vec<Location> {
        self.0.detect()
    }
    fn read(&self, loc: &Location, opts: &ReadOptions) -> Result<Library, TruelibError> {
        let mut o = opts.clone();
        o.include_drive_databases = true;
        self.0.read(loc, &o)
    }
    fn files_touched(&self, lib: &Library, loc: &Location) -> Vec<PathBuf> {
        self.0.files_touched(lib, loc)
    }
    fn write(
        &self,
        lib: &Library,
        loc: &Location,
        opts: &WriteOptions,
    ) -> Result<truelib_core::WriteReport, TruelibError> {
        self.0.write(lib, loc, opts)
    }
    fn timing_frame(&self, codec: truelib_model::Codec) -> truelib_core::TimingFrame {
        self.0.timing_frame(codec)
    }
}

fn split_pair(s: &str, flag: &str) -> Result<(String, String)> {
    s.split_once('=')
        .filter(|(k, _)| !k.is_empty())
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .ok_or_else(|| anyhow!("{flag} expects KEY=VALUE, got `{s}`"))
}

fn build_request(registry: &Registry, a: &ConvertArgs, sync: bool) -> Result<ConvertRequest> {
    let from = resolve(registry, &a.from)?;
    let to = resolve_many(registry, &a.to)?;
    if to.is_empty() {
        bail!("--to needs at least one target");
    }
    if !sync && to.len() > 1 {
        bail!("convert takes one target; use `truelib sync` for several");
    }
    let mut fit = FitPolicy::default();
    for kv in &a.fit {
        let (k, v) = split_pair(kv, "--fit")?;
        fit.set(&k, &v).map_err(|e| anyhow!("--fit {kv}: {e}"))?;
    }
    let mut write = WriteOptions {
        mode: match a.mode {
            Some(ModeArg::Create) => WriteMode::Create,
            Some(ModeArg::Upsert) => WriteMode::Upsert,
            Some(ModeArg::Replace) => WriteMode::Replace,
            None if sync => WriteMode::Upsert,
            None => WriteMode::Create,
        },
        cue_policy: match a.cues {
            CuesArg::Overwrite => CuePolicy::Overwrite,
            CuesArg::FillEmpty => CuePolicy::FillEmpty,
            CuesArg::Skip => CuePolicy::Skip,
        },
        dry_run: a.dry_run,
        experimental: a.experimental,
        ..WriteOptions::default()
    };
    for m in &a.map_path {
        write.path_map.push(split_pair(m, "--map-path")?);
    }
    for o in &a.format_option {
        let (k, v) = split_pair(o, "--format-option")?;
        write.format_options.insert(k, v);
    }
    Ok(ConvertRequest {
        from,
        to,
        playlists: a.playlist.clone(),
        write,
        fit,
        force: a.force,
        yes: a.yes,
    })
}

fn convert(registry: Registry, a: &ConvertArgs, out: &Out, sync: bool) -> Result<i32> {
    let registry = if a.include_drive_databases {
        Registry::new(
            registry
                .formats
                .into_iter()
                .map(|f| Box::new(WithDriveDbs(f)) as Box<dyn Format>)
                .collect(),
        )
    } else {
        registry
    };
    let mut req = build_request(&registry, a, sync)?;

    let cancel = CancelToken::new();
    let handler_token = cancel.clone();
    // Ignore a second registration (tests call `run` more than once in one process).
    let _ = ctrlc::set_handler(move || handler_token.cancel());
    let pipeline = Pipeline::new(backup_root()?)
        .with_process_lister(process_lister())
        .with_cancel_token(cancel);
    let bar = Bar::new(out.progress_enabled());

    // Formats that rewrite audio files: show the plan first, then ask.
    if needs_confirmation(&req, &registry) {
        let mut preview = req.clone();
        preview.write.dry_run = true;
        preview.yes = true;
        let outcome = pipeline.convert(&preview, &registry, &bar);
        bar.finish();
        let outcome = outcome?;
        if !out.json {
            render::outcome(&outcome, out);
        }
        let names: Vec<String> = req
            .to
            .iter()
            .filter(|(id, _)| {
                registry
                    .get(id.as_str())
                    .is_some_and(|f| f.capabilities().writes_audio_files)
            })
            .map(|(id, _)| id.to_string())
            .collect();
        let msg = format!(
            "{} {} your audio files (tags inside the files). Re-run with --yes to confirm.",
            names.join(", "),
            if names.len() == 1 {
                "modifies"
            } else {
                "modify"
            }
        );
        if !interactive(out) {
            return Err(
                UserAbort(format!("{msg} (not asking: not an interactive terminal)")).into(),
            );
        }
        if !ask(&format!(
            "{} modifies audio files. Continue?",
            names.join(", ")
        )) {
            return Err(UserAbort("aborted; nothing was written".into()).into());
        }
        req.yes = true;
    }

    let result = if sync {
        pipeline.sync(&req, &registry, &bar)
    } else {
        pipeline.convert(&req, &registry, &bar)
    };
    bar.finish();
    let outcome = result?;

    if let Some(path) = &a.report {
        let json = serde_json::to_vec_pretty(&outcome)?;
        std::fs::write(path, json).with_context(|| format!("writing report {}", path.display()))?;
    }
    if out.json {
        out.json(&outcome)?;
    } else {
        render::outcome(&outcome, out);
        if let Some(path) = &a.report {
            out.info(format!("Report written to {}", path.display()));
        }
    }
    Ok(outcome_exit_code(&outcome, a.strict, out))
}

fn outcome_exit_code(outcome: &ConvertOutcome, strict: bool, out: &Out) -> i32 {
    if outcome.targets.iter().any(|t| !t.mismatches.is_empty()) {
        if !out.json {
            eprintln!("error: the written file does not match what was intended (see above)");
        }
        return 1;
    }
    if strict && outcome.targets.iter().any(|t| t.losses.total > 0) {
        if !out.json {
            eprintln!("error: data was lost and --strict is set");
        }
        return 2;
    }
    0
}

// ---------------------------------------------------------------------------------------
// backup
// ---------------------------------------------------------------------------------------

fn backup_list(out: &Out) -> Result<i32> {
    let store = BackupStore::new(backup_root()?);
    let list = store.list()?;
    if out.json {
        out.json(&list)?;
        return Ok(0);
    }
    if list.is_empty() {
        out.info(format!("No backups in {}", store.root().display()));
        return Ok(0);
    }
    for m in &list {
        println!(
            "{}  {}  {:<14} {} file(s)",
            m.id,
            m.created_at.format("%Y-%m-%d %H:%M:%S UTC"),
            m.target,
            m.files.len()
        );
    }
    Ok(0)
}

fn backup_restore(registry: &Registry, id: &str, force: bool, yes: bool, out: &Out) -> Result<i32> {
    let store = BackupStore::new(backup_root()?);
    let manifest = store.get(id)?;
    // The pipeline's restore does not check for a running app; we must.
    if !force {
        if let Some(f) = registry.get(manifest.target.as_str()) {
            if let Some(name) = running_app(f.capabilities(), process_lister().as_ref()) {
                return Err(TruelibError::AppRunning(name).into());
            }
        }
    }
    if !yes {
        if !interactive(out) {
            return Err(UserAbort(format!(
                "restoring backup {id} overwrites {} file(s); re-run with --yes to confirm \
                 (not asking: not an interactive terminal)",
                manifest.files.len()
            ))
            .into());
        }
        if !ask(&format!(
            "Restore backup {id}? This overwrites {} file(s) with their backed-up versions.",
            manifest.files.len()
        )) {
            return Err(UserAbort("aborted; nothing was changed".into()).into());
        }
    }
    let report = store.restore(id)?;
    if out.json {
        out.json(&serde_json::json!({
            "id": id,
            "restored": report.restored,
            "removed": report.removed,
        }))?;
    } else {
        for p in &report.restored {
            out.info(format!("restored {}", p.display()));
        }
        for p in &report.removed {
            out.info(format!("removed  {}", p.display()));
        }
        out.info(out.green(&format!("Backup {id} restored.")));
    }
    Ok(0)
}
