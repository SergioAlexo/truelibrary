//! `truelib calibrate`: measure how a DJ app stores hot cue A on the click-track fixtures and
//! suggest `timing.toml` rows.
//!
//! Read-only. The library is read with the built-in timing table switched to `Gapless`
//! (`RawTimingGuard`), so the numbers are exactly what the app stored. Tracks are matched to
//! the fixture files by file name, then by SHA-256 against `MANIFEST.json`. Only the click
//! variants (`click*` and `tempo_change` sources of `GROUND_TRUTH.json`, first click at
//! 1000 ms) are used: the "normal" tracks have no click at the position H2 asks for.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use truelib_core::Registry;
use truelib_model::{CueKind, Library};
use truelib_timing::calibrate::{build_report, CalibrationReport, Observation};
use truelib_timing::{probe, RawTimingGuard};

use crate::args::CalibrateArgs;
use crate::commands::read_library;
use crate::out::Out;

/// Where the repository keeps the ground truth, relative to the current directory.
const DEFAULT_GROUND_TRUTH: &str = "tests/fixtures/audio/GROUND_TRUTH.json";

#[derive(Debug, Deserialize)]
struct GtFile {
    files: BTreeMap<String, String>,
    sources: BTreeMap<String, GtSource>,
}

#[derive(Debug, Deserialize)]
struct GtSource {
    first_transient_ms: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct Manifest {
    files: Vec<ManifestFile>,
}

#[derive(Debug, Deserialize)]
struct ManifestFile {
    file: String,
    sha256: String,
}

/// A click-track variant the library may contain.
#[derive(Debug, Clone)]
struct Variant {
    /// File name (no folder).
    name: String,
    /// Path of the original fixture file, relative to the ground-truth folder.
    rel: String,
    truth_ms: f64,
}

/// Ground truth restricted to the click variants, plus hashes for matching.
#[derive(Debug)]
struct Truth {
    variants: Vec<Variant>,
    by_sha: HashMap<String, usize>,
}

fn base_name(s: &str) -> &str {
    s.rsplit(['/', '\\']).next().unwrap_or(s)
}

fn is_click_source(name: &str) -> bool {
    name.starts_with("click") || name == "tempo_change"
}

fn load_truth(gt_path: &Path) -> Result<Truth> {
    let text = std::fs::read_to_string(gt_path)
        .with_context(|| format!("reading ground truth {}", gt_path.display()))?;
    let gt: GtFile = serde_json::from_str(&text)
        .with_context(|| format!("parsing ground truth {}", gt_path.display()))?;
    let mut variants = Vec::new();
    for (file, source) in &gt.files {
        if !is_click_source(source) {
            continue;
        }
        let truth = gt
            .sources
            .get(source)
            .and_then(|s| s.first_transient_ms)
            .ok_or_else(|| anyhow!("ground truth: source `{source}` has no first_transient_ms"))?;
        variants.push(Variant {
            name: base_name(file).to_string(),
            rel: file.clone(),
            truth_ms: truth,
        });
    }
    if variants.is_empty() {
        bail!(
            "ground truth {} lists no click-track files",
            gt_path.display()
        );
    }
    // MANIFEST.json (optional) sits next to the ground truth.
    let mut by_sha = HashMap::new();
    if let Some(dir) = gt_path.parent() {
        if let Ok(m) = std::fs::read_to_string(dir.join("MANIFEST.json")) {
            if let Ok(m) = serde_json::from_str::<Manifest>(&m) {
                for f in m.files {
                    if let Some(i) = variants.iter().position(|v| v.rel == f.file) {
                        by_sha.insert(f.sha256.to_ascii_lowercase(), i);
                    }
                }
            }
        }
    }
    Ok(Truth { variants, by_sha })
}

fn sha256_hex(path: &Path) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = std::io::Read::read(&mut f, &mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Why a library track was not used.
#[derive(Debug, Clone, Serialize)]
pub struct Skipped {
    /// The track's file name as stored in the library.
    pub file: String,
    /// What was wrong.
    pub reason: String,
}

/// The complete result, also the `--json` document.
#[derive(Debug, Serialize)]
pub struct Analysis {
    /// Library path that was read.
    pub library: PathBuf,
    /// Fitted offsets and the snippet.
    #[serde(flatten)]
    pub report: CalibrationReport,
    /// Library tracks that matched a fixture but could not be measured.
    pub skipped: Vec<Skipped>,
    /// Click-track variants that were not found in the library (nothing to say about them).
    pub not_in_library: Vec<String>,
}

fn analyze(
    lib: &Library,
    truth: &Truth,
    audio_dir: &Path,
    format: &str,
    app_version: &str,
) -> Analysis {
    let mut observations = Vec::new();
    let mut skipped = Vec::new();
    let mut seen = vec![false; truth.variants.len()];
    for t in &lib.tracks {
        let stored = t.location.path.to_string_lossy();
        let name = base_name(&stored).to_string();
        let mut idx = truth
            .variants
            .iter()
            .position(|v| v.name.eq_ignore_ascii_case(&name));
        if idx.is_none() && !truth.by_sha.is_empty() && t.location.path.is_file() {
            idx = sha256_hex(&t.location.path).and_then(|h| truth.by_sha.get(&h).copied());
        }
        let Some(i) = idx else { continue };
        seen[i] = true;
        let v = &truth.variants[i];
        let hot_a = t
            .cues
            .iter()
            .find(|c| c.slot == Some(0) && matches!(c.kind, CueKind::Cue));
        let Some(cue) = hot_a else {
            skipped.push(Skipped {
                file: v.name.clone(),
                reason: "no hot cue A (slot 1) in the library".into(),
            });
            continue;
        };
        // Probe the original fixture file (same bytes the app analysed); fall back to the
        // file the library points at.
        let original = audio_dir.join(&v.rel);
        let probed = probe(&original).or_else(|e| {
            if t.location.path.is_file() {
                probe(&t.location.path)
            } else {
                Err(e)
            }
        });
        match probed {
            Ok(p) => observations.push(Observation {
                file: v.name.clone(),
                probe: p,
                measured_ms: cue.start.0,
                truth_ms: v.truth_ms,
            }),
            Err(e) => skipped.push(Skipped {
                file: v.name.clone(),
                reason: format!("fixture audio file cannot be probed: {e}"),
            }),
        }
    }
    let not_in_library = truth
        .variants
        .iter()
        .zip(&seen)
        .filter(|(_, s)| !**s)
        .map(|(v, _)| v.name.clone())
        .collect();
    Analysis {
        library: PathBuf::new(),
        report: build_report(format, app_version, &observations),
        skipped,
        not_in_library,
    }
}

/// `truelib calibrate`.
pub fn run(registry: &Registry, a: &CalibrateArgs, out: &Out) -> Result<i32> {
    let gt_path = match &a.ground_truth {
        Some(p) => p.clone(),
        None => {
            let p = PathBuf::from(DEFAULT_GROUND_TRUTH);
            if !p.is_file() {
                bail!(
                    "no ground truth at {DEFAULT_GROUND_TRUTH}; run from the repository root or \
                     pass --ground-truth <path to GROUND_TRUTH.json>"
                );
            }
            p
        }
    };
    let truth = load_truth(&gt_path)?;
    let audio_dir = a.audio_dir.clone().unwrap_or_else(|| {
        gt_path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    });
    // Raw read: the guard lives only for the read, and the reader never writes.
    let (fmt, loc, lib) = {
        let _raw = RawTimingGuard::new();
        read_library(registry, &a.from, a.include_drive_databases)?
    };
    let mut analysis = analyze(&lib, &truth, &audio_dir, &fmt, &a.app_version);
    analysis.library = loc.path.clone();
    if analysis.report.observations.is_empty() {
        let mut msg = format!(
            "no click-track fixtures with a hot cue A found in {} ({} tracks read)",
            loc.path.display(),
            lib.tracks.len()
        );
        for s in analysis.skipped.iter().take(5) {
            msg.push_str(&format!("\n  {}: {}", s.file, s.reason));
        }
        msg.push_str(
            "\nTracks are matched by file name or hash; the library must contain the fixture files \
             with hot cue A (slot A) placed on the first click (docs/TESTING.md).",
        );
        bail!(msg);
    }
    if out.json {
        out.json(&analysis)?;
    } else {
        print_text(&analysis, out);
    }
    Ok(0)
}

fn yes_no(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "yes",
        Some(false) => "no",
        None => "-",
    }
}

fn print_text(a: &Analysis, out: &Out) {
    let r = &a.report;
    println!(
        "{} {} ({}), library {}",
        out.bold("Calibration of"),
        r.app_version,
        r.format,
        a.library.display()
    );
    println!("\nRaw hot cue A (no timing correction), offset = stored - ground truth:\n");
    println!(
        "{:<22} {:<6} {:<5} {:>6} {:>13} {:>10} {:>11}  fit",
        "file", "codec", "LAME", "delay", "measured ms", "truth ms", "offset ms"
    );
    for o in &r.observations {
        println!(
            "{:<22} {:<6} {:<5} {:>6} {:>13.3} {:>10.3} {:>+11.3}  {}",
            o.file,
            o.codec,
            yes_no(o.has_lame),
            o.encoder_delay_samples
                .map(|d| d.to_string())
                .unwrap_or_else(|| "-".into()),
            o.measured_ms,
            o.truth_ms,
            o.offset_ms,
            o.kind.label()
        );
    }
    println!("\n{}", out.bold("Suggested TimingFrame per (codec, LAME)"));
    for g in &r.groups {
        let verdict = match &g.suggestion {
            Some(c) => format!(
                "{}  ->  {}{}",
                c.kind.label(),
                truelib_timing::calibrate::frame_toml(&c.frame),
                if c.notes.is_empty() {
                    String::new()
                } else {
                    format!("  [{}]", c.notes.join("; "))
                }
            ),
            None => out.yellow(&format!(
                "files disagree ({:.3} .. {:.3} ms): no suggestion",
                g.min_offset_ms, g.max_offset_ms
            )),
        };
        println!(
            "  {:<6} LAME {:<4} {:>3} file(s)  mean offset {:>+9.3} ms  {verdict}",
            g.codec,
            yes_no(g.has_lame),
            g.files.len(),
            g.mean_offset_ms
        );
    }
    for s in &a.skipped {
        out.warn(format!("skipped {}: {}", s.file, s.reason));
    }
    if !a.not_in_library.is_empty() {
        out.info(format!(
            "Not in the library (no data): {}",
            a.not_in_library.join(", ")
        ));
    }
    println!(
        "\n{}\n",
        out.bold("timing.toml snippet (paste into crates/truelib-timing/timing.toml):")
    );
    print!("{}", r.snippet);
    out.info("\nNothing was written. Re-run after editing timing.toml: hot cue A should then read 1000 ms (+-1).");
}

#[cfg(test)]
mod tests {
    use super::*;
    use truelib_model::{Cue, Ms, Track, TrackLocation};
    use truelib_timing::calibrate::FrameKind;
    use truelib_timing::TimingFrame;

    fn fixtures() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/audio")
    }

    /// A library as an app with known per-file offsets would have saved it.
    fn synthetic(offsets: &[(&str, f64)]) -> Library {
        let mut lib = Library::default();
        for (i, (name, off)) in offsets.iter().enumerate() {
            let mut cue = Cue::new(CueKind::Cue, Ms(1000.0 + off));
            cue.slot = Some(0);
            lib.tracks.push(Track {
                id: truelib_model::TrackId(i as u32),
                location: TrackLocation {
                    path: PathBuf::from(format!("D:\\scratch\\{name}")),
                    ..TrackLocation::default()
                },
                cues: vec![cue],
                ..Track::default()
            });
        }
        lib
    }

    const DELAY_MS: f64 = 576.0 * 1000.0 / 44_100.0;
    const BOTH_MS: f64 = 1105.0 * 1000.0 / 44_100.0;

    #[test]
    fn classifies_known_offsets() {
        let truth = load_truth(&fixtures().join("GROUND_TRUTH.json")).expect("truth");
        let lib = synthetic(&[
            ("click.wav", 0.0),
            ("click.flac", 0.0),
            ("click.aiff", 0.0),
            ("click_lame_cbr.mp3", DELAY_MS),
            ("click_lame_vbr.mp3", DELAY_MS),
            ("click_nolame.mp3", BOTH_MS),
            ("click.m4a", 20.0),
        ]);
        let a = analyze(
            &lib,
            &truth,
            &fixtures(),
            "traktor",
            "Traktor Pro 9.9 (test)",
        );
        assert!(a.skipped.is_empty(), "{:?}", a.skipped);
        assert_eq!(a.report.observations.len(), 7);
        assert_eq!(a.not_in_library, vec!["tempo_change.wav".to_string()]);
        let g = |codec: &str, lame: Option<bool>| {
            a.report
                .groups
                .iter()
                .find(|g| g.codec == codec && g.has_lame == lame)
                .unwrap_or_else(|| panic!("group {codec} {lame:?}"))
        };
        let kind = |g: &truelib_timing::calibrate::Group| g.suggestion.as_ref().expect("fit").kind;
        assert_eq!(kind(g("wav", None)), FrameKind::Identity);
        assert_eq!(kind(g("flac", None)), FrameKind::Identity);
        let lame = g("mp3", Some(true));
        assert_eq!(lame.files.len(), 2);
        assert_eq!(kind(lame), FrameKind::EncoderDelay);
        assert_eq!(
            kind(g("mp3", Some(false))),
            FrameKind::EncoderAndDecoderDelay
        );
        let aac = g("aac", None).suggestion.as_ref().expect("fit");
        assert_eq!(aac.kind, FrameKind::ConstantOffset);
        assert_eq!(aac.frame, TimingFrame::OffsetMs(20.0));

        let s = &a.report.snippet;
        assert!(s.contains("Traktor Pro 9.9 (test)"), "{s}");
        assert!(s.contains(
            "format = \"traktor\"\ncodec = \"mp3\"\nhas_lame = true\nframe = \"Mp3EncoderDelayIncluded\""
        ));
        assert!(s.contains(
            "codec = \"mp3\"\nhas_lame = false\nframe = \"Mp3EncoderAndDecoderDelayIncluded\""
        ));
        assert!(s.contains("codec = \"aac\"\nframe = { OffsetMs = 20.0 }"));
        assert!(s.contains("codec = \"wav\"\nframe = \"Gapless\""));
        // The snippet is valid timing.toml.
        truelib_timing::TimingTable::from_toml_str(s).expect("snippet parses");
    }

    #[test]
    fn missing_hot_cue_a_is_reported_not_guessed() {
        let truth = load_truth(&fixtures().join("GROUND_TRUTH.json")).expect("truth");
        let mut lib = synthetic(&[("click.wav", 0.0), ("click.flac", 0.0)]);
        lib.tracks[1].cues[0].slot = Some(1); // hot cue B only
        let a = analyze(&lib, &truth, &fixtures(), "mixxx", "Mixxx 2.5");
        assert_eq!(a.report.observations.len(), 1);
        assert_eq!(a.skipped.len(), 1);
        assert!(a.skipped[0].reason.contains("no hot cue A"));
    }

    #[test]
    fn matches_by_hash_when_renamed() {
        let truth = load_truth(&fixtures().join("GROUND_TRUTH.json")).expect("truth");
        assert!(!truth.by_sha.is_empty());
        let dir = tempfile::tempdir().expect("tmp");
        let renamed = dir.path().join("my renamed track.wav");
        std::fs::copy(fixtures().join("click.wav"), &renamed).expect("copy");
        let mut lib = synthetic(&[("x.wav", 0.0)]);
        lib.tracks[0].location.path = renamed;
        let a = analyze(&lib, &truth, &fixtures(), "serato", "Serato 3.1");
        assert_eq!(a.report.observations.len(), 1);
        assert_eq!(a.report.observations[0].file, "click.wav");
    }
}
