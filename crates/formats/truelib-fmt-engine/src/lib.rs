//! Denon Engine DJ library format for TrueLibrary (format id `engine`).
//!
//! A [`Location`] is an `Engine Library` folder (desktop `~/Music/Engine Library`, or
//! `<drive>/Engine Library` on a USB stick); the data lives in `Database2/m.db` (SQLite).
//! See `docs/formats/engine.md` for the schema, blob layouts, the clean-room sources and what
//! is still unverified against real libraries.
//!
//! Owning task: T14 (see `docs/plan/tasks/`).

#![warn(missing_docs)]

pub mod blob;
mod conv;
mod db;
mod reader;
mod writer;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use truelib_core::{
    Capabilities, ColorSupport, CueKindTag, Format, GridSupport, Limit, Location, LocationKind,
    LoopSupport, ReadOptions, TimingFrame, TruelibError, WriteMode, WriteOptions, WriteReport,
};
use truelib_model::{Codec, FormatId, Library, Ms};
use truelib_timing::{AudioProbe, ProbeCache, ResolvedTiming};

/// What Engine can store, as far as it is known (see `docs/formats/engine.md`).
pub const CAPS: Capabilities = Capabilities {
    read: true,
    write: true,
    hot_cues: 8,
    // Engine has no memory cues.
    memory_cues: Limit::None,
    // Eight saved loops with their own slots, independent of the hot cues.
    loops: LoopSupport::HotAndMemory {
        max_hot: 8,
        shares_slots: false,
    },
    cue_kinds: &[CueKindTag::Cue, CueKindTag::Loop],
    // Labels are stored with a one byte length; 63 characters always fit.
    max_cue_name_len: Some(63),
    process_names: &[
        "Engine DJ.exe",
        "Engine Prime.exe",
        "Engine DJ",
        "Engine Prime",
    ],
    grid: GridSupport::Variable,
    cue_colors: ColorSupport::Rgb,
    default_cue_colors: None,
    track_colors: ColorSupport::None,
    cue_names: true,
    rating: true,
    // Engine keeps a play indicator hash, not a count.
    play_count: false,
    folders: true,
    smart_playlists: false,
    writes_audio_files: false,
    requires_app_closed: true,
    write_modes: &[WriteMode::Create, WriteMode::Upsert, WriteMode::Replace],
};

/// Formats provided by this crate: `engine`.
pub fn formats() -> Vec<Box<dyn Format>> {
    vec![Box::new(Engine)]
}

/// The Engine DJ format.
#[derive(Debug, Clone, Copy, Default)]
pub struct Engine;

/// Resolved folder layout of an Engine library.
pub(crate) struct Dirs {
    /// The `Engine Library` folder.
    pub lib_dir: PathBuf,
    /// `Database2/m.db`.
    pub db: PathBuf,
}

const LIB_DIR_NAME: &str = "Engine Library";

/// Maps a location (the `Engine Library` folder, a folder containing it, a drive root or
/// `m.db` itself) to the library folder and database file.
pub(crate) fn resolve_dirs(loc: &Location) -> Dirs {
    let p = loc.path.as_path();
    let lib_dir = if p.file_name().is_some_and(|n| n == "m.db") {
        p.parent().and_then(Path::parent).unwrap_or(p).to_path_buf()
    } else if p.join("Database2").is_dir() || p.file_name().is_some_and(|n| n == LIB_DIR_NAME) {
        p.to_path_buf()
    } else if p.join(LIB_DIR_NAME).is_dir() || loc.kind == LocationKind::Drive {
        p.join(LIB_DIR_NAME)
    } else {
        p.to_path_buf()
    };
    let db = lib_dir.join("Database2").join("m.db");
    Dirs { lib_dir, db }
}

/// Probe + timing frame for one track (positions of tracks whose audio is missing are used
/// as stored).
pub(crate) struct Timing {
    rt: Option<ResolvedTiming>,
}

impl Timing {
    pub fn resolve(cache: &ProbeCache, path: &Path) -> Timing {
        Timing {
            rt: path
                .is_file()
                .then(|| cache.resolve(&FormatId::ENGINE, path)),
        }
    }
    pub fn missing(&self) -> bool {
        self.rt.is_none()
    }
    pub fn warning(&self) -> Option<String> {
        self.rt
            .as_ref()
            .and_then(|r| r.warning.as_ref().map(ToString::to_string))
    }
    pub fn probe(&self) -> Option<&Arc<AudioProbe>> {
        self.rt.as_ref().map(|r| &r.probe)
    }
    pub fn sample_rate(&self) -> Option<f64> {
        self.probe()
            .and_then(|p| p.sample_rate)
            .filter(|s| *s > 0)
            .map(f64::from)
    }
    pub fn to_canonical(&self, native_ms: f64) -> Ms {
        match &self.rt {
            Some(r) => truelib_timing::to_canonical(native_ms, &r.frame, &r.probe),
            None => Ms(native_ms),
        }
    }
    pub fn to_native(&self, pos: Ms) -> f64 {
        match &self.rt {
            Some(r) => truelib_timing::from_canonical(pos, &r.frame, &r.probe),
            None => pos.0,
        }
    }
}

impl Format for Engine {
    fn id(&self) -> FormatId {
        FormatId::ENGINE
    }

    fn display_name(&self) -> &'static str {
        "Engine DJ"
    }

    fn capabilities(&self) -> &Capabilities {
        &CAPS
    }

    fn detect(&self) -> Vec<Location> {
        let mut found = Vec::new();
        let mut push = |dir: PathBuf, label: String, kind: LocationKind| {
            if dir.join("Database2").join("m.db").exists() {
                found.push(Location {
                    path: dir,
                    kind,
                    label: Some(label),
                });
            }
        };
        if let Some(dirs) = directories::UserDirs::new() {
            let music = dirs
                .audio_dir()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| dirs.home_dir().join("Music"));
            push(
                music.join(LIB_DIR_NAME),
                "Engine Library (desktop)".into(),
                LocationKind::Directory,
            );
        }
        // USB sticks and external drives.
        if cfg!(windows) {
            for letter in 'D'..='Z' {
                let root = PathBuf::from(format!("{letter}:\\"));
                push(
                    root.join(LIB_DIR_NAME),
                    format!("Engine Library on {letter}:"),
                    LocationKind::Directory,
                );
            }
        } else {
            let mut roots = vec![PathBuf::from("/Volumes")];
            if let Ok(user) = std::env::var("USER") {
                roots.push(PathBuf::from("/media").join(&user));
                roots.push(PathBuf::from("/run/media").join(&user));
            }
            for root in roots {
                let Ok(rd) = std::fs::read_dir(&root) else {
                    continue;
                };
                let mut vols: Vec<PathBuf> = rd.filter_map(|e| e.ok().map(|e| e.path())).collect();
                vols.sort();
                for v in vols {
                    let label = format!(
                        "Engine Library on {}",
                        v.file_name()
                            .map(|n| n.to_string_lossy())
                            .unwrap_or_default()
                    );
                    push(v.join(LIB_DIR_NAME), label, LocationKind::Directory);
                }
            }
        }
        found
    }

    fn read(&self, loc: &Location, opts: &ReadOptions) -> Result<Library, TruelibError> {
        reader::read(loc, opts)
    }

    fn files_touched(&self, _lib: &Library, loc: &Location) -> Vec<PathBuf> {
        let db = resolve_dirs(loc).db;
        let mut v = vec![db.clone()];
        for ext in ["m.db-wal", "m.db-shm", "m.db-journal"] {
            let side = db.with_file_name(ext);
            if side.exists() {
                v.push(side);
            }
        }
        v
    }

    fn write(
        &self,
        lib: &Library,
        loc: &Location,
        opts: &WriteOptions,
    ) -> Result<WriteReport, TruelibError> {
        writer::write(lib, loc, opts)
    }

    fn timing_frame(&self, codec: Codec) -> TimingFrame {
        let _ = codec;
        // Calibrated per codec by T26 through `truelib-timing`'s table; Gapless until then.
        TimingFrame::Gapless
    }
}
