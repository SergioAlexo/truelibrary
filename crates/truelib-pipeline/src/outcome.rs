//! What a conversion did.

use serde::{Deserialize, Serialize};
use truelib_core::{Location, WriteReport};
use truelib_model::FormatId;

use crate::{LossSummary, Plan, Stage};

/// Result of [`Pipeline::convert`](crate::Pipeline::convert). Serializable for
/// `--report <file.json>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConvertOutcome {
    /// Source format.
    pub source: FormatId,
    /// Source location.
    pub source_location: Location,
    /// Number of tracks after playlist selection.
    pub source_tracks: usize,
    /// True if this was a dry run (nothing written, no backups).
    pub dry_run: bool,
    /// Non-fatal problems (missing audio files, ambiguous matches, ...).
    pub warnings: Vec<String>,
    /// Time spent on the shared stages (read, select, map paths).
    pub timings: Vec<StageTiming>,
    /// One entry per target, in request order.
    pub targets: Vec<TargetOutcome>,
}

/// What happened for one target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TargetOutcome {
    /// Target format.
    pub format: FormatId,
    /// Target location.
    pub location: Location,
    /// The plan (diff) for this target.
    pub plan: Plan,
    /// The writer's report; `None` for a dry run.
    pub report: Option<WriteReport>,
    /// Losses from fitting plus those the writer reported.
    pub losses: LossSummary,
    /// Differences between what was intended and what was read back (empty = verified).
    /// Always empty for a dry run.
    pub mismatches: Vec<String>,
    /// ID of the backup taken before writing (`truelib backup restore <id>`); `None` for a
    /// dry run.
    pub backup: Option<String>,
    /// Non-fatal problems specific to this target.
    pub warnings: Vec<String>,
    /// User-facing hints from the writer (`WriteReport::notes`), e.g. how to import the
    /// written file into the app.
    pub notes: Vec<String>,
    /// Time spent per stage.
    pub timings: Vec<StageTiming>,
}

impl TargetOutcome {
    /// True if the write was verified without mismatches (false for a dry run).
    pub fn verified(&self) -> bool {
        self.report.is_some() && self.mismatches.is_empty()
    }
}

/// Wall-clock time of one stage.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct StageTiming {
    /// The stage.
    pub stage: Stage,
    /// Duration in milliseconds.
    pub ms: f64,
}
