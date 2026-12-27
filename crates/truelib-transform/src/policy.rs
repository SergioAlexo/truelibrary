//! [`FitPolicy`]: the knobs of [`fit`](crate::fit).

use serde::{Deserialize, Serialize};
use truelib_model::{DateTimeUtc, FormatId};

/// How [`fit`](crate::fit) resolves conflicts. Every field has a default (see
/// [`FitPolicy::default`]); serde uses kebab-case names and fills missing fields with the
/// defaults, so a partial JSON/TOML object is valid. The CLI sets single fields with
/// [`FitPolicy::set`] (`--fit compact-slots=true`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct FitPolicy {
    /// Renumber hot cues into the lowest free slots (A, C, E → A, B, C) before applying the
    /// slot limit. Default `false`.
    pub compact_slots: bool,
    /// Hot cues that do not fit become memory cues (when the target has memory cues)
    /// instead of being dropped. Default `true`.
    pub demote_hot_cues: bool,
    /// On a target that keeps a limited number of memory cues (Mixxx: one), the other memory
    /// cues and all memory loops take free hot cue slots instead of being dropped or hidden.
    /// Hot cues keep their slots. Default `true`.
    pub promote_memory_cues: bool,
    /// Loops on a target without loops become a memory cue at the loop start instead of
    /// being dropped. Default `true`.
    pub loops_to_cues: bool,
    /// What happens to cue kinds the target cannot store (Load, Fade In, Intro, ...).
    /// Default [`KindFallback::MemoryCue`].
    pub unsupported_cue_kinds: KindFallback,
    /// Clamp positions into `0..=duration`. Default `true`. With `false` the output may not
    /// pass [`satisfies`](crate::satisfies).
    pub clamp_positions: bool,
    /// A colour mapped to a palette is reported (`ColorApproximated`) only when the CIE76
    /// ΔE between the original and the palette colour exceeds this. Default `5.0`.
    pub color_report_threshold: f64,
    /// Separator between folder names when flattening (`"Folder / Sub / Playlist"`).
    /// Default `" / "`.
    pub folder_separator: String,
    /// Evaluate canonical smart-playlist rules when a smart playlist has no materialized
    /// entries and the target has no smart playlists. Default `true`.
    pub evaluate_smart_rules: bool,
    /// Reference time for "in the last N days" rules. `None` uses the library's
    /// `source.read_at`; if that is also missing such rules match nothing. Default `None`
    /// (keeps `fit` pure).
    pub now: Option<DateTimeUtc>,
    /// The format being written, when known (the pipeline sets it). Formats with native smart
    /// playlists write only their own rule dialect, so smart playlists whose rules are not
    /// native to the target (another app's, or canonical only) are materialized even when it
    /// has smart playlists. `None` keeps them all (any target).
    /// Not a user setting: neither serialized nor settable with [`FitPolicy::set`].
    #[serde(skip)]
    pub target: Option<FormatId>,
}

impl Default for FitPolicy {
    fn default() -> Self {
        FitPolicy {
            compact_slots: false,
            demote_hot_cues: true,
            promote_memory_cues: true,
            loops_to_cues: true,
            unsupported_cue_kinds: KindFallback::MemoryCue,
            clamp_positions: true,
            color_report_threshold: 5.0,
            folder_separator: " / ".to_string(),
            evaluate_smart_rules: true,
            now: None,
            target: None,
        }
    }
}

/// What to do with a cue whose kind the target cannot store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum KindFallback {
    /// Keep it as a memory cue at the same position, named after the kind (`"Fade In"`)
    /// unless it already has a name.
    #[default]
    MemoryCue,
    /// Drop it.
    Drop,
}

/// Error from [`FitPolicy::set`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PolicyError {
    /// No policy field has this name.
    #[error("unknown fit policy key {0:?} (known: {known})", known = FitPolicy::KEYS.join(", "))]
    UnknownKey(String),
    /// The value does not parse for this key.
    #[error("invalid value {value:?} for fit policy key {key:?}: expected {expected}")]
    InvalidValue {
        /// The key.
        key: String,
        /// The rejected value.
        value: String,
        /// What was expected.
        expected: &'static str,
    },
}

impl FitPolicy {
    /// Every key accepted by [`FitPolicy::set`] (the serde field names).
    pub const KEYS: &'static [&'static str] = &[
        "compact-slots",
        "demote-hot-cues",
        "promote-memory-cues",
        "loops-to-cues",
        "unsupported-cue-kinds",
        "clamp-positions",
        "color-report-threshold",
        "folder-separator",
        "evaluate-smart-rules",
        "now",
    ];

    /// Sets one field from a CLI-style `key=value` pair. Keys are the kebab-case serde names
    /// ([`FitPolicy::KEYS`]); booleans accept `true/false/yes/no/on/off/1/0`,
    /// `unsupported-cue-kinds` accepts `memory-cue` or `drop`, `now` an RFC 3339 time or
    /// `none`.
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), PolicyError> {
        let invalid = |expected| PolicyError::InvalidValue {
            key: key.to_string(),
            value: value.to_string(),
            expected,
        };
        let boolean = || match value.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "on" | "1" => Ok(true),
            "false" | "no" | "off" | "0" => Ok(false),
            _ => Err(invalid("a boolean")),
        };
        match key {
            "compact-slots" => self.compact_slots = boolean()?,
            "demote-hot-cues" => self.demote_hot_cues = boolean()?,
            "promote-memory-cues" => self.promote_memory_cues = boolean()?,
            "loops-to-cues" => self.loops_to_cues = boolean()?,
            "clamp-positions" => self.clamp_positions = boolean()?,
            "evaluate-smart-rules" => self.evaluate_smart_rules = boolean()?,
            "unsupported-cue-kinds" => {
                self.unsupported_cue_kinds = match value.trim() {
                    "memory-cue" => KindFallback::MemoryCue,
                    "drop" => KindFallback::Drop,
                    _ => return Err(invalid("memory-cue or drop")),
                }
            }
            "color-report-threshold" => {
                self.color_report_threshold = value
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite() && *v >= 0.0)
                    .ok_or_else(|| invalid("a non-negative number"))?
            }
            "folder-separator" => self.folder_separator = value.to_string(),
            "now" => {
                self.now = if value.trim().eq_ignore_ascii_case("none") {
                    None
                } else {
                    let t = chrono::DateTime::parse_from_rfc3339(value.trim())
                        .map_err(|_| invalid("an RFC 3339 time or none"))?;
                    Some(t.with_timezone(&chrono::Utc))
                }
            }
            _ => return Err(PolicyError::UnknownKey(key.to_string())),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_serde() {
        let p = FitPolicy::default();
        let json = serde_json::to_string(&p).unwrap();
        assert!(json.contains("\"compact-slots\":false"));
        let back: FitPolicy = serde_json::from_str(&json).unwrap();
        assert_eq!(back, p);
        let partial: FitPolicy =
            serde_json::from_str(r#"{"compact-slots":true,"unsupported-cue-kinds":"drop"}"#)
                .unwrap();
        assert!(partial.compact_slots);
        assert_eq!(partial.unsupported_cue_kinds, KindFallback::Drop);
        assert!(partial.demote_hot_cues);
    }

    #[test]
    fn set_from_cli() {
        let mut p = FitPolicy::default();
        p.set("compact-slots", "yes").unwrap();
        p.set("unsupported-cue-kinds", "drop").unwrap();
        p.set("color-report-threshold", "2.5").unwrap();
        p.set("folder-separator", " > ").unwrap();
        p.set("now", "2026-01-02T03:04:05Z").unwrap();
        assert!(p.compact_slots);
        assert_eq!(p.unsupported_cue_kinds, KindFallback::Drop);
        assert_eq!(p.color_report_threshold, 2.5);
        assert_eq!(p.folder_separator, " > ");
        assert!(p.now.is_some());
        p.set("now", "none").unwrap();
        assert!(p.now.is_none());
        assert!(matches!(
            p.set("nope", "1"),
            Err(PolicyError::UnknownKey(_))
        ));
        assert!(matches!(
            p.set("compact-slots", "maybe"),
            Err(PolicyError::InvalidValue { .. })
        ));
        assert!(p.set("color-report-threshold", "-1").is_err());
        // Every advertised key is accepted by serde too.
        let json = serde_json::to_value(FitPolicy::default()).unwrap();
        for k in FitPolicy::KEYS {
            assert!(json.get(*k).is_some(), "{k}");
        }
    }
}
