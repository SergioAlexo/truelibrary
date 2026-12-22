#![allow(dead_code)]
//! Shared helpers: fixture copies with placeholders resolved.

use std::path::{Path, PathBuf};

use tempfile::TempDir;
use truelib_core::test_support::fixture_copy;
use truelib_core::{Format, Location, ReadOptions};
use truelib_fmt_virtualdj::VirtualDj;
use truelib_model::Library;

pub struct Fixture {
    pub audio: TempDir,
    pub lib: TempDir,
}

impl Fixture {
    pub fn db(&self) -> PathBuf {
        self.lib.path().join("database.xml")
    }
    pub fn loc(&self) -> Location {
        Location::file(self.db())
    }
    pub fn folders(&self) -> PathBuf {
        self.lib.path().join("Folders")
    }
}

fn replace_in(dir: &Path, from: &str, to: &str) {
    for e in std::fs::read_dir(dir).expect("read dir").flatten() {
        let p = e.path();
        if p.is_dir() {
            replace_in(&p, from, to);
        } else if matches!(
            p.extension().and_then(|x| x.to_str()),
            Some("xml" | "vdjfolder" | "vdjfilter")
        ) {
            let t = std::fs::read_to_string(&p).expect("read");
            std::fs::write(&p, t.replace(from, to)).expect("write");
        }
    }
}

/// Copies audio and the synthetic VirtualDJ library into temp dirs and resolves
/// `{{FIXTURE_AUDIO}}`.
pub fn fixture() -> Fixture {
    let audio = fixture_copy("audio");
    let lib = fixture_copy("synthetic/virtualdj");
    replace_in(
        lib.path(),
        "{{FIXTURE_AUDIO}}",
        &audio.path().display().to_string(),
    );
    Fixture { audio, lib }
}

pub fn read(loc: &Location) -> Library {
    VirtualDj
        .read(loc, &ReadOptions::default())
        .expect("read library")
}
