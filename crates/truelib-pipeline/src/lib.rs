//! Conversion pipeline: read, merge, transform, backup, write, verify (PLAN sections 4.2
//! and 4.5).
//!
//! The CLI builds a [`ConvertRequest`] and calls [`convert`] (or [`sync`]); embedders that
//! need control over the backup directory, the process list or cancellation build a
//! [`Pipeline`] instead. Steps:
//!
//! 1. Read the source once (optionally only some playlists, see [`ConvertRequest::playlists`]).
//! 2. Apply the `--map-path` rewrites and warn about audio files that do not exist.
//!
//! Then, for each target:
//!
//! 3. `Upsert`/`Replace`: read the existing target and merge the source into it (tracks
//!    matched by path; cues per [`CuePolicy`](truelib_core::CuePolicy); playlists with the
//!    same folder path and name replaced, others added; target-only data kept, except that
//!    `Replace` drops target tracks and playlists the source does not have).
//! 4. Fit the result to the target's capabilities.
//! 5. Compute a human-readable [`Plan`]. With `dry_run` the pipeline stops here.
//! 6. Safety: refuse if the target app is running (unless `force`) and refuse formats that
//!    modify audio files unless `yes`. These checks run for **every** target before the
//!    first one is written.
//! 7. Back up every file the write will touch ([`BackupStore`]).
//! 8. Write through the format (formats write atomically with [`truelib_core::io`]).
//! 9. Re-read the target and report every difference from what was intended.
//!
//! # Embedding example
//!
//! Build a [`ConvertRequest`], a [`Registry`](truelib_core::Registry) filled from the format
//! crates you use, and a [`Pipeline`] whose backups go where you want. Writing directly
//! through a format's `write` skips the backup and running-app checks; the pipeline does
//! them. This example uses an empty registry and a throw-away backup folder so that it
//! touches no real library: the unknown format is reported as an error.
//!
//! ```
//! use truelib_core::{Location, Registry, TruelibError};
//! use truelib_pipeline::{ConvertRequest, NoProgress, Pipeline};
//!
//! // With the format crates as dependencies, for each one:
//! //     registry.extend(truelib_fmt_traktor::formats());
//! let registry = Registry::default();
//!
//! let backups = tempfile::tempdir().unwrap();
//! let pipeline = Pipeline::new(backups.path());
//!
//! let mut req = ConvertRequest::new(
//!     ("traktor".into(), Location::file("collection.nml")),
//!     vec![("rekordbox-xml".into(), Location::file("out.xml"))],
//! );
//! req.write.dry_run = true; // plan and losses only, nothing written
//!
//! match pipeline.convert(&req, &registry, &NoProgress) {
//!     // With real formats registered: inspect `outcome.targets[..].plan` and the losses.
//!     Ok(outcome) => println!("{} target(s) planned", outcome.targets.len()),
//!     Err(TruelibError::NotFound(_)) => {} // not registered in this example
//!     Err(other) => panic!("unexpected: {other}"),
//! }
//! ```
//!
//! Owning task: T07 (see `docs/plan/tasks/`).

#![warn(missing_docs)]

mod backup;
mod merge;
mod outcome;
mod pipeline;
mod plan;
mod progress;
mod request;
mod safety;
mod seams;
mod select;

pub use backup::{BackupEntry, BackupManifest, BackupStore, RestoreReport};
pub use outcome::{ConvertOutcome, StageTiming, TargetOutcome};
pub use pipeline::{convert, needs_confirmation, sync, Pipeline};
pub use plan::Plan;
pub use progress::{CancelToken, NoProgress, Progress, Stage};
pub use request::ConvertRequest;
pub use safety::{running_app, ProcessLister, SystemProcessLister};
pub use seams::{FitPolicy, LossSummary};
