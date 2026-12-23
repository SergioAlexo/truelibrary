//! Panic-safety smoke tests (T28): the blob decoders must return `None`, never panic, hang
//! or allocate without bound, whatever bytes they get. Inputs are random bytes and mutated
//! valid blobs (flipped bytes, 0xFF/0x00 runs over length fields, truncation, appended junk).

use proptest::prelude::*;
use truelib_fmt_engine::blob::*;

fn mutated(seeds: Vec<Vec<u8>>) -> impl Strategy<Value = Vec<u8>> {
    let n = seeds.len();
    prop_oneof![
        1 => proptest::collection::vec(any::<u8>(), 0..600),
        4 => (
            0..n,
            proptest::collection::vec((any::<usize>(), any::<u8>(), 0u8..3), 0..8),
            proptest::option::of(any::<usize>()),
            proptest::collection::vec(any::<u8>(), 0..16),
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

fn seeds() -> Vec<Vec<u8>> {
    let m = |o: f64, b: i64, n: u32| RawMarker {
        offset: o,
        beat: b,
        until_next: n,
        unknown: 0,
    };
    let beat = BeatData {
        sample_rate: 44100.0,
        samples: 1e6,
        flag: 1,
        default_grid: vec![m(-100.5, -4, 8), m(900.25, 4, 0)],
        adjusted_grid: vec![m(-100.5, -4, 8)],
    };
    let mut cues = QuickCues {
        cues: vec![RawCue::unset(); 8],
        main: 1.0,
        main_overridden: true,
        default_main: 2.0,
    };
    cues.cues[1] = RawCue {
        label: "A".into(),
        pos: 100.0,
        color: [255, 1, 2, 3],
    };
    let mut loops = vec![RawLoop::unset(); 8];
    loops[0] = RawLoop {
        label: "L".into(),
        start: 1.0,
        end: 2.0,
        start_set: true,
        end_set: true,
        color: [255, 1, 2, 3],
    };
    let track = TrackData {
        sample_rate: 44100.0,
        samples: 1234,
        loudness: 0.5,
        key: 3,
    };
    vec![
        encode_beat_data(&beat),
        encode_quick_cues(&cues),
        encode_loops(&loops),
        encode_track_data(&track),
        // Valid zlib stream whose length header lies.
        {
            let mut p = pack(&[7u8; 64]);
            p[..4].copy_from_slice(&u32::MAX.to_be_bytes());
            p
        },
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 400, failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn blob_decoders_never_panic(bytes in mutated(seeds())) {
        let _ = unpack(&bytes);
        let _ = decode_track_data(&bytes);
        let _ = decode_beat_data(&bytes);
        let _ = decode_quick_cues(&bytes);
        let _ = decode_loops(&bytes);
        // The same bytes inside a (valid) zlib envelope reach the inner decoders.
        let packed = pack(&bytes);
        let _ = decode_track_data(&packed);
        let _ = decode_beat_data(&packed);
        let _ = decode_quick_cues(&packed);
        let _ = decode_loops(&packed);
    }
}
