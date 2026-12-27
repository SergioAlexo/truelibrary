//! `--map-path FROM=TO` prefix rewrites ([`PathMap`]).

use truelib_model::{Library, TrackId};

use crate::{CanonicalPath, FsCache, PathError};

/// One `FROM=TO` rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathMapRule {
    /// Prefix to replace.
    pub from: CanonicalPath,
    /// Replacement prefix (may be another style: `C:\Music` → `/Volumes/USB/Music`).
    pub to: CanonicalPath,
}

impl PathMapRule {
    /// Parses `FROM=TO` (split at the first `=`). Both sides must be absolute paths.
    pub fn parse(arg: &str) -> Result<Self, PathError> {
        let bad = || PathError::InvalidMapRule(arg.to_string());
        let (from, to) = arg.split_once('=').ok_or_else(bad)?;
        let from = CanonicalPath::parse(from.trim()).map_err(|_| bad())?;
        let to = CanonicalPath::parse(to.trim()).map_err(|_| bad())?;
        Ok(PathMapRule { from, to })
    }

    /// Rewrites `p` if it is `from` or below it (segment-wise; case-insensitive when
    /// `from` is a Windows path). The result keeps `p`'s original string.
    pub fn apply(&self, p: &CanonicalPath) -> Option<CanonicalPath> {
        let rest = p.strip_prefix(&self.from)?;
        Some(
            self.to
                .join_segments(rest.iter().map(String::as_str))
                .with_original(p.original()),
        )
    }
}

/// Ordered list of prefix rewrites; the first matching rule wins.
///
/// ```
/// use truelib_paths::{CanonicalPath, PathMap};
/// let map = PathMap::from_args(["c:/music=/Volumes/USB/Music"]).unwrap();
/// let p = CanonicalPath::parse(r"C:\Music\House\a.mp3").unwrap();
/// assert_eq!(map.apply(&p).unwrap().as_str(), "/Volumes/USB/Music/House/a.mp3");
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathMap {
    /// Rules in priority order.
    pub rules: Vec<PathMapRule>,
}

/// A track whose (possibly mapped) path does not exist on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingPath {
    /// The track.
    pub track: TrackId,
    /// Its path after mapping (or unchanged if no rule matched).
    pub path: CanonicalPath,
}

/// Result of [`PathMap::apply_to_library`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathMapReport {
    /// Tracks whose path was rewritten.
    pub mapped: Vec<TrackId>,
    /// Tracks no rule matched and whose path does not exist (candidates for a new
    /// `--map-path`).
    pub unmapped_missing: Vec<MissingPath>,
    /// Tracks that were rewritten but whose new path does not exist (wrong rule?).
    pub mapped_missing: Vec<MissingPath>,
    /// Tracks whose stored path is not an absolute path (left untouched).
    pub unparseable: Vec<TrackId>,
}

impl PathMap {
    /// Empty map (applies no rewrites).
    pub fn new() -> Self {
        Self::default()
    }

    /// Builds a map from `--map-path` arguments, in order.
    pub fn from_args<I, S>(args: I) -> Result<Self, PathError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let rules = args
            .into_iter()
            .map(|a| PathMapRule::parse(a.as_ref()))
            .collect::<Result<_, _>>()?;
        Ok(PathMap { rules })
    }

    /// Appends a rule parsed from `FROM=TO`.
    pub fn push_arg(&mut self, arg: &str) -> Result<(), PathError> {
        self.rules.push(PathMapRule::parse(arg)?);
        Ok(())
    }

    /// Whether there are no rules.
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Rewrites `p` with the first matching rule, `None` if none matches.
    pub fn apply(&self, p: &CanonicalPath) -> Option<CanonicalPath> {
        self.rules.iter().find_map(|r| r.apply(p))
    }

    /// Rewrites every track's `location.path` (`original` and `volume` are left as read,
    /// for round-trips into the source format) and reports paths that do not exist.
    pub fn apply_to_library(&self, lib: &mut Library, fs: &FsCache) -> PathMapReport {
        let mut report = PathMapReport::default();
        for t in &mut lib.tracks {
            let Ok(p) = CanonicalPath::from_path(&t.location.path) else {
                report.unparseable.push(t.id);
                continue;
            };
            match self.apply(&p) {
                Some(m) => {
                    t.location.path = m.to_disk_path();
                    report.mapped.push(t.id);
                    if !fs.exists(&t.location.path) {
                        report.mapped_missing.push(MissingPath {
                            track: t.id,
                            path: m,
                        });
                    }
                }
                None => {
                    if !fs.exists(&p.to_disk_path()) {
                        report.unmapped_missing.push(MissingPath {
                            track: t.id,
                            path: p,
                        });
                    }
                }
            }
        }
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use truelib_model::Track;

    fn cp(s: &str) -> CanonicalPath {
        CanonicalPath::parse(s).unwrap()
    }

    #[test]
    fn parse_rules() {
        let r = PathMapRule::parse(r"C:\Music=/Volumes/USB/Music").unwrap();
        assert_eq!(r.from.as_str(), r"C:\Music");
        assert_eq!(r.to.as_str(), "/Volumes/USB/Music");
        for bad in ["C:\\Music", "=", "Music=/x", "C:\\x=rel", ""] {
            assert!(
                matches!(PathMapRule::parse(bad), Err(PathError::InvalidMapRule(_))),
                "{bad}"
            );
        }
    }

    #[test]
    fn apply_table() {
        let map = PathMap::from_args([
            r"C:\Music\Old=D:\Archive",
            r"C:\Music=/Volumes/USB/Music",
            "/Users/old=/Users/new",
        ])
        .unwrap();
        let cases = [
            (
                r"C:\Music\House\a.mp3",
                Some("/Volumes/USB/Music/House/a.mp3"),
            ),
            (
                r"c:\MUSIC\a b #1.mp3",
                Some("/Volumes/USB/Music/a b #1.mp3"),
            ),
            (r"C:\Music\Old\x.mp3", Some(r"D:\Archive\x.mp3")),
            (r"C:\Music", Some("/Volumes/USB/Music")),
            (r"C:\Music2\a.mp3", None),
            ("/Users/old/Ü.mp3", Some("/Users/new/Ü.mp3")),
            // POSIX is case-sensitive.
            ("/Users/OLD/a.mp3", None),
            (r"D:\a.mp3", None),
        ];
        for (input, want) in cases {
            let got = map.apply(&cp(input));
            assert_eq!(got.as_ref().map(CanonicalPath::as_str), want, "{input}");
            if let Some(g) = got {
                assert_eq!(g.original(), input);
            }
        }
        assert!(PathMap::new().apply(&cp("/a")).is_none());
    }

    #[test]
    fn library_report() {
        let dir = tempfile::tempdir().unwrap();
        let real = CanonicalPath::from_path(dir.path()).unwrap();
        std::fs::write(dir.path().join("present.mp3"), b"x").unwrap();

        let mut lib = Library::default();
        let mk = |p: String| Track {
            location: truelib_model::TrackLocation {
                path: p.into(),
                ..Default::default()
            },
            ..Default::default()
        };
        // Mapped, exists.
        let a = lib.add_track(mk("/old/present.mp3".into()));
        // Mapped, missing.
        let b = lib.add_track(mk("/old/gone.mp3".into()));
        // Unmapped, exists.
        let c = lib.add_track(mk(real.join_segments(["present.mp3"]).as_str().into()));
        // Unmapped, missing.
        let d = lib.add_track(mk(real.join_segments(["nope.mp3"]).as_str().into()));
        // Not absolute.
        let e = lib.add_track(mk("relative.mp3".into()));

        let mut map = PathMap::new();
        map.push_arg(&format!("/old={}", real.as_str())).unwrap();
        let fs = FsCache::new();
        let r = map.apply_to_library(&mut lib, &fs);
        assert_eq!(r.mapped, vec![a, b]);
        assert_eq!(
            r.mapped_missing.iter().map(|m| m.track).collect::<Vec<_>>(),
            vec![b]
        );
        assert_eq!(
            r.unmapped_missing
                .iter()
                .map(|m| m.track)
                .collect::<Vec<_>>(),
            vec![d]
        );
        assert_eq!(r.unparseable, vec![e]);
        let _ = c;
        assert_eq!(
            lib.tracks[0].location.path,
            real.join_segments(["present.mp3"]).to_path_buf()
        );
    }
}
