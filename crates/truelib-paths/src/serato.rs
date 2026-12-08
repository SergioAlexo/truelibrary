//! Serato `database V2` / `.crate` paths (`pfil` / `ptrk`).
//!
//! Serato stores a path **relative to the root of the drive that holds the `_Serato_`
//! folder**, with `/` separators and no leading slash: `C:\Users\x\Music\a.mp3` is stored as
//! `Users/x/Music/a.mp3` in `C:\_Serato_` (on macOS the system drive's `_Serato_` lives in
//! `~/Music`, but paths are still relative to `/`). Tracks on an external drive are listed
//! in that drive's own `_Serato_` folder, relative to that drive.
//!
//! Use [`drive_root`] to find which drive (and so which `_Serato_` database) a track
//! belongs to.

use crate::{CanonicalPath, PathError, PathStyle};

/// Root of the drive holding `p`: `C:\`, `\\server\share`, `/Volumes/<name>` (macOS),
/// `/media/<user>/<name>` or `/run/media/<user>/<name>` (Linux), otherwise `/`.
///
/// ```
/// use truelib_paths::{serato, CanonicalPath};
/// let p = CanonicalPath::parse("/Volumes/USB/Music/a.mp3").unwrap();
/// assert_eq!(serato::drive_root(&p).as_str(), "/Volumes/USB");
/// ```
pub fn drive_root(p: &CanonicalPath) -> CanonicalPath {
    let root = p.root_path();
    if p.style() == PathStyle::Windows {
        return root;
    }
    let segs: Vec<&str> = p.segments().iter().map(String::as_str).collect();
    let keep = match segs.as_slice() {
        ["Volumes", _, ..] => 2,
        ["media", _, _, ..] => 3,
        ["run", "media", _, _, ..] => 4,
        _ => 0,
    };
    // A path that *is* the mount point (`/Volumes/USB`) is still that drive.
    root.join_segments(segs[..keep.min(segs.len())].iter().copied())
}

/// Path → Serato path relative to `drive_root` (`Users/x/Music/a.mp3`).
pub fn encode(p: &CanonicalPath, drive_root: &CanonicalPath) -> Result<String, PathError> {
    let rest = p
        .strip_prefix(drive_root)
        .ok_or_else(|| PathError::NotUnder {
            path: p.as_str().to_string(),
            base: drive_root.as_str().to_string(),
        })?;
    if rest.is_empty() {
        return Err(PathError::Unsupported {
            app: "serato",
            path: p.as_str().to_string(),
            reason: "path is the drive root".to_string(),
        });
    }
    Ok(rest.join("/"))
}

/// Serato path → canonical path under `drive_root`. A leading `/` is tolerated. The
/// original string is `stored`.
pub fn decode(stored: &str, drive_root: &CanonicalPath) -> Result<CanonicalPath, PathError> {
    let rel = stored.trim_start_matches('/');
    if rel.is_empty() {
        return Err(PathError::invalid(stored, "empty Serato path"));
    }
    Ok(drive_root
        .join_segments(rel.split('/'))
        .with_original(stored))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cp(s: &str) -> CanonicalPath {
        CanonicalPath::parse(s).unwrap()
    }

    /// (native, drive root, stored)
    const TABLE: &[(&str, &str, &str)] = &[
        (r"C:\Users\x\Music\a.mp3", r"C:\", "Users/x/Music/a.mp3"),
        (
            r"E:\DJ\a b #1 & 50% + 'c'.mp3",
            r"E:\",
            "DJ/a b #1 & 50% + 'c'.mp3",
        ),
        (
            "/Users/x/Music/Ünï 日本.mp3",
            "/",
            "Users/x/Music/Ünï 日本.mp3",
        ),
        ("/Volumes/USB/Music/a.mp3", "/Volumes/USB", "Music/a.mp3"),
        ("/media/x/USB/a.mp3", "/media/x/USB", "a.mp3"),
        ("/run/media/x/USB/a.mp3", "/run/media/x/USB", "a.mp3"),
        (r"\\nas\music\House\a.mp3", r"\\nas\music", "House/a.mp3"),
    ];

    #[test]
    fn table_both_directions() {
        for (native, root, stored) in TABLE {
            let p = cp(native);
            let r = drive_root(&p);
            assert_eq!(r.as_str(), *root, "{native}");
            assert_eq!(encode(&p, &r).unwrap(), *stored);
            let back = decode(stored, &r).unwrap();
            assert_eq!(back, p);
            assert_eq!(back.original(), *stored);
        }
    }

    #[test]
    fn leading_slash_and_case() {
        let root = cp(r"C:\");
        assert_eq!(
            decode("/Users/x/a.mp3", &root).unwrap().as_str(),
            r"C:\Users\x\a.mp3"
        );
        // Windows prefixes compare case-insensitively.
        let usb = cp(r"e:\");
        assert_eq!(encode(&cp(r"E:\a.mp3"), &usb).unwrap(), "a.mp3");
    }

    #[test]
    fn errors() {
        assert!(matches!(
            encode(&cp(r"D:\a.mp3"), &cp(r"C:\")),
            Err(PathError::NotUnder { .. })
        ));
        assert!(encode(&cp(r"C:\"), &cp(r"C:\")).is_err());
        assert!(decode("", &cp(r"C:\")).is_err());
        assert_eq!(drive_root(&cp("/Volumes")).as_str(), "/");
        assert_eq!(drive_root(&cp("/Volumes/USB")).as_str(), "/Volumes/USB");
    }
}
