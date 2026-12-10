//! Minimal `file://` URL decoding for the experimental reader.
//!
//! TODO(T05/T23): replace with `truelib_paths` once it is merged; AGENTS.md requires all
//! path encodings to go through it. Kept local and tiny so the prototype compiles today.

use std::path::PathBuf;

/// Decodes a `file://` URL as djay stores it to a native path.
///
/// Observed forms: `file:///Users/me/Music/a%20b.mp3` (macOS) and
/// `file:///D:%5CMusic%5Ca.mp3` (Windows, backslashes percent-encoded). `file:///C:/x.mp3`
/// and `file://localhost/...` are accepted too. Returns `None` for other schemes.
pub fn file_url_to_path(url: &str) -> Option<PathBuf> {
    let rest = url
        .strip_prefix("file://")
        .or_else(|| url.strip_prefix("FILE://"))?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let decoded = percent_encoding::percent_decode_str(rest)
        .decode_utf8_lossy()
        .into_owned();
    // "/C:/..." or "/C:\..." -> drive path without the leading slash.
    let b = decoded.as_bytes();
    let path = if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        decoded[1..].to_owned()
    } else {
        decoded
    };
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_observed_forms() {
        assert_eq!(
            file_url_to_path("file:///Users/me/Music/a%20b%C3%A9.mp3"),
            Some(PathBuf::from("/Users/me/Music/a bé.mp3"))
        );
        assert_eq!(
            file_url_to_path("file:///D:%5CNP3%5CVoodoo_People.mp3"),
            Some(PathBuf::from("D:\\NP3\\Voodoo_People.mp3"))
        );
        assert_eq!(
            file_url_to_path("file://localhost/C:/x.flac"),
            Some(PathBuf::from("C:/x.flac"))
        );
        assert_eq!(file_url_to_path("spotify:track:36BMQ"), None);
        assert_eq!(file_url_to_path("file://"), None);
    }
}
