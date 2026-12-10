//! Cached file-system lookups ([`FsCache`], [`exists_cached`]).
//!
//! Large libraries (100k tracks) check the same paths several times (path mapping report,
//! matching by size, writers). One `metadata` call per distinct path is enough.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Copy)]
struct Entry {
    exists: bool,
    /// Size in bytes for regular files.
    size: Option<u64>,
}

/// Thread-safe cache of `exists` / file size per path. Paths are cached as given (no
/// canonicalisation), so pass canonical paths for the best hit rate.
#[derive(Debug, Default)]
pub struct FsCache {
    map: Mutex<HashMap<PathBuf, Entry>>,
}

impl FsCache {
    /// Empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    fn lookup(&self, p: &Path) -> Entry {
        // A poisoned lock only means another thread panicked mid-insert; the map is still
        // a valid cache, so keep using it.
        let mut map = self.map.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(e) = map.get(p) {
            return *e;
        }
        let e = match std::fs::metadata(p) {
            Ok(m) => Entry {
                exists: true,
                size: m.is_file().then_some(m.len()),
            },
            Err(_) => Entry {
                exists: false,
                size: None,
            },
        };
        map.insert(p.to_path_buf(), e);
        e
    }

    /// Whether `p` exists (file or directory). Cached after the first call.
    pub fn exists(&self, p: &Path) -> bool {
        self.lookup(p).exists
    }

    /// Size of the regular file at `p`, `None` if missing or not a file. Cached.
    pub fn file_size(&self, p: &Path) -> Option<u64> {
        self.lookup(p).size
    }

    /// Forgets `p` (after a writer created or removed it).
    pub fn invalidate(&self, p: &Path) {
        self.map.lock().unwrap_or_else(|e| e.into_inner()).remove(p);
    }

    /// Forgets everything.
    pub fn clear(&self) {
        self.map.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    /// Number of cached paths.
    pub fn len(&self) -> usize {
        self.map.lock().unwrap_or_else(|e| e.into_inner()).len()
    }

    /// Whether nothing is cached.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Process-wide [`FsCache`].
pub fn global_cache() -> &'static FsCache {
    static CACHE: OnceLock<FsCache> = OnceLock::new();
    CACHE.get_or_init(FsCache::new)
}

/// `p.exists()` through the process-wide cache ([`global_cache`]).
pub fn exists_cached(p: &Path) -> bool {
    global_cache().exists(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caches_and_invalidates() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("a.mp3");
        let cache = FsCache::new();
        assert!(!cache.exists(&f));
        std::fs::write(&f, b"12345").unwrap();
        // Still cached as missing.
        assert!(!cache.exists(&f));
        assert_eq!(cache.len(), 1);
        cache.invalidate(&f);
        assert!(cache.exists(&f));
        assert_eq!(cache.file_size(&f), Some(5));
        assert!(cache.exists(dir.path()));
        assert_eq!(cache.file_size(dir.path()), None);
        cache.clear();
        assert!(cache.is_empty());
        assert!(exists_cached(&f));
        assert!(!exists_cached(&dir.path().join("missing.mp3")));
    }
}
