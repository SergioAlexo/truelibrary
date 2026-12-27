mod common;

use common::*;
use proptest::prelude::*;
use std::sync::Arc;
use truelib_core::LossKind;
use truelib_model::{Codec, FormatId, Ms};
use truelib_timing::*;

fn mp3_probe(lame: Option<u32>, sample_rate: Option<u32>) -> AudioProbe {
    let mut p = AudioProbe::unknown(Codec::Mp3);
    p.sample_rate = sample_rate;
    p.mp3 = Some(Mp3Info {
        version: MpegVersion::Mpeg1,
        samples_per_frame: 1152,
        first_frame_offset_bytes: 0,
        audio_data_offset_bytes: 417,
        has_xing: true,
        xing_is_info: true,
        has_vbri: false,
        has_lame: lame.is_some(),
        lame_version: lame.map(|_| "LAME3.100".to_string()),
        encoder_delay: lame,
        padding: lame.map(|_| 1000),
        frame_count: Some(100),
        byte_count: None,
    });
    p
}

const ALL_FRAMES: [TimingFrame; 6] = [
    TimingFrame::Gapless,
    TimingFrame::OffsetMs(12.5),
    TimingFrame::OffsetMs(-3.25),
    TimingFrame::Mp3EncoderDelayIncluded,
    TimingFrame::Mp3EncoderAndDecoderDelayIncluded,
    TimingFrame::Mp3FirstFrameExcluded,
];

#[test]
fn gapless_is_identity() {
    let p = mp3_probe(Some(576), Some(44100));
    assert_eq!(to_canonical(1234.5, &TimingFrame::Gapless, &p), Ms(1234.5));
    assert_eq!(
        from_canonical(Ms(1234.5), &TimingFrame::Gapless, &p),
        1234.5
    );
    assert!(to_canonical_detailed(1.0, &TimingFrame::Gapless, &p)
        .warning
        .is_none());
}

#[test]
fn offset_ms() {
    let p = AudioProbe::unknown(Codec::Flac);
    let f = TimingFrame::OffsetMs(20.0);
    assert_eq!(to_canonical(1020.0, &f, &p), Ms(1000.0));
    assert_eq!(from_canonical(Ms(1000.0), &f, &p), 1020.0);
    let bad = to_canonical_detailed(5.0, &TimingFrame::OffsetMs(f64::NAN), &p);
    assert_eq!(bad.ms, 5.0);
    assert_eq!(bad.warning, Some(TimingWarning::InvalidOffset));
}

#[test]
fn encoder_delay_included() {
    let f = TimingFrame::Mp3EncoderDelayIncluded;
    let p = mp3_probe(Some(576), Some(44100));
    let shift = 576.0 / 44100.0 * 1000.0; // ~13.06 ms
    let c = to_canonical_detailed(1000.0, &f, &p);
    assert!((c.ms - (1000.0 - shift)).abs() < 1e-9);
    assert!(c.warning.is_none() && !c.guessed());
    assert!((from_canonical(Ms(1000.0), &f, &p) - (1000.0 + shift)).abs() < 1e-9);

    // No LAME header: identity plus a warning.
    let p = mp3_probe(None, Some(44100));
    let c = to_canonical_detailed(1000.0, &f, &p);
    assert_eq!(c.ms, 1000.0);
    assert_eq!(c.warning, Some(TimingWarning::NoLameHeader));
    assert_eq!(from_canonical(Ms(1000.0), &f, &p), 1000.0);

    // Not an MP3: identity plus a warning.
    let p = AudioProbe::unknown(Codec::Aac);
    let c = to_canonical_detailed(1000.0, &f, &p);
    assert_eq!(c.ms, 1000.0);
    assert_eq!(c.warning, Some(TimingWarning::NotMp3(Codec::Aac)));
}

#[test]
fn encoder_and_decoder_delay_included() {
    let f = TimingFrame::Mp3EncoderAndDecoderDelayIncluded;
    let p = mp3_probe(Some(1105), Some(48000));
    let shift = (1105.0 + 529.0) / 48000.0 * 1000.0;
    let c = to_canonical_detailed(500.0, &f, &p);
    assert!((c.ms - (500.0 - shift)).abs() < 1e-9);
    assert!(!c.guessed());
    assert!((from_canonical(Ms(500.0), &f, &p) - (500.0 + shift)).abs() < 1e-9);

    // No LAME header: 576 + 529 assumed, flagged as guessed.
    let p = mp3_probe(None, Some(44100));
    let c = to_canonical_detailed(500.0, &f, &p);
    let shift = (576.0 + 529.0) / 44100.0 * 1000.0; // ~25.06 ms
    assert!((c.ms - (500.0 - shift)).abs() < 1e-9);
    assert!(c.guessed());
    assert_eq!(
        c.warning,
        Some(TimingWarning::DelayGuessed {
            encoder_delay: 576,
            sample_rate: 44100
        })
    );
    let back = from_canonical_detailed(Ms(500.0), &f, &p);
    assert!((back.ms - (500.0 + shift)).abs() < 1e-9 && back.guessed());

    // Unknown sample rate too: 44.1 kHz assumed.
    let p = mp3_probe(None, None);
    assert!((shift_ms(&f, &p).0 - shift).abs() < 1e-9);

    // Not an MP3.
    let p = AudioProbe::unknown(Codec::Wav);
    assert_eq!(to_canonical(500.0, &f, &p), Ms(500.0));
}

#[test]
fn real_probe_drives_the_shift() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "a.mp3", &build_mp3(&Mp3Spec::mpeg1()));
    let p = probe(&path).unwrap();
    let c = to_canonical(1000.0, &TimingFrame::Mp3EncoderDelayIncluded, &p);
    assert!((c.0 - (1000.0 - 576.0 / 44.1)).abs() < 1e-9);
}

#[test]
fn every_frame_round_trips() {
    let probes = [
        mp3_probe(Some(576), Some(44100)),
        mp3_probe(None, Some(44100)),
        mp3_probe(None, None),
        AudioProbe::unknown(Codec::Flac),
    ];
    for f in ALL_FRAMES {
        for p in &probes {
            for x in [-100.0, 0.0, 0.001, 13.0, 123_456.789] {
                let back = from_canonical(to_canonical(x, &f, p), &f, p);
                assert!((back - x).abs() < 1e-9, "{f:?} {x} -> {back}");
                let c = to_canonical(from_canonical(Ms(x), &f, p), &f, p);
                assert!((c.0 - x).abs() < 1e-9, "{f:?} {x} -> {c:?}");
            }
        }
    }
}

fn arb_frame() -> impl Strategy<Value = TimingFrame> {
    prop_oneof![
        Just(TimingFrame::Gapless),
        (-500.0f64..500.0).prop_map(TimingFrame::OffsetMs),
        Just(TimingFrame::Mp3EncoderDelayIncluded),
        Just(TimingFrame::Mp3EncoderAndDecoderDelayIncluded),
    ]
}

proptest! {
    #[test]
    fn prop_round_trip(
        f in arb_frame(),
        delay in proptest::option::of(0u32..4096),
        sr in proptest::option::of(prop_oneof![Just(32000u32), Just(44100), Just(48000), Just(22050)]),
        x in -1.0e7f64..1.0e7,
    ) {
        let p = mp3_probe(delay, sr);
        let back = from_canonical(to_canonical(x, &f, &p), &f, &p);
        prop_assert!((back - x).abs() < 1e-6);
        let c = to_canonical(from_canonical(Ms(x), &f, &p), &f, &p);
        prop_assert!((c.0 - x).abs() < 1e-6);
    }
}

#[test]
fn first_frame_only_for_files_tagged_by_lame_or_untagged() {
    let f = TimingFrame::Mp3FirstFrameExcluded;
    let frame_ms = 1152.0 / 44.1;
    let lame = mp3_probe(Some(576), Some(44100));
    assert!((from_canonical(Ms(1000.0), &f, &lame) - (1000.0 - frame_ms)).abs() < 1e-9);
    assert!((to_canonical(1000.0, &f, &lame).0 - (1000.0 + frame_ms)).abs() < 1e-9);

    let mut lavc = lame.clone();
    lavc.mp3.as_mut().unwrap().lame_version = Some("Lavc61.19".into());
    // A header without the LAME extension.
    let plain = mp3_probe(None, Some(44100));
    let mut vbri = plain.clone();
    let m = vbri.mp3.as_mut().unwrap();
    (m.has_xing, m.xing_is_info, m.has_vbri) = (false, false, true);
    for p in [&lavc, &plain, &vbri] {
        let c = to_canonical_detailed(1000.0, &f, p);
        assert_eq!((c.ms, c.warning), (1000.0, None));
    }
    let mut untagged = plain.clone();
    let m = untagged.mp3.as_mut().unwrap();
    (m.has_xing, m.xing_is_info) = (false, false);
    assert!((from_canonical(Ms(1000.0), &f, &untagged) - (1000.0 - frame_ms)).abs() < 1e-9);
    // The built-in table uses it for Mixxx.
    assert_eq!(frame_for(&FormatId::MIXXX, &lame), f);
    assert_eq!(frame_for(&FormatId::MIXXX, &untagged), f);
}

#[test]
fn builtin_table_is_gapless_except_mixxx_mp3() {
    let t = TimingTable::from_toml_str(DEFAULT_TIMING_TOML).unwrap();
    assert!(t.entries.len() > 10);
    assert!(t
        .entries
        .iter()
        .filter(|e| e.format.as_deref() != Some("mixxx"))
        .all(|e| e.frame == TimingFrame::Gapless));
    assert_eq!(&t, TimingTable::builtin());
    for id in [FormatId::REKORDBOX_XML, FormatId::TRAKTOR, FormatId::SERATO] {
        for lame in [None, Some(576)] {
            assert_eq!(
                frame_for(&id, &mp3_probe(lame, Some(44100))),
                TimingFrame::Gapless
            );
        }
    }
}

#[test]
fn table_specificity() {
    let t = TimingTable::from_toml_str(
        r#"
        [[entry]]
        format = "*"
        codec = "mp3"
        frame = "Mp3EncoderAndDecoderDelayIncluded"

        [[entry]]
        format = "traktor"
        codec = "mp3"
        has_lame = true
        frame = "Mp3EncoderDelayIncluded"

        [[entry]]
        format = "traktor"
        codec = "*"
        frame = { OffsetMs = 7.5 }

        [[entry]]
        format = "*"
        codec = "AAC"
        frame = { OffsetMs = -2.0 }
        "#,
    )
    .unwrap();
    let lame = mp3_probe(Some(576), Some(44100));
    let no_lame = mp3_probe(None, Some(44100));
    let aac = AudioProbe::unknown(Codec::Aac);
    let serato = FormatId::SERATO;
    let traktor = FormatId::TRAKTOR;
    assert_eq!(
        t.frame_for(&traktor, &lame),
        TimingFrame::Mp3EncoderDelayIncluded
    );
    assert_eq!(t.frame_for(&traktor, &no_lame), TimingFrame::OffsetMs(7.5));
    assert_eq!(t.frame_for(&traktor, &aac), TimingFrame::OffsetMs(7.5));
    assert_eq!(
        t.frame_for(&serato, &no_lame),
        TimingFrame::Mp3EncoderAndDecoderDelayIncluded
    );
    assert_eq!(t.frame_for(&serato, &aac), TimingFrame::OffsetMs(-2.0));
    assert_eq!(t.lookup(&serato, &Codec::Flac, false), TimingFrame::Gapless);
}

#[test]
fn table_rejects_bad_input() {
    let dup = r#"
        [[entry]]
        format = "serato"
        codec = "mp3"
        frame = "Gapless"
        [[entry]]
        format = "serato"
        codec = "mp3"
        frame = "Mp3EncoderDelayIncluded"
    "#;
    assert!(TimingTable::from_toml_str(dup).is_err());
    let unknown_field = r#"
        [[entry]]
        format = "serato"
        codec = "mp3"
        frame = "Gapless"
        typo = 1
    "#;
    assert!(TimingTable::from_toml_str(unknown_field).is_err());
    let bad_frame = r#"
        [[entry]]
        format = "serato"
        codec = "mp3"
        frame = "Sometimes"
    "#;
    assert!(TimingTable::from_toml_str(bad_frame).is_err());
}

#[test]
fn cache_probes_each_file_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "a.mp3", &build_mp3(&Mp3Spec::mpeg1()));
    let cache = ProbeCache::new();
    assert!(cache.is_empty());
    let a = cache.probe(&path).unwrap();
    let b = cache.probe(&path).unwrap();
    assert!(Arc::ptr_eq(&a, &b));
    assert_eq!(cache.len(), 1);

    // Changing the file (size differs) invalidates the entry.
    let spec = Mp3Spec {
        audio_frames: 50,
        lame: Some((b"LAME3.100", 1105, 100)),
        ..Mp3Spec::mpeg1()
    };
    std::fs::write(&path, build_mp3(&spec)).unwrap();
    let c = cache.probe(&path).unwrap();
    assert!(!Arc::ptr_eq(&a, &c));
    assert_eq!(c.mp3.as_ref().unwrap().encoder_delay, Some(1105));
    assert_eq!(cache.len(), 2);
    cache.clear();
    assert!(cache.is_empty());
}

#[test]
fn missing_file_degrades_to_gapless() {
    let dir = tempfile::tempdir().unwrap();
    let cache = ProbeCache::new();
    let table = TimingTable::from_toml_str(
        "[[entry]]\nformat = \"*\"\ncodec = \"mp3\"\nframe = \"Mp3EncoderDelayIncluded\"\n",
    )
    .unwrap();
    let missing = dir.path().join("gone.mp3");
    let r = cache.resolve_with(&table, &FormatId::TRAKTOR, &missing);
    assert_eq!(r.frame, TimingFrame::Gapless);
    assert_eq!(r.probe.codec, Codec::Mp3);
    let w = r.warning.clone().unwrap();
    assert!(matches!(w, TimingWarning::ProbeFailed(_)));
    let loss = w.to_loss(None);
    assert_eq!(loss.kind, LossKind::FieldUnsupported("timing".into()));
    assert!(loss.detail.contains("gone.mp3"));
    assert_eq!(to_canonical(42.0, &r.frame, &r.probe), Ms(42.0));
    assert!(cache.is_empty());

    // The same table on a present file applies the frame.
    let path = write(dir.path(), "here.mp3", &build_mp3(&Mp3Spec::mpeg1()));
    let r = cache.resolve_with(&table, &FormatId::TRAKTOR, &path);
    assert_eq!(r.frame, TimingFrame::Mp3EncoderDelayIncluded);
    assert!(r.warning.is_none());
    // Built-in table: Gapless.
    assert_eq!(
        cache.resolve(&FormatId::TRAKTOR, &path).frame,
        TimingFrame::Gapless
    );
}

#[test]
fn warnings_display() {
    for w in [
        TimingWarning::NotMp3(Codec::Flac),
        TimingWarning::NoLameHeader,
        TimingWarning::DelayGuessed {
            encoder_delay: 576,
            sample_rate: 44100,
        },
        TimingWarning::InvalidOffset,
        TimingWarning::ProbeFailed("x".into()),
    ] {
        assert!(!w.to_string().is_empty());
    }
}
