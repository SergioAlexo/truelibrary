//! Deterministic fixture audio for TrueLibrary.
//!
//! Everything PCM is synthesised with integer arithmetic only (no `sin`/`exp`), so the WAV
//! and AIFF bytes are identical on every platform and every run. Lossy/compressed encodings
//! are produced with an `ffmpeg` that is already on `PATH` (never downloaded); when it is
//! missing those files are skipped and listed under `missing` in `MANIFEST.json`.
//!
//! See `tests/fixtures/README.md` for the full description of the corpus.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Sample rate of every generated file.
pub const SAMPLE_RATE: u32 = 44_100;
/// Channel count of every generated file (both channels carry the same signal).
pub const CHANNELS: u16 = 2;
/// Length of one click in sample frames (10 ms).
pub const CLICK_LEN: u64 = 441;
/// Peak amplitude of a downbeat click (about -0.9 dBFS).
pub const DOWNBEAT_AMP: i64 = 29_491;
/// Peak amplitude of an ordinary beat click (about -6 dBFS).
pub const BEAT_AMP: i64 = 16_384;

/// One constant-tempo section: beats start at `start_ms` and repeat every `60000 / bpm` ms
/// until the next segment starts (or the track ends).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TempoSegment {
    pub start_ms: f64,
    pub bpm: f64,
}

/// A synthetic click track: silence except for a click on every beat.
#[derive(Clone, Debug)]
pub struct ClickSpec {
    pub duration_ms: f64,
    pub segments: Vec<TempoSegment>,
}

/// One rendered click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Beat {
    /// First sample frame of the click (its peak, the transient).
    pub sample: u64,
    /// Every 4th beat, counting from the first beat of the track (bar continuity is kept
    /// across tempo changes).
    pub downbeat: bool,
}

/// Canonical ms to sample frame, rounded to the nearest frame.
pub fn ms_to_sample(ms: f64) -> u64 {
    (ms * f64::from(SAMPLE_RATE) / 1000.0).round() as u64
}

/// Sample frame to canonical ms.
pub fn sample_to_ms(sample: u64) -> f64 {
    sample as f64 * 1000.0 / f64::from(SAMPLE_RATE)
}

impl ClickSpec {
    pub fn constant(duration_ms: f64, first_beat_ms: f64, bpm: f64) -> Self {
        Self {
            duration_ms,
            segments: vec![TempoSegment {
                start_ms: first_beat_ms,
                bpm,
            }],
        }
    }

    pub fn total_samples(&self) -> u64 {
        ms_to_sample(self.duration_ms)
    }

    /// Every click of the track, in order. A beat is only rendered if its whole click fits.
    pub fn beats(&self) -> Vec<Beat> {
        let total = self.total_samples();
        let mut out = Vec::new();
        let mut index = 0u64;
        for (i, seg) in self.segments.iter().enumerate() {
            let end_ms = self
                .segments
                .get(i + 1)
                .map_or(f64::INFINITY, |s| s.start_ms);
            let period = 60_000.0 / seg.bpm;
            let mut k = 0u64;
            loop {
                let ms = seg.start_ms + k as f64 * period;
                let sample = ms_to_sample(ms);
                if ms >= end_ms || sample + CLICK_LEN > total {
                    break;
                }
                out.push(Beat {
                    sample,
                    downbeat: index.is_multiple_of(4),
                });
                index += 1;
                k += 1;
            }
        }
        out
    }

    /// Interleaved 16-bit PCM, `CHANNELS` channels.
    pub fn render(&self) -> Vec<i16> {
        let total = self.total_samples() as usize;
        let ch = usize::from(CHANNELS);
        let mut pcm = vec![0i16; total * ch];
        for beat in self.beats() {
            for n in 0..CLICK_LEN {
                let v = click_sample(n, beat.downbeat);
                let frame = (beat.sample + n) as usize;
                for c in 0..ch {
                    pcm[frame * ch + c] = v;
                }
            }
        }
        pcm
    }

    /// Ground truth for this spec.
    pub fn truth(&self) -> SourceTruth {
        let beats = self.beats();
        let ms: Vec<f64> = beats
            .iter()
            .map(|b| round6(sample_to_ms(b.sample)))
            .collect();
        SourceTruth {
            sample_rate: SAMPLE_RATE,
            channels: CHANNELS,
            total_samples: self.total_samples(),
            duration_ms: self.duration_ms,
            tempo: self.segments.clone(),
            first_transient_ms: ms.first().copied().unwrap_or(0.0),
            transient_samples: beats.iter().map(|b| b.sample).collect(),
            downbeats_ms: beats
                .iter()
                .zip(&ms)
                .filter(|(b, _)| b.downbeat)
                .map(|(_, m)| *m)
                .collect(),
            transients_ms: ms,
        }
    }
}

fn round6(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}

/// Sample `n` (0-based) of a click: a square wave (about 1 kHz, 2 kHz for downbeats) under a
/// linear decay. Sample 0 is the peak, so the transient is exactly the click's first frame.
pub fn click_sample(n: u64, downbeat: bool) -> i16 {
    let (amp, half_period) = if downbeat {
        (DOWNBEAT_AMP, 11)
    } else {
        (BEAT_AMP, 22)
    };
    let env = amp * (CLICK_LEN - n) as i64 / CLICK_LEN as i64;
    let sign = if (n / half_period).is_multiple_of(2) {
        1
    } else {
        -1
    };
    // |env| <= 29_491 < i16::MAX, so the cast cannot truncate.
    (env * sign) as i16
}

// ---------------------------------------------------------------------------------------
// The corpus
// ---------------------------------------------------------------------------------------

/// `click.wav`: 120.000 BPM, first transient at sample 44100 (1.000 s).
pub fn click_spec(long: bool) -> ClickSpec {
    ClickSpec::constant(if long { 90_000.0 } else { 16_000.0 }, 1000.0, 120.0)
}

/// `tempo_change.wav`: 120 BPM from 1.000 s, then 128 BPM. Long: 30 s of 120 BPM (change at
/// 31 s, 60 beats = 15 bars). Short: 8 s of 120 BPM (change at 9 s, 16 beats = 4 bars). The
/// change always lands on a downbeat.
pub fn tempo_change_spec(long: bool) -> ClickSpec {
    let (duration_ms, change_ms) = if long {
        (90_000.0, 31_000.0)
    } else {
        (17_000.0, 9_000.0)
    };
    ClickSpec {
        duration_ms,
        segments: vec![
            TempoSegment {
                start_ms: 1000.0,
                bpm: 120.0,
            },
            TempoSegment {
                start_ms: change_ms,
                bpm: 128.0,
            },
        ],
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NormalKind {
    Wav,
    Mp3,
}

/// A short tagged "normal" track (unicode tags and awkward paths).
#[derive(Clone, Debug)]
pub struct NormalTrack {
    /// Path relative to the audio dir, `/`-separated.
    pub rel_path: &'static str,
    pub source: &'static str,
    pub title: &'static str,
    pub artist: &'static str,
    pub album: &'static str,
    pub genre: &'static str,
    pub bpm: f64,
    pub first_beat_ms: f64,
    pub kind: NormalKind,
}

impl NormalTrack {
    pub fn spec(&self) -> ClickSpec {
        ClickSpec::constant(NORMAL_DURATION_MS, self.first_beat_ms, self.bpm)
    }
}

pub const NORMAL_DURATION_MS: f64 = 6_000.0;

pub fn normal_tracks() -> Vec<NormalTrack> {
    vec![
        NormalTrack {
            rel_path: "ünïcødé — test/Zoë Ångström - Ñandú Señor.mp3",
            source: "normal_120",
            title: "Ñandú Señor (Café Mix)",
            artist: "Zoë Ångström",
            album: "TrueLibrary Synthetic Fixtures",
            genre: "Tech House",
            bpm: 120.0,
            first_beat_ms: 500.0,
            kind: NormalKind::Mp3,
        },
        NormalTrack {
            rel_path: "Rock & Roll #1 100% Mix.wav",
            source: "normal_125",
            title: "Rock & Roll #1 (100% Mix)",
            artist: "DJ Ämpersand & Friends",
            album: "TrueLibrary Synthetic Fixtures",
            genre: "Melodic Techno",
            bpm: 125.0,
            first_beat_ms: 250.0,
            kind: NormalKind::Wav,
        },
        NormalTrack {
            rel_path: "東京の夜.mp3",
            source: "normal_128",
            title: "東京の夜",
            artist: "ДиДжей Тест",
            album: "TrueLibrary Synthetic Fixtures",
            genre: "Techno",
            bpm: 128.0,
            first_beat_ms: 100.0,
            kind: NormalKind::Mp3,
        },
    ]
}

// ---------------------------------------------------------------------------------------
// Containers
// ---------------------------------------------------------------------------------------

/// A 16-bit PCM WAV of `pcm` (interleaved, `CHANNELS` channels), written by `hound`.
pub fn wav_bytes(pcm: &[i16]) -> Vec<u8> {
    let spec = hound::WavSpec {
        channels: CHANNELS,
        sample_rate: SAMPLE_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut cur = Cursor::new(Vec::new());
    {
        // Writing into a Vec cannot fail with an I/O error; hound only fails on misuse.
        let mut w = hound::WavWriter::new(&mut cur, spec).expect("wav header into Vec");
        for &s in pcm {
            w.write_sample(s).expect("wav sample into Vec");
        }
        w.finalize().expect("wav finalize into Vec");
    }
    cur.into_inner()
}

/// Appends a RIFF `LIST/INFO` chunk (UTF-8 values) to a WAV and fixes the RIFF size.
pub fn wav_add_info(mut wav: Vec<u8>, info: &[(&[u8; 4], &str)]) -> Vec<u8> {
    let mut body = b"INFO".to_vec();
    for (id, value) in info {
        let mut data = value.as_bytes().to_vec();
        data.push(0);
        body.extend_from_slice(*id);
        body.extend_from_slice(&(data.len() as u32).to_le_bytes());
        body.extend_from_slice(&data);
        if data.len() % 2 == 1 {
            body.push(0);
        }
    }
    wav.extend_from_slice(b"LIST");
    wav.extend_from_slice(&(body.len() as u32).to_le_bytes());
    wav.extend_from_slice(&body);
    let riff_size = (wav.len() - 8) as u32;
    wav[4..8].copy_from_slice(&riff_size.to_le_bytes());
    wav
}

/// 80-bit IEEE 754 extended encoding of a positive integer sample rate (AIFF `COMM`).
pub fn f80_from_u32(rate: u32) -> [u8; 10] {
    let mut out = [0u8; 10];
    if rate == 0 {
        return out;
    }
    let e = 31 - rate.leading_zeros(); // index of the highest set bit
    let exponent = 16_383 + e as u16;
    let mantissa = u64::from(rate) << (63 - e);
    out[0..2].copy_from_slice(&exponent.to_be_bytes());
    out[2..10].copy_from_slice(&mantissa.to_be_bytes());
    out
}

/// A minimal 16-bit PCM AIFF (FORM/AIFF with COMM + SSND), own writer.
pub fn aiff_bytes(pcm: &[i16]) -> Vec<u8> {
    let frames = (pcm.len() / usize::from(CHANNELS)) as u32;
    let mut comm = Vec::with_capacity(18);
    comm.extend_from_slice(&(CHANNELS as i16).to_be_bytes());
    comm.extend_from_slice(&frames.to_be_bytes());
    comm.extend_from_slice(&16i16.to_be_bytes());
    comm.extend_from_slice(&f80_from_u32(SAMPLE_RATE));

    let ssnd_len = 8 + pcm.len() * 2;
    let mut out = Vec::with_capacity(12 + 8 + comm.len() + 8 + ssnd_len);
    out.extend_from_slice(b"FORM");
    out.extend_from_slice(&((4 + 8 + comm.len() + 8 + ssnd_len) as u32).to_be_bytes());
    out.extend_from_slice(b"AIFF");
    out.extend_from_slice(b"COMM");
    out.extend_from_slice(&(comm.len() as u32).to_be_bytes());
    out.extend_from_slice(&comm);
    out.extend_from_slice(b"SSND");
    out.extend_from_slice(&(ssnd_len as u32).to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes()); // offset
    out.extend_from_slice(&0u32.to_be_bytes()); // block size
    for &s in pcm {
        out.extend_from_slice(&s.to_be_bytes());
    }
    out
}

/// Reads back the interleaved samples of an AIFF written by [`aiff_bytes`].
pub fn aiff_samples(bytes: &[u8]) -> Option<Vec<i16>> {
    if bytes.get(0..4)? != b"FORM" || bytes.get(8..12)? != b"AIFF" {
        return None;
    }
    let mut pos = 12;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let len = u32::from_be_bytes(bytes[pos + 4..pos + 8].try_into().ok()?) as usize;
        let body = bytes.get(pos + 8..pos + 8 + len)?;
        if id == b"SSND" {
            let offset = u32::from_be_bytes(body.get(0..4)?.try_into().ok()?) as usize;
            let data = body.get(8 + offset..)?;
            return Some(
                data.chunks_exact(2)
                    .map(|c| i16::from_be_bytes([c[0], c[1]]))
                    .collect(),
            );
        }
        pos += 8 + len + (len % 2);
    }
    None
}

/// Lower-case hex SHA-256.
pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// ---------------------------------------------------------------------------------------
// Encoder metadata parsers (to record delay/padding in the manifest)
// ---------------------------------------------------------------------------------------

/// What the first frame's Xing/Info + LAME extension says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LameTag {
    /// `"Xing"` (VBR) or `"Info"` (CBR).
    pub kind: String,
    /// The 9-byte encoder string of the LAME extension (e.g. `LAME3.100` or `Lavc...`).
    pub encoder: String,
    pub encoder_delay: u32,
    pub padding: u32,
}

/// Skips an ID3v2 tag, if any; returns the offset of the first audio byte.
pub fn skip_id3v2(b: &[u8]) -> usize {
    if b.len() >= 10 && &b[0..3] == b"ID3" {
        let size = b[6..10]
            .iter()
            .fold(0usize, |acc, &x| (acc << 7) | usize::from(x & 0x7f));
        let footer = if b[5] & 0x10 != 0 { 10 } else { 0 };
        10 + size + footer
    } else {
        0
    }
}

/// Parses the Xing/Info header (and LAME extension) of the first MPEG audio frame.
pub fn parse_lame_tag(b: &[u8]) -> Option<LameTag> {
    let start = skip_id3v2(b);
    let frame =
        (start..b.len().saturating_sub(4)).find(|&i| b[i] == 0xff && b[i + 1] & 0xe0 == 0xe0)?;
    let h = &b[frame..frame + 4];
    let mpeg1 = (h[1] >> 3) & 0x03 == 0x03;
    let mono = h[3] >> 6 == 0x03;
    let side = match (mpeg1, mono) {
        (true, false) => 32,
        (true, true) => 17,
        (false, false) => 17,
        (false, true) => 9,
    };
    let x = frame + 4 + side;
    let kind = b.get(x..x + 4)?;
    if kind != b"Xing" && kind != b"Info" {
        return None;
    }
    let flags = u32::from_be_bytes(b.get(x + 4..x + 8)?.try_into().ok()?);
    let mut p = x + 8;
    if flags & 1 != 0 {
        p += 4;
    }
    if flags & 2 != 0 {
        p += 4;
    }
    if flags & 4 != 0 {
        p += 100;
    }
    if flags & 8 != 0 {
        p += 4;
    }
    let lame = b.get(p..p + 24)?;
    let encoder = String::from_utf8_lossy(&lame[0..9])
        .trim_end_matches('\0')
        .trim_end()
        .to_string();
    let d = &lame[21..24];
    Some(LameTag {
        kind: String::from_utf8_lossy(kind).into_owned(),
        encoder,
        encoder_delay: (u32::from(d[0]) << 4) | (u32::from(d[1]) >> 4),
        padding: ((u32::from(d[1]) & 0x0f) << 8) | u32::from(d[2]),
    })
}

/// Priming (edit-list `media_time`, in samples) and AAC frame count of the first track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mp4Timing {
    pub priming: u64,
    pub frames: u64,
}

pub fn parse_mp4_timing(b: &[u8]) -> Option<Mp4Timing> {
    let mut priming = None;
    let mut frames = None;
    walk_boxes(b, &mut |id, body| match id {
        b"elst" if priming.is_none() => {
            let version = *body.first()?;
            let t = if version == 1 {
                i64::from_be_bytes(body.get(16..24)?.try_into().ok()?)
            } else {
                i64::from(i32::from_be_bytes(body.get(12..16)?.try_into().ok()?))
            };
            priming = Some(t.max(0) as u64);
            Some(())
        }
        b"stsz" if frames.is_none() => {
            frames = Some(u64::from(u32::from_be_bytes(
                body.get(8..12)?.try_into().ok()?,
            )));
            Some(())
        }
        _ => Some(()),
    });
    Some(Mp4Timing {
        priming: priming.unwrap_or(0),
        frames: frames?,
    })
}

type BoxVisitor<'a> = dyn FnMut(&[u8; 4], &[u8]) -> Option<()> + 'a;

fn walk_boxes(b: &[u8], f: &mut BoxVisitor<'_>) {
    const CONTAINERS: [&[u8; 4]; 6] = [b"moov", b"trak", b"edts", b"mdia", b"minf", b"stbl"];
    let mut pos = 0;
    while pos + 8 <= b.len() {
        let size = u32::from_be_bytes([b[pos], b[pos + 1], b[pos + 2], b[pos + 3]]) as usize;
        let id: [u8; 4] = [b[pos + 4], b[pos + 5], b[pos + 6], b[pos + 7]];
        let (hdr, size) = match size {
            0 => (8, b.len() - pos),
            1 => {
                let Some(big) = b.get(pos + 8..pos + 16) else {
                    return;
                };
                let mut a = [0u8; 8];
                a.copy_from_slice(big);
                (16, u64::from_be_bytes(a) as usize)
            }
            s => (8, s),
        };
        if size < hdr || pos + size > b.len() {
            return;
        }
        let body = &b[pos + hdr..pos + size];
        if CONTAINERS.contains(&&id) {
            walk_boxes(body, f);
        } else {
            let _ = f(&id, body);
        }
        pos += size;
    }
}

// ---------------------------------------------------------------------------------------
// Manifest + ground truth
// ---------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SourceTruth {
    pub sample_rate: u32,
    pub channels: u16,
    pub total_samples: u64,
    pub duration_ms: f64,
    /// Constant-tempo sections; `start_ms` of the first is the first beat.
    pub tempo: Vec<TempoSegment>,
    pub first_transient_ms: f64,
    /// Exact sample frame of every transient (the click's first, peak, sample).
    pub transient_samples: Vec<u64>,
    /// `transient_samples` in canonical ms (rounded to 1 ns).
    pub transients_ms: Vec<f64>,
    /// The louder clicks: every 4th transient starting with the first.
    pub downbeats_ms: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GroundTruth {
    pub description: String,
    /// File (relative to the audio dir, `/`-separated) -> source name in `sources`.
    pub files: BTreeMap<String, String>,
    pub sources: BTreeMap<String, SourceTruth>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ManifestEntry {
    pub file: String,
    pub source: String,
    pub codec: String,
    pub encoder: String,
    pub settings: String,
    /// Encoder delay in samples (MP3: the LAME tag value; the decoder adds 529 more).
    pub encoder_delay: Option<u32>,
    /// MP3 decoder delay in samples (529 for the standard MPEG-1 Layer III synthesis).
    pub decoder_delay: Option<u32>,
    pub padding: Option<u32>,
    /// Where `encoder_delay` / `padding` come from.
    pub delay_source: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Missing {
    pub file: String,
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub generator: String,
    pub ffmpeg: Option<String>,
    pub files: Vec<ManifestEntry>,
    pub missing: Vec<Missing>,
}

// ---------------------------------------------------------------------------------------
// Generation
// ---------------------------------------------------------------------------------------

/// The `ffmpeg` found on `PATH`, if any (first line of `ffmpeg -version`).
pub fn find_ffmpeg() -> Option<String> {
    let out = Command::new("ffmpeg").arg("-version").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout);
    s.lines().next().map(|l| l.trim().to_string())
}

fn run_ffmpeg(input: &Path, output: &Path, args: &[&str]) -> io::Result<()> {
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
        .arg(input)
        .args([
            "-map_metadata",
            "-1",
            "-fflags",
            "+bitexact",
            "-flags:a",
            "+bitexact",
        ])
        .args(args)
        .arg(output)
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "ffmpeg failed ({status}) for {}",
            output.display()
        )))
    }
}

/// The WAV bytes of a normal track (with a UTF-8 `LIST/INFO` chunk).
pub fn normal_wav_bytes(t: &NormalTrack) -> Vec<u8> {
    let bpm = format!("{}", t.bpm);
    wav_add_info(
        wav_bytes(&t.spec().render()),
        &[
            (b"INAM", t.title),
            (b"IART", t.artist),
            (b"IPRD", t.album),
            (b"IGNR", t.genre),
            (b"ICMT", &format!("synthetic fixture, {bpm} BPM")),
        ],
    )
}

struct Gen<'a> {
    out: &'a Path,
    ffmpeg: Option<&'a str>,
    entries: Vec<ManifestEntry>,
    missing: Vec<Missing>,
}

impl Gen<'_> {
    fn path(&self, rel: &str) -> PathBuf {
        rel.split('/')
            .fold(self.out.to_path_buf(), |p, c| p.join(c))
    }

    fn write(&self, rel: &str, bytes: &[u8]) -> io::Result<()> {
        let p = self.path(rel);
        if let Some(dir) = p.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(p, bytes)
    }

    #[allow(clippy::too_many_arguments)]
    fn record(
        &mut self,
        rel: &str,
        source: &str,
        codec: &str,
        encoder: &str,
        settings: &str,
        delay: (Option<u32>, Option<u32>, Option<u32>),
        delay_source: &str,
    ) -> io::Result<Vec<u8>> {
        let bytes = fs::read(self.path(rel))?;
        self.entries.push(ManifestEntry {
            file: rel.to_string(),
            source: source.to_string(),
            codec: codec.to_string(),
            encoder: encoder.to_string(),
            settings: settings.to_string(),
            encoder_delay: delay.0,
            decoder_delay: delay.1,
            padding: delay.2,
            delay_source: delay_source.to_string(),
            bytes: bytes.len() as u64,
            sha256: sha256_hex(&bytes),
        });
        Ok(bytes)
    }

    fn lossless(&mut self, rel: &str, source: &str, codec: &str, encoder: &str) -> io::Result<()> {
        self.record(
            rel,
            source,
            codec,
            encoder,
            "16-bit PCM, 44.1 kHz, stereo",
            (Some(0), None, Some(0)),
            "lossless (no delay or padding)",
        )
        .map(drop)
    }

    /// Encodes `input` (relative) to `rel` with ffmpeg, or records it as missing.
    fn encode(&mut self, input: &str, rel: &str, args: &[&str]) -> io::Result<bool> {
        if self.ffmpeg.is_none() {
            self.missing.push(Missing {
                file: rel.to_string(),
                reason: "ffmpeg not on PATH (never downloaded); re-run gen-fixtures where it is installed".into(),
            });
            return Ok(false);
        }
        let out = self.path(rel);
        if let Some(dir) = out.parent() {
            fs::create_dir_all(dir)?;
        }
        run_ffmpeg(&self.path(input), &out, args)?;
        Ok(true)
    }

    fn mp3(
        &mut self,
        input: &str,
        rel: &str,
        source: &str,
        settings: &str,
        args: &[&str],
    ) -> io::Result<Option<LameTag>> {
        if !self.encode(input, rel, args)? {
            return Ok(None);
        }
        let bytes = fs::read(self.path(rel))?;
        let tag = parse_lame_tag(&bytes);
        let (delay, src) = match &tag {
            Some(t) => (
                (Some(t.encoder_delay), Some(529), Some(t.padding)),
                format!("{} tag of the first frame", t.kind),
            ),
            None => (
                (None, Some(529), None),
                "no Xing/Info/LAME tag in the file".into(),
            ),
        };
        self.record(
            rel,
            source,
            "mp3",
            &self.mp3_encoder(&tag),
            settings,
            delay,
            &src,
        )?;
        Ok(tag)
    }

    fn mp3_encoder(&self, tag: &Option<LameTag>) -> String {
        let ff = self.ffmpeg.unwrap_or("ffmpeg");
        match tag {
            Some(t) => format!("libmp3lame via {ff} (tag encoder string {:?})", t.encoder),
            None => format!("libmp3lame via {ff}"),
        }
    }
}

/// Generates the corpus into `out` (the `tests/fixtures/audio` dir, or its `long/` subdir).
/// `long` = brief-length (90 s) click files and no normal tracks. With `use_ffmpeg = false`
/// only the PCM files are written.
pub fn generate(out: &Path, long: bool, use_ffmpeg: bool) -> io::Result<Manifest> {
    let ffmpeg = if use_ffmpeg { find_ffmpeg() } else { None };
    fs::create_dir_all(out)?;
    let mut g = Gen {
        out,
        ffmpeg: ffmpeg.as_deref(),
        entries: Vec::new(),
        missing: Vec::new(),
    };
    let ff = ffmpeg.clone().unwrap_or_else(|| "ffmpeg".into());
    let mut files = BTreeMap::new();
    let mut sources = BTreeMap::new();

    // click: WAV + own AIFF + encodings.
    let click = click_spec(long);
    let pcm = click.render();
    sources.insert("click".to_string(), click.truth());
    g.write("click.wav", &wav_bytes(&pcm))?;
    g.lossless("click.wav", "click", "pcm_s16le", "hound (gen-fixtures)")?;
    g.write("click.aiff", &aiff_bytes(&pcm))?;
    g.lossless(
        "click.aiff",
        "click",
        "pcm_s16be",
        "own AIFF writer (gen-fixtures)",
    )?;

    if g.encode(
        "click.wav",
        "click.flac",
        &["-c:a", "flac", "-compression_level", "5"],
    )? {
        g.lossless("click.flac", "click", "flac", &format!("flac via {ff}"))?;
    }
    let cbr = g.mp3(
        "click.wav",
        "click_lame_cbr.mp3",
        "click",
        "LAME CBR 320 kbit/s, no ID3",
        &["-c:a", "libmp3lame", "-b:a", "320k", "-id3v2_version", "0"],
    )?;
    g.mp3(
        "click.wav",
        "click_lame_vbr.mp3",
        "click",
        "LAME VBR V0 (-q:a 0), no ID3",
        &["-c:a", "libmp3lame", "-q:a", "0", "-id3v2_version", "0"],
    )?;
    if g.encode(
        "click.wav",
        "click_nolame.mp3",
        &[
            "-c:a",
            "libmp3lame",
            "-b:a",
            "320k",
            "-id3v2_version",
            "0",
            "-write_xing",
            "0",
        ],
    )? {
        let delay = cbr
            .as_ref()
            .map(|t| (Some(t.encoder_delay), Some(529), Some(t.padding)));
        g.record(
            "click_nolame.mp3",
            "click",
            "mp3",
            &format!("libmp3lame via {ff}"),
            "LAME CBR 320 kbit/s, no ID3, Xing/Info/LAME tag frame suppressed (-write_xing 0)",
            delay.unwrap_or((None, Some(529), None)),
            "NOT stored in the file; values are those of click_lame_cbr.mp3 (identical encoder settings and input)",
        )?;
    }
    if g.encode("click.wav", "click.m4a", &["-c:a", "aac", "-b:a", "192k"])? {
        let bytes = fs::read(g.path("click.m4a"))?;
        let t = parse_mp4_timing(&bytes);
        let delay = t.as_ref().map_or((None, None, None), |t| {
            let pad = (t.frames * 1024).saturating_sub(t.priming + click.total_samples());
            (Some(t.priming as u32), None, Some(pad as u32))
        });
        g.record(
            "click.m4a",
            "click",
            "aac-lc",
            &format!("native aac via {ff}"),
            "AAC-LC 192 kbit/s in MP4 (.m4a)",
            delay,
            "MP4 edit list (elst media_time) = priming; padding = frames*1024 - priming - source samples",
        )?;
    }
    for f in [
        "click.wav",
        "click.aiff",
        "click.flac",
        "click_lame_cbr.mp3",
        "click_lame_vbr.mp3",
        "click_nolame.mp3",
        "click.m4a",
    ] {
        files.insert(f.to_string(), "click".to_string());
    }

    // tempo_change
    let tc = tempo_change_spec(long);
    sources.insert("tempo_change".to_string(), tc.truth());
    g.write("tempo_change.wav", &wav_bytes(&tc.render()))?;
    g.lossless(
        "tempo_change.wav",
        "tempo_change",
        "pcm_s16le",
        "hound (gen-fixtures)",
    )?;
    files.insert("tempo_change.wav".into(), "tempo_change".into());

    // normal tagged tracks (short set only)
    if !long {
        let tmp_rel = ".gen-tmp.wav";
        for t in normal_tracks() {
            sources.insert(t.source.to_string(), t.spec().truth());
            files.insert(t.rel_path.to_string(), t.source.to_string());
            match t.kind {
                NormalKind::Wav => {
                    g.write(t.rel_path, &normal_wav_bytes(&t))?;
                    g.record(
                        t.rel_path,
                        t.source,
                        "pcm_s16le",
                        "hound + own LIST/INFO writer (gen-fixtures)",
                        "16-bit PCM, 44.1 kHz, stereo, UTF-8 RIFF INFO tags",
                        (Some(0), None, Some(0)),
                        "lossless (no delay or padding)",
                    )?;
                }
                NormalKind::Mp3 => {
                    g.write(tmp_rel, &wav_bytes(&t.spec().render()))?;
                    let bpm = format!("{}", t.bpm);
                    let title = format!("title={}", t.title);
                    let artist = format!("artist={}", t.artist);
                    let album = format!("album={}", t.album);
                    let genre = format!("genre={}", t.genre);
                    let tbpm = format!("TBPM={bpm}");
                    let r = g.mp3(
                        tmp_rel,
                        t.rel_path,
                        t.source,
                        "LAME CBR 192 kbit/s, ID3v2.4 UTF-8 tags",
                        &[
                            "-c:a",
                            "libmp3lame",
                            "-b:a",
                            "192k",
                            "-id3v2_version",
                            "4",
                            "-metadata",
                            &title,
                            "-metadata",
                            &artist,
                            "-metadata",
                            &album,
                            "-metadata",
                            &genre,
                            "-metadata",
                            &tbpm,
                        ],
                    );
                    let _ = fs::remove_file(g.path(tmp_rel));
                    r?;
                }
            }
        }
    }

    let mut entries = g.entries;
    entries.sort_by(|a, b| a.file.cmp(&b.file));
    let manifest = Manifest {
        generator: format!(
            "tools/gen-fixtures {} ({} set)",
            env!("CARGO_PKG_VERSION"),
            if long { "long" } else { "short" }
        ),
        ffmpeg: ffmpeg.clone(),
        files: entries,
        missing: g.missing,
    };
    let truth = GroundTruth {
        description: "Synthetic click tracks. Times are on the canonical timeline (ms from the \
                      first PCM sample a gapless-correct decoder outputs), so the same values \
                      hold for every encoding of a source. transient_samples are exact; \
                      transients_ms = sample * 1000 / 44100. Ideal grid positions are \
                      tempo[i].start_ms + n * 60000 / bpm (within 0.012 ms of the samples)."
            .into(),
        files,
        sources,
    };
    write_json(&out.join("MANIFEST.json"), &manifest)?;
    write_json(&out.join("GROUND_TRUTH.json"), &truth)?;
    Ok(manifest)
}

fn write_json<T: Serialize>(path: &Path, v: &T) -> io::Result<()> {
    let mut s = serde_json::to_string_pretty(v).map_err(io::Error::other)?;
    s.push('\n');
    fs::write(path, s)
}

/// Transient onsets of channel 0 of interleaved PCM: the first non-zero sample after at
/// least `CLICK_LEN` frames of digital silence (or at the file start).
pub fn detect_transients(pcm: &[i16], channels: usize) -> Vec<(u64, i16)> {
    let mut out = Vec::new();
    let mut silent = CLICK_LEN;
    for (i, frame) in pcm.chunks_exact(channels).enumerate() {
        let v = frame[0];
        if v == 0 {
            silent += 1;
        } else {
            if silent >= CLICK_LEN {
                out.push((i as u64, v));
            }
            silent = 0;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f80_44100() {
        assert_eq!(
            f80_from_u32(44_100),
            [0x40, 0x0e, 0xac, 0x44, 0, 0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn click_starts_at_sample_44100() {
        let b = click_spec(false).beats();
        assert_eq!(b[0].sample, 44_100);
        assert_eq!(b[1].sample, 44_100 + 22_050);
        assert!(b[0].downbeat && !b[1].downbeat && b[4].downbeat);
        assert_eq!(click_sample(0, true), DOWNBEAT_AMP as i16);
    }

    #[test]
    fn tempo_change_lands_on_downbeat() {
        for long in [false, true] {
            let spec = tempo_change_spec(long);
            let change = ms_to_sample(spec.segments[1].start_ms);
            let b = spec.beats();
            let i = b.iter().position(|x| x.sample == change).unwrap();
            assert!(b[i].downbeat);
            // 128 BPM beat = 20671.875 samples, rounded per beat.
            assert_eq!(b[i + 1].sample, change + 20_672);
        }
    }

    #[test]
    fn detect_matches_beats() {
        let spec = tempo_change_spec(false);
        let found: Vec<u64> = detect_transients(&spec.render(), 2)
            .into_iter()
            .map(|x| x.0)
            .collect();
        let want: Vec<u64> = spec.beats().iter().map(|b| b.sample).collect();
        assert_eq!(found, want);
    }

    #[test]
    fn aiff_round_trip() {
        let pcm = ClickSpec::constant(2000.0, 100.0, 120.0).render();
        assert_eq!(aiff_samples(&aiff_bytes(&pcm)).unwrap(), pcm);
    }
}
