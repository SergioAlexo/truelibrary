//! Musical key with parsing and formatting in the common DJ notations.

use serde::{Deserialize, Serialize};
use std::str::FromStr;

/// A musical key: tonic pitch class plus mode.
///
/// Parses Camelot (`8A`, `08A`), Open Key (`1m`, `1d`), musical (`Am`, `A#m`, `Bbm`,
/// `A minor`, `a min`, `A♯m`, `B♭m`) via [`Key::parse`] / [`FromStr`], and Traktor's
/// integer index via [`Key::from_traktor_index`]. Per-format integer tables other than
/// Traktor's live in the format crates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Key {
    /// Pitch class of the tonic, `0 = C`, `1 = C#/Db`, ..., `11 = B`.
    pub tonic: u8,
    /// `true` for minor, `false` for major.
    pub minor: bool,
}

/// Error returned when a key string is not recognised.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unrecognised musical key: {0:?}")]
pub struct KeyParseError(pub String);

const SHARP_NAMES: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];
const FLAT_NAMES: [&str; 12] = [
    "C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B",
];

impl Key {
    /// A key from a pitch class (`0..=11`) and mode; `None` if `tonic > 11`.
    pub fn new(tonic: u8, minor: bool) -> Option<Key> {
        (tonic < 12).then_some(Key { tonic, minor })
    }

    /// The 24 keys in Traktor index order (C..B major, then C..B minor).
    pub fn all() -> impl Iterator<Item = Key> {
        (0..24u8).map(|i| Key {
            tonic: i % 12,
            minor: i >= 12,
        })
    }

    /// Parses Camelot, Open Key or musical notation (see the type docs). Leading/trailing
    /// whitespace is ignored. Plain integers are rejected: use
    /// [`Key::from_traktor_index`] for those.
    pub fn parse(s: &str) -> Result<Key, KeyParseError> {
        let t = s.trim();
        parse_wheel(t)
            .or_else(|| parse_musical(t))
            .ok_or_else(|| KeyParseError(s.to_string()))
    }

    /// Camelot wheel position: number `1..=12`.
    fn wheel_number(self, open_key: bool) -> u8 {
        // Moving one step clockwise on either wheel adds a fifth (7 semitones); 7 is its own
        // inverse mod 12, so position = anchor + 7 * (major tonic) mod 12.
        // Camelot anchors C major at 8B, Open Key anchors it at 1d.
        let major_tonic = if self.minor {
            (self.tonic + 3) % 12 // relative major
        } else {
            self.tonic
        };
        let anchor = if open_key { 0 } else { 7 };
        (anchor + 7 * major_tonic) % 12 + 1
    }

    /// Camelot notation, e.g. `8A` (A minor), `8B` (C major). No leading zero.
    pub fn to_camelot(self) -> String {
        format!(
            "{}{}",
            self.wheel_number(false),
            if self.minor { 'A' } else { 'B' }
        )
    }

    /// Open Key notation, e.g. `1m` (A minor), `1d` (C major).
    pub fn to_open_key(self) -> String {
        format!(
            "{}{}",
            self.wheel_number(true),
            if self.minor { 'm' } else { 'd' }
        )
    }

    /// Musical notation with sharps, e.g. `A#m`, `C#`. Major keys have no suffix.
    pub fn to_musical_sharp(self) -> String {
        format!(
            "{}{}",
            SHARP_NAMES[usize::from(self.tonic % 12)],
            if self.minor { "m" } else { "" }
        )
    }

    /// Musical notation with flats, e.g. `Bbm`, `Db`. Major keys have no suffix.
    pub fn to_musical_flat(self) -> String {
        format!(
            "{}{}",
            FLAT_NAMES[usize::from(self.tonic % 12)],
            if self.minor { "m" } else { "" }
        )
    }

    /// Key from Traktor's `MUSICAL_KEY VALUE` index (`0..=23`).
    ///
    /// Mapping: `0..=11` = C, C#, D, ..., B **major**; `12..=23` = C, C#, D, ..., B
    /// **minor** (so `index = tonic + 12 * minor`; A minor = 21).
    ///
    /// Source (facts only): the sample parse output in the `traktor-nml` Ruby gem README,
    /// <https://www.rubydoc.info/gems/traktor-nml/0.3.0>, which lists Traktor's Open Key text
    /// next to the integer for three tracks: `3d`/2 (D major), `12d`/5 (F major) and
    /// `11m`/19 (G minor). All three agree with this mapping. Should be re-checked against a
    /// real `collection.nml` fixture in T11.
    pub fn from_traktor_index(index: u8) -> Option<Key> {
        (index < 24).then_some(Key {
            tonic: index % 12,
            minor: index >= 12,
        })
    }

    /// Traktor `MUSICAL_KEY VALUE` index, see [`Key::from_traktor_index`].
    pub fn to_traktor_index(self) -> u8 {
        self.tonic % 12 + if self.minor { 12 } else { 0 }
    }
}

impl FromStr for Key {
    type Err = KeyParseError;
    fn from_str(s: &str) -> Result<Key, KeyParseError> {
        Key::parse(s)
    }
}

/// Camelot (`8A`/`8B`) or Open Key (`1m`/`1d`): number `1..=12` (optional leading zero)
/// followed by one letter.
fn parse_wheel(t: &str) -> Option<Key> {
    let split = t.find(|c: char| !c.is_ascii_digit())?;
    if split == 0 || split > 2 {
        return None;
    }
    let (num, letter) = t.split_at(split);
    let n: u8 = num.parse().ok()?;
    if !(1..=12).contains(&n) {
        return None;
    }
    let letter = letter.trim();
    let (open_key, minor) = match letter {
        "A" | "a" => (false, true),
        "B" | "b" => (false, false),
        "m" | "M" => (true, true),
        "d" | "D" => (true, false),
        _ => return None,
    };
    // Inverse of `wheel_number`: major_tonic = 7 * (n - 1 - anchor) mod 12.
    let anchor = if open_key { 0 } else { 7 };
    let major_tonic = (7 * ((n - 1 + 12 - anchor) % 12)) % 12;
    let tonic = if minor {
        (major_tonic + 9) % 12 // relative minor
    } else {
        major_tonic
    };
    Some(Key { tonic, minor })
}

/// Musical notation: letter, optional accidental, optional mode word.
fn parse_musical(t: &str) -> Option<Key> {
    let mut chars = t.chars();
    let letter = chars.next()?;
    let base: i32 = match letter.to_ascii_uppercase() {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => return None,
    };
    let rest = chars.as_str();
    let (shift, rest) = if let Some(r) = rest.strip_prefix(['#', '♯']) {
        (1, r)
    } else if let Some(r) = rest.strip_prefix(['b', '♭']) {
        // "Bb" is B-flat; a lone "b" mode word does not exist, so this is unambiguous.
        (-1, r)
    } else {
        (0, rest)
    };
    let mode = rest.trim();
    let minor = match mode {
        "m" => true,
        "M" => false,
        _ => match mode.to_ascii_lowercase().as_str() {
            "" | "maj" | "major" | "dur" => false,
            "min" | "minor" | "moll" => true,
            _ => return None,
        },
    };
    let tonic = u8::try_from((base + shift).rem_euclid(12)).ok()?;
    Some(Key { tonic, minor })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (tonic, minor, camelot, open key, sharp, flat, traktor index), all 24 keys.
    const TABLE: [(u8, bool, &str, &str, &str, &str, u8); 24] = [
        (0, false, "8B", "1d", "C", "C", 0),
        (1, false, "3B", "8d", "C#", "Db", 1),
        (2, false, "10B", "3d", "D", "D", 2),
        (3, false, "5B", "10d", "D#", "Eb", 3),
        (4, false, "12B", "5d", "E", "E", 4),
        (5, false, "7B", "12d", "F", "F", 5),
        (6, false, "2B", "7d", "F#", "Gb", 6),
        (7, false, "9B", "2d", "G", "G", 7),
        (8, false, "4B", "9d", "G#", "Ab", 8),
        (9, false, "11B", "4d", "A", "A", 9),
        (10, false, "6B", "11d", "A#", "Bb", 10),
        (11, false, "1B", "6d", "B", "B", 11),
        (0, true, "5A", "10m", "Cm", "Cm", 12),
        (1, true, "12A", "5m", "C#m", "Dbm", 13),
        (2, true, "7A", "12m", "Dm", "Dm", 14),
        (3, true, "2A", "7m", "D#m", "Ebm", 15),
        (4, true, "9A", "2m", "Em", "Em", 16),
        (5, true, "4A", "9m", "Fm", "Fm", 17),
        (6, true, "11A", "4m", "F#m", "Gbm", 18),
        (7, true, "6A", "11m", "Gm", "Gm", 19),
        (8, true, "1A", "6m", "G#m", "Abm", 20),
        (9, true, "8A", "1m", "Am", "Am", 21),
        (10, true, "3A", "8m", "A#m", "Bbm", 22),
        (11, true, "10A", "3m", "Bm", "Bm", 23),
    ];

    #[test]
    fn exhaustive_table() {
        for &(tonic, minor, cam, ok, sharp, flat, tr) in &TABLE {
            let k = Key { tonic, minor };
            assert_eq!(k.to_camelot(), cam, "{k:?}");
            assert_eq!(k.to_open_key(), ok, "{k:?}");
            assert_eq!(k.to_musical_sharp(), sharp, "{k:?}");
            assert_eq!(k.to_musical_flat(), flat, "{k:?}");
            assert_eq!(k.to_traktor_index(), tr, "{k:?}");
            assert_eq!(Key::from_traktor_index(tr), Some(k));
            for s in [cam, ok, sharp, flat] {
                assert_eq!(Key::parse(s), Ok(k), "parse {s}");
            }
            // Leading zero, lowercase letter variants.
            if cam.len() == 2 {
                assert_eq!(Key::parse(&format!("0{cam}")), Ok(k));
            }
            assert_eq!(Key::parse(&cam.to_lowercase()), Ok(k));
            // Unicode accidentals and long mode words.
            let uni = sharp.replace('#', "♯");
            assert_eq!(Key::parse(&uni), Ok(k));
            let uni_flat = flat.replacen('b', "♭", 1);
            if flat.len() > 1 && flat.as_bytes()[1] == b'b' {
                assert_eq!(Key::parse(&uni_flat), Ok(k));
            }
            let root = sharp.trim_end_matches('m');
            let long = format!("{root} {}", if minor { "minor" } else { "major" });
            assert_eq!(Key::parse(&long), Ok(k), "parse {long}");
            let short = format!(
                "{} {}",
                root.to_lowercase(),
                if minor { "min" } else { "maj" }
            );
            assert_eq!(Key::parse(&short), Ok(k), "parse {short}");
        }
        assert_eq!(Key::all().count(), 24);
        assert!(Key::all()
            .zip(TABLE.iter())
            .all(|(k, r)| k.tonic == r.0 && k.minor == r.1));
    }

    #[test]
    fn examples_from_brief() {
        let am = Key {
            tonic: 9,
            minor: true,
        };
        let bbm = Key {
            tonic: 10,
            minor: true,
        };
        for s in ["8A", "08A", "1m", "Am", "A minor", "a min", " Am "] {
            assert_eq!(Key::parse(s), Ok(am), "{s}");
        }
        for s in ["A#m", "Bbm", "A♯m", "B♭m", "3A", "8m"] {
            assert_eq!(Key::parse(s), Ok(bbm), "{s}");
        }
        assert_eq!(
            Key::parse("1d"),
            Ok(Key {
                tonic: 0,
                minor: false
            })
        );
        assert_eq!(
            "Cb".parse::<Key>(),
            Ok(Key {
                tonic: 11,
                minor: false
            })
        );
        assert_eq!(
            "E#".parse::<Key>(),
            Ok(Key {
                tonic: 5,
                minor: false
            })
        );
    }

    #[test]
    fn rejects_garbage() {
        for s in ["", "13A", "0A", "8C", "H", "Am7", "21", "123A", "C##"] {
            assert!(Key::parse(s).is_err(), "{s} should not parse");
        }
        assert_eq!(Key::from_traktor_index(24), None);
        assert_eq!(Key::new(12, false), None);
        assert_eq!(
            Key::new(11, true),
            Some(Key {
                tonic: 11,
                minor: true
            })
        );
    }
}
