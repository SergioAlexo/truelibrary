//! [`CanonicalPath`], [`PathStyle`] and [`PathError`].

use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use unicode_normalization::UnicodeNormalization;

/// Errors from parsing, encoding or decoding paths.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PathError {
    /// The input is not an absolute path (and no base directory was given to resolve it).
    #[error("not an absolute path: {0:?}")]
    NotAbsolute(String),
    /// The input is malformed.
    #[error("invalid path {input:?}: {reason}")]
    Invalid {
        /// The offending input.
        input: String,
        /// What is wrong with it.
        reason: String,
    },
    /// The input is not a `file:` URL (for example an `http://` stream in an M3U).
    #[error("not a file URL: {0:?}")]
    NotFileUrl(String),
    /// A path had to be expressed relative to a base it does not live under.
    #[error("{path:?} is not under {base:?}")]
    NotUnder {
        /// The path.
        path: String,
        /// The base it should have been under.
        base: String,
    },
    /// The target app cannot represent this path.
    #[error("{app} cannot represent {path:?}: {reason}")]
    Unsupported {
        /// App / encoding name, e.g. `"traktor"`.
        app: &'static str,
        /// The path.
        path: String,
        /// Why.
        reason: String,
    },
    /// A `--map-path` argument without `=` or with an empty / relative side.
    #[error("invalid path mapping {0:?}: expected FROM=TO with two absolute paths")]
    InvalidMapRule(String),
}

impl PathError {
    pub(crate) fn invalid(input: &str, reason: &str) -> Self {
        PathError::Invalid {
            input: input.to_string(),
            reason: reason.to_string(),
        }
    }
}

impl From<PathError> for truelib_core::TruelibError {
    fn from(e: PathError) -> Self {
        truelib_core::TruelibError::Other(e.to_string())
    }
}

/// Which family of path syntax a path uses. Detected from the string, never from the host
/// OS, so a macOS library can be read on Windows and vice versa.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PathStyle {
    /// `C:\Music\a.mp3` or `\\server\share\a.mp3`. Case-insensitive, separator `\`.
    Windows,
    /// `/Users/x/a.mp3`. Case-sensitive, separator `/`.
    Posix,
}

impl PathStyle {
    /// The style of the machine this code runs on.
    pub fn host() -> Self {
        if cfg!(windows) {
            PathStyle::Windows
        } else {
            PathStyle::Posix
        }
    }

    /// Detects the style of an **absolute** path: drive letter (`C:\`, `C:/`, `C:`) or UNC
    /// (`\\server`, `//server`) means Windows, a leading `/` means POSIX. Relative paths give `None`.
    pub fn detect(s: &str) -> Option<Self> {
        let s = strip_verbatim(s);
        if is_drive_prefix(s) || s.starts_with("\\\\") || is_slash_unc(s) {
            Some(PathStyle::Windows)
        } else if s.starts_with('/') {
            Some(PathStyle::Posix)
        } else {
            None
        }
    }

    /// Native separator: `\` or `/`.
    pub fn separator(self) -> char {
        match self {
            PathStyle::Windows => '\\',
            PathStyle::Posix => '/',
        }
    }

    /// Whether file names compare case-insensitively (Windows).
    pub fn is_case_insensitive(self) -> bool {
        self == PathStyle::Windows
    }

    /// Compares two path segments under this style's case rules.
    pub(crate) fn seg_eq(self, a: &str, b: &str) -> bool {
        match self {
            PathStyle::Windows => a == b || a.to_lowercase() == b.to_lowercase(),
            PathStyle::Posix => a == b,
        }
    }
}

/// `//server...` (Qt / forward-slash UNC). `///x` is not UNC.
fn is_slash_unc(s: &str) -> bool {
    s.starts_with("//")
        && s.as_bytes()
            .get(2)
            .is_some_and(|&b| b != b'/' && b != b'\\')
}

/// `X:` followed by end, `\` or `/`.
fn is_drive_prefix(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && (b.len() == 2 || b[2] == b'\\' || b[2] == b'/')
}

/// Strips the Windows verbatim drive prefix: `\\?\C:\x` → `C:\x`. The verbatim UNC form
/// `\\?\UNC\srv\sh` is left alone here and rewritten in [`CanonicalPath::parse_as`].
fn strip_verbatim(s: &str) -> &str {
    match s.strip_prefix("\\\\?\\") {
        Some(rest) if !rest.starts_with("UNC\\") => rest,
        _ => s,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Root {
    /// Upper-case drive letter.
    Drive(char),
    /// `\\server\share`.
    Unc { server: String, share: String },
    /// `/`.
    Posix,
}

/// An absolute, normalised path plus the string it was read from.
///
/// Normalisation (all pure string operations, independent of the host OS):
/// - style detected from the string ([`PathStyle::detect`]);
/// - Windows: `/` → `\`, drive letter upper-case, `\\?\` verbatim prefix removed;
/// - POSIX: `\` is an ordinary file-name character and is kept;
/// - repeated separators and `.` collapsed, `..` resolved lexically (never above the root);
/// - every segment in Unicode NFC (macOS stores NFD);
/// - no trailing separator (except the root itself: `C:\`, `/`).
///
/// Equality, ordering and hashing use the normalised string (case-sensitive). For "same
/// file?" questions use [`CanonicalPath::match_key`], which also folds case on Windows.
#[derive(Debug, Clone)]
pub struct CanonicalPath {
    style: PathStyle,
    root: Root,
    segments: Vec<String>,
    normalized: String,
    original: String,
}

impl PartialEq for CanonicalPath {
    fn eq(&self, other: &Self) -> bool {
        self.normalized == other.normalized
    }
}
impl Eq for CanonicalPath {}
impl Hash for CanonicalPath {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.normalized.hash(state);
    }
}
impl PartialOrd for CanonicalPath {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for CanonicalPath {
    fn cmp(&self, other: &Self) -> Ordering {
        self.normalized.cmp(&other.normalized)
    }
}
impl fmt::Display for CanonicalPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.normalized)
    }
}

impl CanonicalPath {
    /// Parses an absolute path, detecting its style from the string.
    ///
    /// ```
    /// use truelib_paths::CanonicalPath;
    /// let p = CanonicalPath::parse("c:/Music//Sub/./a.mp3").unwrap();
    /// assert_eq!(p.as_str(), r"C:\Music\Sub\a.mp3");
    /// assert_eq!(p.original(), "c:/Music//Sub/./a.mp3");
    /// let q = CanonicalPath::parse("/Users/x/Music/").unwrap();
    /// assert_eq!(q.as_str(), "/Users/x/Music");
    /// ```
    pub fn parse(s: &str) -> Result<Self, PathError> {
        match PathStyle::detect(s) {
            Some(style) => Self::parse_as(s, style),
            None => Err(PathError::NotAbsolute(s.to_string())),
        }
    }

    /// Parses an absolute path in the given style.
    pub fn parse_as(s: &str, style: PathStyle) -> Result<Self, PathError> {
        match style {
            PathStyle::Windows => {
                let body = if let Some(unc) = s.strip_prefix("\\\\?\\UNC\\") {
                    format!("\\\\{unc}")
                } else {
                    strip_verbatim(s).to_string()
                };
                let body = body.replace('/', "\\");
                if is_drive_prefix(&body) {
                    // `is_drive_prefix` proved byte 0 is an ASCII letter.
                    let d = body.as_bytes()[0].to_ascii_uppercase() as char;
                    let rest = &body[2..];
                    Ok(Self::from_parts(
                        PathStyle::Windows,
                        Root::Drive(d),
                        rest.split('\\'),
                        s.to_string(),
                    ))
                } else if let Some(unc) = body.strip_prefix("\\\\") {
                    let mut parts = unc.split('\\').filter(|p| !p.is_empty());
                    let server = parts
                        .next()
                        .ok_or_else(|| PathError::invalid(s, "UNC path without server"))?;
                    let share = parts
                        .next()
                        .ok_or_else(|| PathError::invalid(s, "UNC path without share"))?;
                    let root = Root::Unc {
                        server: server.nfc().collect(),
                        share: share.nfc().collect(),
                    };
                    Ok(Self::from_parts(
                        PathStyle::Windows,
                        root,
                        parts,
                        s.to_string(),
                    ))
                } else {
                    Err(PathError::NotAbsolute(s.to_string()))
                }
            }
            PathStyle::Posix => {
                if !s.starts_with('/') {
                    return Err(PathError::NotAbsolute(s.to_string()));
                }
                Ok(Self::from_parts(
                    PathStyle::Posix,
                    Root::Posix,
                    s.split('/'),
                    s.to_string(),
                ))
            }
        }
    }

    /// Parses a [`Path`] (e.g. [`truelib_model::TrackLocation::path`]).
    pub fn from_path(p: &Path) -> Result<Self, PathError> {
        Self::parse(&p.to_string_lossy())
    }

    pub(crate) fn from_parts<'a, I>(style: PathStyle, root: Root, segs: I, original: String) -> Self
    where
        I: IntoIterator<Item = &'a str>,
    {
        let mut segments: Vec<String> = Vec::new();
        for seg in segs {
            match seg {
                "" | "." => {}
                ".." => {
                    segments.pop();
                }
                s => segments.push(s.nfc().collect()),
            }
        }
        let normalized = build_normalized(&root, &segments);
        CanonicalPath {
            style,
            root,
            segments,
            normalized,
            original,
        }
    }

    /// Resolves `rel` against this path as a directory. If `rel` is itself absolute it is
    /// parsed on its own. On a Windows base both `\` and `/` separate; on a POSIX base only
    /// `/` does, except that a `rel` containing `\` but no `/` (an M3U written on Windows)
    /// is split on `\`. The result's original string is `rel`.
    pub fn join(&self, rel: &str) -> Result<Self, PathError> {
        if PathStyle::detect(rel).is_some() {
            return Self::parse(rel);
        }
        let parts: Vec<&str> = match self.style {
            PathStyle::Windows => rel.split(['\\', '/']).collect(),
            PathStyle::Posix if rel.contains('\\') && !rel.contains('/') => {
                rel.split('\\').collect()
            }
            PathStyle::Posix => rel.split('/').collect(),
        };
        let segs = self.segments.iter().map(String::as_str).chain(parts);
        Ok(Self::from_parts(
            self.style,
            self.root.clone(),
            segs,
            rel.to_string(),
        ))
    }

    /// Appends already-split segments (no separator interpretation beyond `.`/`..`).
    pub fn join_segments<I, S>(&self, segs: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let extra: Vec<S> = segs.into_iter().collect();
        let all = self
            .segments
            .iter()
            .map(String::as_str)
            .chain(extra.iter().map(AsRef::as_ref));
        Self::from_parts(self.style, self.root.clone(), all, self.original.clone())
    }

    /// Returns the same path with a different original string.
    pub fn with_original(mut self, original: impl Into<String>) -> Self {
        self.original = original.into();
        self
    }

    /// The normalised path string (`C:\Music\a.mp3`, `/Users/x/a.mp3`).
    pub fn as_str(&self) -> &str {
        &self.normalized
    }

    /// The string this path was parsed from, kept for round-trips.
    pub fn original(&self) -> &str {
        &self.original
    }

    /// Windows or POSIX.
    pub fn style(&self) -> PathStyle {
        self.style
    }

    /// Upper-case drive letter, for `C:\...` paths.
    pub fn drive_letter(&self) -> Option<char> {
        match self.root {
            Root::Drive(d) => Some(d),
            _ => None,
        }
    }

    /// `(server, share)` for UNC paths.
    pub fn unc(&self) -> Option<(&str, &str)> {
        match &self.root {
            Root::Unc { server, share } => Some((server, share)),
            _ => None,
        }
    }

    pub(crate) fn root(&self) -> &Root {
        &self.root
    }

    /// Path components below the root (`["Music", "a.mp3"]`).
    pub fn segments(&self) -> &[String] {
        &self.segments
    }

    /// Last segment, `None` for a root.
    pub fn file_name(&self) -> Option<&str> {
        self.segments.last().map(String::as_str)
    }

    /// Extension of the file name without the dot.
    pub fn extension(&self) -> Option<&str> {
        let name = self.file_name()?;
        let (stem, ext) = name.rsplit_once('.')?;
        (!stem.is_empty()).then_some(ext)
    }

    /// Parent directory; `None` for a root.
    pub fn parent(&self) -> Option<Self> {
        if self.segments.is_empty() {
            return None;
        }
        let segs = &self.segments[..self.segments.len() - 1];
        Some(Self::from_parts(
            self.style,
            self.root.clone(),
            segs.iter().map(String::as_str),
            self.original.clone(),
        ))
    }

    /// The root alone (`C:\`, `\\srv\share`, `/`).
    pub fn root_path(&self) -> Self {
        Self::from_parts(
            self.style,
            self.root.clone(),
            std::iter::empty(),
            self.original.clone(),
        )
    }

    /// Whether this path is a root.
    pub fn is_root(&self) -> bool {
        self.segments.is_empty()
    }

    /// The normalised string as a [`PathBuf`] (for [`truelib_model::TrackLocation::path`]).
    pub fn to_path_buf(&self) -> PathBuf {
        PathBuf::from(&self.normalized)
    }

    /// Normalised string with `/` separators: `C:/Music/a.mp3`, `//srv/share/a.mp3`,
    /// POSIX unchanged.
    pub fn to_forward_slash_string(&self) -> String {
        match self.style {
            PathStyle::Windows => self.normalized.replace('\\', "/"),
            PathStyle::Posix => self.normalized.clone(),
        }
    }

    /// Key for "is this the same file?": the normalised string, lower-cased on Windows.
    pub fn match_key(&self) -> String {
        match self.style {
            PathStyle::Windows => self.normalized.to_lowercase(),
            PathStyle::Posix => self.normalized.clone(),
        }
    }

    fn same_root(&self, other: &Self) -> bool {
        if self.style != other.style {
            return false;
        }
        match (&self.root, &other.root) {
            (Root::Drive(a), Root::Drive(b)) => a == b,
            (Root::Posix, Root::Posix) => true,
            (
                Root::Unc {
                    server: s1,
                    share: h1,
                },
                Root::Unc {
                    server: s2,
                    share: h2,
                },
            ) => self.style.seg_eq(s1, s2) && self.style.seg_eq(h1, h2),
            _ => false,
        }
    }

    /// If `base` is this path or one of its ancestors, the remaining segments.
    /// Case-insensitive on Windows.
    pub fn strip_prefix(&self, base: &Self) -> Option<&[String]> {
        if !self.same_root(base) || base.segments.len() > self.segments.len() {
            return None;
        }
        let all = self
            .segments
            .iter()
            .zip(&base.segments)
            .all(|(a, b)| self.style.seg_eq(a, b));
        all.then(|| &self.segments[base.segments.len()..])
    }

    /// Whether `base` is this path or one of its ancestors (segment-wise, so `C:\Music`
    /// does not start with `C:\Mus`).
    pub fn starts_with(&self, base: &Self) -> bool {
        self.strip_prefix(base).is_some()
    }

    /// Segments of a relative path from directory `base` to this path, using `..` where
    /// needed. `None` when the roots differ (other drive, other style).
    ///
    /// ```
    /// use truelib_paths::CanonicalPath;
    /// let lib = CanonicalPath::parse(r"C:\Users\x\Music\Engine Library").unwrap();
    /// let t = CanonicalPath::parse(r"C:\Users\x\Music\House\a.mp3").unwrap();
    /// assert_eq!(t.relative_to(&lib).unwrap().join("/"), "../House/a.mp3");
    /// ```
    pub fn relative_to(&self, base: &Self) -> Option<Vec<String>> {
        if !self.same_root(base) {
            return None;
        }
        let common = self
            .segments
            .iter()
            .zip(&base.segments)
            .take_while(|(a, b)| self.style.seg_eq(a, b))
            .count();
        let mut out: Vec<String> = Vec::new();
        out.extend(std::iter::repeat_n(
            "..".to_string(),
            base.segments.len() - common,
        ));
        out.extend(self.segments[common..].iter().cloned());
        Some(out)
    }
}

fn build_normalized(root: &Root, segments: &[String]) -> String {
    match root {
        Root::Drive(d) => format!("{d}:\\{}", segments.join("\\")),
        Root::Unc { server, share } => {
            let mut s = format!("\\\\{server}\\{share}");
            for seg in segments {
                s.push('\\');
                s.push_str(seg);
            }
            s
        }
        Root::Posix => format!("/{}", segments.join("/")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_style() {
        let cases = [
            ("C:\\a", Some(PathStyle::Windows)),
            ("c:/a", Some(PathStyle::Windows)),
            ("D:", Some(PathStyle::Windows)),
            ("\\\\srv\\share", Some(PathStyle::Windows)),
            ("\\\\?\\C:\\a", Some(PathStyle::Windows)),
            ("/Users/x", Some(PathStyle::Posix)),
            ("Music/a.mp3", None),
            ("C:a.mp3", None),
            ("", None),
        ];
        for (s, want) in cases {
            assert_eq!(PathStyle::detect(s), want, "{s}");
        }
    }

    #[test]
    fn normalisation_table() {
        let cases = [
            ("C:\\Music\\a.mp3", "C:\\Music\\a.mp3"),
            ("c:/Music/a.mp3", "C:\\Music\\a.mp3"),
            ("C:\\Music\\\\Sub\\", "C:\\Music\\Sub"),
            ("C:\\Music\\.\\Sub\\..\\a.mp3", "C:\\Music\\a.mp3"),
            ("C:\\..\\..\\a.mp3", "C:\\a.mp3"),
            ("C:", "C:\\"),
            ("C:\\", "C:\\"),
            ("\\\\?\\C:\\Music\\a.mp3", "C:\\Music\\a.mp3"),
            ("\\\\?\\UNC\\srv\\share\\a.mp3", "\\\\srv\\share\\a.mp3"),
            ("//srv/share/Music/", "\\\\srv\\share\\Music"),
            ("\\\\srv\\share", "\\\\srv\\share"),
            ("/Users/x/Music/", "/Users/x/Music"),
            ("/Users///x/./a.mp3", "/Users/x/a.mp3"),
            ("///Users/x", "/Users/x"),
            ("/", "/"),
            ("/Music/a\\b.mp3", "/Music/a\\b.mp3"),
            ("/Music/a #1 & 50% + 'b'.mp3", "/Music/a #1 & 50% + 'b'.mp3"),
        ];
        for (input, want) in cases {
            let p = CanonicalPath::parse(input).unwrap();
            assert_eq!(p.as_str(), want, "{input}");
            assert_eq!(p.original(), input);
        }
    }

    #[test]
    fn unicode_nfc() {
        // "Café" with combining acute (NFD, as macOS stores it).
        let nfd = "/Music/Cafe\u{301}.mp3";
        let p = CanonicalPath::parse(nfd).unwrap();
        assert_eq!(p.as_str(), "/Music/Caf\u{e9}.mp3");
        assert_eq!(p.original(), nfd);
        assert_eq!(p, CanonicalPath::parse("/Music/Caf\u{e9}.mp3").unwrap());
    }

    #[test]
    fn errors() {
        assert!(matches!(
            CanonicalPath::parse("Music/a.mp3"),
            Err(PathError::NotAbsolute(_))
        ));
        assert!(matches!(
            CanonicalPath::parse("\\\\srv"),
            Err(PathError::Invalid { .. })
        ));
        assert!(CanonicalPath::parse_as("C:\\a", PathStyle::Posix).is_err());
    }

    #[test]
    fn match_key_case() {
        let a = CanonicalPath::parse("C:\\MUSIC\\Ä.mp3").unwrap();
        let b = CanonicalPath::parse("c:/music/ä.MP3").unwrap();
        assert_ne!(a, b);
        assert_eq!(a.match_key(), b.match_key());
        let c = CanonicalPath::parse("/Music/A.mp3").unwrap();
        let d = CanonicalPath::parse("/Music/a.mp3").unwrap();
        assert_ne!(c.match_key(), d.match_key());
    }

    #[test]
    fn accessors() {
        let p = CanonicalPath::parse("C:\\Music\\Sub\\a.b.mp3").unwrap();
        assert_eq!(p.drive_letter(), Some('C'));
        assert_eq!(p.file_name(), Some("a.b.mp3"));
        assert_eq!(p.extension(), Some("mp3"));
        assert_eq!(p.parent().unwrap().as_str(), "C:\\Music\\Sub");
        assert_eq!(p.root_path().as_str(), "C:\\");
        assert_eq!(p.to_forward_slash_string(), "C:/Music/Sub/a.b.mp3");
        assert!(p.root_path().parent().is_none());
        let u = CanonicalPath::parse("\\\\srv\\share\\a.mp3").unwrap();
        assert_eq!(u.unc(), Some(("srv", "share")));
        assert_eq!(u.to_forward_slash_string(), "//srv/share/a.mp3");
        assert_eq!(
            CanonicalPath::parse("/x/.hidden").unwrap().extension(),
            None
        );
    }

    #[test]
    fn join_and_relative() {
        let base = CanonicalPath::parse("C:\\Music\\Lists").unwrap();
        assert_eq!(
            base.join("..\\House/a.mp3").unwrap().as_str(),
            "C:\\Music\\House\\a.mp3"
        );
        assert_eq!(base.join("/abs/x").unwrap().as_str(), "/abs/x");
        let pbase = CanonicalPath::parse("/Music/Lists").unwrap();
        assert_eq!(
            pbase.join("..\\House\\a.mp3").unwrap().as_str(),
            "/Music/House/a.mp3"
        );
        assert_eq!(
            pbase.join("../a\\b.mp3").unwrap().as_str(),
            "/Music/a\\b.mp3"
        );

        let t = CanonicalPath::parse("c:\\music\\House\\a.mp3").unwrap();
        assert_eq!(t.relative_to(&base).unwrap(), ["..", "House", "a.mp3"]);
        assert!(t.starts_with(&CanonicalPath::parse("C:\\Music").unwrap()));
        assert!(!t.starts_with(&CanonicalPath::parse("C:\\Mus").unwrap()));
        let d = CanonicalPath::parse("D:\\Music").unwrap();
        assert!(t.relative_to(&d).is_none());
        let px = CanonicalPath::parse("/Music/House/a.mp3").unwrap();
        assert!(px.relative_to(&base).is_none());
        assert!(!px.starts_with(&CanonicalPath::parse("/music").unwrap()));
    }

    #[test]
    fn from_path_round_trip() {
        let p = CanonicalPath::parse("/Users/x/a.mp3").unwrap();
        assert_eq!(CanonicalPath::from_path(&p.to_path_buf()).unwrap(), p);
    }
}
