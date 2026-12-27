//! Conversion between a format's native positions and the canonical timeline.

use crate::mp3::{LAME_DEFAULT_ENCODER_DELAY, MP3_DECODER_DELAY};
use crate::AudioProbe;
use serde::{Deserialize, Serialize};
use std::fmt;
use truelib_core::{Loss, LossKind, TimingFrame};
use truelib_model::{Codec, Ms, TrackId};

/// Sample rate assumed when an MP3 delay has to be guessed and the file's rate is unknown.
pub const ASSUMED_SAMPLE_RATE: u32 = 44_100;

/// Something about a conversion the caller may want to report as a [`Loss`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum TimingWarning {
    /// An MP3 frame was applied to a file that is not an MP3; positions were left unchanged.
    NotMp3(Codec),
    /// [`TimingFrame::Mp3EncoderDelayIncluded`] on an MP3 without a LAME header (or without a
    /// usable delay/sample rate); positions were left unchanged.
    NoLameHeader,
    /// The encoder delay and/or sample rate were not known and defaults were assumed
    /// (576 + 529 samples, 44.1 kHz).
    DelayGuessed {
        /// Encoder delay assumed, in samples.
        encoder_delay: u32,
        /// Sample rate assumed or found, in Hz.
        sample_rate: u32,
    },
    /// [`TimingFrame::OffsetMs`] with a non-finite offset; treated as 0.
    InvalidOffset,
    /// The audio file could not be probed; [`TimingFrame::Gapless`] was used.
    ProbeFailed(String),
}

impl fmt::Display for TimingWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TimingWarning::NotMp3(c) => {
                write!(f, "MP3 timing frame used on a {c:?} file; positions not shifted")
            }
            TimingWarning::NoLameHeader => write!(
                f,
                "MP3 has no LAME header, encoder delay unknown; positions not shifted"
            ),
            TimingWarning::DelayGuessed {
                encoder_delay,
                sample_rate,
            } => write!(
                f,
                "MP3 encoder delay unknown; assumed {encoder_delay} + {MP3_DECODER_DELAY} samples at {sample_rate} Hz"
            ),
            TimingWarning::InvalidOffset => write!(f, "non-finite timing offset treated as 0"),
            TimingWarning::ProbeFailed(msg) => {
                write!(f, "audio file could not be probed ({msg}); assumed gapless timing")
            }
        }
    }
}

impl TimingWarning {
    /// The warning as a [`Loss`] for a write report.
    pub fn to_loss(&self, track: Option<TrackId>) -> Loss {
        Loss {
            track,
            playlist: None,
            kind: LossKind::FieldUnsupported("timing".into()),
            detail: self.to_string(),
        }
    }
}

/// A converted position plus how it was obtained.
#[derive(Debug, Clone, PartialEq)]
pub struct Converted {
    /// The converted position in milliseconds.
    pub ms: f64,
    /// `native - canonical` that was applied, in milliseconds.
    pub shift_ms: f64,
    /// Set when the shift is not exact (assumed values, frame not applicable, ...).
    pub warning: Option<TimingWarning>,
}

impl Converted {
    /// `true` if the shift was based on assumed rather than measured values.
    pub fn guessed(&self) -> bool {
        matches!(self.warning, Some(TimingWarning::DelayGuessed { .. }))
    }
}

/// The offset `native - canonical` in milliseconds for `frame` on the file described by
/// `probe`, with a warning when it is not exact.
pub fn shift_ms(frame: &TimingFrame, probe: &AudioProbe) -> (f64, Option<TimingWarning>) {
    match *frame {
        TimingFrame::Gapless => (0.0, None),
        TimingFrame::OffsetMs(x) if x.is_finite() => (x, None),
        TimingFrame::OffsetMs(_) => (0.0, Some(TimingWarning::InvalidOffset)),
        TimingFrame::Mp3EncoderDelayIncluded => {
            if probe.codec != Codec::Mp3 {
                return (0.0, Some(TimingWarning::NotMp3(probe.codec.clone())));
            }
            match (known_delay(probe), probe.sample_rate.filter(|&r| r > 0)) {
                (Some(d), Some(sr)) => (samples_to_ms(d, sr), None),
                _ => (0.0, Some(TimingWarning::NoLameHeader)),
            }
        }
        TimingFrame::Mp3EncoderAndDecoderDelayIncluded => {
            if probe.codec != Codec::Mp3 {
                return (0.0, Some(TimingWarning::NotMp3(probe.codec.clone())));
            }
            let rate = probe.sample_rate.filter(|&r| r > 0);
            match (known_delay(probe), rate) {
                (Some(d), Some(sr)) => (samples_to_ms(d + MP3_DECODER_DELAY, sr), None),
                (d, sr) => {
                    let d = d.unwrap_or(LAME_DEFAULT_ENCODER_DELAY);
                    let sr = sr.unwrap_or(ASSUMED_SAMPLE_RATE);
                    (
                        samples_to_ms(d + MP3_DECODER_DELAY, sr),
                        Some(TimingWarning::DelayGuessed {
                            encoder_delay: d,
                            sample_rate: sr,
                        }),
                    )
                }
            }
        }
        TimingFrame::Mp3FirstFrameExcluded => {
            if probe.codec != Codec::Mp3 {
                return (0.0, Some(TimingWarning::NotMp3(probe.codec.clone())));
            }
            // LAME's own header frame, or the first audio frame if there is no header. Files
            // tagged by FFmpeg (`Lavc`) show no offset.
            let first = probe.mp3.as_ref().filter(|m| {
                let lame = m.lame_version.as_deref();
                lame.is_some_and(|v| v.starts_with("LAME")) || !(m.has_xing || m.has_vbri)
            });
            match (first, probe.sample_rate.filter(|&r| r > 0)) {
                (Some(m), Some(sr)) => (-samples_to_ms(m.samples_per_frame, sr), None),
                _ => (0.0, None),
            }
        }
    }
}

fn known_delay(probe: &AudioProbe) -> Option<u32> {
    probe
        .mp3
        .as_ref()
        .filter(|m| m.has_lame)
        .and_then(|m| m.encoder_delay)
}

fn samples_to_ms(samples: u32, rate: u32) -> f64 {
    f64::from(samples) * 1000.0 / f64::from(rate)
}

/// Native position (ms in the format's own frame) to the canonical timeline, with details.
pub fn to_canonical_detailed(native_ms: f64, frame: &TimingFrame, probe: &AudioProbe) -> Converted {
    let (shift, warning) = shift_ms(frame, probe);
    Converted {
        ms: native_ms - shift,
        shift_ms: shift,
        warning,
    }
}

/// Canonical position to the format's native frame (ms), with details.
pub fn from_canonical_detailed(pos: Ms, frame: &TimingFrame, probe: &AudioProbe) -> Converted {
    let (shift, warning) = shift_ms(frame, probe);
    Converted {
        ms: pos.0 + shift,
        shift_ms: shift,
        warning,
    }
}

/// Native position (ms in the format's own frame) to the canonical timeline.
///
/// * `Gapless`: identity.
/// * `OffsetMs(x)`: `native - x`.
/// * `Mp3EncoderDelayIncluded`: `native - encoder_delay / sample_rate` for an MP3 with a LAME
///   header; identity otherwise (see [`to_canonical_detailed`] for the warning).
/// * `Mp3EncoderAndDecoderDelayIncluded`: `native - (encoder_delay + 529) / sample_rate`;
///   576 samples (and 44.1 kHz) are assumed when unknown.
/// * `Mp3FirstFrameExcluded`: `native + samples_per_frame / sample_rate` for an MP3 tagged by
///   LAME itself or without any Xing/Info/VBRI header; identity otherwise.
pub fn to_canonical(native_ms: f64, frame: &TimingFrame, probe: &AudioProbe) -> Ms {
    Ms(to_canonical_detailed(native_ms, frame, probe).ms)
}

/// Canonical position to the format's native frame (ms); the inverse of [`to_canonical`].
pub fn from_canonical(pos: Ms, frame: &TimingFrame, probe: &AudioProbe) -> f64 {
    from_canonical_detailed(pos, frame, probe).ms
}
