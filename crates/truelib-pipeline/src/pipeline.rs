//! The pipeline itself.

use std::path::PathBuf;
use std::time::Instant;

use truelib_core::{
    library_diffs_under, CuePolicy, Format, Limit, Location, ReadOptions, Registry, TruelibError,
    WriteMode, WriteReport,
};
use truelib_model::{FormatId, Library, Node};

use crate::backup::BackupStore;
use crate::merge::merge;
use crate::outcome::{ConvertOutcome, StageTiming, TargetOutcome};
use crate::plan::Plan;
use crate::progress::{CancelToken, Progress, Stage};
use crate::request::ConvertRequest;
use crate::safety::{running_app, ProcessLister, SystemProcessLister};
use crate::seams::{self, LossSummary};
use crate::select::select_playlists;

/// How many missing audio files are named in the warning before "... and N more".
const MISSING_LISTED: usize = 10;

/// Runs conversions. Holds what [`convert`] takes from the system (backup directory,
/// process list) so tests and embedders can replace it.
pub struct Pipeline {
    backups: BackupStore,
    processes: Box<dyn ProcessLister>,
    cancel: CancelToken,
}

impl std::fmt::Debug for Pipeline {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pipeline")
            .field("backups", &self.backups)
            .field("cancelled", &self.cancel.is_cancelled())
            .finish_non_exhaustive()
    }
}

/// Converts with the system defaults: backups in
/// [`BackupStore::default_root`], the real process list, no cancellation.
///
/// # Errors
/// See [`Pipeline::convert`].
pub fn convert(
    req: ConvertRequest,
    registry: &Registry,
    progress: &dyn Progress,
) -> Result<ConvertOutcome, TruelibError> {
    Pipeline::system()?.convert(&req, registry, progress)
}

/// [`convert`] in upsert mode (a `Create` mode in `req` becomes `Upsert`), for
/// `truelib sync`: the source is read once and merged into every target.
///
/// # Errors
/// See [`Pipeline::convert`].
pub fn sync(
    req: ConvertRequest,
    registry: &Registry,
    progress: &dyn Progress,
) -> Result<ConvertOutcome, TruelibError> {
    Pipeline::system()?.sync(&req, registry, progress)
}

/// True if the request writes to a format that modifies audio files and `yes` is not set:
/// the CLI should ask the user, then set [`ConvertRequest::yes`]. Unknown formats are
/// ignored here (convert reports them).
pub fn needs_confirmation(req: &ConvertRequest, registry: &Registry) -> bool {
    !req.yes
        && !req.write.dry_run
        && req.to.iter().any(|(id, _)| {
            registry
                .get(id.as_str())
                .is_some_and(|f| f.capabilities().writes_audio_files)
        })
}

impl Pipeline {
    /// A pipeline with backups under `backup_root` and the real process list.
    pub fn new(backup_root: impl Into<PathBuf>) -> Pipeline {
        Pipeline {
            backups: BackupStore::new(backup_root),
            processes: Box::new(SystemProcessLister),
            cancel: CancelToken::new(),
        }
    }

    /// A pipeline with backups under [`BackupStore::default_root`].
    ///
    /// # Errors
    /// [`TruelibError::NotFound`] if there is no user data directory.
    pub fn system() -> Result<Pipeline, TruelibError> {
        Ok(Pipeline::new(BackupStore::default_root()?))
    }

    /// Replaces the process list used by the app-running check.
    pub fn with_process_lister(mut self, lister: Box<dyn ProcessLister>) -> Pipeline {
        self.processes = lister;
        self
    }

    /// Uses this cancellation token (keep a clone to cancel).
    pub fn with_cancel_token(mut self, token: CancelToken) -> Pipeline {
        self.cancel = token;
        self
    }

    /// The backup store (for `truelib backup list | restore`).
    pub fn backups(&self) -> &BackupStore {
        &self.backups
    }

    /// [`convert`](Pipeline::convert) with `Create` mode turned into `Upsert`.
    ///
    /// # Errors
    /// See [`Pipeline::convert`].
    pub fn sync(
        &self,
        req: &ConvertRequest,
        registry: &Registry,
        progress: &dyn Progress,
    ) -> Result<ConvertOutcome, TruelibError> {
        let mut req = req.clone();
        if req.write.mode == WriteMode::Create {
            req.write.mode = WriteMode::Upsert;
        }
        self.convert(&req, registry, progress)
    }

    /// Runs the whole pipeline (see the crate docs for the steps).
    ///
    /// Targets are processed in order; the first failing target stops the run (targets
    /// already written stay written, each with its own backup). The safety checks run for
    /// all targets before anything is written.
    ///
    /// # Errors
    /// - [`TruelibError::NotFound`]: unknown format ID, or a selected playlist does not exist.
    /// - [`TruelibError::AppRunning`]: a target app is running and `force` is not set.
    /// - [`TruelibError::Other`]: the format cannot be read/written in this mode, a format
    ///   that writes audio files was requested without `yes`, cancellation ([`TruelibError::Cancelled`]),
    ///   or a failed write (the message names the backup to restore).
    /// - Any error of the source/target reader, the backup or the writer.
    pub fn convert(
        &self,
        req: &ConvertRequest,
        registry: &Registry,
        progress: &dyn Progress,
    ) -> Result<ConvertOutcome, TruelibError> {
        let (src_id, src_loc) = &req.from;
        let source_fmt = lookup(registry, src_id)?;
        if !source_fmt.capabilities().read {
            return Err(TruelibError::Other(format!("{src_id} cannot be read")));
        }
        if req.to.is_empty() {
            return Err(TruelibError::Other("no target given".into()));
        }
        let mut targets: Vec<(&dyn Format, &Location)> = Vec::with_capacity(req.to.len());
        for (id, loc) in &req.to {
            let f = lookup(registry, id)?;
            let caps = f.capabilities();
            if !caps.write {
                return Err(TruelibError::Other(format!("{id} cannot be written")));
            }
            if !caps.supports_write_mode(req.write.mode) {
                return Err(TruelibError::Other(format!(
                    "{id} does not support write mode {:?} (supported: {:?})",
                    req.write.mode, caps.write_modes
                )));
            }
            targets.push((f, loc));
        }

        let mut warnings = Vec::new();
        let mut timings = Vec::new();

        // Safety first, for every target, so a refused target does not leave the others
        // half done. A dry run only warns.
        let mut t0 = begin(progress, Stage::SafetyCheck, targets.len());
        for (f, _) in &targets {
            if let Err(e) = self.safety_check(*f, req) {
                if req.write.dry_run {
                    warnings.push(format!("a real run would refuse: {e}"));
                } else {
                    return Err(e);
                }
            }
            progress.inc(1);
        }
        end(&mut timings, Stage::SafetyCheck, &mut t0);

        // 1. Read the source once.
        self.cancel.check()?;
        let mut t = begin(progress, Stage::ReadSource, 0);
        let read_opts = ReadOptions {
            playlists_filter: req.playlists.clone(),
            include_unreferenced_tracks: req.playlists.is_empty(),
            ..req.read.clone()
        };
        let source = source_fmt.read(src_loc, &read_opts)?;
        end(&mut timings, Stage::ReadSource, &mut t);

        let mut t = begin(progress, Stage::SelectPlaylists, 0);
        let mut source = select_playlists(&source, &req.playlists)?;
        end(&mut timings, Stage::SelectPlaylists, &mut t);

        // 2. Path map + missing files.
        let mut t = begin(progress, Stage::MapPaths, source.tracks.len());
        self.map_paths(&mut source, &req.write.path_map, progress, &mut warnings)?;
        end(&mut timings, Stage::MapPaths, &mut t);

        let mut out = ConvertOutcome {
            source: src_id.clone(),
            source_location: src_loc.clone(),
            source_tracks: source.tracks.len(),
            dry_run: req.write.dry_run,
            warnings,
            timings,
            targets: Vec::new(),
        };
        let n = targets.len();
        for (i, (f, loc)) in targets.into_iter().enumerate() {
            self.cancel.check()?;
            progress.message(&format!(
                "target {}/{n}: {} -> {}",
                i + 1,
                f.id(),
                loc.path.display()
            ));
            out.targets
                .push(self.run_target(f, loc, &source, req, registry, progress)?);
        }
        Ok(out)
    }

    fn safety_check(&self, f: &dyn Format, req: &ConvertRequest) -> Result<(), TruelibError> {
        let caps = f.capabilities();
        if !req.force {
            if let Some(name) = running_app(caps, self.processes.as_ref()) {
                return Err(TruelibError::AppRunning(name));
            }
        }
        if caps.writes_audio_files && !req.yes {
            return Err(TruelibError::Other(format!(
                "{} modifies audio files; confirm with --yes",
                f.id()
            )));
        }
        Ok(())
    }

    fn map_paths(
        &self,
        lib: &mut Library,
        rules: &[(String, String)],
        progress: &dyn Progress,
        warnings: &mut Vec<String>,
    ) -> Result<(), TruelibError> {
        let map = seams::build_path_map(rules)?;
        self.cancel.check()?;
        let fs = truelib_paths::FsCache::new();
        let report = map.apply_to_library(lib, &fs);
        progress.inc(lib.tracks.len() as u64);
        let missing: Vec<String> = report
            .mapped_missing
            .iter()
            .chain(&report.unmapped_missing)
            .map(|m| m.path.to_path_buf().display().to_string())
            .collect();
        if !missing.is_empty() {
            let mut msg = format!("{} audio file(s) not found:", missing.len());
            for m in missing.iter().take(MISSING_LISTED) {
                msg.push_str("\n  ");
                msg.push_str(m);
            }
            if missing.len() > MISSING_LISTED {
                msg.push_str(&format!(
                    "\n  ... and {} more",
                    missing.len() - MISSING_LISTED
                ));
            }
            progress.message(&msg);
            warnings.push(msg);
        }
        Ok(())
    }

    /// Steps 3–11 for one target.
    fn run_target(
        &self,
        f: &dyn Format,
        loc: &Location,
        source: &Library,
        req: &ConvertRequest,
        registry: &Registry,
        progress: &dyn Progress,
    ) -> Result<TargetOutcome, TruelibError> {
        let caps = f.capabilities();
        let id = f.id();
        let mode = req.write.mode;
        let mut timings = Vec::new();
        let mut warnings = Vec::new();

        // 3. Read the existing target and merge.
        let existing = if mode != WriteMode::Create && loc.path.exists() {
            let mut t = begin(progress, Stage::ReadTarget, 0);
            let lib = f.read(loc, &side_read_opts(req))?;
            end(&mut timings, Stage::ReadTarget, &mut t);
            Some(lib)
        } else {
            if mode != WriteMode::Create {
                warnings.push(format!(
                    "{} does not exist yet; it will be created",
                    loc.path.display()
                ));
            }
            None
        };
        let mut fit_policy = req.fit.clone();
        fit_policy.target = Some(f.id());
        let mut losses = Vec::new();
        let merged = match &existing {
            Some(target) => {
                let mut t = begin(progress, Stage::Merge, source.tracks.len());
                // Memory cues of the source take free hot cue slots before the merge: cues the
                // target already has are its own and stay as they are.
                let promoted;
                let source = if fit_policy.promote_memory_cues
                    && caps.memory_cues != Limit::Unlimited
                    && req.write.cue_policy != CuePolicy::Skip
                {
                    (promoted, losses) = seams::fit_cues_only(source, caps, &fit_policy);
                    &promoted
                } else {
                    source
                };
                fit_policy.promote_memory_cues = false;
                let matches = seams::match_tracks(source, target);
                let (lib, notes) = merge(
                    source,
                    target,
                    &matches,
                    mode,
                    req.write.cue_policy,
                    &self.cancel,
                    progress,
                )?;
                for p in notes.ambiguous {
                    warnings.push(format!("ambiguous match, track skipped: {p}"));
                }
                end(&mut timings, Stage::Merge, &mut t);
                lib
            }
            None => source.clone(),
        };

        // 4. Fit.
        let mut t = begin(progress, Stage::Fit, 0);
        let (fitted, fit_losses) = seams::fit(&merged, caps, &fit_policy);
        losses.extend(fit_losses);
        end(&mut timings, Stage::Fit, &mut t);

        // 5. Plan.
        let mut t = begin(progress, Stage::Plan, 0);
        let files = f.files_changed(&fitted, loc, &req.write)?;
        let plan = Plan::compute(
            id.clone(),
            loc.clone(),
            mode,
            existing.as_ref(),
            &fitted,
            files,
        );
        end(&mut timings, Stage::Plan, &mut t);

        // 6. Dry run stops here.
        if req.write.dry_run {
            return Ok(TargetOutcome {
                format: id,
                location: loc.clone(),
                plan,
                report: None,
                losses: LossSummary::new(&losses),
                mismatches: Vec::new(),
                backup: None,
                warnings,
                notes: Vec::new(),
                timings,
            });
        }

        // 7. Safety was checked for all targets up front. 8. Backup.
        self.cancel.check()?;
        let mut t = begin(progress, Stage::Backup, plan.files_touched.len());
        let backup = self.backups.create(&id, &plan.files_touched)?;
        end(&mut timings, Stage::Backup, &mut t);

        // 9. Write. Not cancellable: the format writes atomically.
        let mut t = begin(progress, Stage::Write, fitted.tracks.len());
        let report = f.write(&fitted, loc, &req.write).map_err(|e| {
            TruelibError::Other(format!(
                "writing {id} to {} failed: {e} (backup {} can undo partial changes: \
                 truelib backup restore {})",
                loc.path.display(),
                backup.id,
                backup.id
            ))
        })?;
        end(&mut timings, Stage::Write, &mut t);
        losses.extend(report.losses.iter().cloned());
        let notes = report.notes.clone();

        // 10. Verify.
        let mut t = begin(progress, Stage::Verify, 0);
        let mismatches = verify(f, loc, &fitted, &report, registry, req);
        end(&mut timings, Stage::Verify, &mut t);
        if !mismatches.is_empty() {
            progress.message(&format!(
                "{id}: {} difference(s) after writing; backup {}",
                mismatches.len(),
                backup.id
            ));
        }

        Ok(TargetOutcome {
            format: id,
            location: loc.clone(),
            plan,
            report: Some(report),
            losses: LossSummary::new(&losses),
            mismatches,
            backup: Some(backup.id),
            warnings,
            notes,
            timings,
        })
    }
}

/// Read options for the target and for verification: only what describes *where* to read
/// from, not what to select.
fn side_read_opts(req: &ConvertRequest) -> ReadOptions {
    ReadOptions {
        include_drive_databases: req.read.include_drive_databases,
        ..ReadOptions::default()
    }
}

/// Re-reads what was written and compares it with `fitted`.
///
/// - The location is the requested one; if that path no longer exists (the writer chose
///   another name, e.g. `out.m3u` became `out.m3u8`), the first path of
///   `report.files_written` that exists is used instead.
/// - If the report names a [`verify_format`](WriteReport::verify_format) (djay and DJUCED
///   write rekordbox XML), the files are read with that format and compared under the
///   intersection of both formats' capabilities, so fields the verify format cannot hold
///   are not reported. An unknown verify format is reported as a mismatch.
fn verify(
    f: &dyn Format,
    loc: &Location,
    fitted: &Library,
    report: &WriteReport,
    registry: &Registry,
    req: &ConvertRequest,
) -> Vec<String> {
    let (reader, caps) = match &report.verify_format {
        Some(vid) => match registry.get(vid.as_str()) {
            Some(vf) => (vf, f.capabilities().intersection(vf.capabilities())),
            None => {
                return vec![format!(
                    "cannot verify: verify format {vid} is not registered"
                )]
            }
        },
        None => (f, f.capabilities().clone()),
    };
    let mut read_loc = loc.clone();
    if !read_loc.path.exists() {
        if let Some(p) = report.files_written.iter().find(|p| p.exists()) {
            read_loc.path = p.clone();
        }
    }
    match reader.read(&read_loc, &side_read_opts(req)) {
        Ok(mut back) => {
            let mut expected;
            let mut expected_ref = fitted;
            if !report.path_map.is_empty() {
                expected = fitted.clone();
                relocate(&mut expected, &report.path_map);
                expected_ref = &expected;
            }
            let mut sorted;
            if report.unordered_playlists {
                sorted = expected_ref.clone();
                normalize_playlist_order(&mut sorted.playlists);
                normalize_playlist_order(&mut back.playlists);
                expected_ref = &sorted;
            }
            library_diffs_under(&caps, expected_ref, &back)
        }
        Err(e) => vec![format!("re-reading the target failed: {e}")],
    }
}

/// Rewrites track paths through the writer's `path_map` (see `WriteReport::path_map`).
fn relocate(lib: &mut Library, map: &[(std::path::PathBuf, std::path::PathBuf)]) {
    let by_old: std::collections::HashMap<&std::path::Path, &std::path::PathBuf> =
        map.iter().map(|(a, b)| (a.as_path(), b)).collect();
    for t in &mut lib.tracks {
        if let Some(new) = by_old.get(t.location.path.as_path()) {
            t.location.path = (*new).clone();
        }
    }
}

/// Sorts siblings by name (folders after playlists of the same name) and drops folders that
/// hold no playlist, for formats flagged `WriteReport::unordered_playlists`.
fn normalize_playlist_order(nodes: &mut Vec<Node>) {
    for n in nodes.iter_mut() {
        if let Node::Folder { children, .. } = n {
            normalize_playlist_order(children);
        }
    }
    nodes.retain(|n| !matches!(n, Node::Folder { children, .. } if children.is_empty()));
    nodes.sort_by_key(|n| (n.name().to_lowercase(), matches!(n, Node::Folder { .. })));
}

fn lookup<'r>(registry: &'r Registry, id: &FormatId) -> Result<&'r dyn Format, TruelibError> {
    registry
        .get(id.as_str())
        .ok_or_else(|| TruelibError::NotFound(format!("format {id}")))
}

fn begin(progress: &dyn Progress, stage: Stage, total: usize) -> Instant {
    progress.start(stage, total as u64);
    Instant::now()
}

fn end(timings: &mut Vec<StageTiming>, stage: Stage, started: &mut Instant) {
    timings.push(StageTiming {
        stage,
        ms: started.elapsed().as_secs_f64() * 1000.0,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use truelib_model::Track;

    fn lib_with(paths: &[&str]) -> Library {
        let mut lib = Library::default();
        for p in paths {
            let mut t = Track::default();
            t.location.path = PathBuf::from(p);
            lib.add_track(t);
        }
        lib
    }

    #[test]
    fn relocate_rewrites_listed_paths_only() {
        let mut lib = lib_with(&["/a/one.mp3", "/a/two.mp3"]);
        relocate(
            &mut lib,
            &[(PathBuf::from("/a/one.mp3"), PathBuf::from("/usb/one.mp3"))],
        );
        assert_eq!(lib.tracks[0].location.path, PathBuf::from("/usb/one.mp3"));
        assert_eq!(lib.tracks[1].location.path, PathBuf::from("/a/two.mp3"));
    }

    #[test]
    fn normalize_sorts_siblings_and_drops_empty_folders() {
        let mut nodes = vec![
            Node::playlist("b", vec![]),
            Node::folder("empty", vec![Node::folder("deeper", vec![])]),
            Node::folder(
                "F",
                vec![Node::playlist("z", vec![]), Node::playlist("a", vec![])],
            ),
            Node::playlist("A", vec![]),
        ];
        normalize_playlist_order(&mut nodes);
        let names: Vec<&str> = nodes.iter().map(Node::name).collect();
        assert_eq!(names, ["A", "b", "F"]);
        let Node::Folder { children, .. } = &nodes[2] else {
            panic!("folder")
        };
        let inner: Vec<&str> = children.iter().map(Node::name).collect();
        assert_eq!(inner, ["a", "z"]);
    }
}
