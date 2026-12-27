//! Conversions shared by reader and writer: timing, sample units, dates, cue types.

use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, NaiveDateTime, Utc};
use truelib_core::TimingFrame;
use truelib_model::{FormatId, Key, Ms, Rgb};
use truelib_timing::{
    from_canonical, to_canonical, AudioProbe, ProbeCache, TimingTable, TimingWarning,
};

/// `cues.type` values (hypothesis, see docs/formats/mixxx.md).
pub(crate) mod cue_type {
    pub const HOT_CUE: i64 = 1;
    pub const MAIN_CUE: i64 = 2;
    pub const LOOP: i64 = 4;
    pub const INTRO: i64 = 6;
    pub const OUTRO: i64 = 7;
    /// Types this crate maps to the model (and therefore replaces on upsert).
    pub const MANAGED: [i64; 5] = [HOT_CUE, MAIN_CUE, LOOP, INTRO, OUTRO];
}

/// Number of hot cue slots.
pub(crate) const HOT_CUES: u8 = 36;

/// Colour of cues that have none (what Mixxx gives its own main, intro and outro cues).
pub(crate) const DEFAULT_CUE_COLOR: Rgb = Rgb(0xFF, 0x80, 0x00);

/// Timing frame + probe of one track's file.
pub(crate) struct Timing {
    frame: TimingFrame,
    pub probe: Arc<AudioProbe>,
    pub warning: Option<TimingWarning>,
}

impl Timing {
    /// Probes the file if it exists; otherwise positions are kept as they are.
    pub fn resolve(cache: &ProbeCache, path: &Path) -> Timing {
        if path.is_file() {
            let r = cache.resolve_with(TimingTable::builtin(), &FormatId::MIXXX, path);
            Timing {
                frame: r.frame,
                probe: r.probe,
                warning: r.warning,
            }
        } else {
            Timing {
                frame: TimingFrame::Gapless,
                probe: Arc::new(AudioProbe::from_extension(path)),
                warning: None,
            }
        }
    }

    pub fn to_canonical(&self, native_ms: f64) -> Ms {
        to_canonical(native_ms, &self.frame, &self.probe)
    }

    pub fn to_native(&self, pos: Ms) -> f64 {
        from_canonical(pos, &self.frame, &self.probe)
    }
}

/// Mixxx positions count samples of both channels.
pub(crate) fn samples_to_ms(samples: f64, sample_rate: f64) -> f64 {
    samples / 2.0 / sample_rate * 1000.0
}

/// Inverse of [`samples_to_ms`]; rounds to a whole frame so the result is even.
pub(crate) fn ms_to_samples(ms: f64, sample_rate: f64) -> i64 {
    (ms * sample_rate / 1000.0).round() as i64 * 2
}

const DT_FORMATS: [&str; 4] = [
    "%Y-%m-%d %H:%M:%S%.f",
    "%Y-%m-%dT%H:%M:%S%.f",
    "%Y-%m-%d %H:%M:%S%.fZ",
    "%Y-%m-%dT%H:%M:%S%.fZ",
];

/// Parses the timestamps Mixxx stores (ISO-like text, taken as UTC).
pub(crate) fn parse_datetime(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();
    if let Ok(d) = DateTime::parse_from_rfc3339(s) {
        return Some(d.with_timezone(&Utc));
    }
    DT_FORMATS
        .iter()
        .find_map(|f| NaiveDateTime::parse_from_str(s, f).ok())
        .map(|n| n.and_utc())
}

/// `library.last_played_at`, `Playlists.date_*` and `PlaylistTracks.pl_datetime_added` style.
pub(crate) fn format_datetime(d: DateTime<Utc>) -> String {
    d.format("%Y-%m-%d %H:%M:%S").to_string()
}

/// `library.datetime_added` style (`2025-12-24T17:53:57.648Z`).
pub(crate) fn format_datetime_added(d: DateTime<Utc>) -> String {
    d.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// Key text as Mixxx itself stores it, by `key_id - 1`: flats, except F sharp.
const KEY_TEXT: [&str; 12] = [
    "C", "Db", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B",
];

/// `library.key_id`: 1..=12 are C..B major, 13..=24 C..B minor.
pub(crate) fn key_id(k: Key) -> i64 {
    i64::from(k.tonic % 12) + 1 + if k.minor { 12 } else { 0 }
}

/// `library.key` text for `k`.
pub(crate) fn key_text(k: Key) -> String {
    format!(
        "{}{}",
        KEY_TEXT[usize::from(k.tonic % 12)],
        if k.minor { "m" } else { "" }
    )
}

/// Leading ASCII digits of `s` as a number (`"3/12"` -> 3, `"2020-05"` with `max_len` 4 -> 2020).
pub(crate) fn leading_number(s: &str, max_len: usize) -> Option<i64> {
    let digits: String = s
        .trim()
        .chars()
        .take_while(char::is_ascii_digit)
        .take(max_len)
        .collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units() {
        assert_eq!(ms_to_samples(1000.0, 44_100.0), 88_200);
        assert!((samples_to_ms(88_200.0, 44_100.0) - 1000.0).abs() < 1e-9);
        assert_eq!(ms_to_samples(0.0, 48_000.0), 0);
    }

    #[test]
    fn dates_and_numbers() {
        let want = DateTime::from_timestamp(1_700_000_000, 0);
        assert_eq!(parse_datetime("2023-11-14 22:13:20"), want);
        assert_eq!(parse_datetime("2023-11-14T22:13:20Z"), want);
        assert_eq!(parse_datetime("2023-11-14T22:13:20.000"), want);
        assert_eq!(parse_datetime("garbage"), None);
        assert_eq!(leading_number("3/12", 9), Some(3));
        assert_eq!(leading_number("2020-05-01", 4), Some(2020));
        assert_eq!(leading_number("x", 4), None);
    }
}
