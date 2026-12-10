//! Traktor NML: `<LOCATION VOLUME="C:" DIR="/:Music/:Sub/:" FILE="a.mp3"/>` and
//! `<PRIMARYKEY KEY="C:/:Music/:Sub/:a.mp3"/>` (playlist entries).
//!
//! - Windows: `VOLUME` is the drive (`C:`), `DIR` the folders, each followed by `/:`.
//! - macOS: `VOLUME` is the volume name. The system volume (default
//!   [`MAC_SYSTEM_VOLUME`], `Macintosh HD`) maps to `/`; any other name `N` maps to
//!   `/Volumes/N`. Pass the real system volume name if the user renamed theirs.
//! - The primary key is `VOLUME + DIR + FILE`.
//! - UNC paths are not representable (Traktor maps network shares to drive letters).
//! - `VOLUMEID` is not derived from the path; keep it in `extras` on read.

use crate::canonical::Root;
use crate::{CanonicalPath, PathError, PathStyle};

/// Default macOS system volume name.
pub const MAC_SYSTEM_VOLUME: &str = "Macintosh HD";

/// Separator Traktor puts between directory names.
const SEP: &str = "/:";

/// The three `LOCATION` attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraktorLocation {
    /// `VOLUME`: `C:` or a macOS volume name.
    pub volume: String,
    /// `DIR`: `/:Music/:Sub/:` (`/:` for the volume root).
    pub dir: String,
    /// `FILE`: the file name.
    pub file: String,
}

impl TraktorLocation {
    /// Splits a canonical file path into `VOLUME`/`DIR`/`FILE`.
    ///
    /// ```
    /// use truelib_paths::{traktor::{TraktorLocation, MAC_SYSTEM_VOLUME}, CanonicalPath};
    /// let p = CanonicalPath::parse(r"C:\Music\Sub\a.mp3").unwrap();
    /// let l = TraktorLocation::from_path(&p, MAC_SYSTEM_VOLUME).unwrap();
    /// assert_eq!((l.volume.as_str(), l.dir.as_str(), l.file.as_str()), ("C:", "/:Music/:Sub/:", "a.mp3"));
    /// assert_eq!(l.primary_key(), "C:/:Music/:Sub/:a.mp3");
    /// ```
    pub fn from_path(p: &CanonicalPath, mac_system_volume: &str) -> Result<Self, PathError> {
        let unsupported = |reason: &str| PathError::Unsupported {
            app: "traktor",
            path: p.as_str().to_string(),
            reason: reason.to_string(),
        };
        let segs = p.segments();
        let (volume, dirs): (String, &[String]) = match p.root() {
            Root::Drive(d) => (format!("{d}:"), segs),
            Root::Unc { .. } => return Err(unsupported("UNC paths have no Traktor volume")),
            Root::Posix => {
                if segs.len() >= 2 && segs[0] == "Volumes" {
                    (segs[1].clone(), &segs[2..])
                } else {
                    (mac_system_volume.to_string(), segs)
                }
            }
        };
        let (file, dirs) = dirs
            .split_last()
            .ok_or_else(|| unsupported("path has no file name"))?;
        if dirs.iter().chain([file]).any(|s| s.contains(SEP)) {
            return Err(unsupported("a name contains \"/:\""));
        }
        Ok(TraktorLocation {
            volume,
            dir: encode_dir(dirs),
            file: file.clone(),
        })
    }

    /// Joins `VOLUME`/`DIR`/`FILE` back into a canonical path. The original string is the
    /// primary key.
    pub fn to_path(&self, mac_system_volume: &str) -> Result<CanonicalPath, PathError> {
        let dirs = decode_dir(&self.dir)
            .ok_or_else(|| PathError::invalid(&self.dir, "Traktor DIR must start with \"/:\""))?;
        if self.file.is_empty() {
            return Err(PathError::invalid(&self.primary_key(), "empty FILE"));
        }
        let segs = dirs.into_iter().chain([self.file.as_str()]);
        let v = self.volume.as_str();
        let original = self.primary_key();
        if is_drive(v) {
            let root = CanonicalPath::parse_as(v, PathStyle::Windows)?;
            return Ok(root.join_segments(segs).with_original(original));
        }
        if v.is_empty() {
            return Err(PathError::invalid(&original, "empty VOLUME"));
        }
        let base = if v.eq_ignore_ascii_case(mac_system_volume) {
            CanonicalPath::parse_as("/", PathStyle::Posix)?
        } else {
            CanonicalPath::parse_as("/Volumes", PathStyle::Posix)?.join_segments([v])
        };
        Ok(base.join_segments(segs).with_original(original))
    }

    /// `PRIMARYKEY KEY`: `VOLUME + DIR + FILE`.
    pub fn primary_key(&self) -> String {
        format!("{}{}{}", self.volume, self.dir, self.file)
    }

    /// Parses a `PRIMARYKEY KEY` (`C:/:Music/:a.mp3`, `Macintosh HD/:Users/:x/:a.mp3`).
    pub fn from_primary_key(key: &str) -> Result<Self, PathError> {
        let first = key
            .find(SEP)
            .ok_or_else(|| PathError::invalid(key, "Traktor key without \"/:\""))?;
        let last = key
            .rfind(SEP)
            .ok_or_else(|| PathError::invalid(key, "Traktor key without \"/:\""))?;
        Ok(TraktorLocation {
            volume: key[..first].to_string(),
            dir: key[first..last + SEP.len()].to_string(),
            file: key[last + SEP.len()..].to_string(),
        })
    }
}

/// Path → `(VOLUME, DIR, FILE)` (see [`TraktorLocation::from_path`]).
pub fn encode(p: &CanonicalPath, mac_system_volume: &str) -> Result<TraktorLocation, PathError> {
    TraktorLocation::from_path(p, mac_system_volume)
}

/// `(VOLUME, DIR, FILE)` → path (see [`TraktorLocation::to_path`]).
pub fn decode(
    volume: &str,
    dir: &str,
    file: &str,
    mac_system_volume: &str,
) -> Result<CanonicalPath, PathError> {
    TraktorLocation {
        volume: volume.to_string(),
        dir: dir.to_string(),
        file: file.to_string(),
    }
    .to_path(mac_system_volume)
}

/// Path → `PRIMARYKEY KEY`.
pub fn encode_primary_key(p: &CanonicalPath, mac_system_volume: &str) -> Result<String, PathError> {
    Ok(TraktorLocation::from_path(p, mac_system_volume)?.primary_key())
}

/// `PRIMARYKEY KEY` → path.
pub fn decode_primary_key(key: &str, mac_system_volume: &str) -> Result<CanonicalPath, PathError> {
    TraktorLocation::from_primary_key(key)?.to_path(mac_system_volume)
}

fn is_drive(v: &str) -> bool {
    let b = v.as_bytes();
    b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn encode_dir(dirs: &[String]) -> String {
    let mut s = String::from(SEP);
    for d in dirs {
        s.push_str(d);
        s.push_str(SEP);
    }
    s
}

fn decode_dir(dir: &str) -> Option<Vec<&str>> {
    let rest = dir.strip_prefix(SEP)?;
    Some(rest.split(SEP).filter(|s| !s.is_empty()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cp(s: &str) -> CanonicalPath {
        CanonicalPath::parse(s).unwrap()
    }

    /// (native, VOLUME, DIR, FILE, PRIMARYKEY)
    const TABLE: &[(&str, &str, &str, &str, &str)] = &[
        (
            r"C:\Music\Sub\a.mp3",
            "C:",
            "/:Music/:Sub/:",
            "a.mp3",
            "C:/:Music/:Sub/:a.mp3",
        ),
        (r"D:\a.mp3", "D:", "/:", "a.mp3", "D:/:a.mp3"),
        (
            "/Users/x/Music/a b #1 & 50% + 'c'.mp3",
            "Macintosh HD",
            "/:Users/:x/:Music/:",
            "a b #1 & 50% + 'c'.mp3",
            "Macintosh HD/:Users/:x/:Music/:a b #1 & 50% + 'c'.mp3",
        ),
        (
            "/Volumes/DJ USB/Tracks/Ünïcødé 日本.flac",
            "DJ USB",
            "/:Tracks/:",
            "Ünïcødé 日本.flac",
            "DJ USB/:Tracks/:Ünïcødé 日本.flac",
        ),
        (
            r"E:\Ärger\x:y.mp3",
            "E:",
            "/:Ärger/:",
            "x:y.mp3",
            "E:/:Ärger/:x:y.mp3",
        ),
    ];

    #[test]
    fn table_both_directions() {
        for (native, vol, dir, file, key) in TABLE {
            let p = cp(native);
            let l = encode(&p, MAC_SYSTEM_VOLUME).unwrap();
            assert_eq!(l.volume, *vol, "{native}");
            assert_eq!(l.dir, *dir, "{native}");
            assert_eq!(l.file, *file, "{native}");
            assert_eq!(l.primary_key(), *key);
            assert_eq!(encode_primary_key(&p, MAC_SYSTEM_VOLUME).unwrap(), *key);

            let back = decode(vol, dir, file, MAC_SYSTEM_VOLUME).unwrap();
            assert_eq!(back, p, "{native}");
            assert_eq!(back.original(), *key);
            assert_eq!(decode_primary_key(key, MAC_SYSTEM_VOLUME).unwrap(), p);
            assert_eq!(TraktorLocation::from_primary_key(key).unwrap(), l);
        }
    }

    #[test]
    fn custom_system_volume_and_case() {
        let p = cp("/Users/x/a.mp3");
        let l = encode(&p, "Data").unwrap();
        assert_eq!(l.volume, "Data");
        assert_eq!(decode("data", "/:Users/:x/:", "a.mp3", "Data").unwrap(), p);
        // A volume that is not the system volume is an external drive.
        assert_eq!(
            decode("Macintosh HD", "/:a/:", "b.mp3", "Data")
                .unwrap()
                .as_str(),
            "/Volumes/Macintosh HD/a/b.mp3"
        );
        assert_eq!(
            decode("c:", "/:Music/:", "a.mp3", MAC_SYSTEM_VOLUME)
                .unwrap()
                .as_str(),
            r"C:\Music\a.mp3"
        );
    }

    #[test]
    fn errors() {
        assert!(encode(&cp(r"\\nas\share\a.mp3"), MAC_SYSTEM_VOLUME).is_err());
        assert!(encode(&cp(r"C:\"), MAC_SYSTEM_VOLUME).is_err());
        assert!(decode("C:", "Music/:", "a.mp3", MAC_SYSTEM_VOLUME).is_err());
        assert!(decode("C:", "/:", "", MAC_SYSTEM_VOLUME).is_err());
        assert!(decode("", "/:", "a.mp3", MAC_SYSTEM_VOLUME).is_err());
        assert!(TraktorLocation::from_primary_key("C:\\a.mp3").is_err());
    }
}
