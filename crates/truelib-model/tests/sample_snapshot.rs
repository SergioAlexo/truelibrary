//! JSON snapshot of a hand-built sample library (`tests/snapshots/sample.json`).
//!
//! The snapshot pins the serialized shape of the model, which `truelib inspect --json` and
//! every format's golden files depend on. Regenerate after an intended (additive) model
//! change with `UPDATE_SNAPSHOTS=1 cargo test -p truelib-model --test sample_snapshot`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use truelib_model::*;

fn date(s: &str) -> DateTimeUtc {
    s.parse().expect("valid RFC 3339 date in test data")
}

fn sample() -> Library {
    let mut lib = Library {
        source: SourceInfo {
            format: Some(FormatId::REKORDBOX_XML),
            app_version: Some("7.2.4".into()),
            path: Some(PathBuf::from("/fixtures/rekordbox.xml")),
            read_at: Some(date("2026-12-07T12:00:00Z")),
        },
        ..Library::default()
    };
    lib.extras
        .insert("rekordbox.product".into(), serde_json::json!("rekordbox"));

    let mut a = Track {
        location: TrackLocation {
            path: PathBuf::from("/music/Artist - Groove (Extended Mix).mp3"),
            original: "file://localhost/music/Artist%20-%20Groove%20(Extended%20Mix).mp3".into(),
            volume: None,
        },
        file: FileInfo {
            size: Some(14_532_100),
            mtime: Some(date("2025-03-01T08:30:00Z")),
            codec: Some(Codec::Mp3),
            sample_rate: Some(44_100),
            bitrate: Some(320),
            channels: Some(2),
            duration_ms: Some(Ms(362_448.0)),
        },
        tags: Tags {
            title: Some("Groove".into()),
            artist: Some("Artist".into()),
            album: Some("Groove EP".into()),
            remixer: Some("Remixer".into()),
            label: Some("Label Records".into()),
            genre: Some("Tech House".into()),
            comment: Some("8A - Energy 7".into()),
            year: Some(2025),
            track_no: Some(1),
            mix_name: Some("Extended Mix".into()),
            isrc: Some("GBABC2500001".into()),
            ..Tags::default()
        },
        bpm: Some(126.0),
        key: Some(Key::parse("8A").expect("valid key")),
        rating: Some(4),
        play_count: Some(12),
        date_added: Some(date("2025-03-02T10:00:00Z")),
        last_played: Some(date("2026-11-30T23:15:00Z")),
        color: Some(TrackColor {
            rgb: Rgb(0xFF, 0x00, 0x7F),
            name: Some("Pink".into()),
        }),
        grid: Some(BeatGrid::constant(Ms(52.381), 126.0, 1)),
        source_ids: BTreeMap::from([(FormatId::REKORDBOX_XML, "123456".to_string())]),
        ..Track::default()
    };
    a.cues = vec![
        Cue {
            slot: Some(0),
            name: Some("Intro".into()),
            color: Some(Rgb(0x28, 0xE2, 0x14)),
            ..Cue::new(CueKind::Cue, Ms(52.381))
        },
        Cue {
            end: Some(Ms(1957.143)),
            slot: Some(1),
            active_loop: true,
            ..Cue::new(CueKind::Loop, Ms(52.381))
        },
        Cue::new(CueKind::Load, Ms(52.381)),
        Cue {
            end: Some(Ms(30_528.571)),
            ..Cue::new(CueKind::Intro, Ms(52.381))
        },
        Cue::new(
            CueKind::Jump {
                target: Ms(122_000.0),
            },
            Ms(91_480.952),
        ),
    ];
    a.extras
        .insert("rekordbox.tonality".into(), serde_json::json!("Am"));
    let a = lib.add_track(a);

    let b = lib.add_track(Track {
        location: TrackLocation {
            path: PathBuf::from("/music/Other - Tune.flac"),
            original: "/music/Other - Tune.flac".into(),
            volume: Some("Music".into()),
        },
        file: FileInfo {
            codec: Some(Codec::Flac),
            ..FileInfo::default()
        },
        tags: Tags {
            title: Some("Tune".into()),
            artist: Some("Other".into()),
            ..Tags::default()
        },
        bpm: Some(123.5),
        key: Some(Key::parse("Bbm").expect("valid key")),
        grid: Some(BeatGrid {
            markers: vec![
                GridMarker::new(Ms(10.0), 123.5, 1),
                GridMarker::new(Ms(60_000.0), 124.0, 3),
            ],
        }),
        ..Track::default()
    });

    lib.playlists = vec![
        Node::Folder {
            name: "Gigs".into(),
            children: vec![Node::Playlist {
                name: "Friday".into(),
                entries: vec![b, a, b],
                source_ids: BTreeMap::from([(FormatId::REKORDBOX_XML, "4021".into())]),
                extras: BTreeMap::from([(
                    "rekordbox.key_type".to_string(),
                    serde_json::Value::from(0),
                )]),
            }],
            source_ids: BTreeMap::new(),
            extras: Extras::new(),
        },
        Node::Smart {
            name: "Fast minor".into(),
            rules: SmartRules {
                canonical: Some(RuleSet {
                    match_all: true,
                    rules: vec![
                        Rule {
                            field: RuleField::Bpm,
                            op: RuleOp::Between,
                            value: RuleValue::Range(122.0, 128.0),
                        },
                        Rule {
                            field: RuleField::DateAdded,
                            op: RuleOp::InLast(30),
                            value: RuleValue::None,
                        },
                    ],
                }),
                native: None,
            },
            materialized: vec![a],
            source_ids: BTreeMap::new(),
            extras: Extras::new(),
        },
    ];
    lib
}

#[test]
fn sample_library_snapshot() {
    let lib = sample();
    assert!(lib.validate().is_empty(), "{:?}", lib.validate());
    let json = serde_json::to_string_pretty(&lib).expect("serializable") + "\n";
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots/sample.json");
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::create_dir_all(file.parent().expect("has parent")).expect("mkdir");
        std::fs::write(&file, &json).expect("write snapshot");
    }
    let stored = std::fs::read_to_string(&file)
        .expect("read snapshot")
        .replace("\r\n", "\n");
    assert_eq!(
        stored, json,
        "snapshot differs; rerun with UPDATE_SNAPSHOTS=1 if the change is intended"
    );
    let back: Library = serde_json::from_str(&stored).expect("snapshot deserializes");
    assert_eq!(back, lib);
}
