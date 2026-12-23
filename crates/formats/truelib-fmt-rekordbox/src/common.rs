//! Shared rekordbox tables: colour palettes, key, rating and file-kind mappings and number
//! formatting helpers.
//!
//! Owning task: T10.
//!
//! The palettes are best-effort (see `docs/formats/rekordbox.md`, "Colours"): the track
//! colours are the eight values rekordbox writes to `TRACK/@Colour`; the sixteen hot cue
//! colours are rb-exp's menu table (one table for XML and master.db, reconciled in T21) and
//! have **not** been verified against a real rekordbox 7 export yet (HUMAN H2/H4).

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

/// The sixteen hot cue colours rekordbox's colour menu offers, as `(ColorTableIndex, RGB)` in
/// menu order. This is the **single** hot cue palette of the crate (XML `POSITION_MARK`
/// colours and master.db `djmdCue.ColorTableIndex` both use it). Source: baken-export via
/// rb-exp (MIT, see THIRD_PARTY.md), which ties each RGB to the `ColorTableIndex` rekordbox
/// itself stores; it replaced an older XML-only list whose values were collected from
/// write-ups and could not be tied to an index. Still not verified against a real
/// rekordbox 7 library (HUMAN H2/H4); see `docs/formats/rekordbox.md`, "Colours".
pub const HOT_CUE_TABLE: [(i64, Rgb); 16] = [
    (0x01, Rgb(48, 90, 255)),
    (0x05, Rgb(80, 180, 255)),
    (0x09, Rgb(0, 224, 255)),
    (0x0e, Rgb(31, 163, 146)),
    (0x12, Rgb(16, 177, 118)),
    (0x16, Rgb(40, 226, 20)),
    (0x1a, Rgb(165, 225, 22)),
    (0x1e, Rgb(180, 190, 4)),
    (0x20, Rgb(195, 175, 4)),
    (0x26, Rgb(224, 100, 27)),
    (0x2a, Rgb(230, 40, 40)),
    (0x2d, Rgb(255, 18, 123)),
    (0x31, Rgb(222, 68, 207)),
    (0x38, Rgb(180, 50, 255)),
    (0x3c, Rgb(170, 114, 255)),
    (0x3e, Rgb(100, 115, 255)),
];

/// The sixteen hot cue colours of [`HOT_CUE_TABLE`], without their indexes.
pub const HOT_CUE_COLORS: [Rgb; 16] = {
    let mut out = [Rgb(0, 0, 0); 16];
    let mut i = 0;
    while i < 16 {
        out[i] = HOT_CUE_TABLE[i].1;
        i += 1;
    }
    out
};

/// RGB of a stored `ColorTableIndex` (nearest table entry for indexes in between; `None` for
/// `<= 0`, which means "no colour").
pub fn hot_cue_rgb(index: i64) -> Option<Rgb> {
    if index <= 0 {
        return None;
    }
    HOT_CUE_TABLE
        .iter()
        .min_by_key(|(code, _)| (code - index).abs())
        .map(|(_, rgb)| *rgb)
}

/// The `ColorTableIndex` and exact-ness of the table colour closest to `rgb`.
pub fn hot_cue_index(rgb: Rgb) -> (i64, bool) {
    let dist = |c: Rgb| {
        let d = |a: u8, b: u8| (i32::from(a) - i32::from(b)).pow(2);
        d(c.0, rgb.0) + d(c.1, rgb.1) + d(c.2, rgb.2)
    };
    let (idx, best) = HOT_CUE_TABLE
        .iter()
        .min_by_key(|(_, c)| dist(*c))
        .map(|(i, c)| (*i, *c))
        .unwrap_or(HOT_CUE_TABLE[0]);
    (idx, best == rgb)
}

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
