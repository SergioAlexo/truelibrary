//! Generic playlist formats for TrueLibrary: M3U/M3U8 (`m3u`), PLS (`pls`), XSPF (`xspf`)
//! and the iTunes / Music library XML (`itunes-xml`).
//!
//! - `m3u`, `pls` and `xspf` read and write either **one playlist file** or a **directory**
//!   of them (sub-directories are folders; writing mirrors the folder tree, one file per
//!   playlist). They carry no cues, grids or colours; tags are read from the audio files
//!   with `lofty` when `ReadOptions::read_audio_tags` is set.
//! - `itunes-xml` is a complete property list (tracks, playlists, folders, ratings, play
//!   counts, BPM, comments, grouping). `Upsert` merges into an existing file without
//!   touching tracks and playlists the source does not mention.
//!
//! Paths go through `truelib_paths`. The writers use relative paths when the track is on the
//! same drive as the playlist; [`WriteConfig::absolute_paths`] forces absolute paths.
//! See `docs/formats/playlists.md` for the field mapping and quirks.
//!
//! Owning task: T09 (see `docs/plan/tasks/`).

#![warn(missing_docs)]

mod codec;
mod common;
mod files;
mod itunes;
mod plist;
mod xml;

pub use files::{PlaylistFileFormat, FILE_CAPABILITIES};
pub use itunes::{ItunesXml, CAPABILITIES as ITUNES_CAPABILITIES};

use truelib_core::Format;

/// Writer options of the playlist file formats (the core `WriteOptions` has no slot for
/// format-specific switches).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WriteConfig {
    /// Write absolute paths instead of paths relative to the playlist file.
    pub absolute_paths: bool,
}

/// Every format of this crate with the default [`WriteConfig`] (relative paths):
/// `m3u`, `pls`, `xspf`, `itunes-xml`.
pub fn formats() -> Vec<Box<dyn Format>> {
    formats_with(WriteConfig::default())
}

/// Like [`formats`], with explicit writer options.
pub fn formats_with(cfg: WriteConfig) -> Vec<Box<dyn Format>> {
    vec![
        Box::new(PlaylistFileFormat::m3u(cfg)),
        Box::new(PlaylistFileFormat::pls(cfg)),
        Box::new(PlaylistFileFormat::xspf(cfg)),
        Box::new(ItunesXml),
    ]
}
