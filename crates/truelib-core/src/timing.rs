//! Timing frames: how a format's stored positions relate to the canonical timeline.

use serde::{Deserialize, Serialize};

/// How a format's positions map to the canonical (gapless) timeline of
/// [`Ms`](truelib_model::Ms), per codec.
///
/// Plain data: formats return it from
/// [`Format::timing_frame`](crate::Format::timing_frame); truelib-timing implements the
/// conversion math (it needs the file's encoder delay, decoder delay, etc.).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum TimingFrame {
    /// Positions are already on the canonical timeline.
    #[default]
    Gapless,
    /// Positions are offset by a constant number of milliseconds: `native = canonical + ms`.
    OffsetMs(f64),
    /// Positions count from the first decoded MP3 frame sample, i.e. the encoder delay
    /// (LAME/Xing header) is included.
    Mp3EncoderDelayIncluded,
    /// Positions include both the MP3 encoder delay and the decoder's own delay; the exact
    /// decoder delay is truelib-timing's business.
    Mp3EncoderAndDecoderDelayIncluded,
    /// Positions are one MP3 frame (1152 samples for MPEG-1) earlier than canonical in files
    /// whose Xing/Info header was written by LAME itself and in files without any such header,
    /// and equal in all other files: the app does not play that first frame, while the
    /// reference app counts it as audio.
    Mp3FirstFrameExcluded,
}
