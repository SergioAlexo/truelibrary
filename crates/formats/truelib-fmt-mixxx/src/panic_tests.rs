//! Panic-safety smoke tests (T28): the hand-written protobuf reader behind Mixxx's
//! `BeatGrid-2.0` / `BeatMap-1.0` blobs must return `None` for any input, never panic,
//! hang or allocate without bound.

use proptest::prelude::*;

use crate::proto::{
    decode_beatgrid, decode_beatmap, decode_keymap_id, encode_beatgrid, encode_keymap, parse,
};

fn mutated(seeds: Vec<Vec<u8>>) -> impl Strategy<Value = Vec<u8>> {
    let n = seeds.len();
    prop_oneof![
        1 => proptest::collection::vec(any::<u8>(), 0..300),
        4 => (
            0..n,
            proptest::collection::vec((any::<usize>(), any::<u8>(), 0u8..3), 0..6),
            proptest::option::of(any::<usize>()),
            proptest::collection::vec(any::<u8>(), 0..12),
        )
            .prop_map(move |(i, ops, cut, tail)| {
                let mut b = seeds[i].clone();
                for (pos, val, kind) in ops {
                    if b.is_empty() {
                        break;
                    }
                    let p = pos % b.len();
                    let end = (p + 4).min(b.len());
                    match kind {
                        0 => b[p] = val,
                        1 => b[p..end].fill(0xFF),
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

/// A `BeatMap-1.0` blob: field 1 holds one length-delimited marker with a fixed64 position.
fn beatmap_seed() -> Vec<u8> {
    let mut pos = vec![0x09];
    pos.extend_from_slice(&22_150.0f64.to_le_bytes());
    let mut blob = vec![0x0a, pos.len() as u8];
    blob.extend(pos);
    blob
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 500, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn beat_blobs_never_panic(bytes in mutated(vec![
        encode_beatgrid(120.0, 44_100),
        beatmap_seed(),
        encode_keymap(14, "Dbm"),
        // Deeply "nested" length prefixes and an unterminated varint.
        vec![0x0a, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01],
        vec![0x80; 20],
    ])) {
        let _ = parse(&bytes);
        let _ = decode_beatgrid(&bytes);
        let _ = decode_beatmap(&bytes);
        let _ = decode_keymap_id(&bytes);
    }
}
