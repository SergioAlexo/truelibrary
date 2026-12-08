//! Colours: RGB values, hex conversion and perceptual nearest-palette lookup.
//!
//! Palettes are format-specific (rekordbox's 8 cue colours, Serato's 18, ...) and are defined
//! as `&'static [Rgb]` consts in the format crates, not here.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;

/// A 24-bit sRGB colour. Serializes as `"#RRGGBB"`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

/// Error returned when a hex colour string is malformed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid hex colour: {0:?}")]
pub struct RgbParseError(pub String);

/// A track colour: the RGB value plus the palette entry name when the source has one
/// (e.g. rekordbox "Pink", Traktor colour index names).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackColor {
    /// The colour.
    pub rgb: Rgb,
    /// Name of the palette entry in the source app, if any.
    pub name: Option<String>,
}

impl Rgb {
    /// Parses `#RRGGBB`, `RRGGBB`, `0xRRGGBB`, `#RGB` or `RGB` (case-insensitive).
    pub fn from_hex(s: &str) -> Result<Rgb, RgbParseError> {
        let err = || RgbParseError(s.to_string());
        let t = s.trim();
        let h = t
            .strip_prefix('#')
            .or_else(|| t.strip_prefix("0x"))
            .or_else(|| t.strip_prefix("0X"))
            .unwrap_or(t);
        if !h.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(err());
        }
        match h.len() {
            6 => {
                let v = u32::from_str_radix(h, 16).map_err(|_| err())?;
                Ok(Rgb::from_u32(v))
            }
            3 => {
                let v = u32::from_str_radix(h, 16).map_err(|_| err())?;
                // Each nibble n expands to n * 0x11.
                let r = ((v >> 8) & 0xF) as u8 * 0x11;
                let g = ((v >> 4) & 0xF) as u8 * 0x11;
                let b = (v & 0xF) as u8 * 0x11;
                Ok(Rgb(r, g, b))
            }
            _ => Err(err()),
        }
    }

    /// `#RRGGBB`, uppercase.
    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }

    /// From `0xRRGGBB` (bits above 24 ignored).
    pub fn from_u32(v: u32) -> Rgb {
        Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
    }

    /// As `0xRRGGBB`.
    pub fn to_u32(self) -> u32 {
        (u32::from(self.0) << 16) | (u32::from(self.1) << 8) | u32::from(self.2)
    }

    /// CIELAB (D65 white point) coordinates `(L*, a*, b*)` of this sRGB colour.
    pub fn to_lab(self) -> (f64, f64, f64) {
        fn linear(c: u8) -> f64 {
            let c = f64::from(c) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        let (r, g, b) = (linear(self.0), linear(self.1), linear(self.2));
        // sRGB -> XYZ (D65), IEC 61966-2-1 matrix.
        let x = 0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b;
        let y = 0.212_672_9 * r + 0.715_152_2 * g + 0.072_175_0 * b;
        let z = 0.019_333_9 * r + 0.119_192_0 * g + 0.950_304_1 * b;
        // D65 reference white.
        let (xn, yn, zn) = (0.950_47, 1.0, 1.088_83);
        fn f(t: f64) -> f64 {
            const D: f64 = 6.0 / 29.0;
            if t > D * D * D {
                t.cbrt()
            } else {
                t / (3.0 * D * D) + 4.0 / 29.0
            }
        }
        let (fx, fy, fz) = (f(x / xn), f(y / yn), f(z / zn));
        (116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz))
    }

    /// Squared CIE76 colour difference (Euclidean distance in CIELAB, squared).
    pub fn lab_distance_sq(self, other: Rgb) -> f64 {
        let (l1, a1, b1) = self.to_lab();
        let (l2, a2, b2) = other.to_lab();
        (l1 - l2).powi(2) + (a1 - a2).powi(2) + (b1 - b2).powi(2)
    }
}

/// Index of the palette entry perceptually closest to `c` (CIE76: Euclidean distance in
/// CIELAB). Ties resolve to the lowest index, so the result is stable.
///
/// Returns `0` for an empty palette; callers with possibly-empty palettes must check
/// `palette.is_empty()` first.
pub fn nearest(c: Rgb, palette: &[Rgb]) -> usize {
    let mut best = 0;
    let mut best_d = f64::INFINITY;
    for (i, p) in palette.iter().enumerate() {
        let d = c.lab_distance_sq(*p);
        if d < best_d {
            best = i;
            best_d = d;
        }
    }
    best
}

impl FromStr for Rgb {
    type Err = RgbParseError;
    fn from_str(s: &str) -> Result<Rgb, RgbParseError> {
        Rgb::from_hex(s)
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl Serialize for Rgb {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_hex())
    }
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Rgb, D::Error> {
        let s = String::deserialize(d)?;
        Rgb::from_hex(&s).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_parse_and_format() {
        assert_eq!(Rgb::from_hex("#FF8000"), Ok(Rgb(255, 128, 0)));
        assert_eq!(Rgb::from_hex("ff8000"), Ok(Rgb(255, 128, 0)));
        assert_eq!(Rgb::from_hex("0xFF8000"), Ok(Rgb(255, 128, 0)));
        assert_eq!(Rgb::from_hex("#f80"), Ok(Rgb(255, 136, 0)));
        assert!(Rgb::from_hex("#GG0000").is_err());
        assert!(Rgb::from_hex("#12345").is_err());
        assert!(Rgb::from_hex("").is_err());
        assert!(Rgb::from_hex("+12345").is_err());
        assert_eq!(Rgb(1, 2, 255).to_hex(), "#0102FF");
        assert_eq!(Rgb(1, 2, 255).to_string(), "#0102FF");
        assert_eq!("#0102ff".parse::<Rgb>(), Ok(Rgb(1, 2, 255)));
        assert_eq!(Rgb::from_u32(0x00AB_CDEF), Rgb(0xAB, 0xCD, 0xEF));
        assert_eq!(Rgb(0xAB, 0xCD, 0xEF).to_u32(), 0x00AB_CDEF);
    }

    #[test]
    fn serde_as_hex_string() {
        let json = serde_json::to_string(&Rgb(255, 0, 16)).unwrap();
        assert_eq!(json, "\"#FF0010\"");
        assert_eq!(serde_json::from_str::<Rgb>(&json).unwrap(), Rgb(255, 0, 16));
        assert!(serde_json::from_str::<Rgb>("\"nope\"").is_err());
    }

    #[test]
    fn lab_reference_values() {
        // White, black and pure red against published sRGB->Lab values.
        let (l, a, b) = Rgb(255, 255, 255).to_lab();
        assert!((l - 100.0).abs() < 0.01 && a.abs() < 0.01 && b.abs() < 0.01);
        let (l, a, b) = Rgb(0, 0, 0).to_lab();
        assert!(l.abs() < 1e-9 && a.abs() < 1e-9 && b.abs() < 1e-9);
        let (l, a, b) = Rgb(255, 0, 0).to_lab();
        assert!((l - 53.24).abs() < 0.05, "{l}");
        assert!((a - 80.09).abs() < 0.05, "{a}");
        assert!((b - 67.20).abs() < 0.05, "{b}");
    }

    #[test]
    fn nearest_picks_perceptual_match() {
        let palette = [
            Rgb(255, 0, 0),
            Rgb(0, 255, 0),
            Rgb(0, 0, 255),
            Rgb(255, 255, 0),
        ];
        assert_eq!(nearest(Rgb(250, 10, 10), &palette), 0);
        assert_eq!(nearest(Rgb(20, 200, 30), &palette), 1);
        assert_eq!(nearest(Rgb(10, 10, 180), &palette), 2);
        assert_eq!(nearest(Rgb(230, 220, 40), &palette), 3);
        // Ties go to the lowest index.
        assert_eq!(nearest(Rgb(1, 1, 1), &[Rgb(0, 0, 0), Rgb(0, 0, 0)]), 0);
        assert_eq!(nearest(Rgb(1, 1, 1), &[]), 0);
    }
}
