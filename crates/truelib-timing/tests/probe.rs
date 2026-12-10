mod common;

use common::*;
use truelib_model::Codec;
use truelib_timing::{probe, symphonia_probe, AacDelaySource, MpegVersion};

fn approx(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

#[test]
fn mp3_info_with_lame() {
    let dir = tempfile::tempdir().unwrap();
    let spec = Mp3Spec::mpeg1();
    let path = write(dir.path(), "a.mp3", &build_mp3(&spec));
    let p = probe(&path).unwrap();
    assert_eq!(p.codec, Codec::Mp3);
    assert_eq!(p.sample_rate, Some(44100));
    assert_eq!(p.channels, Some(2));
    assert!(p.has_lame_header());
    let m = p.mp3.as_ref().unwrap();
    assert_eq!(m.version, MpegVersion::Mpeg1);
    assert!(m.has_xing && m.xing_is_info && m.has_lame && !m.has_vbri);
    assert_eq!(m.lame_version.as_deref(), Some("LAME3.100"));
    assert_eq!(m.encoder_delay, Some(576));
    assert_eq!(m.padding, Some(1234));
    assert_eq!(m.frame_count, Some(100));
    assert_eq!(m.first_frame_offset_bytes, 1010);
    assert_eq!(m.audio_data_offset_bytes, 1010 + 417);
    // Gapless duration: 100 * 1152 - 576 - 1234 samples.
    let expected = (100.0 * 1152.0 - 576.0 - 1234.0) / 44100.0 * 1000.0;
    assert!(approx(p.duration.unwrap().0, expected, 1e-9));
    // 100 * 417 bytes over 100 * 1152 samples at 44.1 kHz ~ 127.7 kbit/s.
    assert_eq!(p.bitrate_kbps, Some(128));
}

#[test]
fn mp3_xing_without_lame() {
    let dir = tempfile::tempdir().unwrap();
    let spec = Mp3Spec {
        vbr: Vbr::Xing,
        lame: None,
        id3v2_body: 0,
        ..Mp3Spec::mpeg1()
    };
    let p = probe(&write(dir.path(), "x.mp3", &build_mp3(&spec))).unwrap();
    let m = p.mp3.as_ref().unwrap();
    assert!(m.has_xing && !m.xing_is_info && !m.has_lame);
    assert_eq!(m.encoder_delay, None);
    assert_eq!(m.first_frame_offset_bytes, 0);
    assert!(!p.has_lame_header());
    let expected = 100.0 * 1152.0 / 44100.0 * 1000.0;
    assert!(approx(p.duration.unwrap().0, expected, 1e-9));
}

#[test]
fn mp3_ffmpeg_lavf_tag_counts_as_lame() {
    let dir = tempfile::tempdir().unwrap();
    let spec = Mp3Spec {
        lame: Some((b"Lavf60.16", 1105, 300)),
        ..Mp3Spec::mpeg1()
    };
    let p = probe(&write(dir.path(), "f.mp3", &build_mp3(&spec))).unwrap();
    let m = p.mp3.unwrap();
    assert!(m.has_lame);
    assert_eq!(m.lame_version.as_deref(), Some("Lavf60.16"));
    assert_eq!((m.encoder_delay, m.padding), (Some(1105), Some(300)));
}

#[test]
fn mp3_cbr_without_header_and_id3v1() {
    let dir = tempfile::tempdir().unwrap();
    let spec = Mp3Spec {
        vbr: Vbr::None,
        lame: None,
        id3v1: true,
        ..Mp3Spec::mpeg1()
    };
    let p = probe(&write(dir.path(), "c.mp3", &build_mp3(&spec))).unwrap();
    let m = p.mp3.as_ref().unwrap();
    assert!(!m.has_xing && !m.has_lame && !m.has_vbri);
    assert_eq!(m.frame_count, None);
    assert_eq!(p.bitrate_kbps, Some(128));
    // Estimate from bytes: 100 * 417 * 8 / 128000 s (ID3v1 excluded).
    let expected = 100.0 * 417.0 * 8.0 / 128.0;
    assert!(approx(p.duration.unwrap().0, expected, 1e-6));
}

#[test]
fn mp3_vbri() {
    let dir = tempfile::tempdir().unwrap();
    let spec = Mp3Spec {
        vbr: Vbr::Vbri,
        lame: None,
        ..Mp3Spec::mpeg1()
    };
    let p = probe(&write(dir.path(), "v.mp3", &build_mp3(&spec))).unwrap();
    let m = p.mp3.as_ref().unwrap();
    assert!(m.has_vbri && !m.has_xing && !m.has_lame);
    assert_eq!(m.frame_count, Some(100));
    assert_eq!(m.audio_data_offset_bytes, 1010 + 417);
}

#[test]
fn mp3_mpeg2_mono() {
    let dir = tempfile::tempdir().unwrap();
    let spec = Mp3Spec::mpeg2_mono();
    let p = probe(&write(dir.path(), "m.mp3", &build_mp3(&spec))).unwrap();
    assert_eq!(p.sample_rate, Some(22050));
    assert_eq!(p.channels, Some(1));
    let m = p.mp3.as_ref().unwrap();
    assert_eq!(m.version, MpegVersion::Mpeg2);
    assert_eq!(m.samples_per_frame, 576);
    assert_eq!(m.encoder_delay, Some(576));
    let expected = (100.0 * 576.0 - 576.0 - 1234.0) / 22050.0 * 1000.0;
    assert!(approx(p.duration.unwrap().0, expected, 1e-9));
}

#[test]
fn mp3_junk_before_first_frame_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let mut bytes = build_mp3(&Mp3Spec {
        id3v2_body: 0,
        ..Mp3Spec::mpeg1()
    });
    // A lone false sync followed by junk must not be taken for the first frame.
    let mut junk = vec![0xFF, 0xFB, 0x90, 0x00, 1, 2, 3];
    junk.append(&mut bytes);
    let p = probe(&write(dir.path(), "j.mp3", &junk)).unwrap();
    assert_eq!(p.mp3.unwrap().first_frame_offset_bytes, 7);
}

#[test]
fn symphonia_cross_check_mp3() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "s.mp3", &build_mp3(&Mp3Spec::mpeg1()));
    let ours = probe(&path).unwrap();
    let theirs = symphonia_probe(&path).expect("symphonia opens the synthetic MP3");
    assert_eq!(theirs.sample_rate, ours.sample_rate);
    assert_eq!(theirs.channels, ours.channels);
    // Symphonia may or may not trim delay/padding; within one frame plus the trim.
    let d = theirs.duration_secs.unwrap() * 1000.0;
    assert!(
        approx(d, ours.duration.unwrap().0, 70.0),
        "{d} vs {:?}",
        ours.duration
    );
}

#[test]
fn wav_via_symphonia() {
    let dir = tempfile::tempdir().unwrap();
    let path = write(dir.path(), "a.wav", &build_wav(48000, 2, 24000));
    let p = probe(&path).unwrap();
    assert_eq!(p.codec, Codec::Wav);
    assert_eq!(p.sample_rate, Some(48000));
    assert_eq!(p.channels, Some(2));
    assert!(approx(p.duration.unwrap().0, 500.0, 1e-6));
    assert!(p.mp3.is_none() && p.aac.is_none());
}

#[test]
fn m4a_itunsmpb() {
    let dir = tempfile::tempdir().unwrap();
    let spec = M4aSpec {
        entry: *b"mp4a",
        sample_rate: 44100,
        channels: 2,
        media_samples: 441_000 + 2112 + 458,
        edit: Some((10_000, 2112)),
        itunsmpb: Some(format!(
            " 00000000 {:08X} {:08X} {:016X} 00000000 00000000",
            2112, 458, 441_000
        )),
    };
    let p = probe(&write(dir.path(), "a.m4a", &build_m4a(&spec))).unwrap();
    assert_eq!(p.codec, Codec::Aac);
    assert_eq!(p.sample_rate, Some(44100));
    assert_eq!(p.channels, Some(2));
    let a = p.aac.unwrap();
    assert_eq!(a.source, Some(AacDelaySource::ITunSmpb));
    assert_eq!((a.priming, a.remainder), (Some(2112), Some(458)));
    assert_eq!(a.original_samples, Some(441_000));
    assert!(approx(p.duration.unwrap().0, 10_000.0, 1e-6));
}

#[test]
fn m4a_edit_list_only() {
    let dir = tempfile::tempdir().unwrap();
    let spec = M4aSpec {
        entry: *b"mp4a",
        sample_rate: 48000,
        channels: 2,
        media_samples: 96_000 + 1024,
        edit: Some((2_000, 1024)),
        itunsmpb: None,
    };
    let p = probe(&write(dir.path(), "e.m4a", &build_m4a(&spec))).unwrap();
    let a = p.aac.unwrap();
    assert_eq!(a.source, Some(AacDelaySource::EditList));
    assert_eq!(a.priming, Some(1024));
    assert_eq!(a.remainder, None);
    assert!(approx(p.duration.unwrap().0, 2_000.0, 1e-6));
}

#[test]
fn m4a_without_gapless_info_and_alac() {
    let dir = tempfile::tempdir().unwrap();
    let spec = M4aSpec {
        entry: *b"mp4a",
        sample_rate: 44100,
        channels: 1,
        media_samples: 44100,
        edit: None,
        itunsmpb: None,
    };
    let p = probe(&write(dir.path(), "n.m4a", &build_m4a(&spec))).unwrap();
    let a = p.aac.unwrap();
    assert_eq!((a.priming, a.source), (None, None));
    assert!(approx(p.duration.unwrap().0, 1000.0, 1e-6));

    let alac = M4aSpec {
        entry: *b"alac",
        ..spec
    };
    let p = probe(&write(dir.path(), "l.m4a", &build_m4a(&alac))).unwrap();
    assert_eq!(p.codec, Codec::Alac);
    assert!(p.aac.is_none());
}

#[test]
fn errors() {
    let dir = tempfile::tempdir().unwrap();
    assert!(probe(&dir.path().join("missing.mp3")).is_err());
    let junk = write(dir.path(), "junk.mp3", b"not audio at all");
    assert!(probe(&junk).is_err());
    let empty = write(dir.path(), "empty.flac", b"");
    assert!(probe(&empty).is_err());
}
