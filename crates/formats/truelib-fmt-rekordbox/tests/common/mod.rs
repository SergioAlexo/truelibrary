//! Shared helpers for the rekordbox XML tests.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use tempfile::TempDir;
use truelib_core::model::Library;
use truelib_core::test_support::fixture_copy;
use truelib_core::{Format, Location, ReadOptions, WriteMode, WriteOptions};
use truelib_fmt_rekordbox::formats;
use truelib_paths::{rekordbox, CanonicalPath};

pub fn xml_format() -> Box<dyn Format> {
    formats()
        .into_iter()
        .find(|f| f.id().as_str() == "rekordbox-xml")
        .expect("rekordbox-xml is registered")
}

/// The synthetic fixture with its audio placeholders resolved against a temp copy of the
/// audio corpus. Keep the guard alive for as long as the files are used.
pub struct Fixture {
    pub audio: TempDir,
    pub dir: TempDir,
    pub xml: PathBuf,
}

pub fn fixture() -> Fixture {
    let audio = fixture_copy("audio");
    let dir = fixture_copy("synthetic/rekordbox-xml");
    let xml = dir.path().join("rekordbox.xml");
    let cp = CanonicalPath::from_path(audio.path()).expect("absolute temp dir");
    let url = rekordbox::encode(&cp);
    let url_path = url
        .strip_prefix("file://localhost")
        .expect("localhost URL")
        .to_string();
    let text = std::fs::read_to_string(&xml).expect("fixture readable");
    std::fs::write(&xml, text.replace("{{FIXTURE_AUDIO_URL}}", &url_path)).expect("fixture write");
    Fixture { audio, dir, xml }
}

pub fn read(path: &Path) -> Library {
    read_with(path, &ReadOptions::default())
}

pub fn read_with(path: &Path, opts: &ReadOptions) -> Library {
    xml_format()
        .read(&Location::file(path), opts)
        .expect("read succeeds")
}

pub fn write(lib: &Library, path: &Path, mode: WriteMode) -> truelib_core::WriteReport {
    xml_format()
        .write(
            lib,
            &Location::file(path),
            &WriteOptions {
                mode,
                ..WriteOptions::default()
            },
        )
        .expect("write succeeds")
}
