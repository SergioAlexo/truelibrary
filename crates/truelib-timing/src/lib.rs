//! Codec probing, MP3 encoder-delay handling and per-format timing frames.
//!
//! Owning task: T04 (see `docs/plan/tasks/`).
//!
//! Positions in the canonical model ([`Ms`](truelib_model::Ms)) are on the gapless timeline:
//! `t = 0` is the first real sample, encoder delay and padding removed. DJ apps store
//! positions in their own frame ([`TimingFrame`]), which for MP3 may include the encoder delay
//! (from the LAME header) and/or the decoder delay (529 samples). This crate:
//!
//! * [`probe`]s audio files (MP3 Xing/LAME/VBRI and MP4 `iTunSMPB`/`elst` parsed directly;
//!   other containers via symphonia),
//! * converts positions with [`to_canonical`] / [`from_canonical`],
//! * maps `(format, codec, has LAME header)` to a frame with [`frame_for`] (data-driven, from
//!   `timing.toml`; all `Gapless` until calibrated by T26),
//! * caches probes per `(path, size, mtime)` in [`ProbeCache`], which also turns unreadable
//!   files into `Gapless` plus a [`TimingWarning`] instead of failing.
//!
//! Typical use in a format reader:
//!
//! ```no_run
//! use truelib_timing::{to_canonical, ProbeCache};
//! use truelib_model::FormatId;
//! # let path = std::path::Path::new("track.mp3");
//! let cache = ProbeCache::new();
//! let t = cache.resolve(&FormatId::TRAKTOR, path);
//! let canonical = to_canonical(1234.5, &t.frame, &t.probe);
//! ```

#![warn(missing_docs)]

mod cache;
pub mod calibrate;
mod convert;
mod mp3;
mod mp4;
mod probe;
mod table;

pub use cache::{ProbeCache, ResolvedTiming};
pub use convert::{
    from_canonical, from_canonical_detailed, shift_ms, to_canonical, to_canonical_detailed,
    Converted, TimingWarning, ASSUMED_SAMPLE_RATE,
};
pub use mp3::{Mp3Info, MpegVersion, LAME_DEFAULT_ENCODER_DELAY, MP3_DECODER_DELAY};
pub use mp4::{AacDelaySource, AacInfo};
pub use probe::{probe, symphonia_probe, AudioProbe, SymphoniaProbe};
pub use table::{
    codec_key, frame_for, RawTimingGuard, TimingEntry, TimingTable, DEFAULT_TIMING_TOML,
};
pub use truelib_core::TimingFrame;
