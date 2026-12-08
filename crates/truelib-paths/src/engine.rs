//! Engine DJ `Track.path`: relative to the `Engine Library` folder, `/`-separated
//! (`../Music/a.mp3`).
//!
//! - Desktop: the library folder is usually `~/Music/Engine Library`.
//! - USB: the library folder is `<drive root>/Engine Library` ([`usb_library_dir`]); tracks
//!   on the same drive are stored relative to it.
//! - A track on another drive than the library cannot be relative; [`encode`] then falls
//!   back to the absolute path with `/` separators (`D:/Music/a.mp3`), and [`decode`]
//!   accepts absolute paths.

use crate::{serato, CanonicalPath, PathError};

/// Name of Engine DJ's library folder.
pub const LIBRARY_DIR_NAME: &str = "Engine Library";

/// `<drive root>/Engine Library` for the drive holding `p` (or `p` itself if it is a drive
/// root such as `E:\` or `/Volumes/USB`).
pub fn usb_library_dir(p: &CanonicalPath) -> CanonicalPath {
    serato::drive_root(p).join_segments([LIBRARY_DIR_NAME])
}

/// Path → `Track.path` relative to `library_dir` (the `Engine Library` folder).
///
/// ```
/// use truelib_paths::{engine, CanonicalPath};
/// let lib = CanonicalPath::parse(r"E:\Engine Library").unwrap();
/// let t = CanonicalPath::parse(r"E:\Music\a b.mp3").unwrap();
/// assert_eq!(engine::encode(&t, &lib), "../Music/a b.mp3");
/// ```
pub fn encode(p: &CanonicalPath, library_dir: &CanonicalPath) -> String {
    match p.relative_to(library_dir) {
        Some(segs) if !segs.is_empty() => segs.join("/"),
        _ => p.to_forward_slash_string(),
    }
}

/// `Track.path` → canonical path. Relative paths are resolved against `library_dir`; the
/// original string is `stored`.
pub fn decode(stored: &str, library_dir: &CanonicalPath) -> Result<CanonicalPath, PathError> {
    if stored.is_empty() {
        return Err(PathError::invalid(stored, "empty Engine path"));
    }
    Ok(library_dir.join(stored)?.with_original(stored))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cp(s: &str) -> CanonicalPath {
        CanonicalPath::parse(s).unwrap()
    }

    /// (track, library dir, stored)
    const TABLE: &[(&str, &str, &str)] = &[
        (
            r"C:\Users\x\Music\House\a.mp3",
            r"C:\Users\x\Music\Engine Library",
            "../House/a.mp3",
        ),
        (r"E:\Music\a.mp3", r"E:\Engine Library", "../Music/a.mp3"),
        (
            "/Users/x/Music/a #1 & 50% + 'b' Ü.mp3",
            "/Users/x/Music/Engine Library",
            "../a #1 & 50% + 'b' Ü.mp3",
        ),
        (
            "/Volumes/USB/Contents/a.mp3",
            "/Volumes/USB/Engine Library",
            "../Contents/a.mp3",
        ),
        (
            "/Users/x/Engine Library/Music/a.mp3",
            "/Users/x/Engine Library",
            "Music/a.mp3",
        ),
        (
            r"D:\Music\a.mp3",
            r"C:\Users\x\Music\Engine Library",
            "D:/Music/a.mp3",
        ),
        (
            "/Users/x/a.mp3",
            "/Volumes/USB/Engine Library",
            "../../../Users/x/a.mp3",
        ),
    ];

    #[test]
    fn table_both_directions() {
        for (native, lib, stored) in TABLE {
            let p = cp(native);
            let l = cp(lib);
            assert_eq!(encode(&p, &l), *stored, "{native}");
            let back = decode(stored, &l).unwrap();
            assert_eq!(back, p, "{stored}");
            assert_eq!(back.original(), *stored);
        }
    }

    #[test]
    fn usb_dir() {
        assert_eq!(
            usb_library_dir(&cp(r"E:\Music\a.mp3")).as_str(),
            r"E:\Engine Library"
        );
        assert_eq!(
            usb_library_dir(&cp("/Volumes/USB")).as_str(),
            "/Volumes/USB/Engine Library"
        );
        assert!(decode("", &cp(r"E:\Engine Library")).is_err());
    }
}
