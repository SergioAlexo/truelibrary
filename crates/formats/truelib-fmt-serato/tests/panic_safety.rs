//! Panic-safety smoke tests (T28): every Serato binary parser must return an error or a
//! best-effort result for any input, never panic, hang or allocate without bound. Inputs
//! are random bytes and mutated valid payloads (flipped bytes, 0xFF/0x00 runs over length
//! fields, damage near the end, truncation, appended junk).

mod common;

use common::*;
use proptest::prelude::*;
use truelib_fmt_serato::audio::payload::{detect, payload_hash};
use truelib_fmt_serato::db::{parse_crate, parse_database, parse_neworder};
use truelib_fmt_serato::geob::{
    decode_serato_base64, unwrap_container, Autotags, BeatGridTag, LegacyMarkers, Markers2,
};
use truelib_fmt_serato::tags::read_raw_tags;
use truelib_fmt_serato::tlv::{decode_utf16be, parse_fields};

fn mutated(seeds: Vec<Vec<u8>>) -> impl Strategy<Value = Vec<u8>> {
    let n = seeds.len();
    prop_oneof![
        1 => proptest::collection::vec(any::<u8>(), 0..600),
        4 => (
            0..n,
            proptest::collection::vec((any::<usize>(), any::<u8>(), 0u8..4), 0..8),
            proptest::option::of(any::<usize>()),
            proptest::collection::vec(any::<u8>(), 0..16),
        )
            .prop_map(move |(i, ops, cut, tail)| {
                let mut b = seeds[i].clone();
                for (pos, val, kind) in ops {
                    if b.is_empty() {
                        break;
                    }
                    let p = if kind == 3 {
                        b.len() - 1 - pos % b.len().min(512)
                    } else {
                        pos % b.len().min(4096)
                    };
                    let end = (p + 4).min(b.len());
                    match kind {
                        0 => b[p] = val,
                        1 | 3 => b[p..end].fill(0xFF),
                        _ => b[p..end].fill(0),
                    }
                }
                if let Some(c) = cut {
                    b.truncate(c % (b.len() + 1));
                }
                b.extend(tail);
                b
            }),
    ]
}

fn payload_seeds() -> Vec<Vec<u8>> {
    let m2 = sample_markers2().encode();
    vec![
        m2.clone(),
        sample_beatgrid().encode(),
        sample_autotags().encode(),
        // Legacy Markers_: header, entry count, 2 entries, track colour.
        {
            let mut v = vec![2u8, 5, 0, 0, 0, 2];
            v.extend_from_slice(&[0x7F; 44]);
            v.extend_from_slice(&[0; 4]);
            v
        },
        wrap_seed(&m2),
    ]
}

fn wrap_seed(data: &[u8]) -> Vec<u8> {
    truelib_fmt_serato::geob::wrap_container("Serato Markers2", data)
}

fn library_seeds() -> Vec<Vec<u8>> {
    vec![
        database_bytes(
            "2.0/Serato Scratch LIVE Database",
            &[
                TrackSpec::new("C:/Music/a.mp3")
                    .text(b"tsng", "Song")
                    .num(b"utkn", 7),
                TrackSpec::new("C:/Music/b.flac").flag(b"bbgl", true),
            ],
        ),
        crate_bytes(&["C:/Music/a.mp3", "C:/Music/b.flac"]),
        smart_crate_bytes(),
        "A\nA%%B\n".as_bytes().to_vec(),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 500, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn tlv_database_and_crates_never_panic(bytes in mutated(library_seeds())) {
        let _ = parse_fields(&bytes);
        let _ = decode_utf16be(&bytes);
        let _ = parse_database(&bytes);
        let _ = parse_crate(&bytes);
        let _ = parse_neworder(&bytes);
    }

    #[test]
    fn tag_payload_decoders_never_panic(bytes in mutated(payload_seeds())) {
        let _ = Markers2::decode(&bytes);
        let _ = BeatGridTag::decode(&bytes);
        let _ = Autotags::decode(&bytes);
        let _ = LegacyMarkers::decode(&bytes);
        let _ = unwrap_container(&bytes);
        let _ = decode_serato_base64(&bytes);
        // Valid-looking container around the junk.
        let _ = Markers2::decode(&wrap_seed(&bytes));
    }
}

/// The audio parsers: mutated copies of every container flavour (the committed synthetic
/// fixtures, whose first 4 KiB or whole body is damaged) through the payload hasher and the
/// tag reader.
#[test]
fn audio_containers_never_panic() {
    let mut seeds: Vec<(&str, Vec<u8>)> = Vec::new();
    for name in AUDIO_FIXTURES {
        let bytes = std::fs::read(audio(name)).unwrap();
        let ext = name.rsplit('.').next().unwrap();
        let keep = match ext {
            "m4a" | "flac" => bytes.len().min(64 * 1024),
            _ => bytes.len().min(4096),
        };
        seeds.push((ext, bytes[..keep].to_vec()));
    }
    seeds.push(("ogg", synthetic_ogg()));
    let dir = tempfile::tempdir().unwrap();
    let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig {
        cases: 40,
        failure_persistence: None,
        ..ProptestConfig::default()
    });
    for (ext, seed) in seeds {
        let path = dir.path().join(format!("fuzz.{ext}"));
        runner
            .run(&mutated(vec![seed]), |bytes| {
                std::fs::write(&path, &bytes).unwrap();
                let _ = detect(&path);
                let _ = payload_hash(&path);
                let _ = read_raw_tags(&path);
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{ext}: {e}"));
    }
}
