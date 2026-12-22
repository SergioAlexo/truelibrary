//! Shared rekordbox tables: colour palettes, key, rating and file-kind mappings and number
//! formatting helpers.
//!
//! Owning task: T10.
//!
//! The palettes are best-effort (see `docs/formats/rekordbox.md`, "Colours"): the track
//! colours are the eight values rekordbox writes to `TRACK/@Colour`; the sixteen hot cue
//! colours are collected from public write-ups and the synthetic fixtures and have **not**
//! been verified against a real rekordbox 7 export yet (HUMAN H2/H4).

use truelib_core::model::{Codec, Key, Rgb};

/// The eight track colours rekordbox offers (`TRACK/@Colour`), in rekordbox's order, with
/// their names.
pub const TRACK_COLOR_NAMES: [&str; 8] = [
    "Pink", "Red", "Orange", "Yellow", "Green", "Aqua", "Blue", "Purple",
];

/// The eight track colours, same order as [`TRACK_COLOR_NAMES`].
pub const TRACK_COLORS: [Rgb; 8] = [
    Rgb(0xFF, 0x00, 0x7F),
    Rgb(0xFF, 0x00, 0x00),
    Rgb(0xFF, 0xA5, 0x00),
    Rgb(0xFF, 0xFF, 0x00),
    Rgb(0x00, 0xFF, 0x00),
    Rgb(0x25, 0xFD, 0xE9),
    Rgb(0x00, 0x00, 0xFF),
    Rgb(0x66, 0x00, 0x99),
];

/// The sixteen hot cue colours (`POSITION_MARK/@Red,@Green,@Blue`). UNVERIFIED palette: see
/// the module docs.
pub const HOT_CUE_COLORS: [Rgb; 16] = [
    Rgb(222, 68, 207),
    Rgb(230, 40, 40),
    Rgb(224, 100, 27),
    Rgb(195, 175, 4),
    Rgb(255, 255, 0),
    Rgb(40, 226, 20),
    Rgb(100, 255, 180),
    Rgb(25, 253, 233),
    Rgb(0, 200, 200),
    Rgb(80, 180, 255),
    Rgb(48, 90, 255),
    Rgb(100, 70, 255),
    Rgb(170, 114, 255),
    Rgb(180, 50, 255),
    Rgb(255, 0, 127),
    Rgb(255, 155, 155),
];

/// Name of a track colour if `rgb` is exactly one of [`TRACK_COLORS`].
pub fn track_color_name(rgb: Rgb) -> Option<&'static str> {
    TRACK_COLORS
        .iter()
        .position(|c| *c == rgb)
        .map(|i| TRACK_COLOR_NAMES[i])
}

/// rekordbox `Rating` attribute (`0, 51, ..., 255`) to stars (`0..=5`), rounding to nearest.
pub fn rating_to_stars(raw: u32) -> u8 {
    // The value is capped at 5 before the cast, so it cannot truncate.
    ((raw + 25) / 51).min(5) as u8
}

/// Stars (`0..=5`, larger values are clamped) to the rekordbox `Rating` attribute.
pub fn stars_to_rating(stars: u8) -> u32 {
    u32::from(stars.min(5)) * 51
}

const KEY_MAJOR: [&str; 12] = [
    "C", "Db", "D", "Eb", "E", "F", "F#", "G", "Ab", "A", "Bb", "B",
];
const KEY_MINOR: [&str; 12] = [
    "Cm", "C#m", "Dm", "Ebm", "Em", "Fm", "F#m", "Gm", "G#m", "Am", "Bbm", "Bm",
];

/// The `Tonality` string rekordbox shows for a key (`Am`, `Bbm`, `F#`, ...).
pub fn key_to_tonality(key: Key) -> String {
    let i = usize::from(key.tonic % 12);
    if key.minor {
        KEY_MINOR[i]
    } else {
        KEY_MAJOR[i]
    }
    .to_string()
}

/// Parses a `Tonality` string (musical, Camelot or Open Key notation).
pub fn tonality_to_key(s: &str) -> Option<Key> {
    Key::parse(s).ok()
}

/// The `Kind` attribute for a codec (`"MP3 File"`, ...), `None` for unknown codecs.
pub fn kind_for_codec(codec: &Codec) -> Option<&'static str> {
    Some(match codec {
        Codec::Mp3 => "MP3 File",
        Codec::Aac | Codec::Alac => "M4A File",
        Codec::Flac => "FLAC File",
        Codec::Wav => "WAV File",
        Codec::Aiff => "AIFF File",
        Codec::Ogg => "OGG File",
        Codec::Opus | Codec::Other(_) => return None,
    })
}

/// The codec a `Kind` attribute names (`"MP3 File"`, `"M4A File"`, ...), if recognised.
pub fn codec_for_kind(kind: &str) -> Option<Codec> {
    let k = kind.trim().to_ascii_lowercase();
    let word = k.split_whitespace().next()?;
    match word {
        "mp3" => Some(Codec::Mp3),
        "m4a" | "mp4" | "aac" => Some(Codec::Aac),
        "flac" => Some(Codec::Flac),
        "wav" | "wave" => Some(Codec::Wav),
        "aiff" | "aif" => Some(Codec::Aiff),
        "ogg" => Some(Codec::Ogg),
        "opus" => Some(Codec::Opus),
        _ => None,
    }
}

/// Formats `x` with the fewest decimals in `min_dec..=max_dec` that reproduce it within
/// `tol` (so `128.0` is `128.00` as rekordbox writes it, `127.3451` keeps more decimals).
pub fn fmt_decimal(x: f64, min_dec: usize, max_dec: usize, tol: f64) -> String {
    let mut s = String::new();
    for d in min_dec..=max_dec {
        s = format!("{x:.d$}");
        if s.parse::<f64>().is_ok_and(|p| (p - x).abs() <= tol) {
            break;
        }
    }
    s
}

/// Milliseconds to the seconds string rekordbox uses for positions (three decimals).
pub fn ms_to_secs_str(ms: f64) -> String {
    format!("{:.3}", ms / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rating_round_trip() {
        for s in 0..=5u8 {
            assert_eq!(rating_to_stars(stars_to_rating(s)), s);
        }
        assert_eq!(rating_to_stars(255), 5);
        assert_eq!(rating_to_stars(1000), 5);
        assert_eq!(rating_to_stars(80), 2);
    }

    #[test]
    fn tonality_round_trip() {
        for k in Key::all() {
            assert_eq!(tonality_to_key(&key_to_tonality(k)), Some(k));
        }
        assert_eq!(key_to_tonality(Key::parse("Am").unwrap()), "Am");
        assert_eq!(key_to_tonality(Key::parse("A#m").unwrap()), "Bbm");
    }

    #[test]
    fn kinds() {
        assert_eq!(codec_for_kind("MP3 File"), Some(Codec::Mp3));
        assert_eq!(codec_for_kind("M4A File"), Some(Codec::Aac));
        assert_eq!(codec_for_kind("Weird"), None);
        assert_eq!(kind_for_codec(&Codec::Wav), Some("WAV File"));
    }

    #[test]
    fn decimals() {
        assert_eq!(fmt_decimal(128.0, 2, 6, 4e-4), "128.00");
        assert_eq!(fmt_decimal(127.3451, 2, 6, 4e-4), "127.345");
        assert_eq!(ms_to_secs_str(1000.0), "1.000");
        assert_eq!(track_color_name(Rgb(255, 0, 0)), Some("Red"));
    }
}
