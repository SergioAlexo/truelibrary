//! Panic-safety smoke test (T28): `probe` reads MP3 (ID3/Xing/LAME/VBRI) and MP4 (`moov`)
//! headers by hand; whatever the file contains it must return `Ok`/`Err`, never panic, hang
//! or allocate without bound. Seeds are the hand-built fixtures, mutated.

mod common;

use common::*;
use proptest::prelude::*;
use truelib_timing::probe;

fn mutated(seeds: Vec<Vec<u8>>) -> impl Strategy<Value = Vec<u8>> {
    let n = seeds.len();
    prop_oneof![
        1 => proptest::collection::vec(any::<u8>(), 0..300),
        6 => (
            0..n,
            proptest::collection::vec((any::<usize>(), any::<u8>(), 0u8..3), 0..8),
            proptest::option::of(any::<usize>()),
            proptest::collection::vec(any::<u8>(), 0..12),
        )
            .prop_map(move |(i, ops, cut, tail)| {
                let mut b = seeds[i].clone();
                for (pos, val, kind) in ops {
                    if b.is_empty() {
                        break;
                    }
                    // Damage mostly the first KiB, where the headers are.
                    let p = pos % b.len().min(1500);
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

#[test]
fn probe_never_panics_on_damaged_audio() {
    let m4a = |entry: &[u8; 4]| {
        build_m4a(&M4aSpec {
            entry: *entry,
            sample_rate: 44100,
            channels: 2,
            media_samples: 441_000,
            edit: Some((10_000, 2112)),
            itunsmpb: Some(" 00000000 00000840 000001CA 000000000006BAA8 0 0".into()),
        })
    };
    let seeds: Vec<(&str, Vec<u8>)> = vec![
        ("mp3", build_mp3(&Mp3Spec::mpeg1())),
        ("mp3", build_mp3(&Mp3Spec::mpeg2_mono())),
        ("m4a", m4a(b"mp4a")),
        ("wav", build_wav(44100, 2, 4410)),
    ];
    let dir = tempfile::tempdir().unwrap();
    let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig {
        cases: 150,
        failure_persistence: None,
        ..ProptestConfig::default()
    });
    for (ext, seed) in seeds {
        let path = dir.path().join(format!("fuzz.{ext}"));
        runner
            .run(&mutated(vec![seed]), |bytes| {
                std::fs::write(&path, &bytes).unwrap();
                let _ = probe(&path);
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{ext}: {e}"));
    }
}
