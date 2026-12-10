//! Checks the committed corpus in `tests/fixtures/audio/` against the generator and against
//! GROUND_TRUTH.json.

use std::fs;
use std::path::PathBuf;

use gen_fixtures::*;

fn audio_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/audio")
}

fn rel(p: &str) -> PathBuf {
    p.split('/').fold(audio_dir(), |acc, c| acc.join(c))
}

fn ground_truth() -> GroundTruth {
    serde_json::from_slice(&fs::read(audio_dir().join("GROUND_TRUTH.json")).unwrap()).unwrap()
}

fn manifest() -> Manifest {
    serde_json::from_slice(&fs::read(audio_dir().join("MANIFEST.json")).unwrap()).unwrap()
}

fn pcm_of(file: &str) -> Vec<i16> {
    let bytes = fs::read(rel(file)).unwrap();
    if file.ends_with(".aiff") {
        aiff_samples(&bytes).unwrap()
    } else {
        let r = hound::WavReader::new(std::io::Cursor::new(bytes)).unwrap();
        assert_eq!(r.spec().sample_rate, SAMPLE_RATE);
        assert_eq!(r.spec().channels, CHANNELS);
        r.into_samples::<i16>().map(Result::unwrap).collect()
    }
}

/// Locates the transients in every committed PCM file and compares them with GROUND_TRUTH.
#[test]
fn ground_truth_matches_pcm_files() {
    let gt = ground_truth();
    let mut checked = 0;
    for (file, source) in &gt.files {
        if !(file.ends_with(".wav") || file.ends_with(".aiff")) {
            continue;
        }
        let truth = &gt.sources[source];
        let pcm = pcm_of(file);
        assert_eq!(
            pcm.len() as u64,
            truth.total_samples * u64::from(CHANNELS),
            "{file}"
        );
        let found = detect_transients(&pcm, usize::from(CHANNELS));
        let samples: Vec<u64> = found.iter().map(|x| x.0).collect();
        assert_eq!(
            samples, truth.transient_samples,
            "{file}: transient samples"
        );

        // ms values are the samples, downbeats are the louder clicks.
        for (s, ms) in samples.iter().zip(&truth.transients_ms) {
            assert!((sample_to_ms(*s) - ms).abs() < 1e-6, "{file}: {s} vs {ms}");
        }
        let loud: Vec<f64> = found
            .iter()
            .filter(|x| i64::from(x.1) == DOWNBEAT_AMP)
            .map(|x| sample_to_ms(x.0))
            .collect();
        assert_eq!(loud.len(), truth.downbeats_ms.len(), "{file}: downbeats");
        for (a, b) in loud.iter().zip(&truth.downbeats_ms) {
            assert!((a - b).abs() < 1e-6, "{file}: downbeat {a} vs {b}");
        }
        // Grid positions agree with the tempo segments within one sample.
        let first = &truth.tempo[0];
        assert!((truth.first_transient_ms - first.start_ms).abs() < 0.03);
        checked += 1;
    }
    assert!(checked >= 4, "only {checked} PCM files checked");

    let click = &gt.sources["click"];
    assert_eq!(click.transient_samples[0], 44_100);
    assert_eq!(click.tempo[0].bpm, 120.0);
}

/// The committed WAV/AIFF bytes are exactly what the generator produces (reproducibility).
#[test]
fn committed_pcm_files_are_reproducible() {
    let m = manifest();
    let mut expect = vec![
        ("click.wav", wav_bytes(&click_spec(false).render())),
        ("click.aiff", aiff_bytes(&click_spec(false).render())),
        (
            "tempo_change.wav",
            wav_bytes(&tempo_change_spec(false).render()),
        ),
    ];
    for t in normal_tracks() {
        if t.kind == NormalKind::Wav {
            expect.push((t.rel_path, normal_wav_bytes(&t)));
        }
    }
    for (file, bytes) in expect {
        let entry = m.files.iter().find(|e| e.file == file).unwrap();
        assert_eq!(entry.sha256, sha256_hex(&bytes), "{file}: manifest sha256");
        assert_eq!(
            sha256_hex(&fs::read(rel(file)).unwrap()),
            entry.sha256,
            "{file}: committed file"
        );
    }
}

/// Every file in the manifest exists with the recorded hash; MP3 tags agree with the manifest.
#[test]
fn manifest_matches_files() {
    let m = manifest();
    let gt = ground_truth();
    for e in &m.files {
        let bytes = fs::read(rel(&e.file)).unwrap();
        assert_eq!(sha256_hex(&bytes), e.sha256, "{}", e.file);
        assert_eq!(bytes.len() as u64, e.bytes, "{}", e.file);
        assert!(
            gt.files.contains_key(&e.file),
            "{} not in ground truth",
            e.file
        );
        if e.codec == "mp3" {
            match parse_lame_tag(&bytes) {
                Some(t) => {
                    assert_eq!(Some(t.encoder_delay), e.encoder_delay, "{}", e.file);
                    assert_eq!(Some(t.padding), e.padding, "{}", e.file);
                }
                None => assert!(e.delay_source.starts_with("NOT stored"), "{}", e.file),
            }
        }
    }
}

/// Two generations into fresh dirs give identical PCM files (no ffmpeg needed).
#[test]
fn generation_is_deterministic() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let ma = generate(a.path(), false, false).unwrap();
    let mb = generate(b.path(), false, false).unwrap();
    assert_eq!(ma.files, mb.files);
    assert!(
        !ma.missing.is_empty(),
        "encoded files are listed as missing"
    );
    let committed = manifest();
    for e in &ma.files {
        let c = committed.files.iter().find(|c| c.file == e.file).unwrap();
        assert_eq!(c.sha256, e.sha256, "{}", e.file);
    }
    let fresh: GroundTruth =
        serde_json::from_slice(&fs::read(a.path().join("GROUND_TRUTH.json")).unwrap()).unwrap();
    assert_eq!(fresh, ground_truth());
}
