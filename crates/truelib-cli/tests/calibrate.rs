//! `truelib calibrate` end to end on a hand-written rekordbox XML with known offsets.
//! Fixtures are copied to a temp dir; nothing real is read.

use std::fs;
use std::path::PathBuf;

use assert_cmd::Command;
use predicates::prelude::*;
use truelib_core::test_support::fixture_copy;
use truelib_paths::{rekordbox, CanonicalPath};

/// Writes a rekordbox XML whose hot cue A on each file sits at 1000 ms + offset.
fn world(entries: &[(&str, f64)]) -> (tempfile::TempDir, tempfile::TempDir, PathBuf) {
    let audio = fixture_copy("audio");
    let work = tempfile::tempdir().expect("tempdir");
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<DJ_PLAYLISTS Version=\"1.0.0\">\n\
         <PRODUCT Name=\"rekordbox\" Version=\"6.8.5\" Company=\"AlphaTheta\"/>\n\
         <COLLECTION Entries=\"{N}\">\n",
    )
    .replace("{N}", &entries.len().to_string());
    for (i, (name, off_ms)) in entries.iter().enumerate() {
        let cp = CanonicalPath::from_path(&audio.path().join(name)).expect("absolute");
        let url = rekordbox::encode(&cp);
        xml.push_str(&format!(
            "<TRACK TrackID=\"{}\" Name=\"{name}\" Artist=\"t\" Kind=\"File\" TotalTime=\"16\" \
             Location=\"{url}\">\n<POSITION_MARK Name=\"\" Type=\"0\" Start=\"{:.6}\" Num=\"0\"/>\n</TRACK>\n",
            i + 1,
            (1000.0 + off_ms) / 1000.0
        ));
    }
    xml.push_str("</COLLECTION>\n<PLAYLISTS><NODE Type=\"0\" Name=\"ROOT\" Count=\"0\"/></PLAYLISTS>\n</DJ_PLAYLISTS>\n");
    let path = work.path().join("rekordbox.xml");
    fs::write(&path, xml).expect("write xml");
    (audio, work, path)
}

fn gt() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/audio/GROUND_TRUTH.json")
}

const DELAY_MS: f64 = 576.0 * 1000.0 / 44_100.0;

#[test]
fn prints_table_and_snippet_and_writes_nothing() {
    let (audio, _work, xml) = world(&[
        ("click.wav", 0.0),
        ("click_lame_cbr.mp3", DELAY_MS),
        ("click_lame_vbr.mp3", DELAY_MS),
    ]);
    let before = fs::read(&xml).expect("read");
    Command::cargo_bin("truelib")
        .expect("bin")
        .env("NO_COLOR", "1")
        .arg("calibrate")
        .arg("--from")
        .arg(format!("rekordbox-xml={}", xml.display()))
        .arg("--ground-truth")
        .arg(gt())
        .arg("--audio-dir")
        .arg(audio.path())
        .args(["--app-version", "TestApp 1.2.3"])
        .assert()
        .success()
        .stdout(predicate::str::contains("click_lame_cbr.mp3"))
        .stdout(predicate::str::contains("encoder delay"))
        .stdout(predicate::str::contains("identity"))
        .stdout(predicate::str::contains("# rekordbox-xml: measured with `truelib calibrate` from TestApp 1.2.3"))
        .stdout(predicate::str::contains(
            "format = \"rekordbox-xml\"\ncodec = \"mp3\"\nhas_lame = true\nframe = \"Mp3EncoderDelayIncluded\"",
        ));
    assert_eq!(fs::read(&xml).expect("read"), before, "library untouched");
}

#[test]
fn json_output_has_groups_and_snippet() {
    let (audio, _work, xml) = world(&[("click.flac", 0.0), ("click_nolame.mp3", 30.0)]);
    let out = Command::cargo_bin("truelib")
        .expect("bin")
        .arg("--json")
        .arg("calibrate")
        .arg("--from")
        .arg(format!("rekordbox-xml={}", xml.display()))
        .arg("--ground-truth")
        .arg(gt())
        .arg("--audio-dir")
        .arg(audio.path())
        .args(["--app-version", "TestApp 2"])
        .output()
        .expect("run");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    assert_eq!(v["format"], "rekordbox-xml");
    assert_eq!(v["observations"].as_array().expect("obs").len(), 2);
    let mp3 = v["groups"]
        .as_array()
        .expect("groups")
        .iter()
        .find(|g| g["codec"] == "mp3")
        .expect("mp3 group");
    assert_eq!(mp3["has_lame"], false);
    assert_eq!(mp3["suggestion"]["kind"], "constant_offset");
    assert!(v["snippet"]
        .as_str()
        .expect("snippet")
        .contains("{ OffsetMs = 30.0 }"));
}

#[test]
fn library_without_fixtures_is_an_error() {
    let (audio, _work, xml) = world(&[("click.wav", 0.0)]);
    let text = fs::read_to_string(&xml)
        .expect("read")
        .replace("Num=\"0\"", "Num=\"3\"");
    fs::write(&xml, text).expect("write");
    Command::cargo_bin("truelib")
        .expect("bin")
        .arg("calibrate")
        .arg("--from")
        .arg(format!("rekordbox-xml={}", xml.display()))
        .arg("--ground-truth")
        .arg(gt())
        .arg("--audio-dir")
        .arg(audio.path())
        .args(["--app-version", "x"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("no hot cue A"));
}
