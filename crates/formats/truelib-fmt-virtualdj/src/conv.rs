//! Small value conversions: numbers, colours, file names, timing.

use std::path::Path;
use std::sync::Arc;

use truelib_core::TimingFrame;
use truelib_model::{FormatId, Ms, Rgb};
use truelib_timing::{from_canonical, to_canonical, AudioProbe, ProbeCache, TimingWarning};

/// Parses a finite float.
pub fn pf(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Parses an unsigned integer (also accepts `12.0`).
pub fn pu(s: &str) -> Option<u64> {
    let t = s.trim();
    t.parse::<u64>().ok().or_else(|| {
        let f = pf(t)?;
        (f >= 0.0 && f.fract() == 0.0 && f < 1.8e19).then_some(f as u64)
    })
}

/// Shortest exact decimal text of a float (no exponent).
pub fn fmt_f64(v: f64) -> String {
    format!("{v}")
}

/// Seconds with microsecond resolution (`1.500000`).
pub fn fmt_secs(v: f64) -> String {
    format!("{v:.6}")
}

/// Parses a colour attribute. Accepts `0xAARRGGBB`, `#AARRGGBB`, `0xRRGGBB`, `#RRGGBB`,
/// decimal ARGB (also negative, as a signed 32-bit value). `0` and fully transparent
/// black mean "no colour".
pub fn parse_color(s: &str) -> Option<Rgb> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    let hex = t
        .strip_prefix("0x")
        .or_else(|| t.strip_prefix("0X"))
        .or_else(|| t.strip_prefix('#'));
    let v: u32 = match hex {
        Some(h) if h.len() == 6 => u32::from_str_radix(h, 16).ok()? | 0xFF00_0000,
        Some(h) if h.len() == 8 => u32::from_str_radix(h, 16).ok()?,
        Some(_) => return None,
        None => {
            let n: i64 = t.parse().ok()?;
            if !(i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(&n) {
                return None;
            }
            let v = n as u32;
            if v == 0 {
                return None;
            }
            if v <= 0xFF_FFFF {
                v | 0xFF00_0000
            } else {
                v
            }
        }
    };
    if v == 0 || (v >> 24 == 0 && v & 0xFF_FFFF == 0) {
        return None;
    }
    Some(Rgb::from_u32(v))
}

/// `0xFFRRGGBB`.
pub fn fmt_color(c: Rgb) -> String {
    format!("0x{:08X}", 0xFF00_0000 | c.to_u32())
}

/// Unix seconds to a UTC timestamp.
pub fn from_unix(secs: u64) -> Option<truelib_model::DateTimeUtc> {
    chrono::DateTime::from_timestamp(i64::try_from(secs).ok()?, 0)
}

/// Stands for `/` in file names (U+2215 DIVISION SLASH); `unescape_name` maps it back.
pub const SLASH: char = '\u{2215}';

/// The playlist name for a file or directory name written by [`sanitize_file_name`].
pub fn unescape_name(file_name: &str) -> String {
    file_name.replace(SLASH, "/")
}

/// Makes a name usable as a file or directory name on Windows, macOS and Linux. Returns the
/// name and whether it had to change (`/` becomes [`SLASH`], reversibly, and does not count).
pub fn sanitize_file_name(name: &str) -> (String, bool) {
    const MAX_CHARS: usize = 100;
    let mut s: String = name
        .chars()
        .map(|c| {
            if c == '/' {
                SLASH
            } else if c.is_control() || "<>:\"\\|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .take(MAX_CHARS)
        .collect();
    while s.ends_with(' ') || s.ends_with('.') {
        s.pop();
    }
    let s = s.trim_start().to_string();
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    let s = if s.is_empty() || reserved {
        format!("_{s}")
    } else {
        s
    };
    // `/` is escaped reversibly (the reader maps it back), so it is not a change.
    let changed = s != name.replace('/', &SLASH.to_string());
    (s, changed)
}

/// How one track's positions map between its native frame and the canonical timeline.
pub struct TimeMap {
    frame: TimingFrame,
    probe: Arc<AudioProbe>,
    /// Set when the audio file could not be probed (positions are used as stored).
    pub warning: Option<TimingWarning>,
}

impl TimeMap {
    /// Resolves the frame for the file at `path` (never fails).
    pub fn new(cache: &ProbeCache, path: &Path) -> TimeMap {
        let r = cache.resolve(&FormatId::VIRTUALDJ, path);
        TimeMap {
            frame: r.frame,
            probe: r.probe,
            warning: r.warning,
        }
    }

    /// Native seconds to canonical.
    pub fn canon(&self, secs: f64) -> Ms {
        to_canonical(secs * 1000.0, &self.frame, &self.probe)
    }

    /// Canonical to native seconds (never negative).
    pub fn native_secs(&self, pos: Ms) -> f64 {
        (from_canonical(pos, &self.frame, &self.probe) / 1000.0).max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert_eq!(parse_color("0xFFFF0000"), Some(Rgb(255, 0, 0)));
        assert_eq!(parse_color("#00FF00"), Some(Rgb(0, 255, 0)));
        assert_eq!(parse_color("4294901760"), Some(Rgb(255, 0, 0)));
        assert_eq!(parse_color("-65536"), Some(Rgb(255, 0, 0)));
        assert_eq!(parse_color("0"), None);
        assert_eq!(parse_color(""), None);
        assert_eq!(parse_color("0x00000000"), None);
        assert_eq!(parse_color("zz"), None);
        let c = Rgb(1, 2, 3);
        assert_eq!(parse_color(&fmt_color(c)), Some(c));
        assert_eq!(
            parse_color(&fmt_color(Rgb(0, 0, 0))),
            Some(Rgb(0, 0, 0)),
            "opaque black survives"
        );
    }

    #[test]
    fn file_names() {
        assert_eq!(sanitize_file_name("a/b"), ("a\u{2215}b".to_string(), false));
        assert_eq!(unescape_name("a\u{2215}b"), "a/b");
        assert_eq!(sanitize_file_name("a:b"), ("a_b".to_string(), true));
        assert_eq!(
            sanitize_file_name("ok name"),
            ("ok name".to_string(), false)
        );
        assert_eq!(sanitize_file_name("CON").0, "_CON");
        assert_eq!(sanitize_file_name("x. ").0, "x");
        assert_eq!(sanitize_file_name("").0, "_");
    }

    #[test]
    fn numbers() {
        assert_eq!(pu("12.0"), Some(12));
        assert_eq!(pu("-1"), None);
        assert_eq!(pf("nan"), None);
        assert_eq!(fmt_f64(0.5), "0.5");
        assert_eq!(fmt_secs(1.5), "1.500000");
    }
}
