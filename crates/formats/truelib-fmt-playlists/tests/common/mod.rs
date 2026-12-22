#![allow(dead_code)]

use std::path::{Path, PathBuf};

use tempfile::TempDir;
use truelib_core::model::{Library, Node, TrackId};
use truelib_core::test_support::fixture_copy;
use truelib_core::{Format, Location, ReadOptions, WriteOptions};
use truelib_paths::{file_url, CanonicalPath, FileUrlHost};

pub fn format(id: &str) -> Box<dyn Format> {
    truelib_fmt_playlists::formats()
        .into_iter()
        .find(|f| f.id().as_str() == id)
        .unwrap_or_else(|| panic!("no format {id}"))
}

/// A synthetic fixture directory copied to a temp dir with the audio placeholders replaced.
/// Returns (audio temp dir, lists temp dir).
pub fn prepare(fixture_dir: &str) -> (TempDir, TempDir) {
    let audio = fixture_copy("audio");
    let lists = fixture_copy(&format!("synthetic/{fixture_dir}"));
    let a = CanonicalPath::from_path(audio.path()).expect("audio dir path");
    let native = a.as_str().to_string();
    let url = file_url::encode(&a, FileUrlHost::Empty)
        .strip_prefix("file://")
        .expect("file url")
        .to_string();
    rewrite(lists.path(), &native, &url);
    (audio, lists)
}

fn rewrite(dir: &Path, native: &str, url: &str) {
    for entry in std::fs::read_dir(dir).expect("read dir") {
        let p = entry.expect("entry").path();
        if p.is_dir() {
            rewrite(&p, native, url);
        } else if let Ok(text) = std::fs::read_to_string(&p) {
            let new = text
                .replace("{{FIXTURE_AUDIO_URL}}", url)
                .replace("{{FIXTURE_AUDIO}}", native);
            if new != text {
                std::fs::write(&p, new).expect("write fixture copy");
            }
        }
    }
}

/// Makes a library snapshot-stable: temp audio dir -> `{AUDIO}`, no timestamps/source path,
/// no `original` strings (they hold the temp dir in native form).
pub fn normalize(mut lib: Library, audio: &Path) -> Library {
    lib.source.path = None;
    lib.source.read_at = None;
    lib.extras.remove("itunes-xml.Music Folder"); // holds the temp dir
    for t in &mut lib.tracks {
        let rel = t
            .location
            .path
            .strip_prefix(audio)
            .map(|r| {
                r.components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .unwrap_or_else(|_| t.location.path.to_string_lossy().into_owned());
        t.location.path = PathBuf::from(format!("{{AUDIO}}/{rel}"));
        t.location.original = String::new();
    }
    lib
}

pub fn read(fmt: &dyn Format, path: &Path) -> Library {
    fmt.read(&Location::file(path), &ReadOptions::default())
        .unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

pub fn read_dir(fmt: &dyn Format, path: &Path) -> Library {
    fmt.read(&Location::directory(path), &ReadOptions::default())
        .unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

pub fn write(fmt: &dyn Format, lib: &Library, loc: &Location) -> truelib_core::WriteReport {
    fmt.write(lib, loc, &WriteOptions::default())
        .unwrap_or_else(|e| panic!("write {}: {e}", loc.path.display()))
}

/// Names of all playlists (depth first) as `folder/.../name`.
pub fn playlist_paths(lib: &Library) -> Vec<String> {
    lib.all_playlists_flat()
        .into_iter()
        .map(|(mut f, n)| {
            f.push(n.name().to_string());
            f.join("/")
        })
        .collect()
}

pub fn entries_of<'a>(lib: &'a Library, name: &str) -> Vec<&'a str> {
    lib.all_playlists_flat()
        .into_iter()
        .find(|(_, n)| n.name() == name)
        .map(|(_, n)| {
            n.track_ids()
                .iter()
                .map(|id: &TrackId| lib.tracks[id.index()].tags.title.as_deref().unwrap_or(""))
                .collect()
        })
        .unwrap_or_default()
}

pub fn first_playlist(lib: &Library) -> &Node {
    &lib.playlists[0]
}
