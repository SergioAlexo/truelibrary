//! Value conversions shared by the NML reader and writer: colours, ratings, dates, cue types.

use chrono::{Datelike, NaiveDate, TimeZone, Utc};
use truelib_core::model::{CueKind, DateTimeUtc, Rgb};
use truelib_timing::{from_canonical, to_canonical, AudioProbe};

use truelib_core::model::Ms;
use truelib_core::TimingFrame;

/// Traktor's track colour palette (`INFO COLOR="1".."7"`), approximate screen values.
/// Index 0 is `COLOR="1"`.
pub static TRACK_COLORS: [Rgb; 7] = [
    Rgb(0xE6, 0x28, 0x28), // 1 red
    Rgb(0xF5, 0x82, 0x1F), // 2 orange
    Rgb(0xF7, 0xDC, 0x1E), // 3 yellow
    Rgb(0x2E, 0xC8, 0x4B), // 4 green
    Rgb(0x1E, 0x8C, 0xF0), // 5 blue
    Rgb(0x8C, 0x3C, 0xDC), // 6 violet
    Rgb(0xE6, 0x32, 0xAA), // 7 magenta
];

/// Names of [`TRACK_COLORS`].
pub(crate) const TRACK_COLOR_NAMES: [&str; 7] = [
    "Red", "Orange", "Yellow", "Green", "Blue", "Violet", "Magenta",
];

/// Cue `TYPE` values.
pub(crate) mod cue_type {
    pub const CUE: i32 = 0;
    pub const FADE_IN: i32 = 1;
    pub const FADE_OUT: i32 = 2;
    pub const LOAD: i32 = 3;
    pub const GRID: i32 = 4;
    pub const LOOP: i32 = 5;
}

/// The name Traktor shows for an unnamed cue.
pub(crate) const UNNAMED_CUE: &str = "n.n.";

/// Name of the grid marker cue.
pub(crate) const GRID_CUE_NAME: &str = "AutoGrid";

pub(crate) fn kind_for_type(ty: i32) -> Option<CueKind> {
    Some(match ty {
        cue_type::CUE => CueKind::Cue,
        cue_type::FADE_IN => CueKind::FadeIn,
        cue_type::FADE_OUT => CueKind::FadeOut,
        cue_type::LOAD => CueKind::Load,
        cue_type::LOOP => CueKind::Loop,
        _ => return None,
    })
}

pub(crate) fn type_for_kind(kind: &CueKind) -> Option<i32> {
    Some(match kind {
        CueKind::Cue => cue_type::CUE,
        CueKind::FadeIn => cue_type::FADE_IN,
        CueKind::FadeOut => cue_type::FADE_OUT,
        CueKind::Load => cue_type::LOAD,
        CueKind::Loop => cue_type::LOOP,
        CueKind::Intro | CueKind::Outro | CueKind::Jump { .. } => return None,
    })
}

/// `RANKING` (0-255) to stars: Traktor uses multiples of 51.
pub(crate) fn stars_from_ranking(r: u32) -> Option<u8> {
    let stars = ((r + 25) / 51).min(5);
    // `stars` is at most 5.
    (stars > 0).then_some(stars as u8)
}

pub(crate) fn ranking_from_stars(s: u8) -> u32 {
    u32::from(s.min(5)) * 51
}

/// `2026/12/8` (no zero padding) to midnight UTC. Empty and invalid values give `None`.
pub(crate) fn parse_date(s: &str) -> Option<DateTimeUtc> {
    let mut it = s.trim().split('/');
    let y: i32 = it.next()?.trim().parse().ok()?;
    let m: u32 = it.next()?.trim().parse().ok()?;
    let d: u32 = it.next()?.trim().parse().ok()?;
    if it.next().is_some() {
        return None;
    }
    let date = NaiveDate::from_ymd_opt(y, m, d)?;
    Some(Utc.from_utc_datetime(&date.and_hms_opt(0, 0, 0)?))
}

pub(crate) fn format_date(d: &DateTimeUtc) -> String {
    format!("{}/{}/{}", d.year(), d.month(), d.day())
}

/// Year of a `RELEASE_DATE` (`2026/1/1` or just `2026`).
pub(crate) fn parse_year(s: &str) -> Option<i32> {
    s.trim()
        .split('/')
        .next()?
        .trim()
        .parse()
        .ok()
        .filter(|y| (1..=9999).contains(y))
}

/// Converts a native position (ms) to the canonical timeline.
pub(crate) fn to_canon(t: Option<&Timing>, native: f64) -> f64 {
    match t {
        Some(t) => to_canonical(native, &t.frame, &t.probe).0,
        None => native,
    }
}

pub(crate) fn from_canon(t: Option<&Timing>, pos: Ms) -> f64 {
    match t {
        Some(t) => from_canonical(pos, &t.frame, &t.probe),
        None => pos.0,
    }
}

/// How one track's positions relate to the canonical timeline.
pub(crate) struct Timing {
    pub frame: TimingFrame,
    pub probe: std::sync::Arc<AudioProbe>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_ratings() {
        let d = parse_date("2026/12/8").unwrap();
        assert_eq!(format_date(&d), "2026/12/8");
        assert!(parse_date("").is_none());
        assert!(parse_date("2026/13/1").is_none());
        assert_eq!(parse_year("2019/1/1"), Some(2019));
        assert_eq!(parse_year("2019"), Some(2019));
        assert_eq!(stars_from_ranking(0), None);
        assert_eq!(stars_from_ranking(153), Some(3));
        assert_eq!(stars_from_ranking(255), Some(5));
        assert_eq!(ranking_from_stars(4), 204);
    }
}
