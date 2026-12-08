//! Playlist files: M3U/M3U8, PLS and XSPF. Re-exported at the crate root as `m3u`, `pls`,
//! `xspf`.

use crate::{file_url, CanonicalPath, FileUrlHost, PathError, PathStyle};

/// Whether a playlist writer stores absolute or relative entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EntryMode {
    /// Absolute paths (M3U/PLS) or `file:///` URLs (XSPF).
    #[default]
    Absolute,
    /// Relative to the playlist file's directory. Falls back to absolute when the track is
    /// on another drive.
    Relative,
}

/// Shared M3U/PLS decoding: `file:` URL, absolute path, or relative to `playlist_dir`.
fn decode_plain(entry: &str, playlist_dir: &CanonicalPath) -> Result<CanonicalPath, PathError> {
    let e = entry.trim();
    if e.is_empty() {
        return Err(PathError::invalid(entry, "empty playlist entry"));
    }
    if file_url::is_file_url(e) {
        return file_url::decode(e);
    }
    if file_url::is_other_url(e) {
        return Err(PathError::NotFileUrl(e.to_string()));
    }
    Ok(playlist_dir.join(e)?.with_original(entry))
}

fn encode_plain(p: &CanonicalPath, playlist_dir: &CanonicalPath, mode: EntryMode) -> String {
    if mode == EntryMode::Relative {
        if let Some(segs) = p.relative_to(playlist_dir) {
            if !segs.is_empty() {
                return segs.join(&p.style().separator().to_string());
            }
        }
    }
    p.as_str().to_string()
}

/// M3U / M3U8 entry lines: native paths (`C:\Music\a.mp3`, `..\Music\a.mp3`,
/// `/Users/x/a.mp3`) or `file:` URLs.
pub mod m3u {
    use super::*;

    /// Path → entry line (native separators).
    ///
    /// ```
    /// use truelib_paths::{m3u, CanonicalPath, EntryMode};
    /// let dir = CanonicalPath::parse(r"C:\Music\Lists").unwrap();
    /// let t = CanonicalPath::parse(r"C:\Music\a.mp3").unwrap();
    /// assert_eq!(m3u::encode(&t, &dir, EntryMode::Relative), r"..\a.mp3");
    /// assert_eq!(m3u::encode(&t, &dir, EntryMode::Absolute), r"C:\Music\a.mp3");
    /// ```
    pub fn encode(p: &CanonicalPath, playlist_dir: &CanonicalPath, mode: EntryMode) -> String {
        encode_plain(p, playlist_dir, mode)
    }

    /// Entry line → path. Relative entries resolve against `playlist_dir`; `file:` URLs
    /// are decoded; other URLs (`http://`) give [`PathError::NotFileUrl`]. Surrounding
    /// whitespace is ignored; `#EXTINF` lines must be filtered out by the caller.
    pub fn decode(entry: &str, playlist_dir: &CanonicalPath) -> Result<CanonicalPath, PathError> {
        decode_plain(entry, playlist_dir)
    }
}

/// PLS `FileN=` values: same rules as [`m3u`].
pub mod pls {
    use super::*;

    /// Path → `FileN` value.
    pub fn encode(p: &CanonicalPath, playlist_dir: &CanonicalPath, mode: EntryMode) -> String {
        encode_plain(p, playlist_dir, mode)
    }

    /// `FileN` value → path.
    pub fn decode(entry: &str, playlist_dir: &CanonicalPath) -> Result<CanonicalPath, PathError> {
        decode_plain(entry, playlist_dir)
    }
}

/// XSPF `<location>`: `file:///` URIs, or percent-encoded relative references.
pub mod xspf {
    use super::*;

    /// Path → `<location>` text (not yet XML-escaped).
    ///
    /// ```
    /// use truelib_paths::{xspf, CanonicalPath, EntryMode};
    /// let dir = CanonicalPath::parse("/Users/x/Lists").unwrap();
    /// let t = CanonicalPath::parse("/Users/x/Music/a b.mp3").unwrap();
    /// assert_eq!(xspf::encode(&t, &dir, EntryMode::Absolute), "file:///Users/x/Music/a%20b.mp3");
    /// assert_eq!(xspf::encode(&t, &dir, EntryMode::Relative), "../Music/a%20b.mp3");
    /// ```
    pub fn encode(p: &CanonicalPath, playlist_dir: &CanonicalPath, mode: EntryMode) -> String {
        if mode == EntryMode::Relative {
            if let Some(segs) = p.relative_to(playlist_dir) {
                if !segs.is_empty() {
                    return file_url::encode_relative(&segs);
                }
            }
        }
        file_url::encode(p, FileUrlHost::Empty)
    }

    /// `<location>` → path: `file:` URL, or a percent-encoded relative reference resolved
    /// against `playlist_dir`. Other URLs give [`PathError::NotFileUrl`].
    pub fn decode(
        location: &str,
        playlist_dir: &CanonicalPath,
    ) -> Result<CanonicalPath, PathError> {
        let l = location.trim();
        if l.is_empty() {
            return Err(PathError::invalid(location, "empty XSPF location"));
        }
        if file_url::is_file_url(l) {
            return file_url::decode(l);
        }
        if file_url::is_other_url(l) {
            return Err(PathError::NotFileUrl(l.to_string()));
        }
        let rel = file_url::percent_decode(l, location)?;
        if PathStyle::detect(&rel).is_some() {
            return Ok(CanonicalPath::parse(&rel)?.with_original(location));
        }
        Ok(playlist_dir
            .join_segments(rel.split('/'))
            .with_original(location))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cp(s: &str) -> CanonicalPath {
        CanonicalPath::parse(s).unwrap()
    }

    /// (track, playlist dir, relative entry, absolute entry)
    const M3U_TABLE: &[(&str, &str, &str, &str)] = &[
        (
            r"C:\Music\House\a b.mp3",
            r"C:\Music\Lists",
            r"..\House\a b.mp3",
            r"C:\Music\House\a b.mp3",
        ),
        (
            r"C:\Music\Lists\#1 & 50% + 'x'.mp3",
            r"C:\Music\Lists",
            r"#1 & 50% + 'x'.mp3",
            r"C:\Music\Lists\#1 & 50% + 'x'.mp3",
        ),
        (
            "/Users/x/Music/Ünï 日本.flac",
            "/Users/x/Lists",
            "../Music/Ünï 日本.flac",
            "/Users/x/Music/Ünï 日本.flac",
        ),
        // Other drive: relative mode falls back to absolute.
        (r"D:\a.mp3", r"C:\Music\Lists", r"D:\a.mp3", r"D:\a.mp3"),
    ];

    #[test]
    fn m3u_pls_table() {
        for (native, dir, rel, abs) in M3U_TABLE {
            let p = cp(native);
            let d = cp(dir);
            assert_eq!(m3u::encode(&p, &d, EntryMode::Relative), *rel, "{native}");
            assert_eq!(m3u::encode(&p, &d, EntryMode::Absolute), *abs);
            assert_eq!(pls::encode(&p, &d, EntryMode::Relative), *rel);
            assert_eq!(m3u::decode(rel, &d).unwrap(), p, "{rel}");
            assert_eq!(m3u::decode(abs, &d).unwrap(), p);
            assert_eq!(pls::decode(rel, &d).unwrap(), p);
            assert_eq!(m3u::decode(rel, &d).unwrap().original(), *rel);
        }
    }

    #[test]
    fn m3u_decode_variants() {
        let d = cp("/Users/x/Lists");
        let cases = [
            ("  a.mp3 \r", "/Users/x/Lists/a.mp3"),
            ("..\\Music\\a.mp3", "/Users/x/Music/a.mp3"),
            ("file:///Users/x/a%20b.mp3", "/Users/x/a b.mp3"),
            ("C:\\Music\\a.mp3", "C:\\Music\\a.mp3"),
        ];
        for (entry, want) in cases {
            assert_eq!(m3u::decode(entry, &d).unwrap().as_str(), want, "{entry}");
        }
        assert!(matches!(
            m3u::decode("http://radio/stream", &d),
            Err(PathError::NotFileUrl(_))
        ));
        assert!(m3u::decode("   ", &d).is_err());
    }

    /// (track, playlist dir, relative location, absolute location)
    const XSPF_TABLE: &[(&str, &str, &str, &str)] = &[
        (
            r"C:\Music\House\a b.mp3",
            r"C:\Music\Lists",
            "../House/a%20b.mp3",
            "file:///C:/Music/House/a%20b.mp3",
        ),
        (
            "/Users/x/Lists/#1 & 50% + 'x':y.mp3",
            "/Users/x/Lists",
            "%231%20&%2050%25%20+%20'x'%3Ay.mp3",
            "file:///Users/x/Lists/%231%20&%2050%25%20+%20'x':y.mp3",
        ),
        (
            "/Users/x/Music/Ü.flac",
            "/Users/x/Lists",
            "../Music/%C3%9C.flac",
            "file:///Users/x/Music/%C3%9C.flac",
        ),
        (
            r"D:\a.mp3",
            r"C:\Music\Lists",
            "file:///D:/a.mp3",
            "file:///D:/a.mp3",
        ),
    ];

    #[test]
    fn xspf_table() {
        for (native, dir, rel, abs) in XSPF_TABLE {
            let p = cp(native);
            let d = cp(dir);
            assert_eq!(xspf::encode(&p, &d, EntryMode::Relative), *rel, "{native}");
            assert_eq!(xspf::encode(&p, &d, EntryMode::Absolute), *abs);
            assert_eq!(xspf::decode(rel, &d).unwrap(), p, "{rel}");
            assert_eq!(xspf::decode(abs, &d).unwrap(), p);
            assert_eq!(xspf::decode(rel, &d).unwrap().original(), *rel);
        }
        let d = cp("/x");
        assert!(xspf::decode("https://a/b.mp3", &d).is_err());
        assert!(xspf::decode("", &d).is_err());
        assert_eq!(
            xspf::decode("/abs/a%20b.mp3", &d).unwrap().as_str(),
            "/abs/a b.mp3"
        );
    }
}
