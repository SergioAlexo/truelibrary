//! [`ProbeCache`]: probe each file once per conversion, and degrade gracefully when it is
//! missing.

use crate::convert::TimingWarning;
use crate::table::TimingTable;
use crate::{probe, AudioProbe};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::SystemTime;
use truelib_core::{Result, TimingFrame};
use truelib_model::FormatId;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    path: PathBuf,
    size: u64,
    mtime: Option<SystemTime>,
}

/// Thread-safe cache of [`AudioProbe`]s keyed by `(path, size, mtime)`: a file that changes
/// on disk is probed again, an unchanged one never twice. Failed probes are not cached.
#[derive(Debug, Default)]
pub struct ProbeCache {
    map: Mutex<HashMap<CacheKey, Arc<AudioProbe>>>,
}

/// The timing information for one track, from [`ProbeCache::resolve`].
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedTiming {
    /// The frame to convert this track's positions with.
    pub frame: TimingFrame,
    /// What is known about the file ([`AudioProbe::from_extension`] if it could not be read).
    pub probe: Arc<AudioProbe>,
    /// Set when the file could not be probed (then `frame` is [`TimingFrame::Gapless`]).
    pub warning: Option<TimingWarning>,
}

impl ProbeCache {
    /// An empty cache.
    pub fn new() -> ProbeCache {
        ProbeCache::default()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<CacheKey, Arc<AudioProbe>>> {
        // A panic while holding the lock cannot leave the map half-updated (single insert),
        // so a poisoned lock is safe to reuse.
        self.map.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Probes `path`, or returns the cached result if the file's size and mtime are unchanged.
    pub fn probe(&self, path: &Path) -> Result<Arc<AudioProbe>> {
        let meta = std::fs::metadata(path)?;
        let key = CacheKey {
            path: path.to_path_buf(),
            size: meta.len(),
            mtime: meta.modified().ok(),
        };
        if let Some(p) = self.lock().get(&key) {
            return Ok(Arc::clone(p));
        }
        let p = Arc::new(probe(path)?);
        self.lock().insert(key, Arc::clone(&p));
        Ok(p)
    }

    /// Number of cached probes.
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// `true` if nothing is cached.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Drops all cached probes.
    pub fn clear(&self) {
        self.lock().clear();
    }

    /// Probes `path` and looks up the frame `format` uses for it in `table`. Never fails: if
    /// the file cannot be probed, returns [`TimingFrame::Gapless`], a probe guessed from the
    /// extension and a [`TimingWarning::ProbeFailed`] to report as a loss.
    pub fn resolve_with(
        &self,
        table: &TimingTable,
        format: &FormatId,
        path: &Path,
    ) -> ResolvedTiming {
        match self.probe(path) {
            Ok(p) => ResolvedTiming {
                frame: table.frame_for(format, &p),
                probe: p,
                warning: None,
            },
            Err(e) => ResolvedTiming {
                frame: TimingFrame::Gapless,
                probe: Arc::new(AudioProbe::from_extension(path)),
                warning: Some(TimingWarning::ProbeFailed(format!(
                    "{}: {e}",
                    path.display()
                ))),
            },
        }
    }

    /// [`resolve_with`](ProbeCache::resolve_with) using the built-in table.
    pub fn resolve(&self, format: &FormatId, path: &Path) -> ResolvedTiming {
        self.resolve_with(TimingTable::builtin(), format, path)
    }
}
