//! [`probe`]: codec, stream parameters and gapless information of an audio file.

use crate::mp3::{self, Mp3Info};
use crate::mp4::{self, AacInfo};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use truelib_core::{Result, TruelibError};
use truelib_model::{Codec, Ms};

/// What [`probe`] found out about an audio file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioProbe {
    /// Codec / container.
    pub codec: Codec,
    /// Sample rate in Hz.
    pub sample_rate: Option<u32>,
    /// Number of channels.
    pub channels: Option<u8>,
    /// Duration on the canonical (gapless) timeline: encoder delay and padding removed when
    /// the file says how much they are.
    pub duration: Option<Ms>,
    /// Average bit rate in kbit/s (for MP4 an estimate from the file size).
    pub bitrate_kbps: Option<u32>,
    /// MP3 header details (only for MP3).
    pub mp3: Option<Mp3Info>,
    /// AAC gapless details (only for AAC in MP4).
    pub aac: Option<AacInfo>,
}

impl AudioProbe {
    /// A probe that knows nothing but the codec. Used when the file cannot be read.
    pub fn unknown(codec: Codec) -> AudioProbe {
        AudioProbe {
            codec,
            sample_rate: None,
            channels: None,
            duration: None,
            bitrate_kbps: None,
            mp3: None,
            aac: None,
        }
    }

    /// A probe built from the codec guessed from `path`'s extension only.
    pub fn from_extension(path: &Path) -> AudioProbe {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        AudioProbe::unknown(Codec::from_extension(ext))
    }

    /// `true` for an MP3 whose LAME extension was found.
    pub fn has_lame_header(&self) -> bool {
        self.mp3.as_ref().is_some_and(|m| m.has_lame)
    }
}

/// Probes an audio file.
///
/// MP3 and MP4/M4A headers are parsed directly (spec-based, only the first few KiB and the
/// `moov` box are read); other containers (WAV, AIFF, FLAC, ...) go through symphonia.
///
/// Errors: the file cannot be opened/read, or it is not a recognised audio file.
pub fn probe(path: &Path) -> Result<AudioProbe> {
    let file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut r = BufReader::new(file);
    let mut head = [0u8; 12];
    let n = read_up_to(&mut r, &mut head)?;
    let head = &head[..n];
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    if mp4::sniff(head) {
        return probe_mp4(&mut r, len);
    }
    if mp3::sniff(head) || ext == "mp3" {
        if let Some(p) = probe_mp3(&mut r, len)? {
            return Ok(p);
        }
    }
    probe_symphonia(path, &ext).ok_or_else(|| {
        TruelibError::Other(format!("{}: not a recognised audio file", path.display()))
    })
}

fn read_up_to<R: Read>(r: &mut R, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

fn probe_mp3<R: Read + Seek>(r: &mut R, len: u64) -> Result<Option<AudioProbe>> {
    let Some(p) = mp3::parse_mp3(r)? else {
        return Ok(None);
    };
    let sr = p.header.sample_rate;
    let info = p.info;
    let spf = u64::from(info.samples_per_frame);
    let (duration, bitrate) = match info.frame_count {
        Some(frames) if frames > 0 => {
            let total = u64::from(frames) * spf;
            let trim = u64::from(info.encoder_delay.unwrap_or(0) + info.padding.unwrap_or(0));
            let samples = total.saturating_sub(trim);
            let secs_raw = total as f64 / f64::from(sr);
            let bitrate = info
                .byte_count
                .map(|b| (f64::from(b) * 8.0 / secs_raw / 1000.0).round() as u32)
                .or(Some(p.header.bitrate_kbps));
            (Some(samples as f64 / f64::from(sr)), bitrate)
        }
        _ => {
            // CBR estimate from the audio byte count.
            let tail = if mp3::has_id3v1(r, len)? { 128 } else { 0 };
            let audio = len.saturating_sub(info.audio_data_offset_bytes + tail);
            let kbps = p.header.bitrate_kbps;
            let mut secs = audio as f64 * 8.0 / (f64::from(kbps) * 1000.0);
            if let (Some(d), Some(pad)) = (info.encoder_delay, info.padding) {
                secs -= f64::from(d + pad) / f64::from(sr);
            }
            (Some(secs.max(0.0)), Some(kbps))
        }
    };
    Ok(Some(AudioProbe {
        codec: Codec::Mp3,
        sample_rate: Some(sr),
        channels: Some(p.channels),
        duration: duration.map(Ms::from_secs),
        bitrate_kbps: bitrate,
        mp3: Some(info),
        aac: None,
    }))
}

fn probe_mp4<R: Read + Seek>(r: &mut R, len: u64) -> Result<AudioProbe> {
    r.seek(SeekFrom::Start(0))?;
    let Some(p) = mp4::parse_mp4(r, len)? else {
        return Err(TruelibError::Other("MP4 file without a moov box".into()));
    };
    let codec = match p.sample_entry.as_ref() {
        Some(b"mp4a") => Codec::Aac,
        Some(b"alac") => Codec::Alac,
        Some(other) => Codec::Other(String::from_utf8_lossy(other).trim().to_string()),
        None => {
            return Err(TruelibError::Other(
                "MP4 file without an audio track".into(),
            ))
        }
    };
    let bitrate = p
        .duration_secs
        .filter(|&d| d > 0.0)
        .map(|d| (len as f64 * 8.0 / d / 1000.0).round() as u32);
    Ok(AudioProbe {
        codec,
        sample_rate: p.sample_rate,
        channels: p.channels,
        duration: p.duration_secs.map(Ms::from_secs),
        bitrate_kbps: bitrate,
        mp3: None,
        aac: p.aac,
    })
}

/// Stream parameters as symphonia reports them (for cross-checks and non-MP3/MP4 files).
#[derive(Debug, Clone, PartialEq)]
pub struct SymphoniaProbe {
    /// Sample rate in Hz.
    pub sample_rate: Option<u32>,
    /// Number of channels.
    pub channels: Option<u8>,
    /// Number of frames (samples per channel) symphonia reports for the default audio track.
    pub num_frames: Option<u64>,
    /// Duration in seconds (`num_frames / sample_rate`, or the track duration).
    pub duration_secs: Option<f64>,
}

/// Probes a file with symphonia. `None` if symphonia cannot open it or finds no audio track.
pub fn symphonia_probe(path: &Path) -> Option<SymphoniaProbe> {
    use symphonia::core::codecs::CodecParameters;
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::{FormatOptions, TrackType};
    use symphonia::core::io::{MediaSourceStream, MediaSourceStreamOptions};
    use symphonia::core::meta::MetadataOptions;

    let file = File::open(path).ok()?;
    let mss = MediaSourceStream::new(Box::new(file), MediaSourceStreamOptions::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let reader = symphonia::default::get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .ok()?;
    let track = reader.default_track(TrackType::Audio)?;
    let params = match &track.codec_params {
        Some(CodecParameters::Audio(a)) => Some(a),
        _ => None,
    };
    let sample_rate = params.and_then(|a| a.sample_rate);
    let channels = params
        .and_then(|a| a.channels.as_ref())
        .and_then(|c| u8::try_from(c.count()).ok());
    let num_frames = track.num_frames;
    let duration_secs = match (num_frames, sample_rate) {
        (Some(n), Some(sr)) if sr > 0 => Some(n as f64 / f64::from(sr)),
        _ => track
            .duration
            .zip(track.time_base)
            .and_then(|(d, tb)| tb.calc_duration(d))
            .map(|t| t.as_secs_f64()),
    };
    Some(SymphoniaProbe {
        sample_rate,
        channels,
        num_frames,
        duration_secs,
    })
}

fn probe_symphonia(path: &Path, ext: &str) -> Option<AudioProbe> {
    let s = symphonia_probe(path)?;
    Some(AudioProbe {
        codec: Codec::from_extension(ext),
        sample_rate: s.sample_rate,
        channels: s.channels,
        duration: s.duration_secs.map(Ms::from_secs),
        bitrate_kbps: None,
        mp3: None,
        aac: None,
    })
}
