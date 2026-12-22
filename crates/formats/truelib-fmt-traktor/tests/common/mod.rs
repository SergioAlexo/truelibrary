//! Shared helpers: a temp copy of the audio fixtures plus the synthetic NML with its
//! placeholders filled in.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use tempfile::TempDir;
use truelib_core::model::Library;
use truelib_core::test_support::fixture_copy;
use truelib_core::{Format, Location, ReadOptions, WriteMode, WriteOptions};
use truelib_fmt_traktor::Traktor;
use truelib_paths::{traktor, CanonicalPath};

pub struct Env {
    pub tmp: TempDir,
    pub nml: PathBuf,
    pub volume: String,
    pub dir: String,
}

/// Temp copy of `tests/fixtures/audio` with `lib/collection.nml` (the synthetic fixture,
/// placeholders replaced) beside it.
pub fn env() -> Env {
    let tmp = fixture_copy("audio");
    let probe = CanonicalPath::from_path(&tmp.path().join("x.mp3")).expect("temp path");
    let loc = traktor::encode(&probe, traktor::MAC_SYSTEM_VOLUME).expect("encode temp path");
    let src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../tests/fixtures/synthetic/traktor/collection.nml");
    let text = std::fs::read_to_string(src)
        .expect("fixture")
        .replace("{{FIXTURE_AUDIO_NML_VOLUME}}", &loc.volume)
        .replace("{{FIXTURE_AUDIO_NML_DIR}}", &loc.dir);
    std::fs::create_dir_all(tmp.path().join("lib")).expect("mkdir");
    let nml = tmp.path().join("lib").join("collection.nml");
    std::fs::write(&nml, text).expect("write nml");
    Env {
        tmp,
        nml,
        volume: loc.volume,
        dir: loc.dir,
    }
}

pub fn read(path: &Path) -> Library {
    Traktor
        .read(&Location::file(path), &ReadOptions::default())
        .expect("read")
}

pub fn write(lib: &Library, path: &Path, mode: WriteMode) -> truelib_core::WriteReport {
    let opts = WriteOptions {
        mode,
        ..WriteOptions::default()
    };
    Traktor
        .write(lib, &Location::file(path), &opts)
        .expect("write")
}

/// `None` if the two files hold the same text, else the first differing line of each.
pub fn first_diff(a: &Path, b: &Path) -> Option<String> {
    let ta = std::fs::read_to_string(a).expect("read a");
    let tb = std::fs::read_to_string(b).expect("read b");
    if ta == tb {
        return None;
    }
    let (la, lb): (Vec<_>, Vec<_>) = (ta.lines().collect(), tb.lines().collect());
    for i in 0..la.len().max(lb.len()) {
        if la.get(i) != lb.get(i) {
            return Some(format!(
                "line {}:\n  a: {}\n  b: {}",
                i + 1,
                la.get(i).unwrap_or(&"<end>"),
                lb.get(i).unwrap_or(&"<end>")
            ));
        }
    }
    Some("texts differ in line endings".into())
}
