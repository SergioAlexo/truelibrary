//! Tracks: location, file info, tags and per-track performance data.

use crate::{BeatGrid, Cue, DateTimeUtc, Extras, FormatId, Key, Ms, TrackColor, TrackId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// One track in a [`crate::Library`].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Track {
    /// Index of this track in [`crate::Library::tracks`].
    pub id: TrackId,
    /// Where the audio file lives.
    pub location: TrackLocation,
    /// Technical file properties.
    pub file: FileInfo,
    /// Textual metadata.
    pub tags: Tags,
    /// Average / display BPM. The authoritative tempo map is [`Track::grid`].
    pub bpm: Option<f64>,
    /// Musical key.
    pub key: Option<Key>,
    /// Rating in stars, `0..=5`.
    pub rating: Option<u8>,
    /// Number of times played.
    pub play_count: Option<u32>,
    /// When the track was added to the library.
    pub date_added: Option<DateTimeUtc>,
    /// When the track was last played.
    pub last_played: Option<DateTimeUtc>,
    /// Track colour (RGB plus optional palette name).
    pub color: Option<TrackColor>,
    /// Beat grid.
    pub grid: Option<BeatGrid>,
    /// Hot cues, memory cues and loops, in no particular order.
    pub cues: Vec<Cue>,
    /// Native IDs per format (rekordbox TrackID, Traktor AUDIO_ID, Engine id, ...).
    pub source_ids: BTreeMap<FormatId, String>,
    /// Native data without a model field, keys namespaced `"<format>.<field>"`.
    pub extras: Extras,
}

/// Location of a track's audio file.
///
/// Encoding and decoding of native forms (file URLs, Traktor `VOLUME` + `DIR`, ...) belongs to
/// `truelib-paths`; this type only stores the results.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackLocation {
    /// Canonical absolute path on the machine the library was read on.
    pub path: PathBuf,
    /// The location exactly as the source stored it (URL, relative path, ...).
    pub original: String,
    /// Volume name or ID when the source stores one separately (Traktor, Serato, USB).
    pub volume: Option<String>,
}

/// Technical properties of the audio file. All fields are optional because most formats
/// store only some of them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileInfo {
    /// File size in bytes.
    pub size: Option<u64>,
    /// File modification time.
    pub mtime: Option<DateTimeUtc>,
    /// Audio codec / container.
    pub codec: Option<Codec>,
    /// Sample rate in Hz.
    pub sample_rate: Option<u32>,
    /// Bit rate in kbit/s.
    pub bitrate: Option<u32>,
    /// Number of channels.
    pub channels: Option<u8>,
    /// Duration on the canonical timeline.
    pub duration_ms: Option<Ms>,
}

/// Audio codec or container of a file.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Codec {
    /// MPEG-1/2 Layer III.
    Mp3,
    /// AAC (usually `.m4a` / `.mp4`).
    Aac,
    /// Apple Lossless (also `.m4a`).
    Alac,
    /// FLAC.
    Flac,
    /// WAV / RIFF PCM.
    Wav,
    /// AIFF / AIFC.
    Aiff,
    /// Ogg Vorbis.
    Ogg,
    /// Opus.
    Opus,
    /// Anything else, with the name or extension as given by the source.
    Other(String),
}

impl Codec {
    /// Best guess from a file extension (case-insensitive, with or without the dot).
    /// `m4a`/`mp4` map to [`Codec::Aac`] because ALAC cannot be told apart by extension.
    pub fn from_extension(ext: &str) -> Codec {
        let e = ext.trim_start_matches('.').to_ascii_lowercase();
        match e.as_str() {
            "mp3" => Codec::Mp3,
            "m4a" | "mp4" | "aac" => Codec::Aac,
            "alac" => Codec::Alac,
            "flac" => Codec::Flac,
            "wav" | "wave" => Codec::Wav,
            "aif" | "aiff" | "aifc" => Codec::Aiff,
            "ogg" | "oga" => Codec::Ogg,
            "opus" => Codec::Opus,
            _ => Codec::Other(e),
        }
    }
}

/// Textual metadata. Empty strings should be normalised to `None` by readers.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tags {
    /// Title.
    pub title: Option<String>,
    /// Artist.
    pub artist: Option<String>,
    /// Album.
    pub album: Option<String>,
    /// Album artist.
    pub album_artist: Option<String>,
    /// Remixer.
    pub remixer: Option<String>,
    /// Original artist.
    pub original_artist: Option<String>,
    /// Composer.
    pub composer: Option<String>,
    /// Record label.
    pub label: Option<String>,
    /// Genre.
    pub genre: Option<String>,
    /// Grouping.
    pub grouping: Option<String>,
    /// Comment.
    pub comment: Option<String>,
    /// Release year.
    pub year: Option<i32>,
    /// Track number.
    pub track_no: Option<u32>,
    /// Disc number.
    pub disc_no: Option<u32>,
    /// Mix name / version (e.g. "Extended Mix").
    pub mix_name: Option<String>,
    /// ISRC.
    pub isrc: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codec_from_extension() {
        assert_eq!(Codec::from_extension("MP3"), Codec::Mp3);
        assert_eq!(Codec::from_extension(".m4a"), Codec::Aac);
        assert_eq!(Codec::from_extension("aif"), Codec::Aiff);
        assert_eq!(Codec::from_extension("flac"), Codec::Flac);
        assert_eq!(Codec::from_extension("Wav"), Codec::Wav);
        assert_eq!(Codec::from_extension("ogg"), Codec::Ogg);
        assert_eq!(Codec::from_extension("opus"), Codec::Opus);
        assert_eq!(Codec::from_extension("wma"), Codec::Other("wma".into()));
    }

    #[test]
    fn missing_fields_deserialize_to_default() {
        let t: Track = serde_json::from_str(r#"{"id": 3, "bpm": 128.0}"#).unwrap();
        assert_eq!(t.id, TrackId(3));
        assert_eq!(t.bpm, Some(128.0));
        assert_eq!(t.tags, Tags::default());
        assert!(t.cues.is_empty());
    }
}
