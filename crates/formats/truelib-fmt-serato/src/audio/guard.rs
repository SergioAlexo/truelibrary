//! The audio-payload guard: every modification of an audio file goes through
//! [`guarded_rewrite`].
//!
//! Protocol (the original file is only ever replaced by an atomic rename, and only after
//! every check passed):
//!
//! 1. Hash the audio payload of the original ([`payload_hash`]). A file that cannot be hashed
//!    is never touched ([`GuardError::Unhashable`]).
//! 2. Copy the original to a backup file next to it (`*.truelib-bak-<pid>`) and to a work
//!    file (`*.truelib-tmp-<pid>`).
//! 3. Let the caller edit the **work file** only.
//! 4. Hash the work file; if the payload differs, delete it and report
//!    [`GuardError::PayloadChanged`]. The original was never modified.
//! 5. Atomically rename the work file over the original and hash the result again. If that
//!    fails or differs, the original is restored from the backup copy.
//! 6. Delete the backup.
//!
//! On any error the temporary files are removed; the original is bit-identical to what it
//! was before the call (or restored to it).

use std::fs;
use std::path::{Path, PathBuf};

use super::payload::{payload_hash, Hash};

/// Why a guarded rewrite did not happen.
#[derive(Debug, thiserror::Error)]
pub enum GuardError {
    /// The file cannot be hashed (unsupported or damaged container, read-only, symlink, ...).
    /// It was not touched.
    #[error("{0}")]
    Unhashable(String),
    /// The editing step failed. The original was not touched.
    #[error("tag write failed: {0}")]
    Edit(String),
    /// The audio payload of the edited copy differs from the original. The original was not
    /// touched.
    #[error("audio payload changed by the tag write; the file was left untouched")]
    PayloadChanged,
    /// Putting the edited file in place failed; the original is intact.
    #[error("could not replace the file: {0}")]
    Commit(String),
    /// The file was replaced but the check afterwards failed; the original was restored from
    /// the backup copy.
    #[error("post-write check failed ({0}); the original was restored")]
    Restored(String),
    /// The post-write check failed AND the restore failed. The backup copy was kept.
    #[error("post-write check failed ({0}) and restoring failed ({1}); backup kept at {2}")]
    RestoreFailed(String, String, String),
}

fn sibling(path: &Path, kind: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".truelib-{kind}-{}", std::process::id()));
    path.with_file_name(name)
}

/// Rewrites `path` through `edit`, which receives the path of a private copy to modify.
///
/// # Errors
/// See [`GuardError`]. In every error case the original file is unchanged.
pub fn guarded_rewrite<F>(path: &Path, edit: F) -> Result<(), GuardError>
where
    F: FnOnce(&Path) -> Result<(), String>,
{
    guarded_rewrite_with(path, edit, &|p| payload_hash(p).map(|(_, h)| h))
}

/// [`guarded_rewrite`] with an injectable hash function (tests).
pub(crate) fn guarded_rewrite_with<F>(
    path: &Path,
    edit: F,
    hash: &dyn Fn(&Path) -> Result<Hash, String>,
) -> Result<(), GuardError>
where
    F: FnOnce(&Path) -> Result<(), String>,
{
    let meta = fs::symlink_metadata(path)
        .map_err(|e| GuardError::Unhashable(format!("{}: {e}", path.display())))?;
    if !meta.is_file() {
        return Err(GuardError::Unhashable(format!(
            "{}: not a regular file (symlinks are not followed)",
            path.display()
        )));
    }
    if meta.permissions().readonly() {
        return Err(GuardError::Unhashable(format!(
            "{}: read-only",
            path.display()
        )));
    }
    let before = hash(path).map_err(|e| {
        GuardError::Unhashable(format!(
            "{}: cannot hash audio payload: {e}",
            path.display()
        ))
    })?;

    let tmp = sibling(path, "tmp");
    let bak = sibling(path, "bak");
    let cleanup = |p: &Path| {
        let _ = fs::remove_file(p);
    };
    cleanup(&tmp);
    cleanup(&bak);
    if let Err(e) = fs::copy(path, &bak) {
        cleanup(&bak);
        return Err(GuardError::Commit(format!("backup copy: {e}")));
    }
    if let Err(e) = fs::copy(path, &tmp) {
        cleanup(&tmp);
        cleanup(&bak);
        return Err(GuardError::Commit(format!("work copy: {e}")));
    }

    let fail = |e: GuardError| {
        cleanup(&tmp);
        cleanup(&bak);
        Err(e)
    };

    if let Err(e) = edit(&tmp) {
        return fail(GuardError::Edit(e));
    }
    match hash(&tmp) {
        Ok(h) if h == before => {}
        Ok(_) => return fail(GuardError::PayloadChanged),
        Err(e) => {
            return fail(GuardError::Edit(format!(
                "edited copy cannot be hashed: {e}"
            )))
        }
    }

    // Commit: an atomic replace.
    if let Err(e) = fs::rename(&tmp, path) {
        return fail(GuardError::Commit(e.to_string()));
    }
    let post = match hash(path) {
        Ok(h) if h == before => Ok(()),
        Ok(_) => Err("audio payload differs after the replace".to_string()),
        Err(e) => Err(format!("cannot hash the replaced file: {e}")),
    };
    match post {
        Ok(()) => {
            cleanup(&bak);
            Ok(())
        }
        Err(why) => {
            // Restore through a fresh work copy so the restore is itself an atomic rename.
            let restore = fs::copy(&bak, &tmp)
                .and_then(|_| fs::rename(&tmp, path))
                .map_err(|e| e.to_string());
            match restore {
                Ok(()) => {
                    cleanup(&tmp);
                    cleanup(&bak);
                    Err(GuardError::Restored(why))
                }
                Err(re) => {
                    cleanup(&tmp);
                    Err(GuardError::RestoreFailed(
                        why,
                        re,
                        bak.display().to_string(),
                    ))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn mp3(dir: &Path) -> PathBuf {
        let p = dir.join("a.mp3");
        let mut v = vec![0xFFu8, 0xFB, 0x90, 0x00];
        v.extend((0..2000u32).map(|i| (i % 253) as u8));
        fs::write(&p, v).unwrap();
        p
    }

    fn leftovers(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn success_replaces_and_cleans_up() {
        let d = tempfile::tempdir().unwrap();
        let p = mp3(d.path());
        guarded_rewrite(&p, |t| {
            // An ID3v2 tag in front: the payload is unchanged.
            let mut v = b"ID3\x03\x00\x00\x00\x00\x00\x04abcd".to_vec();
            v.extend(fs::read(t).unwrap());
            fs::write(t, v).map_err(|e| e.to_string())
        })
        .unwrap();
        assert!(fs::read(&p).unwrap().starts_with(b"ID3"));
        assert_eq!(leftovers(d.path()), vec!["a.mp3"]);
    }

    #[test]
    fn failing_edit_leaves_original_and_no_temp_files() {
        let d = tempfile::tempdir().unwrap();
        let p = mp3(d.path());
        let orig = fs::read(&p).unwrap();
        let err = guarded_rewrite(&p, |t| {
            // Simulate a write that dies halfway: truncate, then fail.
            let f = fs::OpenOptions::new().write(true).open(t).unwrap();
            f.set_len(10).unwrap();
            Err("disk full".to_string())
        })
        .unwrap_err();
        assert!(matches!(err, GuardError::Edit(_)), "{err}");
        assert_eq!(fs::read(&p).unwrap(), orig);
        assert_eq!(leftovers(d.path()), vec!["a.mp3"]);
    }

    #[test]
    fn corrupting_edit_is_detected_and_not_committed() {
        let d = tempfile::tempdir().unwrap();
        let p = mp3(d.path());
        let orig = fs::read(&p).unwrap();
        let err = guarded_rewrite(&p, |t| {
            let mut v = fs::read(t).unwrap();
            v[500] ^= 0xFF; // flip one audio byte
            fs::write(t, v).map_err(|e| e.to_string())
        })
        .unwrap_err();
        assert!(matches!(err, GuardError::PayloadChanged), "{err}");
        assert_eq!(fs::read(&p).unwrap(), orig);
        assert_eq!(leftovers(d.path()), vec!["a.mp3"]);
    }

    #[test]
    fn truncating_edit_that_still_hashes_differently_is_detected() {
        let d = tempfile::tempdir().unwrap();
        let p = mp3(d.path());
        let orig = fs::read(&p).unwrap();
        let err = guarded_rewrite(&p, |t| {
            let f = fs::OpenOptions::new().write(true).open(t).unwrap();
            f.set_len(1000).unwrap();
            Ok(())
        })
        .unwrap_err();
        assert!(matches!(err, GuardError::PayloadChanged), "{err}");
        assert_eq!(fs::read(&p).unwrap(), orig);
    }

    #[test]
    fn post_commit_mismatch_restores_the_original() {
        let d = tempfile::tempdir().unwrap();
        let p = mp3(d.path());
        let orig = fs::read(&p).unwrap();
        // Calls: 1 = original, 2 = work copy, 3 = file after the replace (made to differ),
        // 4+ = never (the restore is not hashed).
        let calls = Cell::new(0u32);
        let hash = |q: &Path| -> Result<Hash, String> {
            let n = calls.get() + 1;
            calls.set(n);
            let (_, h) = payload_hash(q)?;
            if n == 3 {
                let mut bad = h;
                bad[0] ^= 1;
                return Ok(bad);
            }
            Ok(h)
        };
        let err = guarded_rewrite_with(
            &p,
            |t| {
                let mut v = b"ID3\x03\x00\x00\x00\x00\x00\x02ab".to_vec();
                v.extend(fs::read(t).unwrap());
                fs::write(t, v).map_err(|e| e.to_string())
            },
            &hash,
        )
        .unwrap_err();
        assert!(matches!(err, GuardError::Restored(_)), "{err}");
        assert_eq!(fs::read(&p).unwrap(), orig, "original must be restored");
        assert_eq!(leftovers(d.path()), vec!["a.mp3"]);
    }

    #[test]
    fn unhashable_and_missing_files_are_never_touched() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("notes.txt");
        fs::write(&p, b"definitely not audio").unwrap();
        let called = Cell::new(false);
        let err = guarded_rewrite(&p, |_| {
            called.set(true);
            Ok(())
        })
        .unwrap_err();
        assert!(matches!(err, GuardError::Unhashable(_)), "{err}");
        assert!(!called.get(), "edit must not run for an unhashable file");
        assert_eq!(fs::read(&p).unwrap(), b"definitely not audio");
        let err = guarded_rewrite(&d.path().join("nope.mp3"), |_| Ok(())).unwrap_err();
        assert!(matches!(err, GuardError::Unhashable(_)));
        assert_eq!(leftovers(d.path()), vec!["notes.txt"]);
    }
}
