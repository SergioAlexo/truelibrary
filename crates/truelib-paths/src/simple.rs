//! Thin app-named wrappers: rekordbox XML, iTunes XML, VirtualDJ and Mixxx.
//! Re-exported at the crate root as `rekordbox`, `itunes`, `virtualdj`, `mixxx`.

/// rekordbox XML `TRACK/@Location`: `file://localhost/C:/Music/a%20b.mp3` (Windows) and
/// `file://localhost/Users/x/a.mp3` (macOS).
pub mod rekordbox {
    use crate::{file_url, CanonicalPath, FileUrlHost, PathError};

    /// Path → `Location` attribute value (not yet XML-escaped).
    pub fn encode(p: &CanonicalPath) -> String {
        file_url::encode(p, FileUrlHost::Localhost)
    }

    /// `Location` attribute value (already XML-unescaped) → path. Accepts every `file:`
    /// spelling [`file_url::decode`] does.
    pub fn decode(location: &str) -> Result<CanonicalPath, PathError> {
        file_url::decode(location)
    }
}

/// iTunes / Music.app `Library.xml` `Location`: same `file://localhost/` URLs as rekordbox.
pub mod itunes {
    use crate::{file_url, CanonicalPath, FileUrlHost, PathError};

    /// Path → `Location` string value.
    pub fn encode(p: &CanonicalPath) -> String {
        file_url::encode(p, FileUrlHost::Localhost)
    }

    /// `Location` string value → path.
    pub fn decode(location: &str) -> Result<CanonicalPath, PathError> {
        file_url::decode(location)
    }
}

/// VirtualDJ `database.xml` `Song/@FilePath`: the absolute native path as-is
/// (`C:\Music\a.mp3`, `/Users/x/a.mp3`).
pub mod virtualdj {
    use crate::{CanonicalPath, PathError};

    /// Path → `FilePath` (native separators).
    pub fn encode(p: &CanonicalPath) -> String {
        p.as_str().to_string()
    }

    /// `FilePath` → path.
    pub fn decode(file_path: &str) -> Result<CanonicalPath, PathError> {
        CanonicalPath::parse(file_path)
    }
}

/// Mixxx `track_locations.location`: absolute path with forward slashes on Windows too
/// (`C:/Music/a.mp3`, `/home/x/a.mp3`).
pub mod mixxx {
    use crate::{CanonicalPath, PathError};

    /// Path → `location`.
    pub fn encode(p: &CanonicalPath) -> String {
        p.to_forward_slash_string()
    }

    /// `location` → path.
    pub fn decode(location: &str) -> Result<CanonicalPath, PathError> {
        CanonicalPath::parse(location)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CanonicalPath;

    fn cp(s: &str) -> CanonicalPath {
        CanonicalPath::parse(s).unwrap()
    }

    #[test]
    fn rekordbox_and_itunes_table() {
        let table = [
            (r"C:\Music\a b.mp3", "file://localhost/C:/Music/a%20b.mp3"),
            ("/Users/x/a.mp3", "file://localhost/Users/x/a.mp3"),
            (
                "/Users/x/R&B #2 100% + 'Ü'.mp3",
                "file://localhost/Users/x/R&B%20%232%20100%25%20+%20'%C3%9C'.mp3",
            ),
        ];
        for (native, url) in table {
            let p = cp(native);
            assert_eq!(rekordbox::encode(&p), url);
            assert_eq!(itunes::encode(&p), url);
            assert_eq!(rekordbox::decode(url).unwrap(), p);
            assert_eq!(itunes::decode(url).unwrap(), p);
            assert_eq!(rekordbox::decode(url).unwrap().original(), url);
        }
    }

    #[test]
    fn virtualdj_table() {
        let table = [
            (
                r"C:\Music\a #1 & b + 50%.mp3",
                r"C:\Music\a #1 & b + 50%.mp3",
            ),
            ("c:/Music/é.mp3", "C:\\Music\\\u{e9}.mp3"),
            ("/Users/x/a 'b'.mp3", "/Users/x/a 'b'.mp3"),
        ];
        for (stored, canon) in table {
            let p = virtualdj::decode(stored).unwrap();
            assert_eq!(p.as_str(), canon);
            assert_eq!(p.original(), stored);
            assert_eq!(virtualdj::encode(&p), canon);
        }
        assert!(virtualdj::decode("Music/a.mp3").is_err());
    }

    #[test]
    fn mixxx_table() {
        let table = [
            ("C:/Music/a #1 & b.mp3", r"C:\Music\a #1 & b.mp3"),
            ("/home/x/Müsic/a + b.mp3", "/home/x/Müsic/a + b.mp3"),
            ("//nas/share/a.mp3", r"\\nas\share\a.mp3"),
        ];
        for (stored, canon) in table {
            let p = mixxx::decode(stored).unwrap();
            assert_eq!(p.as_str(), canon, "{stored}");
            assert_eq!(mixxx::encode(&p), stored);
        }
    }
}
