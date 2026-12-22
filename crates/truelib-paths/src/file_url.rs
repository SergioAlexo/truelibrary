//! `file:` URLs (RFC 8089), percent-encoded per RFC 3986 path rules.
//!
//! Used by [`crate::rekordbox`], [`crate::itunes`] and [`crate::xspf`]. Prefer those
//! app-named wrappers in format crates.
//!
//! Encoding keeps RFC 3986 `pchar`s literal (`A-Z a-z 0-9 - . _ ~ ! $ & ' ( ) * + , ; = : @`)
//! and percent-encodes everything else as UTF-8 (space → `%20`, `#` → `%23`, `%` → `%25`,
//! `é` → `%C3%A9`). Decoding accepts any percent-encoding, never treats `+` as a space and
//! does not split off `?query` or `#fragment` (DJ apps sometimes write a literal `#`).

use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};

use crate::canonical::Root;
use crate::{CanonicalPath, PathError};

/// RFC 3986 `pchar` minus `/` (we encode one segment at a time).
const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'!')
    .remove(b'$')
    .remove(b'&')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')')
    .remove(b'*')
    .remove(b'+')
    .remove(b',')
    .remove(b';')
    .remove(b'=')
    .remove(b':')
    .remove(b'@');

/// Like [`SEGMENT`] but also encodes `:`, for relative references (a first segment such as
/// `a:b.mp3` would otherwise parse as a URL scheme).
const REL_SEGMENT: &AsciiSet = &SEGMENT.add(b':');

/// What goes between `file://` and the path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileUrlHost {
    /// `file://localhost/C:/a.mp3` (rekordbox, iTunes).
    Localhost,
    /// `file:///C:/a.mp3` (XSPF, most other software).
    Empty,
}

/// Percent-encodes one path segment (RFC 3986 `pchar`).
pub fn encode_segment(seg: &str) -> String {
    utf8_percent_encode(seg, SEGMENT).to_string()
}

/// Percent-encodes a relative reference from segments (`../House/a%20b.mp3`).
pub fn encode_relative(segments: &[String]) -> String {
    segments
        .iter()
        .map(|s| utf8_percent_encode(s, REL_SEGMENT).to_string())
        .collect::<Vec<_>>()
        .join("/")
}

/// Encodes an absolute path as a `file:` URL.
///
/// UNC paths become `file://server/share/...` whatever `host` says.
///
/// ```
/// use truelib_paths::{file_url, CanonicalPath, FileUrlHost};
/// let p = CanonicalPath::parse(r"C:\Music\a b#1.mp3").unwrap();
/// assert_eq!(
///     file_url::encode(&p, FileUrlHost::Localhost),
///     "file://localhost/C:/Music/a%20b%231.mp3"
/// );
/// ```
pub fn encode(p: &CanonicalPath, host: FileUrlHost) -> String {
    let host_str = match host {
        FileUrlHost::Localhost => "localhost",
        FileUrlHost::Empty => "",
    };
    let mut out = String::from("file://");
    match p.root() {
        Root::Drive(d) => {
            out.push_str(host_str);
            out.push('/');
            out.push(*d);
            out.push(':');
            if p.segments().is_empty() {
                out.push('/');
            }
        }
        Root::Unc { server, share } => {
            out.push_str(&encode_segment(server));
            out.push('/');
            out.push_str(&encode_segment(share));
        }
        Root::Posix => {
            out.push_str(host_str);
            if p.segments().is_empty() {
                out.push('/');
            }
        }
    }
    for (i, seg) in p.segments().iter().enumerate() {
        out.push('/');
        let b = seg.as_bytes();
        // A POSIX folder literally named `A:` must not look like `/A:` (a drive) to the decoder.
        if i == 0
            && matches!(p.root(), Root::Posix)
            && b.len() == 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
        {
            out.push(b[0] as char);
            out.push_str("%3A");
        } else {
            out.push_str(&encode_segment(seg));
        }
    }
    out
}

/// Whether `s` starts with `file:` (case-insensitive).
pub fn is_file_url(s: &str) -> bool {
    s.get(..5).is_some_and(|p| p.eq_ignore_ascii_case("file:"))
}

/// Whether `s` looks like a URL with a scheme other than `file:` (`http://...`).
pub(crate) fn is_other_url(s: &str) -> bool {
    match s.find("://") {
        Some(i) => {
            let scheme = &s[..i];
            !scheme.is_empty()
                && scheme.len() > 1 // `C://x` is a drive, not a scheme
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
                && !is_file_url(s)
        }
        None => false,
    }
}

pub(crate) fn percent_decode(s: &str, whole: &str) -> Result<String, PathError> {
    percent_decode_str(s)
        .decode_utf8()
        .map(|c| c.into_owned())
        .map_err(|_| PathError::invalid(whole, "percent-encoding is not valid UTF-8"))
}

/// Decodes a `file:` URL to a canonical path; the original string is the URL.
///
/// Accepts `file://localhost/C:/...`, `file:///C:/...`, `file:/C:/...`, `file:///C|/...`,
/// `file://localhost/Users/...`, `file:///Users/...`, and UNC as `file://server/share/...`,
/// `file:////server/share/...` or `file://localhost//server/share/...`. Scheme and
/// `localhost` are case-insensitive.
pub fn decode(url: &str) -> Result<CanonicalPath, PathError> {
    if !is_file_url(url) {
        return Err(PathError::NotFileUrl(url.to_string()));
    }
    let rest = &url[5..];
    let (host, path) = match rest.strip_prefix("//") {
        Some(r) => match r.find('/') {
            Some(i) => (&r[..i], &r[i..]),
            None => (r, ""),
        },
        None => ("", rest),
    };
    let host = percent_decode(host, url)?;
    // Drive detection uses the raw path: an encoded `%3A` (`/A%3A`) is a folder named `A:`.
    let raw_drive = is_slash_drive(path);
    let path = percent_decode(path, url)?;
    let local = host.is_empty() || host.eq_ignore_ascii_case("localhost");
    let native = if !local {
        format!("\\\\{host}{}", path.replace('/', "\\"))
    } else if path.starts_with("//") {
        path.replace('/', "\\")
    } else if raw_drive {
        let mut s = path[1..].to_string();
        s.replace_range(1..2, ":");
        s
    } else if path.starts_with('/') {
        path
    } else {
        return Err(PathError::invalid(url, "file URL without an absolute path"));
    };
    Ok(CanonicalPath::parse(&native)?.with_original(url))
}

/// `/C:`, `/C:/...`, `/C|/...`.
fn is_slash_drive(p: &str) -> bool {
    let b = p.as_bytes();
    b.len() >= 3
        && b[0] == b'/'
        && b[1].is_ascii_alphabetic()
        && (b[2] == b':' || b[2] == b'|')
        && (b.len() == 3 || b[3] == b'/')
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn cp(s: &str) -> CanonicalPath {
        CanonicalPath::parse(s).unwrap()
    }

    /// (native path, file://localhost URL, file:/// URL)
    const TABLE: &[(&str, &str, &str)] = &[
        (
            r"C:\Music\a b.mp3",
            "file://localhost/C:/Music/a%20b.mp3",
            "file:///C:/Music/a%20b.mp3",
        ),
        (
            "/Users/x/a.mp3",
            "file://localhost/Users/x/a.mp3",
            "file:///Users/x/a.mp3",
        ),
        (
            r"C:\Music\#1 100% & Co + 'Mix' (Edit).mp3",
            "file://localhost/C:/Music/%231%20100%25%20&%20Co%20+%20'Mix'%20(Edit).mp3",
            "file:///C:/Music/%231%20100%25%20&%20Co%20+%20'Mix'%20(Edit).mp3",
        ),
        (
            "/Users/x/Beyoncé/Ünïcødé 日本.flac",
            "file://localhost/Users/x/Beyonc%C3%A9/%C3%9Cn%C3%AFc%C3%B8d%C3%A9%20%E6%97%A5%E6%9C%AC.flac",
            "file:///Users/x/Beyonc%C3%A9/%C3%9Cn%C3%AFc%C3%B8d%C3%A9%20%E6%97%A5%E6%9C%AC.flac",
        ),
        (
            "/Volumes/USB [1]/a?b.mp3",
            "file://localhost/Volumes/USB%20%5B1%5D/a%3Fb.mp3",
            "file:///Volumes/USB%20%5B1%5D/a%3Fb.mp3",
        ),
        (r"D:\", "file://localhost/D:/", "file:///D:/"),
        ("/", "file://localhost/", "file:///"),
        (
            r"\\nas\music\a b.mp3",
            "file://nas/music/a%20b.mp3",
            "file://nas/music/a%20b.mp3",
        ),
    ];

    #[test]
    fn encode_decode_table() {
        for (native, lh, empty) in TABLE {
            let p = cp(native);
            assert_eq!(encode(&p, FileUrlHost::Localhost), *lh, "{native}");
            assert_eq!(encode(&p, FileUrlHost::Empty), *empty, "{native}");
            let d1 = decode(lh).unwrap();
            assert_eq!(d1.as_str(), p.as_str(), "{lh}");
            assert_eq!(d1.original(), *lh);
            assert_eq!(decode(empty).unwrap().as_str(), p.as_str(), "{empty}");
        }
    }

    #[test]
    fn decode_variants() {
        let cases = [
            ("FILE://LOCALHOST/c:/Music/a.mp3", r"C:\Music\a.mp3"),
            ("file:/C:/Music/a.mp3", r"C:\Music\a.mp3"),
            ("file:///C|/Music/a.mp3", r"C:\Music\a.mp3"),
            ("file://localhost/C:/a%26b%2Bc.mp3", r"C:\a&b+c.mp3"),
            ("file://localhost/C:/a+b.mp3", r"C:\a+b.mp3"),
            ("file://localhost/C:/a b#c.mp3", r"C:\a b#c.mp3"),
            ("file:////nas/music/a.mp3", r"\\nas\music\a.mp3"),
            ("file://localhost//nas/music/a.mp3", r"\\nas\music\a.mp3"),
            ("file:/Users/x/a.mp3", "/Users/x/a.mp3"),
            // NFD (macOS) becomes NFC.
            ("file:///Users/x/Cafe%CC%81.mp3", "/Users/x/Caf\u{e9}.mp3"),
            (
                "file://localhost/C:/Music/%c3%a9.mp3",
                "C:\\Music\\\u{e9}.mp3",
            ),
        ];
        for (url, want) in cases {
            assert_eq!(decode(url).unwrap().as_str(), want, "{url}");
        }
    }

    #[test]
    fn posix_folder_named_like_drive_round_trips() {
        for native in ["/A:", "/A:/b.mp3", "/z:/x/y"] {
            let p = cp(native);
            for host in [FileUrlHost::Localhost, FileUrlHost::Empty] {
                let url = encode(&p, host);
                assert!(url.contains("%3A"), "{url}");
                assert_eq!(decode(&url).unwrap().as_str(), native, "{url}");
            }
        }
        assert_eq!(decode("file:///A:").unwrap().as_str(), r"A:\");
    }

    #[test]
    fn decode_errors() {
        assert!(matches!(
            decode("http://x/a.mp3"),
            Err(PathError::NotFileUrl(_))
        ));
        assert!(decode("file:relative/a.mp3").is_err());
        assert!(decode("file:///a%FF.mp3").is_err());
    }

    #[test]
    fn other_url_detection() {
        assert!(is_other_url("http://x/a.mp3"));
        assert!(is_other_url("rtmp+s://x"));
        assert!(!is_other_url("file:///a.mp3"));
        assert!(!is_other_url("C://a.mp3"));
        assert!(!is_other_url("/a/b.mp3"));
    }

    #[test]
    fn relative_encoding() {
        let segs = vec!["..".to_string(), "a:b c.mp3".to_string()];
        assert_eq!(encode_relative(&segs), "../a%3Ab%20c.mp3");
    }

    proptest! {
        #[test]
        fn round_trip_any_segment(
            segs in proptest::collection::vec("[^/\\\\\u{0}]{1,12}", 1..4),
            windows in any::<bool>(),
        ) {
            prop_assume!(segs.iter().all(|s| s != "." && s != ".."));
            let native = if windows {
                format!("C:\\{}", segs.join("\\"))
            } else {
                format!("/{}", segs.join("/"))
            };
            let p = CanonicalPath::parse(&native).unwrap();
            for host in [FileUrlHost::Localhost, FileUrlHost::Empty] {
                let url = encode(&p, host);
                let back = decode(&url).unwrap();
                prop_assert_eq!(back.as_str(), p.as_str());
            }
        }
    }
}
