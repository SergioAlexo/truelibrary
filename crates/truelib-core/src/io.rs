//! Safe write helpers for format writers (PLAN section 4.5, rule 3).
//!
//! Every format writer must leave the target either fully old or fully new, never half
//! written. Two helpers cover the two storage kinds:
//!
//! - [`atomic_write`] for whole files (XML, NML, crates, playlists): the bytes go to a
//!   temporary sibling file `<name>.<pid>.truelib-tmp`, which is flushed to disk (`fsync`)
//!   and then renamed over the target. A crash leaves either the old file or the new one,
//!   plus at worst a stray `*.truelib-tmp` file.
//! - `with_sqlite_tx` / `with_sqlite_tx_conn` for SQLite databases (Engine DJ, Mixxx,
//!   rekordbox `master.db`): every change runs inside one `IMMEDIATE` transaction that is
//!   committed only if the closure returns `Ok`. These need the crate feature **`sqlite`**
//!   (which pulls in `rusqlite`); with it enabled, `rusqlite::Error` converts into
//!   [`TruelibError::Sqlite`] so `?` works inside the closure.
//!
//! Formats call these helpers themselves; the pipeline (truelib-pipeline) handles backups
//! before calling [`Format::write`](crate::Format::write), so formats never depend on the
//! pipeline.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::TruelibError;

/// Suffix of the temporary file [`atomic_write`] writes before renaming.
pub const TMP_SUFFIX: &str = "truelib-tmp";

/// Atomically replaces (or creates) the file at `path` with `bytes`.
///
/// Steps: write `bytes` to `<file name>.<process id>.truelib-tmp` in the same directory,
/// `fsync` it, rename it over `path` (on Windows `std::fs::rename` replaces an existing
/// file), then on Unix `fsync` the directory so the rename itself is durable. If any step
/// fails the temporary file is removed and `path` is left untouched.
///
/// The parent directory must already exist; this function never creates directories, so a
/// wrong path fails instead of silently creating a library somewhere unexpected. If `path`
/// is a symlink the link is replaced by a regular file. File permissions of an existing
/// target are not copied to the new file.
///
/// # Errors
/// [`TruelibError::Io`] for any file system failure, [`TruelibError::Other`] if `path` has
/// no file name.
///
/// # Example
/// ```
/// # fn main() -> Result<(), truelib_core::TruelibError> {
/// let dir = std::env::temp_dir().join(format!("truelib-doc-{}", std::process::id()));
/// std::fs::create_dir_all(&dir)?;
/// let file = dir.join("collection.nml");
/// truelib_core::io::atomic_write(&file, b"<NML/>")?;
/// assert_eq!(std::fs::read(&file)?, b"<NML/>");
/// # std::fs::remove_dir_all(&dir)?;
/// # Ok(())
/// # }
/// ```
pub fn atomic_write(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> Result<(), TruelibError> {
    let path = path.as_ref();
    let tmp = tmp_path(path)?;
    let result = write_and_rename(&tmp, path, bytes.as_ref());
    if result.is_err() {
        // Best effort: the temp file may not exist if creating it was what failed.
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// The temporary sibling path [`atomic_write`] uses for `path`.
fn tmp_path(path: &Path) -> Result<PathBuf, TruelibError> {
    let name = path.file_name().ok_or_else(|| {
        TruelibError::Other(format!(
            "atomic_write: path has no file name: {}",
            path.display()
        ))
    })?;
    let mut tmp_name = name.to_os_string();
    tmp_name.push(format!(".{}.{TMP_SUFFIX}", std::process::id()));
    Ok(path.with_file_name(tmp_name))
}

fn write_and_rename(tmp: &Path, path: &Path, bytes: &[u8]) -> Result<(), TruelibError> {
    {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    fs::rename(tmp, path)?;
    sync_parent_dir(path);
    Ok(())
}

/// Makes the rename durable on Unix by syncing the directory entry. Windows has no
/// equivalent for directories (and `MoveFileEx` is already durable enough), so it is a no-op
/// there. Failures are ignored: the data itself is already on disk.
fn sync_parent_dir(path: &Path) {
    #[cfg(unix)]
    {
        let parent = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        if let Ok(dir) = fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(feature = "sqlite")]
pub use sqlite::{with_sqlite_tx, with_sqlite_tx_conn};

#[cfg(feature = "sqlite")]
mod sqlite {
    use std::path::Path;
    use std::time::Duration;

    use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior};

    use crate::TruelibError;

    /// How long SQLite waits for a lock held by another connection before failing.
    const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

    impl From<rusqlite::Error> for TruelibError {
        fn from(e: rusqlite::Error) -> Self {
            TruelibError::Sqlite(Box::new(e))
        }
    }

    /// Opens the **existing** SQLite database at `path` and runs `f` inside one transaction
    /// (feature `sqlite`).
    ///
    /// The transaction is `BEGIN IMMEDIATE`, so the write lock is taken up front and a
    /// concurrent writer (e.g. the DJ app, if the app-running check was overridden) makes
    /// this fail early instead of half-way. It is committed only if `f` returns `Ok`; if
    /// `f` returns `Err` or panics, everything is rolled back and the file is unchanged.
    /// SQLite waits up to 5 s for a busy lock.
    ///
    /// The database is opened read-write **without** create: a missing file is
    /// [`TruelibError::NotFound`] rather than a new empty database. To create a database, or
    /// to open one that needs special setup first (SQLCipher key for rekordbox `master.db`,
    /// pragmas), open the [`Connection`] yourself and use [`with_sqlite_tx_conn`].
    ///
    /// Because `rusqlite::Error` converts into [`TruelibError::Sqlite`], `?` works on
    /// rusqlite calls inside `f`.
    ///
    /// # Errors
    /// [`TruelibError::NotFound`] if `path` does not exist, [`TruelibError::Sqlite`] if the
    /// database cannot be opened, locked or committed, or whatever `f` returns.
    ///
    /// # Example
    /// ```
    /// # fn main() -> Result<(), truelib_core::TruelibError> {
    /// # let dir = std::env::temp_dir().join(format!("truelib-doc-sql-{}", std::process::id()));
    /// # std::fs::create_dir_all(&dir)?;
    /// # let db = dir.join("m.db");
    /// # rusqlite::Connection::open(&db)?.execute_batch("CREATE TABLE Track (id INTEGER, bpm REAL)")?;
    /// use truelib_core::io::with_sqlite_tx;
    /// let rows = with_sqlite_tx(&db, |tx| {
    ///     tx.execute("INSERT INTO Track (id, bpm) VALUES (1, 124.0)", [])?;
    ///     Ok(tx.execute("UPDATE Track SET bpm = 125.0 WHERE id = 1", [])?)
    /// })?;
    /// assert_eq!(rows, 1);
    /// # std::fs::remove_dir_all(&dir)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn with_sqlite_tx<T>(
        path: impl AsRef<Path>,
        f: impl FnOnce(&Transaction<'_>) -> Result<T, TruelibError>,
    ) -> Result<T, TruelibError> {
        let path = path.as_ref();
        if !path.is_file() {
            return Err(TruelibError::NotFound(format!(
                "SQLite database {}",
                path.display()
            )));
        }
        let mut conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        with_sqlite_tx_conn(&mut conn, f)
    }

    /// Runs `f` inside one `BEGIN IMMEDIATE` transaction on an already open connection
    /// (feature `sqlite`): committed if `f` returns `Ok`, rolled back if it returns `Err`
    /// or panics. Use this when the connection needs setup [`with_sqlite_tx`] does not do
    /// (SQLCipher key, creating a new database, pragmas).
    ///
    /// # Errors
    /// [`TruelibError::Sqlite`] if the transaction cannot start or commit, or whatever `f`
    /// returns.
    pub fn with_sqlite_tx_conn<T>(
        conn: &mut Connection,
        f: impl FnOnce(&Transaction<'_>) -> Result<T, TruelibError>,
    ) -> Result<T, TruelibError> {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        // On Err (or panic) `tx` is dropped, and rusqlite's default drop behaviour rolls back.
        let value = f(&tx)?;
        tx.commit()?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir_entries(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir)
            .expect("read_dir")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    #[test]
    fn atomic_write_creates_and_replaces_without_leftovers() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let file = tmp.path().join("rekordbox.xml");
        atomic_write(&file, b"first").expect("create");
        assert_eq!(fs::read(&file).expect("read"), b"first");
        atomic_write(&file, "second, longer content").expect("replace");
        assert_eq!(
            fs::read_to_string(&file).expect("read"),
            "second, longer content"
        );
        atomic_write(&file, b"").expect("empty");
        assert_eq!(fs::read(&file).expect("read"), b"");
        assert_eq!(dir_entries(tmp.path()), vec!["rekordbox.xml".to_string()]);
    }

    #[test]
    fn atomic_write_into_missing_dir_fails_and_creates_nothing() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let file = tmp.path().join("no-such-dir").join("a.nml");
        let err = atomic_write(&file, b"x").expect_err("must fail");
        assert!(matches!(err, TruelibError::Io(_)), "{err}");
        assert!(dir_entries(tmp.path()).is_empty());
    }

    #[test]
    fn atomic_write_failed_rename_keeps_old_target() {
        // Renaming a file over a non-empty directory fails on every OS.
        let tmp = tempfile::tempdir().expect("tempdir");
        let target = tmp.path().join("target");
        fs::create_dir(&target).expect("mkdir");
        fs::write(target.join("keep.txt"), b"keep").expect("write");
        assert!(atomic_write(&target, b"new").is_err());
        assert_eq!(fs::read(target.join("keep.txt")).expect("read"), b"keep");
        assert_eq!(dir_entries(tmp.path()), vec!["target".to_string()]);
    }

    #[test]
    fn atomic_write_rejects_path_without_file_name() {
        assert!(matches!(
            atomic_write(Path::new("/"), b"x"),
            Err(TruelibError::Other(_)) | Err(TruelibError::Io(_))
        ));
    }

    #[test]
    fn tmp_path_is_a_sibling() {
        let p = Path::new("dir").join("db.xml");
        let t = tmp_path(&p).expect("tmp");
        assert_eq!(t.parent(), p.parent());
        let name = t.file_name().expect("name").to_string_lossy().into_owned();
        assert!(name.starts_with("db.xml."), "{name}");
        assert!(name.ends_with(".truelib-tmp"), "{name}");
    }

    #[cfg(feature = "sqlite")]
    mod sqlite_tests {
        use super::super::*;
        use rusqlite::Connection;

        fn make_db(dir: &Path) -> PathBuf {
            let db = dir.join("m.db");
            Connection::open(&db)
                .expect("open")
                .execute_batch("CREATE TABLE t (id INTEGER PRIMARY KEY, v TEXT);")
                .expect("schema");
            db
        }

        fn count(db: &Path) -> i64 {
            Connection::open(db)
                .expect("open")
                .query_row("SELECT COUNT(*) FROM t", [], |r| r.get(0))
                .expect("count")
        }

        #[test]
        fn commits_on_ok() {
            let tmp = tempfile::tempdir().expect("tempdir");
            let db = make_db(tmp.path());
            let n = with_sqlite_tx(&db, |tx| {
                tx.execute("INSERT INTO t (v) VALUES ('a')", [])?;
                tx.execute("INSERT INTO t (v) VALUES ('b')", [])?;
                Ok(2)
            })
            .expect("tx");
            assert_eq!(n, 2);
            assert_eq!(count(&db), 2);
        }

        #[test]
        fn rolls_back_on_err_and_on_sql_error() {
            let tmp = tempfile::tempdir().expect("tempdir");
            let db = make_db(tmp.path());
            let r: Result<(), _> = with_sqlite_tx(&db, |tx| {
                tx.execute("INSERT INTO t (v) VALUES ('a')", [])?;
                Err(TruelibError::Other("abort".into()))
            });
            assert!(matches!(r, Err(TruelibError::Other(_))));
            assert_eq!(count(&db), 0);

            let r: Result<(), _> = with_sqlite_tx(&db, |tx| {
                tx.execute("INSERT INTO t (v) VALUES ('a')", [])?;
                tx.execute("INSERT INTO nope (v) VALUES ('a')", [])?;
                Ok(())
            });
            assert!(matches!(r, Err(TruelibError::Sqlite(_))));
            assert_eq!(count(&db), 0);
        }

        #[test]
        fn rolls_back_on_panic() {
            let tmp = tempfile::tempdir().expect("tempdir");
            let db = make_db(tmp.path());
            let db2 = db.clone();
            let res = std::panic::catch_unwind(move || {
                let _: Result<(), TruelibError> = with_sqlite_tx(&db2, |tx| {
                    tx.execute("INSERT INTO t (v) VALUES ('a')", [])?;
                    panic!("writer bug");
                });
            });
            assert!(res.is_err());
            assert_eq!(count(&db), 0);
        }

        #[test]
        fn missing_db_is_not_found_and_not_created() {
            let tmp = tempfile::tempdir().expect("tempdir");
            let db = tmp.path().join("missing.db");
            let r = with_sqlite_tx(&db, |_| Ok(()));
            assert!(matches!(r, Err(TruelibError::NotFound(_))));
            assert!(!db.exists());
        }

        #[test]
        fn conn_variant_works_on_new_db() {
            let tmp = tempfile::tempdir().expect("tempdir");
            let mut conn = Connection::open(tmp.path().join("new.db")).expect("open");
            with_sqlite_tx_conn(&mut conn, |tx| {
                tx.execute_batch("CREATE TABLE x (a INTEGER); INSERT INTO x VALUES (1);")?;
                Ok(())
            })
            .expect("tx");
            let a: i64 = conn
                .query_row("SELECT a FROM x", [], |r| r.get(0))
                .expect("row");
            assert_eq!(a, 1);
        }
    }
}
