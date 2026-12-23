//! Serato colours.
//!
//! Hot cue / loop colours are stored as plain RGB, but the Serato DJ Pro UI offers a fixed
//! palette ([`CUE_COLORS`]); writers should snap to it ([`snap_cue_color`]).
//!
//! Track colours (`ulbl` in `database V2`, the `COLOR` entry of `Markers2`) are also plain
//! RGB. Serato DJ shows them through its own track-colour palette, and community write-ups
//! report that the *stored* value differs from the *displayed* one for the preset colours.
//! The mapping is **unverified** (no real fixtures yet, HUMAN H2), so this crate reads the
//! stored RGB as is and [`displayed_track_color`] is the identity; the hook exists so the
//! mapping can be added in one place.

use truelib_model::{nearest, Rgb};

/// The 18 colours of Serato DJ's hot cue colour picker (hue steps of the 0xCC-saturated
/// rainbow, from public write-ups; unverified against the app).
pub const CUE_COLORS: [Rgb; 18] = [
    Rgb(0xCC, 0x00, 0x00),
    Rgb(0xCC, 0x44, 0x00),
    Rgb(0xCC, 0x88, 0x00),
    Rgb(0xCC, 0xCC, 0x00),
    Rgb(0x88, 0xCC, 0x00),
    Rgb(0x44, 0xCC, 0x00),
    Rgb(0x00, 0xCC, 0x00),
    Rgb(0x00, 0xCC, 0x44),
    Rgb(0x00, 0xCC, 0x88),
    Rgb(0x00, 0xCC, 0xCC),
    Rgb(0x00, 0x88, 0xCC),
    Rgb(0x00, 0x44, 0xCC),
    Rgb(0x00, 0x00, 0xCC),
    Rgb(0x44, 0x00, 0xCC),
    Rgb(0x88, 0x00, 0xCC),
    Rgb(0xCC, 0x00, 0xCC),
    Rgb(0xCC, 0x00, 0x88),
    Rgb(0xCC, 0x00, 0x44),
];

/// Colour Serato gives a saved loop that has no colour of its own.
pub const DEFAULT_LOOP_COLOR: Rgb = Rgb(0x27, 0xAA, 0xE1);

/// Nearest [`CUE_COLORS`] entry (perceptual distance).
pub fn snap_cue_color(c: Rgb) -> Rgb {
    CUE_COLORS[nearest(c, &CUE_COLORS)]
}

/// Stored track colour to the colour Serato displays. Identity until the real mapping is
/// known (see the module docs).
pub fn displayed_track_color(stored: Rgb) -> Rgb {
    stored
}

/// Displayed track colour to the value to store (inverse of [`displayed_track_color`]).
pub fn stored_track_color(displayed: Rgb) -> Rgb {
    displayed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapping() {
        assert_eq!(snap_cue_color(Rgb(0xFF, 0, 0)), CUE_COLORS[0]);
        assert_eq!(snap_cue_color(CUE_COLORS[9]), CUE_COLORS[9]);
        assert_eq!(displayed_track_color(Rgb(1, 2, 3)), Rgb(1, 2, 3));
        assert_eq!(stored_track_color(Rgb(1, 2, 3)), Rgb(1, 2, 3));
    }
}
