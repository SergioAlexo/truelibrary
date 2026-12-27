//! Finding the file behind a canonical path when its name is stored in another Unicode form.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use unicode_normalization::{is_nfc, UnicodeNormalization};

use crate::{CanonicalPath, PathStyle};

/// Names in one directory that are not in Unicode NFC, by [`name_key`].
type Names = HashMap<String, OsString>;

/// Listings by directory, valid while the directory's modification time stays the same.
type Listings = HashMap<PathBuf, (Option<SystemTime>, Arc<Names>)>;

/// Same equality as [`CanonicalPath::match_key`], for one segment.
fn name_key(name: &str) -> String {
    let nfc: String = name.nfc().collect();
    match PathStyle::host() {
        PathStyle::Windows => nfc.to_lowercase(),
        PathStyle::Posix => nfc,
    }
}

fn non_nfc_names(dir: &Path) -> Option<Arc<Names>> {
    static LISTINGS: OnceLock<Mutex<Listings>> = OnceLock::new();
    let listings = LISTINGS.get_or_init(Mutex::default);
    let mtime = std::fs::metadata(dir).ok()?.modified().ok();
    // A poisoned lock only means another thread panicked; every entry is still complete.
    if let Some((t, names)) = listings.lock().unwrap_or_else(|e| e.into_inner()).get(dir) {
        if mtime.is_some() && *t == mtime {
            return Some(Arc::clone(names));
        }
    }
    let mut names = Names::new();
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let name = e.file_name();
        if let Some(s) = name.to_str().filter(|s| !is_nfc(s)) {
            names.insert(name_key(s), name);
        }
    }
    let names = Arc::new(names);
    listings
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(dir.to_path_buf(), (mtime, Arc::clone(&names)));
    Some(names)
}

impl CanonicalPath {
    /// The path to open the file with: [`to_path_buf`](CanonicalPath::to_path_buf), or, if
    /// nothing exists there, the same path with the names as the disk spells them.
    ///
    /// Canonical paths are in Unicode NFC, but files copied from macOS often have decomposed
    /// names (`и` + U+0306 for `й`), which Windows and Linux treat as different names. Returns
    /// `to_path_buf()` if there is no such file either. Directories are only listed for paths
    /// with non-ASCII names that do not exist as they are.
    pub fn to_disk_path(&self) -> PathBuf {
        let plain = self.to_path_buf();
        if self.as_str().is_ascii() || self.style() != PathStyle::host() || plain.exists() {
            return plain;
        }
        let mut found = self.root_path().to_path_buf();
        for seg in self.segments() {
            let next = found.join(seg);
            if seg.is_ascii() || next.exists() {
                found = next;
                continue;
            }
            match non_nfc_names(&found).and_then(|n| n.get(&name_key(seg)).cloned()) {
                Some(name) => found.push(name),
                None => return plain,
            }
        }
        if found.exists() {
            found
        } else {
            plain
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_decomposed_names() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Му\u{0438}\u{0306}"); // decomposed й in the folder too
        std::fs::create_dir(&dir).unwrap();
        let file = dir.join("Се\u{0435}\u{0308} - a.mp3");
        std::fs::write(&file, b"x").unwrap();
        let cp = CanonicalPath::from_path(&file).unwrap();
        assert!(is_nfc(cp.as_str()));
        let got = cp.to_disk_path();
        assert!(got.is_file(), "{got:?}");
        assert_eq!(CanonicalPath::from_path(&got).unwrap(), cp);

        // A file added later is found although the folder was listed before.
        let later = dir.join("e\u{0301}.mp3");
        let cp = CanonicalPath::from_path(&later).unwrap();
        assert_eq!(cp.to_disk_path(), cp.to_path_buf());
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&later, b"x").unwrap();
        assert!(cp.to_disk_path().is_file());
    }

    #[test]
    fn prefers_the_composed_name_and_keeps_missing_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let composed = tmp.path().join("\u{00e9}.mp3");
        std::fs::write(&composed, b"x").unwrap();
        let cp = CanonicalPath::from_path(&composed).unwrap();
        assert_eq!(cp.to_disk_path(), cp.to_path_buf());
        for missing in ["\u{00fc}.mp3", "a.mp3", "\u{00fc}/\u{00e9}.mp3"] {
            let cp = CanonicalPath::from_path(&tmp.path().join(missing)).unwrap();
            assert_eq!(cp.to_disk_path(), cp.to_path_buf());
        }
    }
}
