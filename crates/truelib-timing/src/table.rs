//! [`TimingTable`]: data-driven `(format, codec, has LAME header) -> TimingFrame` mapping.

use crate::AudioProbe;
use serde::Deserialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use truelib_core::{TimingFrame, TruelibError};
use truelib_model::{Codec, FormatId};

/// The built-in table (`crates/truelib-timing/timing.toml`).
pub const DEFAULT_TIMING_TOML: &str = include_str!("../timing.toml");

/// One row of the table. `None` fields match anything.
#[derive(Debug, Clone, PartialEq)]
pub struct TimingEntry {
    /// Format ID, or `None` for any format (`"*"` in TOML).
    pub format: Option<String>,
    /// Lower-case codec name (`mp3`, `aac`, ...), or `None` for any codec (`"*"`).
    pub codec: Option<String>,
    /// Whether the MP3 has a LAME header, or `None` for either.
    pub has_lame: Option<bool>,
    /// The frame to use.
    pub frame: TimingFrame,
}

impl TimingEntry {
    fn matches(&self, format: &str, codec: &str, has_lame: bool) -> bool {
        self.format.as_deref().is_none_or(|f| f == format)
            && self.codec.as_deref().is_none_or(|c| c == codec)
            && self.has_lame.is_none_or(|l| l == has_lame)
    }

    /// More specific rows win: format beats codec beats LAME flag.
    fn specificity(&self) -> u8 {
        (u8::from(self.format.is_some()) << 2)
            | (u8::from(self.codec.is_some()) << 1)
            | u8::from(self.has_lame.is_some())
    }

    fn key(&self) -> (Option<&str>, Option<&str>, Option<bool>) {
        (self.format.as_deref(), self.codec.as_deref(), self.has_lame)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTable {
    #[serde(default)]
    entry: Vec<RawEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEntry {
    format: String,
    codec: String,
    has_lame: Option<bool>,
    frame: TimingFrame,
}

fn wildcard(s: String) -> Option<String> {
    (s != "*").then_some(s)
}

/// Lower-case codec name used as the table key.
pub fn codec_key(codec: &Codec) -> String {
    match codec {
        Codec::Mp3 => "mp3".into(),
        Codec::Aac => "aac".into(),
        Codec::Alac => "alac".into(),
        Codec::Flac => "flac".into(),
        Codec::Wav => "wav".into(),
        Codec::Aiff => "aiff".into(),
        Codec::Ogg => "ogg".into(),
        Codec::Opus => "opus".into(),
        Codec::Other(s) => s.to_ascii_lowercase(),
    }
}

/// Mapping from `(FormatId, Codec, has_lame_header)` to a [`TimingFrame`].
///
/// Lookup picks the most specific matching row (a row naming the format beats one naming
/// only the codec, which beats one naming only the LAME flag). With no match the frame is
/// [`TimingFrame::Gapless`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TimingTable {
    /// The rows, in file order.
    pub entries: Vec<TimingEntry>,
}

impl TimingTable {
    /// Parses a table from TOML (`[[entry]]` rows with `format`, `codec`, optional
    /// `has_lame` and `frame`; see `timing.toml`). Duplicate keys are an error.
    pub fn from_toml_str(s: &str) -> Result<TimingTable, TruelibError> {
        let raw: RawTable =
            toml::from_str(s).map_err(|e| TruelibError::Other(format!("timing table: {e}")))?;
        let entries: Vec<TimingEntry> = raw
            .entry
            .into_iter()
            .map(|e| TimingEntry {
                format: wildcard(e.format),
                codec: wildcard(e.codec.to_ascii_lowercase()),
                has_lame: e.has_lame,
                frame: e.frame,
            })
            .collect();
        for (i, a) in entries.iter().enumerate() {
            if entries[..i].iter().any(|b| b.key() == a.key()) {
                return Err(TruelibError::Other(format!(
                    "timing table: duplicate entry {:?}",
                    a.key()
                )));
            }
        }
        Ok(TimingTable { entries })
    }

    /// The built-in table, parsed once.
    pub fn builtin() -> &'static TimingTable {
        static TABLE: OnceLock<TimingTable> = OnceLock::new();
        // The embedded file is checked by a unit test; an empty table (all Gapless) is the
        // safe fallback should it ever fail to parse.
        TABLE.get_or_init(|| TimingTable::from_toml_str(DEFAULT_TIMING_TOML).unwrap_or_default())
    }

    /// The frame for a format, codec and LAME flag.
    ///
    /// While a [`RawTimingGuard`] is alive the built-in table answers
    /// [`TimingFrame::Gapless`] for everything (stored positions are returned unchanged).
    pub fn lookup(&self, format: &FormatId, codec: &Codec, has_lame: bool) -> TimingFrame {
        if RAW_MODE.load(Ordering::SeqCst) && std::ptr::eq(self, TimingTable::builtin()) {
            return TimingFrame::Gapless;
        }
        let codec = codec_key(codec);
        self.entries
            .iter()
            .filter(|e| e.matches(format.as_str(), &codec, has_lame))
            .max_by_key(|e| e.specificity())
            .map(|e| e.frame)
            .unwrap_or_default()
    }

    /// The frame for a format and a probed file.
    pub fn frame_for(&self, format: &FormatId, probe: &AudioProbe) -> TimingFrame {
        self.lookup(format, &probe.codec, probe.has_lame_header())
    }
}

/// The frame a format uses for a probed file, from the built-in table.
pub fn frame_for(format: &FormatId, probe: &AudioProbe) -> TimingFrame {
    TimingTable::builtin().frame_for(format, probe)
}

static RAW_MODE: AtomicBool = AtomicBool::new(false);

/// While alive, the built-in table ([`TimingTable::builtin`], [`frame_for`],
/// [`ProbeCache::resolve`](crate::ProbeCache::resolve)) returns [`TimingFrame::Gapless`] for
/// every format, so readers hand back a library's stored cue positions uncorrected. Used by
/// `truelib calibrate` to measure an app's raw offsets. Tables passed explicitly (e.g. in
/// tests) are not affected. The switch is process-wide: do not hold it across unrelated work.
#[derive(Debug)]
pub struct RawTimingGuard {
    _private: (),
}

impl RawTimingGuard {
    /// Turns raw mode on until the guard is dropped.
    pub fn new() -> RawTimingGuard {
        RAW_MODE.store(true, Ordering::SeqCst);
        RawTimingGuard { _private: () }
    }
}

impl Default for RawTimingGuard {
    fn default() -> Self {
        RawTimingGuard::new()
    }
}

impl Drop for RawTimingGuard {
    fn drop(&mut self) {
        RAW_MODE.store(false, Ordering::SeqCst);
    }
}
