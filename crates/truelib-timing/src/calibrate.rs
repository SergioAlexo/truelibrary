//! Timing calibration maths: from "where an app stored hot cue A on a click track" to a
//! suggested [`TimingFrame`] and a `timing.toml` snippet.
//!
//! Pure functions, no I/O: the CLI (`truelib calibrate`) reads the library and the audio
//! files; this module turns the numbers into a report. Offsets use the sign convention of
//! [`TimingFrame`]: `offset = stored - canonical` (a positive offset means the app counts
//! from earlier than the gapless start, e.g. it includes the encoder delay).

use crate::{codec_key, shift_ms, AudioProbe, TimingWarning};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use truelib_core::TimingFrame;
use truelib_model::Codec;

/// A measured offset closer than this (ms) to a candidate frame's shift counts as that frame.
pub const MATCH_TOLERANCE_MS: f64 = 0.5;

/// Offsets of one (app, codec, LAME) group may differ by at most this much (ms) to be
/// suggested as one row.
pub const GROUP_SPREAD_MS: f64 = 1.0;

/// One measurement: where the app stored hot cue A on one click-track file.
#[derive(Debug, Clone, Serialize)]
pub struct Observation {
    /// File name of the click-track variant.
    pub file: String,
    /// What the file is (codec, LAME header, encoder delay, ...).
    pub probe: AudioProbe,
    /// Hot cue A as stored, read raw (no timing correction), in ms.
    pub measured_ms: f64,
    /// Ground truth (the click) in ms on the gapless timeline.
    pub truth_ms: f64,
}

impl Observation {
    /// `measured - truth`.
    pub fn offset_ms(&self) -> f64 {
        self.measured_ms - self.truth_ms
    }

    /// `Some(has_lame)` for MP3, `None` for other codecs (the table ignores the flag there).
    pub fn lame_key(&self) -> Option<bool> {
        (self.probe.codec == Codec::Mp3).then(|| self.probe.has_lame_header())
    }
}

/// What kind of frame an offset corresponds to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameKind {
    /// No offset: the app counts from the first real sample.
    Identity,
    /// The offset equals the file's encoder delay.
    EncoderDelay,
    /// The offset equals encoder delay plus decoder delay (529 samples).
    EncoderAndDecoderDelay,
    /// Some other constant.
    ConstantOffset,
}

impl FrameKind {
    /// Human-readable name.
    pub fn label(self) -> &'static str {
        match self {
            FrameKind::Identity => "identity",
            FrameKind::EncoderDelay => "encoder delay",
            FrameKind::EncoderAndDecoderDelay => "encoder+decoder delay",
            FrameKind::ConstantOffset => "constant offset",
        }
    }
}

/// The frame that explains an offset.
#[derive(Debug, Clone, Serialize)]
pub struct Classification {
    /// Kind of frame.
    pub kind: FrameKind,
    /// The frame to put in `timing.toml`.
    pub frame: TimingFrame,
    /// The shift (ms) the frame applies to this file; compare with the measured offset.
    pub frame_shift_ms: f64,
    /// Remaining difference `offset - frame_shift_ms`.
    pub residual_ms: f64,
    /// Extra remarks (assumed delays, closeness to an MP3 frame or AAC priming, ...).
    pub notes: Vec<String>,
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

/// Fits one offset (ms) on one file to the simplest [`TimingFrame`] that explains it.
///
/// Tries, in order: identity, encoder delay (needs a LAME header), encoder+decoder delay,
/// then falls back to a constant offset rounded to 0.001 ms. Candidate shifts come from
/// [`shift_ms`], i.e. exactly what a reader or writer would apply.
pub fn classify(offset_ms: f64, probe: &AudioProbe) -> Classification {
    let mut notes = Vec::new();
    let candidates = [
        (FrameKind::Identity, TimingFrame::Gapless),
        (
            FrameKind::EncoderDelay,
            TimingFrame::Mp3EncoderDelayIncluded,
        ),
        (
            FrameKind::EncoderAndDecoderDelay,
            TimingFrame::Mp3EncoderAndDecoderDelayIncluded,
        ),
    ];
    for (kind, frame) in candidates {
        let (shift, warning) = shift_ms(&frame, probe);
        // A warning means the frame cannot be applied to this file (no LAME header, not an
        // MP3), except a guessed delay, which is applied but must be reported.
        let guessed = matches!(warning, Some(TimingWarning::DelayGuessed { .. }));
        if warning.is_some() && !guessed {
            continue;
        }
        if (offset_ms - shift).abs() <= MATCH_TOLERANCE_MS {
            if guessed {
                notes.push("delay assumed (576 + 529 samples): file has no LAME header".into());
            }
            return Classification {
                kind,
                frame,
                frame_shift_ms: shift,
                residual_ms: offset_ms - shift,
                notes,
            };
        }
    }
    let rate = f64::from(probe.sample_rate.filter(|&r| r > 0).unwrap_or(44_100));
    let frame_ms = 1152.0 * 1000.0 / rate;
    if probe.codec == Codec::Mp3 && (offset_ms.abs() - frame_ms).abs() <= MATCH_TOLERANCE_MS * 2.0 {
        notes.push(format!(
            "about one MP3 frame ({frame_ms:.2} ms): the app may be off by a whole frame"
        ));
    }
    if let Some(p) = probe.aac.as_ref().and_then(|a| a.priming) {
        let priming_ms = f64::from(p) * 1000.0 / rate;
        if (offset_ms - priming_ms).abs() <= MATCH_TOLERANCE_MS {
            notes.push(format!("equals the AAC priming ({p} samples)"));
        }
    }
    let x = round3(offset_ms);
    Classification {
        kind: FrameKind::ConstantOffset,
        frame: TimingFrame::OffsetMs(x),
        frame_shift_ms: x,
        residual_ms: offset_ms - x,
        notes,
    }
}

/// `timing.toml` spelling of a frame.
pub fn frame_toml(frame: &TimingFrame) -> String {
    match frame {
        TimingFrame::Gapless => "\"Gapless\"".into(),
        TimingFrame::Mp3EncoderDelayIncluded => "\"Mp3EncoderDelayIncluded\"".into(),
        TimingFrame::Mp3EncoderAndDecoderDelayIncluded => {
            "\"Mp3EncoderAndDecoderDelayIncluded\"".into()
        }
        TimingFrame::Mp3LameTagFrameExcluded => "\"Mp3LameTagFrameExcluded\"".into(),
        TimingFrame::OffsetMs(x) => format!("{{ OffsetMs = {x:?} }}"),
    }
}

/// All observations of one (codec, LAME flag) for the app, with the fitted row.
#[derive(Debug, Clone, Serialize)]
pub struct Group {
    /// Lower-case codec name (`mp3`, `aac`, `wav`, ...).
    pub codec: String,
    /// MP3 only: LAME/Info header present.
    pub has_lame: Option<bool>,
    /// Files in the group.
    pub files: Vec<String>,
    /// Mean offset (ms).
    pub mean_offset_ms: f64,
    /// Smallest and largest offset (ms).
    pub min_offset_ms: f64,
    /// Largest offset (ms).
    pub max_offset_ms: f64,
    /// `true` if the files agree (spread within [`GROUP_SPREAD_MS`] and same frame kind).
    pub consistent: bool,
    /// The fit; `None` when the group is inconsistent.
    pub suggestion: Option<Classification>,
}

/// The whole result of a calibration run for one app.
#[derive(Debug, Clone, Serialize)]
pub struct CalibrationReport {
    /// Format ID of the library that was read.
    pub format: String,
    /// App and version as given by the owner.
    pub app_version: String,
    /// One row per measured file.
    pub observations: Vec<ObservationRow>,
    /// One row per (codec, LAME) group.
    pub groups: Vec<Group>,
    /// Ready-to-paste `timing.toml` rows.
    pub snippet: String,
}

/// An [`Observation`] flattened for printing.
#[derive(Debug, Clone, Serialize)]
pub struct ObservationRow {
    /// File name.
    pub file: String,
    /// Codec key.
    pub codec: String,
    /// MP3: LAME header present.
    pub has_lame: Option<bool>,
    /// Encoder delay in samples, if the file says.
    pub encoder_delay_samples: Option<u32>,
    /// Raw hot cue A (ms).
    pub measured_ms: f64,
    /// Ground truth (ms).
    pub truth_ms: f64,
    /// `measured - truth` (ms).
    pub offset_ms: f64,
    /// Fit of this file alone.
    pub kind: FrameKind,
}

/// Fits all observations and builds the report and snippet.
pub fn build_report(
    format: &str,
    app_version: &str,
    observations: &[Observation],
) -> CalibrationReport {
    let mut rows = Vec::new();
    let mut by_group: BTreeMap<(String, Option<bool>), Vec<&Observation>> = BTreeMap::new();
    for o in observations {
        let codec = codec_key(&o.probe.codec);
        rows.push(ObservationRow {
            file: o.file.clone(),
            codec: codec.clone(),
            has_lame: o.lame_key(),
            encoder_delay_samples: o.probe.mp3.as_ref().and_then(|m| m.encoder_delay),
            measured_ms: o.measured_ms,
            truth_ms: o.truth_ms,
            offset_ms: o.offset_ms(),
            kind: classify(o.offset_ms(), &o.probe).kind,
        });
        by_group.entry((codec, o.lame_key())).or_default().push(o);
    }
    rows.sort_by(|a, b| (&a.codec, a.has_lame, &a.file).cmp(&(&b.codec, b.has_lame, &b.file)));
    let groups: Vec<Group> = by_group
        .into_iter()
        .map(|((codec, has_lame), obs)| fit_group(codec, has_lame, &obs))
        .collect();
    let snippet = snippet(format, app_version, &groups);
    CalibrationReport {
        format: format.to_string(),
        app_version: app_version.to_string(),
        observations: rows,
        groups,
        snippet,
    }
}

fn fit_group(codec: String, has_lame: Option<bool>, obs: &[&Observation]) -> Group {
    let offsets: Vec<f64> = obs.iter().map(|o| o.offset_ms()).collect();
    let min = offsets.iter().copied().fold(f64::INFINITY, f64::min);
    let max = offsets.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let mean = offsets.iter().sum::<f64>() / offsets.len() as f64;
    let fits: Vec<Classification> = obs
        .iter()
        .map(|o| classify(o.offset_ms(), &o.probe))
        .collect();
    let same_kind = fits.windows(2).all(|w| w[0].kind == w[1].kind);
    let consistent = max - min <= GROUP_SPREAD_MS && same_kind;
    let suggestion = consistent.then(|| {
        // Constant offsets use the group mean; delay-based frames are already exact.
        match fits[0].kind {
            FrameKind::ConstantOffset => classify(mean, &obs[0].probe),
            _ => fits[0].clone(),
        }
    });
    Group {
        codec,
        has_lame,
        files: obs.iter().map(|o| o.file.clone()).collect(),
        mean_offset_ms: mean,
        min_offset_ms: min,
        max_offset_ms: max,
        consistent,
        suggestion,
    }
}

/// Builds the `timing.toml` rows for the fitted groups. The comment cites the app version.
pub fn snippet(format: &str, app_version: &str, groups: &[Group]) -> String {
    let mut s = String::new();
    let _ = writeln!(
        s,
        "# {format}: measured with `truelib calibrate` from {app_version}\n\
         # (hot cue A placed on the click of each fixture; offset = stored - canonical).\n\
         # Replace this format's existing rows in crates/truelib-timing/timing.toml."
    );
    for g in groups {
        let lame = match g.has_lame {
            Some(true) => " (LAME header)",
            Some(false) => " (no LAME header)",
            None => "",
        };
        let Some(fit) = &g.suggestion else {
            let _ = writeln!(
                s,
                "\n# NOT SUGGESTED: {}{lame}: files disagree (offsets {:.3} .. {:.3} ms); measure again",
                g.codec, g.min_offset_ms, g.max_offset_ms
            );
            continue;
        };
        let _ = writeln!(
            s,
            "\n# {}{lame}: offset {:+.3} ms = {}{}",
            g.codec,
            g.mean_offset_ms,
            fit.kind.label(),
            if fit.notes.is_empty() {
                String::new()
            } else {
                format!(" ({})", fit.notes.join("; "))
            }
        );
        let _ = writeln!(
            s,
            "[[entry]]\nformat = \"{format}\"\ncodec = \"{}\"",
            g.codec
        );
        if let Some(l) = g.has_lame {
            let _ = writeln!(s, "has_lame = {l}");
        }
        let _ = writeln!(s, "frame = {}", frame_toml(&fit.frame));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Mp3Info;
    use crate::MpegVersion;

    fn mp3_probe(lame: bool, delay: Option<u32>) -> AudioProbe {
        let mut p = AudioProbe::unknown(Codec::Mp3);
        p.sample_rate = Some(44_100);
        p.mp3 = Some(Mp3Info {
            version: MpegVersion::Mpeg1,
            samples_per_frame: 1152,
            first_frame_offset_bytes: 0,
            audio_data_offset_bytes: 0,
            has_xing: lame,
            xing_is_info: false,
            has_vbri: false,
            has_lame: lame,
            lame_version: None,
            encoder_delay: delay,
            padding: None,
            frame_count: None,
            byte_count: None,
        });
        p
    }

    #[test]
    fn identity_and_delays() {
        let p = mp3_probe(true, Some(576));
        assert_eq!(classify(0.2, &p).kind, FrameKind::Identity);
        let d = 576.0 * 1000.0 / 44_100.0;
        assert_eq!(classify(d, &p).kind, FrameKind::EncoderDelay);
        let dd = 1105.0 * 1000.0 / 44_100.0;
        assert_eq!(classify(dd, &p).kind, FrameKind::EncoderAndDecoderDelay);
        let c = classify(7.0, &p);
        assert_eq!(c.kind, FrameKind::ConstantOffset);
        assert_eq!(c.frame, TimingFrame::OffsetMs(7.0));
    }

    #[test]
    fn no_lame_header_cannot_be_encoder_delay() {
        let p = mp3_probe(false, None);
        let d = 576.0 * 1000.0 / 44_100.0;
        // 13.06 ms with no LAME header: not a delay frame, a constant.
        assert_eq!(classify(d, &p).kind, FrameKind::ConstantOffset);
        // 25.06 ms: the assumed 576 + 529 guess fits, and says so.
        let dd = 1105.0 * 1000.0 / 44_100.0;
        let c = classify(dd, &p);
        assert_eq!(c.kind, FrameKind::EncoderAndDecoderDelay);
        assert!(!c.notes.is_empty());
    }

    #[test]
    fn non_mp3_is_identity_or_constant() {
        let p = AudioProbe::unknown(Codec::Flac);
        assert_eq!(classify(0.0, &p).kind, FrameKind::Identity);
        assert_eq!(classify(-3.5, &p).frame, TimingFrame::OffsetMs(-3.5));
    }

    #[test]
    fn inconsistent_group_is_not_suggested() {
        let p = mp3_probe(true, Some(576));
        let o = |f: &str, m: f64| Observation {
            file: f.into(),
            probe: p.clone(),
            measured_ms: m,
            truth_ms: 1000.0,
        };
        let r = build_report(
            "traktor",
            "Traktor 3.11",
            &[o("a.mp3", 1000.0), o("b.mp3", 1030.0)],
        );
        assert!(!r.groups[0].consistent);
        assert!(r.snippet.contains("NOT SUGGESTED"));
        assert!(!r.snippet.contains("[[entry]]"));
    }
}
