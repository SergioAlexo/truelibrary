//! Progress reporting and cancellation.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use truelib_core::TruelibError;

/// A pipeline stage, reported through [`Progress::start`] and in timings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Stage {
    /// Reading the source library.
    ReadSource,
    /// Applying the playlist selection.
    SelectPlaylists,
    /// Applying `--map-path` and checking that audio files exist.
    MapPaths,
    /// Reading the existing target library (upsert / replace).
    ReadTarget,
    /// Merging the source into the target.
    Merge,
    /// Fitting to the target's capabilities.
    Fit,
    /// Computing the plan / diff.
    Plan,
    /// App-running and confirmation checks.
    SafetyCheck,
    /// Backing up the files about to be written.
    Backup,
    /// Writing the target.
    Write,
    /// Re-reading the target and comparing.
    Verify,
}

/// Receives progress updates. Methods take `&self`; implementations needing state use
/// interior mutability (a progress bar handle usually already does).
pub trait Progress {
    /// A stage begins; `total` is the number of [`inc`](Progress::inc) units to expect
    /// (tracks, files), or 0 if unknown.
    fn start(&self, stage: Stage, total: u64);
    /// `n` more units of the current stage are done.
    fn inc(&self, n: u64);
    /// A human-readable status line (`"target 2/3: traktor"`, warnings).
    fn message(&self, msg: &str);
}

/// A [`Progress`] that ignores everything.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoProgress;

impl Progress for NoProgress {
    fn start(&self, _stage: Stage, _total: u64) {}
    fn inc(&self, _n: u64) {}
    fn message(&self, _msg: &str) {}
}

/// Shared cancellation flag. Clone it, hand one clone to the [`Pipeline`](crate::Pipeline)
/// and call [`cancel`](CancelToken::cancel) on another (e.g. from a Ctrl-C handler). The
/// pipeline checks it between tracks and between stages; it never stops in the middle of a
/// format write, so the target is never left half written.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

/// Message of the [`TruelibError::Other`] returned when the pipeline was cancelled.
pub(crate) const CANCELLED: &str = "cancelled";

impl CancelToken {
    /// A token that is not cancelled.
    pub fn new() -> CancelToken {
        CancelToken::default()
    }

    /// Requests cancellation.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// True once [`cancel`](CancelToken::cancel) was called on any clone.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// `Err(TruelibError::Other("cancelled"))` if cancelled.
    pub(crate) fn check(&self) -> Result<(), TruelibError> {
        if self.is_cancelled() {
            Err(TruelibError::Other(CANCELLED.into()))
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_is_shared_between_clones() {
        let a = CancelToken::new();
        let b = a.clone();
        assert!(a.check().is_ok());
        b.cancel();
        assert!(a.is_cancelled());
        assert!(matches!(a.check(), Err(TruelibError::Other(m)) if m == CANCELLED));
        let p = NoProgress;
        p.start(Stage::Write, 3);
        p.inc(1);
        p.message("x");
    }
}
