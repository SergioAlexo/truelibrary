//! `proptest` strategies for the canonical model (feature `proptest`).
//!
//! Everything generated here passes [`Library::validate`]: track ids match indices, playlist
//! entries point at existing tracks, grids are sorted with consistent bar counting, loops have
//! `end > start`, hot cue slots are unique, ratings are `0..=5`. Positions have millisecond
//! resolution of 1 µs (three decimals) so formats with coarse units can still round-trip
//! them within tolerance.
//!
//! Format crates enable it with
//! `truelib-model = { path = "...", features = ["proptest"] }` under `[dev-dependencies]`.

use crate::{
    BeatGrid, Codec, Cue, CueKind, DateTimeUtc, Extras, FileInfo, FormatId, GridMarker, Key,
    Library, Ms, Node, Rgb, Rule, RuleField, RuleOp, RuleSet, RuleValue, SmartRules, SourceInfo,
    Tags, Track, TrackColor, TrackId, TrackLocation,
};
use proptest::collection::{btree_map, vec};
use proptest::option;
use proptest::prelude::*;
use proptest::sample::select;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Milliseconds in `0..max_ms` with three decimals.
fn arb_ms_value(max_ms: u32) -> impl Strategy<Value = f64> {
    (0..max_ms.saturating_mul(1000)).prop_map(|x| f64::from(x) / 1000.0)
}

/// BPM in `60.00..200.00` with two decimals.
fn arb_bpm() -> impl Strategy<Value = f64> {
    (6000u32..20000).prop_map(|x| f64::from(x) / 100.0)
}

/// Short non-empty text with some non-ASCII characters.
fn arb_text() -> impl Strategy<Value = String> {
    "[A-Za-z0-9 äöüéñ&'()-]{1,16}"
}

/// A UTC timestamp with whole seconds between 1970 and 2033.
pub fn arb_date() -> impl Strategy<Value = DateTimeUtc> {
    (0i64..2_000_000_000).prop_map(|s| chrono::DateTime::from_timestamp(s, 0).unwrap_or_default())
}

/// Any RGB colour.
pub fn arb_rgb() -> impl Strategy<Value = Rgb> {
    any::<(u8, u8, u8)>().prop_map(|(r, g, b)| Rgb(r, g, b))
}

/// Any of the 24 keys.
pub fn arb_key() -> impl Strategy<Value = Key> {
    (0u8..12, any::<bool>()).prop_map(|(tonic, minor)| Key { tonic, minor })
}

/// One of the format ids declared in [`FormatId`].
pub fn arb_format_id() -> impl Strategy<Value = FormatId> {
    select(vec![
        FormatId::REKORDBOX_XML,
        FormatId::REKORDBOX_DB,
        FormatId::REKORDBOX_USB,
        FormatId::TRAKTOR,
        FormatId::SERATO,
        FormatId::VIRTUALDJ,
        FormatId::ENGINE,
        FormatId::MIXXX,
        FormatId::DJAY,
        FormatId::DJUCED,
    ])
}

/// A small namespaced extras map (integer, string and bool values).
pub fn arb_extras() -> impl Strategy<Value = Extras> {
    let value = prop_oneof![
        any::<i64>().prop_map(serde_json::Value::from),
        "[ -~]{0,12}".prop_map(serde_json::Value::from),
        any::<bool>().prop_map(serde_json::Value::from),
    ];
    btree_map("[a-z]{1,8}\\.[a-z_]{1,8}", value, 0..3)
}

/// Any [`CueKind`].
pub fn arb_cue_kind() -> impl Strategy<Value = CueKind> {
    prop_oneof![
        Just(CueKind::Cue),
        Just(CueKind::Loop),
        Just(CueKind::Load),
        Just(CueKind::FadeIn),
        Just(CueKind::FadeOut),
        Just(CueKind::Intro),
        Just(CueKind::Outro),
        arb_ms_value(600_000).prop_map(|t| CueKind::Jump { target: Ms(t) }),
    ]
}

/// A valid cue: `end` is `Some` (and after `start`) exactly for loop/intro/outro;
/// `active_loop` only on loops; slot `0..8` or memory cue.
pub fn arb_cue() -> impl Strategy<Value = Cue> {
    (
        arb_cue_kind(),
        arb_ms_value(600_000),
        1u32..64_000_000,
        option::of(0u8..8),
        option::of(arb_text()),
        option::of(arb_rgb()),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(kind, start, len, slot, name, color, active, locked)| {
            let mut c = Cue {
                kind,
                start: Ms(start),
                end: None,
                slot,
                name,
                color,
                active_loop: false,
                locked,
            };
            if c.kind_has_end() {
                c.end = Some(Ms(start + f64::from(len) / 1000.0));
            }
            c.active_loop = c.is_loop() && active;
            c
        })
}

/// A valid grid of 1-4 markers. Every marker after the first sits exactly on a beat of the
/// previous segment (2-63 beats later), adjacent tempos differ by at least 2 BPM, and
/// `beat_in_bar` is counted consistently, so
/// `BeatGrid::from_beats_with_phase(g.beat_positions(d), g.markers[0].beat_in_bar)`
/// reproduces `g`.
pub fn arb_grid() -> impl Strategy<Value = BeatGrid> {
    (
        arb_ms_value(10_000),
        1u8..=4,
        vec((arb_bpm(), 2u32..64), 1..5),
    )
        .prop_map(|(start, first_beat_in_bar, segments)| {
            let mut markers = Vec::new();
            let mut pos = start;
            let mut bib = first_beat_in_bar;
            let mut prev: Option<f64> = None;
            for (bpm, beats) in segments {
                let bpm = match prev {
                    Some(p) if (bpm - p).abs() < 2.0 => {
                        if p + 3.0 <= 200.0 {
                            p + 3.0
                        } else {
                            p - 3.0
                        }
                    }
                    _ => bpm,
                };
                let m = GridMarker::new(Ms(pos), bpm, bib);
                pos += f64::from(beats) * m.beat_len();
                // beats % 4 < 4, so the cast is lossless.
                bib = (bib - 1 + (beats % 4) as u8) % 4 + 1;
                prev = Some(bpm);
                markers.push(m);
            }
            BeatGrid { markers }
        })
}

fn arb_codec() -> impl Strategy<Value = Codec> {
    prop_oneof![
        Just(Codec::Mp3),
        Just(Codec::Aac),
        Just(Codec::Alac),
        Just(Codec::Flac),
        Just(Codec::Wav),
        Just(Codec::Aiff),
        Just(Codec::Ogg),
        Just(Codec::Opus),
        "[a-z]{2,4}".prop_map(Codec::Other),
    ]
}

fn arb_location() -> impl Strategy<Value = TrackLocation> {
    (
        "[A-Za-z0-9_ -]{1,12}",
        select(vec!["mp3", "flac", "m4a", "wav", "aiff"]),
        option::of("[A-Za-z0-9 ]{1,8}"),
    )
        .prop_map(|(name, ext, volume)| {
            let original = if cfg!(windows) {
                format!("C:\\Music\\{name}.{ext}")
            } else {
                format!("/music/{name}.{ext}")
            };
            TrackLocation {
                path: PathBuf::from(&original),
                original,
                volume,
            }
        })
}

fn arb_file_info() -> impl Strategy<Value = FileInfo> {
    (
        option::of(any::<u32>().prop_map(u64::from)),
        option::of(arb_date()),
        option::of(arb_codec()),
        option::of(select(vec![44_100u32, 48_000, 96_000])),
        option::of(64u32..1500),
        option::of(1u8..=2),
        option::of(arb_ms_value(1_200_000).prop_map(Ms)),
    )
        .prop_map(
            |(size, mtime, codec, sample_rate, bitrate, channels, duration_ms)| FileInfo {
                size,
                mtime,
                codec,
                sample_rate,
                bitrate,
                channels,
                duration_ms,
            },
        )
}

fn arb_tags() -> impl Strategy<Value = Tags> {
    let o = || option::of(arb_text());
    (
        (o(), o(), o(), o(), o(), o(), o(), o()),
        (
            o(),
            o(),
            o(),
            option::of(1900i32..2100),
            option::of(1u32..100),
            option::of(1u32..10),
            o(),
            option::of("[A-Z]{2}[A-Z0-9]{3}[0-9]{7}"),
        ),
    )
        .prop_map(
            |(
                (title, artist, album, album_artist, remixer, original_artist, composer, label),
                (genre, grouping, comment, year, track_no, disc_no, mix_name, isrc),
            )| Tags {
                title,
                artist,
                album,
                album_artist,
                remixer,
                original_artist,
                composer,
                label,
                genre,
                grouping,
                comment,
                year,
                track_no,
                disc_no,
                mix_name,
                isrc,
            },
        )
}

/// A valid track (id `0`; [`arb_library`] renumbers). Duplicate hot cue slots are turned
/// into memory cues.
pub fn arb_track() -> impl Strategy<Value = Track> {
    (
        (
            arb_location(),
            arb_file_info(),
            arb_tags(),
            option::of(arb_bpm()),
            option::of(arb_key()),
            option::of(0u8..=5),
            option::of(0u32..10_000),
            option::of(arb_date()),
            option::of(arb_date()),
            option::of(
                (arb_rgb(), option::of(arb_text()))
                    .prop_map(|(rgb, name)| TrackColor { rgb, name }),
            ),
            option::of(arb_grid()),
            vec(arb_cue(), 0..8),
        ),
        (btree_map(arb_format_id(), "[0-9]{1,6}", 0..3), arb_extras()),
    )
        .prop_map(
            |(
                (
                    location,
                    file,
                    tags,
                    bpm,
                    key,
                    rating,
                    play_count,
                    date_added,
                    last_played,
                    color,
                    grid,
                    mut cues,
                ),
                (source_ids, extras),
            )| {
                let mut hot_cues = BTreeSet::new();
                let mut hot_loops = BTreeSet::new();
                for c in &mut cues {
                    if let Some(s) = c.slot {
                        let set = if c.is_loop() {
                            &mut hot_loops
                        } else {
                            &mut hot_cues
                        };
                        if !set.insert(s) {
                            c.slot = None;
                        }
                    }
                }
                Track {
                    id: TrackId(0),
                    location,
                    file,
                    tags,
                    bpm,
                    key,
                    rating,
                    play_count,
                    date_added,
                    last_played,
                    color,
                    grid,
                    cues,
                    source_ids,
                    extras,
                }
            },
        )
}

fn arb_rule() -> impl Strategy<Value = Rule> {
    let field = select(vec![
        RuleField::Bpm,
        RuleField::Key,
        RuleField::Genre,
        RuleField::Artist,
        RuleField::Title,
        RuleField::Rating,
        RuleField::DateAdded,
        RuleField::Comment,
        RuleField::Label,
        RuleField::Year,
        RuleField::Color,
        RuleField::PlayCount,
    ]);
    let op = prop_oneof![
        select(vec![
            RuleOp::Is,
            RuleOp::IsNot,
            RuleOp::Contains,
            RuleOp::NotContains,
            RuleOp::StartsWith,
            RuleOp::Gt,
            RuleOp::Lt,
            RuleOp::Between,
        ]),
        (1u32..366).prop_map(RuleOp::InLast),
    ];
    let value = prop_oneof![
        Just(RuleValue::None),
        arb_text().prop_map(RuleValue::Text),
        (0u32..100_000).prop_map(|x| RuleValue::Number(f64::from(x) / 100.0)),
        (0u32..1000, 0u32..1000)
            .prop_map(|(a, b)| RuleValue::Range(f64::from(a.min(b)), f64::from(a.max(b)))),
        arb_key().prop_map(RuleValue::Key),
        arb_date().prop_map(RuleValue::Date),
        arb_rgb().prop_map(RuleValue::Color),
    ];
    (field, op, value).prop_map(|(field, op, value)| Rule { field, op, value })
}

fn arb_smart_rules() -> impl Strategy<Value = SmartRules> {
    (
        option::of((any::<bool>(), vec(arb_rule(), 0..4)))
            .prop_map(|o| o.map(|(match_all, rules)| RuleSet { match_all, rules })),
        option::of((arb_format_id(), "[ -~]{0,24}")),
    )
        .prop_map(|(canonical, native)| SmartRules { canonical, native })
}

fn arb_entries(n_tracks: usize) -> BoxedStrategy<Vec<TrackId>> {
    match u32::try_from(n_tracks) {
        Ok(n) if n > 0 => vec((0..n).prop_map(TrackId), 0..10).boxed(),
        _ => Just(Vec::new()).boxed(),
    }
}

/// A playlist tree node (folders up to 3 levels deep) whose entries reference tracks
/// `0..n_tracks`.
pub fn arb_node(n_tracks: usize) -> impl Strategy<Value = Node> {
    let leaf = prop_oneof![
        (arb_text(), arb_entries(n_tracks), arb_node_meta()).prop_map(
            |(name, entries, (source_ids, extras))| Node::Playlist {
                name,
                entries,
                source_ids,
                extras,
            }
        ),
        (
            arb_text(),
            arb_smart_rules(),
            arb_entries(n_tracks),
            arb_node_meta()
        )
            .prop_map(
                |(name, rules, materialized, (source_ids, extras))| Node::Smart {
                    name,
                    rules,
                    materialized,
                    source_ids,
                    extras,
                }
            ),
    ];
    leaf.prop_recursive(3, 16, 4, |inner| {
        (arb_text(), vec(inner, 0..4), arb_node_meta()).prop_map(
            |(name, children, (source_ids, extras))| Node::Folder {
                name,
                children,
                source_ids,
                extras,
            },
        )
    })
}

/// Native IDs (numeric or UUID-like) and extras for a playlist tree node.
fn arb_node_meta() -> impl Strategy<Value = (BTreeMap<FormatId, String>, Extras)> {
    (
        btree_map(arb_format_id(), "[0-9]{1,6}|[0-9a-f]{8}-[0-9a-f]{4}", 0..3),
        arb_extras(),
    )
}

fn arb_source_info() -> impl Strategy<Value = SourceInfo> {
    (
        option::of(arb_format_id()),
        option::of("[0-9]{1,2}\\.[0-9]{1,2}\\.[0-9]{1,2}"),
        option::of("[a-z]{1,8}".prop_map(PathBuf::from)),
        option::of(arb_date()),
    )
        .prop_map(|(format, app_version, path, read_at)| SourceInfo {
            format,
            app_version,
            path,
            read_at,
        })
}

/// A valid library with up to `max_tracks` tracks and up to 4 top-level playlist nodes.
pub fn arb_library(max_tracks: usize) -> impl Strategy<Value = Library> {
    vec(arb_track(), 0..=max_tracks)
        .prop_flat_map(|tracks| {
            let n = tracks.len();
            (
                Just(tracks),
                vec(arb_node(n), 0..4),
                arb_source_info(),
                arb_extras(),
            )
        })
        .prop_map(|(tracks, playlists, source, extras)| {
            let mut lib = Library {
                tracks: Vec::new(),
                playlists,
                source,
                extras,
            };
            for t in tracks {
                lib.add_track(t);
            }
            lib
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nearest;

    proptest! {
        #[test]
        fn generated_libraries_are_valid_and_json_round_trip(lib in arb_library(6)) {
            prop_assert_eq!(lib.validate(), vec![]);
            let json = serde_json::to_string(&lib).unwrap();
            let back: Library = serde_json::from_str(&json).unwrap();
            prop_assert_eq!(back, lib);
        }

        #[test]
        fn key_round_trips_through_every_notation(k in arb_key()) {
            prop_assert_eq!(Key::parse(&k.to_camelot()), Ok(k));
            prop_assert_eq!(Key::parse(&k.to_open_key()), Ok(k));
            prop_assert_eq!(Key::parse(&k.to_musical_sharp()), Ok(k));
            prop_assert_eq!(Key::parse(&k.to_musical_flat()), Ok(k));
            prop_assert_eq!(Key::from_traktor_index(k.to_traktor_index()), Some(k));
        }

        #[test]
        fn nearest_is_minimal_and_stable(
            c in arb_rgb(),
            palette in vec(arb_rgb(), 1..20),
            more in vec(arb_rgb(), 0..5),
        ) {
            let i = nearest(c, &palette);
            prop_assert!(i < palette.len());
            prop_assert_eq!(nearest(c, &palette), i);
            let d = c.lab_distance_sq(palette[i]);
            for p in &palette {
                prop_assert!(d <= c.lab_distance_sq(*p));
            }
            // Every palette entry maps to itself (or an identical earlier entry).
            for p in &palette {
                prop_assert_eq!(palette[nearest(*p, &palette)], *p);
            }
            // Appending entries only changes the answer if a new entry is strictly closer.
            let mut ext = palette.clone();
            ext.extend(&more);
            let j = nearest(c, &ext);
            prop_assert!(j == i || (j >= palette.len() && c.lab_distance_sq(ext[j]) < d));
        }
    }
}
