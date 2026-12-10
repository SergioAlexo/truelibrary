//! Backups taken before every write (PLAN section 4.5, rule 2), and restore.
//!
//! Layout of one backup:
//!
//! ```text
//! <root>/<UTC yyyymmddThhmmssZ>-<target format>[-N]/
//!     manifest.json         BackupManifest
//!     files/<drive>/<path>  copy of each original file, relative structure preserved
//! ```

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use truelib_core::{io::atomic_write, TruelibError};
use truelib_model::{DateTimeUtc, FormatId};

const MANIFEST: &str = "manifest.json";
const FILES_DIR: &str = "files";

/// Where backups live and how to take, list and restore them.
#[derive(Debug, Clone)]
pub struct BackupStore {
    root: PathBuf,
}

/// The manifest of one backup (`manifest.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupManifest {
    /// Backup ID (the directory name), used by `truelib backup restore <id>`.
    pub id: String,
    /// When the backup was taken.
    pub created_at: DateTimeUtc,
    /// Format that was about to be written.
    pub target: FormatId,
    /// One entry per file.
    pub files: Vec<BackupEntry>,
}

/// One backed-up file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackupEntry {
    /// Absolute path of the original file.
    pub original: PathBuf,
    /// Path of the copy, relative to the backup directory. `None` if the file did not exist
    /// before the write: restoring then deletes the file the write created.
    pub stored: Option<PathBuf>,
    /// SHA-256 of the original content (lower-case hex), `None` if it did not exist.
    pub sha256: Option<String>,
    /// Size in bytes, `None` if it did not exist.
    pub size: Option<u64>,
}

/// What [`BackupStore::restore`] did.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RestoreReport {
    /// Files written back to their original content.
    pub restored: Vec<PathBuf>,
    /// Files deleted because they did not exist before the write.
    pub removed: Vec<PathBuf>,
}

impl BackupStore {
    /// A store rooted at `root` (created on first backup).
    pub fn new(root: impl Into<PathBuf>) -> BackupStore {
        BackupStore { root: root.into() }
    }

    /// `<data_dir>/truelib/backups`, where `data_dir` is the per-user data directory
    /// (`%APPDATA%` on Windows, `~/Library/Application Support` on macOS,
    /// `$XDG_DATA_HOME` or `~/.local/share` on Linux).
    ///
    /// # Errors
    /// [`TruelibError::NotFound`] if the OS reports no home directory.
    pub fn default_root() -> Result<PathBuf, TruelibError> {
        let base = directories::BaseDirs::new()
            .ok_or_else(|| TruelibError::NotFound("user data directory".into()))?;
        Ok(base.data_dir().join("truelib").join("backups"))
    }

    /// The store at [`default_root`](BackupStore::default_root).
    ///
    /// # Errors
    /// As [`default_root`](BackupStore::default_root).
    pub fn system() -> Result<BackupStore, TruelibError> {
        Ok(BackupStore::new(Self::default_root()?))
    }

    /// The root directory.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Backs up `files` before writing `target`. Directories are backed up recursively;
    /// paths that do not exist are recorded so that restore removes them again.
    ///
    /// # Errors
    /// [`TruelibError::Io`] if a file cannot be read or the backup cannot be written. A
    /// failed backup leaves no partial backup directory behind (best effort).
    pub fn create(
        &self,
        target: &FormatId,
        files: &[PathBuf],
    ) -> Result<BackupManifest, TruelibError> {
        fs::create_dir_all(&self.root)?;
        let now = chrono::Utc::now();
        let (id, dir) = self.new_backup_dir(&format!(
            "{}-{}",
            now.format("%Y%m%dT%H%M%SZ"),
            sanitize(target.as_str())
        ))?;
        match self.fill(&dir, &id, now, target, files) {
            Ok(m) => Ok(m),
            Err(e) => {
                let _ = fs::remove_dir_all(&dir);
                Err(e)
            }
        }
    }

    fn new_backup_dir(&self, base: &str) -> Result<(String, PathBuf), TruelibError> {
        for n in 1..1000 {
            let id = if n == 1 {
                base.to_string()
            } else {
                format!("{base}-{n}")
            };
            let dir = self.root.join(&id);
            match fs::create_dir(&dir) {
                Ok(()) => return Ok((id, dir)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
        Err(TruelibError::Other(format!(
            "too many backups named {base} in {}",
            self.root.display()
        )))
    }

    fn fill(
        &self,
        dir: &Path,
        id: &str,
        created_at: DateTimeUtc,
        target: &FormatId,
        files: &[PathBuf],
    ) -> Result<BackupManifest, TruelibError> {
        let mut all = Vec::new();
        for f in files {
            expand(f, &mut all)?;
        }
        let mut entries = Vec::new();
        for original in all {
            if entries.iter().any(|e: &BackupEntry| e.original == original) {
                continue;
            }
            if !original.exists() {
                entries.push(BackupEntry {
                    original,
                    stored: None,
                    sha256: None,
                    size: None,
                });
                continue;
            }
            let rel = Path::new(FILES_DIR).join(relative_store_path(&original));
            let dst = dir.join(&rel);
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)?;
            }
            let (sha, size) = copy_hashing(&original, &dst)?;
            entries.push(BackupEntry {
                original,
                stored: Some(rel),
                sha256: Some(sha),
                size: Some(size),
            });
        }
        let manifest = BackupManifest {
            id: id.to_string(),
            created_at,
            target: target.clone(),
            files: entries,
        };
        let json = serde_json::to_vec_pretty(&manifest)
            .map_err(|e| TruelibError::Other(format!("backup manifest: {e}")))?;
        atomic_write(dir.join(MANIFEST), json)?;
        Ok(manifest)
    }

    /// All backups, oldest first. Directories without a readable manifest are skipped.
    ///
    /// # Errors
    /// [`TruelibError::Io`] if the root exists but cannot be listed.
    pub fn list(&self) -> Result<Vec<BackupManifest>, TruelibError> {
        if !self.root.exists() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        for e in fs::read_dir(&self.root)? {
            let e = e?;
            if let Some(id) = e.file_name().to_str() {
                if let Ok(m) = self.get(id) {
                    out.push(m);
                }
            }
        }
        out.sort_by(|a, b| (a.created_at, &a.id).cmp(&(b.created_at, &b.id)));
        Ok(out)
    }

    /// The manifest of backup `id`.
    ///
    /// # Errors
    /// [`TruelibError::NotFound`] if there is no such backup, [`TruelibError::Other`] for an
    /// invalid ID or unreadable manifest.
    pub fn get(&self, id: &str) -> Result<BackupManifest, TruelibError> {
        let dir = self.dir_of(id)?;
        let path = dir.join(MANIFEST);
        if !path.is_file() {
            return Err(TruelibError::NotFound(format!("backup {id}")));
        }
        let bytes = fs::read(&path)?;
        serde_json::from_slice(&bytes)
            .map_err(|e| TruelibError::Other(format!("backup {id}: bad manifest: {e}")))
    }

    /// Restores backup `id`: every backed-up file gets its original bytes back (written
    /// atomically, parent directories recreated if needed) and files that did not exist at
    /// backup time are deleted. Every stored copy is checked against its SHA-256 **before**
    /// anything is touched; a corrupt backup restores nothing.
    ///
    /// Restoring does not check whether the DJ app is running; callers should (the CLI
    /// does).
    ///
    /// # Errors
    /// [`TruelibError::NotFound`] for an unknown backup, [`TruelibError::Other`] if a stored
    /// copy is missing or fails its checksum, [`TruelibError::Io`] on write failure.
    pub fn restore(&self, id: &str) -> Result<RestoreReport, TruelibError> {
        let manifest = self.get(id)?;
        let dir = self.dir_of(id)?;
        let mut contents = Vec::new();
        for e in &manifest.files {
            match (&e.stored, &e.sha256) {
                (Some(rel), Some(sha)) => {
                    let bytes = fs::read(dir.join(rel)).map_err(|err| {
                        TruelibError::Other(format!(
                            "backup {id}: copy of {} unreadable: {err}",
                            e.original.display()
                        ))
                    })?;
                    if &hex_sha256(&bytes) != sha {
                        return Err(TruelibError::Other(format!(
                            "backup {id}: copy of {} fails its checksum; nothing restored",
                            e.original.display()
                        )));
                    }
                    contents.push(Some(bytes));
                }
                _ => contents.push(None),
            }
        }
        let mut report = RestoreReport::default();
        for (e, bytes) in manifest.files.iter().zip(contents) {
            match bytes {
                Some(bytes) => {
                    if let Some(parent) = e.original.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    atomic_write(&e.original, bytes)?;
                    report.restored.push(e.original.clone());
                }
                None => {
                    if e.original.is_file() {
                        fs::remove_file(&e.original)?;
                        report.removed.push(e.original.clone());
                    }
                }
            }
        }
        Ok(report)
    }

    fn dir_of(&self, id: &str) -> Result<PathBuf, TruelibError> {
        let valid = !id.is_empty()
            && id != "."
            && id != ".."
            && id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
        if !valid {
            return Err(TruelibError::Other(format!("invalid backup id {id:?}")));
        }
        Ok(self.root.join(id))
    }
}

/// Adds `p` (or every file below it, if it is a directory) to `out`.
fn expand(p: &Path, out: &mut Vec<PathBuf>) -> Result<(), TruelibError> {
    if p.is_dir() {
        let mut children: Vec<PathBuf> = fs::read_dir(p)?
            .map(|e| e.map(|e| e.path()))
            .collect::<Result<_, _>>()?;
        children.sort();
        for c in children {
            expand(&c, out)?;
        }
    } else {
        out.push(p.to_path_buf());
    }
    Ok(())
}

/// `C:\Music\a.mp3` → `C/Music/a.mp3`; `/home/x/a` → `home/x/a`.
fn relative_store_path(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::Prefix(pre) => {
                let s = pre.as_os_str().to_string_lossy();
                let cleaned = sanitize(s.trim_start_matches(['\\', '/', '?', '.']));
                if !cleaned.is_empty() {
                    out.push(cleaned);
                }
            }
            Component::RootDir | Component::CurDir => {}
            Component::ParentDir => out.push("_up_"),
            Component::Normal(s) => out.push(s),
        }
    }
    out
}

/// Keeps `[A-Za-z0-9._-]`, maps everything else (`:` `\` `/` spaces) to `_`, trims `_`.
fn sanitize(s: &str) -> String {
    let mapped: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = mapped.trim_matches('_');
    // "C:" becomes "C" rather than "C_".
    trimmed.to_string()
}

fn copy_hashing(src: &Path, dst: &Path) -> Result<(String, u64), TruelibError> {
    let mut input = File::open(src)?;
    let mut output = File::create(dst)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        output.write_all(&buf[..n])?;
        size += n as u64;
    }
    output.sync_all()?;
    Ok((to_hex(&hasher.finalize()), size))
}

fn hex_sha256(bytes: &[u8]) -> String {
    to_hex(&Sha256::digest(bytes))
}

fn to_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        // Writing to a String cannot fail.
        let _ = write!(s, "{b:02x}");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_paths_are_relative() {
        assert_eq!(
            relative_store_path(Path::new("/home/x/a.nml")),
            PathBuf::from("home/x/a.nml")
        );
        #[cfg(windows)]
        assert_eq!(
            relative_store_path(Path::new(r"C:\Music\a b.mp3")),
            PathBuf::from("C").join("Music").join("a b.mp3")
        );
        assert_eq!(sanitize("rekordbox-xml"), "rekordbox-xml");
        assert_eq!(sanitize("C:"), "C");
    }

    #[test]
    fn sha256_hex() {
        assert_eq!(
            hex_sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn create_list_restore() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let lib_dir = tmp.path().join("lib");
        fs::create_dir_all(lib_dir.join("sub")).expect("mkdir");
        let a = lib_dir.join("a.xml");
        let b = lib_dir.join("sub").join("b.crate");
        let new = lib_dir.join("new.db");
        fs::write(&a, b"original a").expect("write");
        fs::write(&b, [0u8, 1, 2, 255]).expect("write");

        let store = BackupStore::new(tmp.path().join("backups"));
        assert!(store.list().expect("list").is_empty());
        let m = store
            .create(
                &FormatId::SERATO,
                &[a.clone(), lib_dir.join("sub"), new.clone()],
            )
            .expect("backup");
        assert_eq!(m.files.len(), 3);
        assert_eq!(m.files[0].size, Some(10));
        assert!(m.files[2].stored.is_none());
        let m2 = store
            .create(&FormatId::SERATO, std::slice::from_ref(&a))
            .expect("backup 2");
        assert_ne!(m.id, m2.id);
        assert_eq!(store.list().expect("list").len(), 2);

        fs::write(&a, b"changed").expect("write");
        fs::remove_file(&b).expect("rm");
        fs::write(&new, b"created by write").expect("write");
        let r = store.restore(&m.id).expect("restore");
        assert_eq!(r.restored.len(), 2);
        assert_eq!(r.removed, vec![new.clone()]);
        assert_eq!(fs::read(&a).expect("read"), b"original a");
        assert_eq!(fs::read(&b).expect("read"), [0u8, 1, 2, 255]);
        assert!(!new.exists());
    }

    #[test]
    fn corrupt_backup_restores_nothing() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let a = tmp.path().join("a.xml");
        fs::write(&a, b"original").expect("write");
        let store = BackupStore::new(tmp.path().join("backups"));
        let m = store
            .create(&FormatId::TRAKTOR, std::slice::from_ref(&a))
            .expect("backup");
        let stored = store
            .root()
            .join(&m.id)
            .join(m.files[0].stored.as_ref().expect("stored"));
        fs::write(stored, b"tampered").expect("write");
        fs::write(&a, b"current").expect("write");
        assert!(matches!(store.restore(&m.id), Err(TruelibError::Other(_))));
        assert_eq!(fs::read(&a).expect("read"), b"current");
    }

    #[test]
    fn bad_ids() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let store = BackupStore::new(tmp.path());
        assert!(matches!(store.get("../x"), Err(TruelibError::Other(_))));
        assert!(matches!(store.get(".."), Err(TruelibError::Other(_))));
        assert!(matches!(
            store.restore("20260101T000000Z-traktor"),
            Err(TruelibError::NotFound(_))
        ));
    }
}
