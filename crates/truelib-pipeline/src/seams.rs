//! Thin wrappers over truelib-paths (path map, track matching) and re-exports of
//! truelib-transform (fit policy, loss summary).

use truelib_core::TruelibError;
use truelib_model::{Library, TrackId};

// ---------------------------------------------------------------------------------------
// Paths and matching (truelib-paths)
// ---------------------------------------------------------------------------------------

/// Source → target track matches.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Matches {
    /// Per source track (index = source `TrackId`): the matched target track.
    pub(crate) by_source: Vec<Option<TrackId>>,
    /// Source tracks with several equally good target candidates. They are neither merged
    /// nor appended.
    pub(crate) ambiguous: Vec<(TrackId, Vec<TrackId>)>,
}

/// Parses `--map-path` rules (`(from, to)` pairs) into a [`truelib_paths::PathMap`].
pub(crate) fn build_path_map(
    rules: &[(String, String)],
) -> Result<truelib_paths::PathMap, TruelibError> {
    let args: Vec<String> = rules.iter().map(|(f, t)| format!("{f}={t}")).collect();
    truelib_paths::PathMap::from_args(args)
        .map_err(|e| TruelibError::Other(format!("bad --map-path rule: {e}")))
}

/// Matches source tracks to target tracks with [`truelib_paths::TrackMatcher`] (path, name +
/// size, artist + title + duration). The source paths are already mapped.
pub(crate) fn match_tracks(source: &Library, target: &Library) -> Matches {
    let fs = truelib_paths::FsCache::new();
    let report = truelib_paths::TrackMatcher::new()
        .with_fs_cache(&fs)
        .match_libraries(source, target);
    let by_source = source
        .tracks
        .iter()
        .map(|t| report.target_of(t.id))
        .collect();
    let ambiguous = report
        .ambiguous
        .iter()
        .map(|a| (a.source, a.candidates.clone()))
        .collect();
    Matches {
        by_source,
        ambiguous,
    }
}

pub(crate) use truelib_transform::{fit, fit_cues_only};
pub use truelib_transform::{FitPolicy, LossSummary};
