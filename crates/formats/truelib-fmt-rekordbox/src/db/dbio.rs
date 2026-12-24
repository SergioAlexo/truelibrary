//! File-level plumbing of the master.db writer: decrypt a temporary copy, re-encrypt, verify
//! and swap. No SQL about rekordbox's tables lives here.
//!
//! The target is never opened in place. The sequence is
//!
//! 1. refuse if a non-empty `-wal` sits next to the database (rekordbox did not shut down
//!    cleanly; its newest data would be missing from the copy we edit),
//! 2. decrypt (SQLCipher 4, via rb-exp) or copy (plain SQLite, tests) into a temp dir,
//! 3. the caller edits the copy inside one transaction,
//! 4. encrypt the copy into `<name>.<pid>.truelib-tmp` next to the target, re-read it
//!    (HMAC check, `PRAGMA integrity_check`, caller verification),
//! 5. rename it over the target.

use std::path::{Path, PathBuf};

use rb_exp::sqlcipher::{decrypt_database, encrypt_database, REKORDBOX_PASSPHRASE};
use rusqlite::{Connection, OpenFlags};
use truelib_core::io::TMP_SUFFIX;
use truelib_core::TruelibError;

/// A temporary file that is deleted when dropped unless [`Tmp::keep`] was called.
pub(super) struct Tmp(pub PathBuf, bool);

impl Tmp {
    pub fn new(path: PathBuf) -> Tmp {
        Tmp(path, false)
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        if !self.1 {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

/// The side files rekordbox keeps next to `master.db`.
pub(super) fn sidecars(db: &Path) -> [PathBuf; 2] {
    let side = |suffix: &str| {
        let mut n = db.as_os_str().to_os_string();
        n.push(suffix);
        PathBuf::from(n)
    };
    [side("-wal"), side("-shm")]
}

/// Refuses a database with un-checkpointed WAL content. Reads replay the WAL; writes never do
/// (rekordbox may still be running and would overwrite our swap).
pub(super) fn refuse_wal(db: &Path) -> Result<(), TruelibError> {
    let [wal, _] = sidecars(db);
    if std::fs::metadata(&wal)
        .map(|m| m.len() > 0)
        .unwrap_or(false)
    {
        return Err(TruelibError::Other(format!(
            "rekordbox-db: {} is not empty, so rekordbox did not shut down cleanly (or is still \
             running). Close rekordbox completely, let it exit, and try again.",
            wal.display()
        )));
    }
    Ok(())
}

fn sql_err(m: String) -> TruelibError {
    TruelibError::Sqlite(m.into())
}

/// An editable plain-SQLite copy of the target.
pub(super) struct Working {
    pub plain: PathBuf,
    /// SQLCipher salt of the original (re-used when encrypting again); `None` for plain files.
    pub salt: Option<[u8; 16]>,
}

/// Creates the plain copy at `plain` (decrypting if needed).
pub(super) fn open_copy(target: &Path, plain: &Path) -> Result<Working, TruelibError> {
    if super::is_plain_sqlite(target)? {
        std::fs::copy(target, plain)?;
        return Ok(Working {
            plain: plain.to_path_buf(),
            salt: None,
        });
    }
    let mut salt = [0u8; 16];
    {
        use std::io::Read;
        std::fs::File::open(target)?.read_exact(&mut salt)?;
    }
    decrypt_database(target, plain, REKORDBOX_PASSPHRASE).map_err(sql_err)?;
    Ok(Working {
        plain: plain.to_path_buf(),
        salt: Some(salt),
    })
}

/// Writes the edited copy next to `target` as a temp file (encrypted again if the original
/// was). Returns the guard of the new file.
pub(super) fn stage(target: &Path, w: &Working) -> Result<Tmp, TruelibError> {
    let name = target
        .file_name()
        .ok_or_else(|| TruelibError::Other("master.db path has no file name".into()))?;
    let mut tmp_name = name.to_os_string();
    tmp_name.push(format!(".{}.{TMP_SUFFIX}", std::process::id()));
    let tmp = Tmp::new(target.with_file_name(tmp_name));
    match w.salt {
        Some(salt) => {
            encrypt_database(&w.plain, &tmp.0, REKORDBOX_PASSPHRASE, salt).map_err(sql_err)?;
        }
        None => {
            std::fs::copy(&w.plain, &tmp.0)?;
        }
    }
    Ok(tmp)
}

/// Decrypts (or copies) `staged` into `scratch` and runs `PRAGMA integrity_check` on it.
pub(super) fn integrity_check(
    staged: &Path,
    scratch: &Path,
    encrypted: bool,
) -> Result<(), TruelibError> {
    let _ = std::fs::remove_file(scratch);
    if encrypted {
        decrypt_database(staged, scratch, REKORDBOX_PASSPHRASE).map_err(sql_err)?;
    } else {
        std::fs::copy(staged, scratch)?;
    }
    let conn = Connection::open_with_flags(scratch, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let rows: Vec<String> = conn
        .prepare("PRAGMA integrity_check")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<_, _>>()?;
    drop(conn);
    if rows != ["ok"] {
        return Err(TruelibError::Other(format!(
            "rekordbox-db: integrity_check of the written database failed: {}",
            rows.join("; ")
        )));
    }
    Ok(())
}

/// Atomically replaces `target` with the staged file.
pub(super) fn swap(target: &Path, mut staged: Tmp) -> Result<(), TruelibError> {
    std::fs::rename(&staged.0, target)?;
    staged.1 = true; // renamed away: nothing to delete
    Ok(())
}
