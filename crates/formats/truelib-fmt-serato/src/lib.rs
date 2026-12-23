//! Serato DJ library and tag format for TrueLibrary (format ID `serato`), **read side**.
//!
//! A Serato library is spread over several places (see `docs/formats/serato.md`):
//!
//! * `_Serato_/database V2`: the track list with tags (TLV, UTF-16BE strings),
//! * `_Serato_/Subcrates/*.crate`: playlists; folders are encoded in the file name
//!   (`Parent%%Child.crate`), their order in `neworder.pref`,
//! * `_Serato_/SmartCrates/*.scrate`: smart crates (kept as native data),
//! * cues, loops, beat grid and colour live **inside the audio files** (ID3 `GEOB` frames,
//!   Vorbis comments, MP4 freeform atoms); [`geob`] holds the codecs (decode and encode, so
//!   the writer of T20 can reuse them) and [`tags`] reads them out of a file.
//!
//! This crate never modifies audio files or Serato data. [`Format::write`] returns an error
//! until T20.
//!
//! Owning task: T15 (see `docs/plan/tasks/`).

#![warn(missing_docs)]

pub mod db;
pub mod geob;
pub mod palette;
pub mod tags;
pub mod tlv;
pub mod track;

mod read;

use std::path::{Path, PathBuf};

use truelib_core::{
    Capabilities, ColorSupport, CueKindTag, Format, GridSupport, Limit, Location, LocationKind,
    LoopSupport, ReadOptions, TruelibError, WriteOptions, WriteReport,
};
use truelib_model::{FormatId, Library};

/// Name of Serato's data folder.
pub const SERATO_DIR: &str = "_Serato_";

static CAPS: Capabilities = Capabilities {
    read: true,
    // Reading only until T20.
    write: false,
    hot_cues: 8,
    memory_cues: Limit::None,
    // Saved loops have their own slots (8), independent of the hot cues.
    loops: LoopSupport::HotAndMemory {
        max_hot: 8,
        shares_slots: false,
    },
    cue_kinds: &[CueKindTag::Cue, CueKindTag::Loop],
    max_cue_name_len: None,
    process_names: &[
        "Serato DJ Pro.exe",
        "Serato DJ Lite.exe",
        "Serato DJ Pro",
        "Serato DJ Lite",
    ],
    grid: GridSupport::Variable,
    cue_colors: ColorSupport::Palette(&palette::CUE_COLORS),
    track_colors: ColorSupport::Rgb,
    cue_names: true,
    rating: false,
    play_count: false,
    folders: true,
    smart_playlists: true,
    writes_audio_files: true,
    requires_app_closed: true,
    write_modes: &[],
};

/// The Serato format.
#[derive(Debug, Clone, Default)]
pub struct Serato {
    /// Use this directory as the drive root that `pfil` / `ptrk` paths are relative to,
    /// instead of deriving it from where `_Serato_` lives (tests, relocated libraries).
    drive_root: Option<PathBuf>,
}

/// Formats provided by this crate.
pub fn formats() -> Vec<Box<dyn Format>> {
    vec![Box::new(Serato::default())]
}

impl Serato {
    /// A reader that resolves stored paths against `root` instead of the drive that holds
    /// the `_Serato_` folder.
    pub fn with_drive_root(root: impl Into<PathBuf>) -> Serato {
        Serato {
            drive_root: Some(root.into()),
        }
    }

    /// The `_Serato_` directory a location refers to.
    ///
    /// # Errors
    /// [`TruelibError::NotFound`] when there is none.
    pub fn serato_dir(loc: &Location) -> Result<PathBuf, TruelibError> {
        let is_serato = |p: &Path| p.file_name().is_some_and(|n| n == SERATO_DIR);
        let found = match loc.kind {
            LocationKind::File => loc.path.parent().map(Path::to_path_buf),
            LocationKind::Drive => Some(loc.path.join(SERATO_DIR)),
            LocationKind::Directory => {
                if is_serato(&loc.path) || loc.path.join("database V2").is_file() {
                    Some(loc.path.clone())
                } else {
                    Some(loc.path.join(SERATO_DIR))
                }
            }
        };
        found.filter(|d| d.is_dir()).ok_or_else(|| {
            TruelibError::NotFound(format!("{} (no _Serato_ folder)", loc.path.display()))
        })
    }

    /// `_Serato_` folders on external drives.
    pub fn detect_drives(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if cfg!(windows) {
            for c in 'D'..='Z' {
                let p = PathBuf::from(format!("{c}:\\{SERATO_DIR}"));
                if p.is_dir() {
                    out.push(p);
                }
            }
        } else {
            let mut roots: Vec<PathBuf> = Vec::new();
            for base in ["/Volumes", "/media", "/run/media"] {
                if let Ok(rd) = std::fs::read_dir(base) {
                    for e in rd.flatten() {
                        roots.push(e.path());
                        // /media/<user>/<drive>
                        if let Ok(rd2) = std::fs::read_dir(e.path()) {
                            roots.extend(rd2.flatten().map(|e| e.path()));
                        }
                    }
                }
            }
            roots.sort();
            out.extend(
                roots
                    .into_iter()
                    .map(|r| r.join(SERATO_DIR))
                    .filter(|p| p.is_dir()),
            );
        }
        out
    }

    fn home_dir(&self) -> Option<PathBuf> {
        directories::UserDirs::new()
            .and_then(|d| d.audio_dir().map(Path::to_path_buf))
            .or_else(|| directories::BaseDirs::new().map(|d| d.home_dir().join("Music")))
            .map(|m| m.join(SERATO_DIR))
    }

    /// Reads `loc` and merges the libraries in `more` (further `_Serato_` folders, typically
    /// from [`Serato::detect_drives`]). Tracks are matched by path, crates by name.
    pub fn read_merged(
        &self,
        loc: &Location,
        more: &[PathBuf],
        opts: &ReadOptions,
    ) -> Result<Library, TruelibError> {
        let mut dirs = vec![Serato::serato_dir(loc)?];
        dirs.extend(more.iter().cloned());
        read::read_dirs(&dirs, self.drive_root.as_deref(), opts)
    }
}

impl Format for Serato {
    fn id(&self) -> FormatId {
        FormatId::SERATO
    }

    fn display_name(&self) -> &'static str {
        "Serato DJ"
    }

    fn capabilities(&self) -> &Capabilities {
        &CAPS
    }

    fn detect(&self) -> Vec<Location> {
        let mut out = Vec::new();
        if let Some(p) = self.home_dir().filter(|p| p.is_dir()) {
            out.push(Location::directory(p).with_label("Serato (home library)"));
        }
        for p in self.detect_drives() {
            let label = format!(
                "Serato (drive {})",
                p.parent()
                    .map_or_else(String::new, |d| d.display().to_string())
            );
            out.push(Location::directory(p).with_label(label));
        }
        out
    }

    fn read(&self, loc: &Location, opts: &ReadOptions) -> Result<Library, TruelibError> {
        self.read_merged(loc, &[], opts)
    }

    fn files_touched(&self, _lib: &Library, _loc: &Location) -> Vec<PathBuf> {
        // Nothing is written until T20 (which will return the audio files here).
        Vec::new()
    }

    fn write(
        &self,
        _lib: &Library,
        _loc: &Location,
        _opts: &WriteOptions,
    ) -> Result<WriteReport, TruelibError> {
        Err(TruelibError::Other(
            "serato: writing is not implemented yet (T20)".to_string(),
        ))
    }
}
