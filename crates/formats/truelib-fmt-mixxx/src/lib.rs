//! Mixxx library format (`mixxxdb.sqlite`) for TrueLibrary.
//!
//! Clean-room implementation: the schema was learned from public documentation (see
//! `docs/formats/mixxx.md`), never from Mixxx source code. Mixxx is GPL-2+; nothing here is
//! derived from it.
//!
//! * Reads tracks, tags, key, rating, play count, colour, beat grid, hot cues, loops, main
//!   cue, intro/outro, playlists and crates.
//! * Writes a fresh database (`WriteMode::Create`, our own DDL) or upserts into an existing
//!   one of a supported schema version. Columns are discovered at run time, unknown columns
//!   and rows are left alone.
//! * The database is only ever read from a temporary copy.
//!
//! Owning task: T13.

#![warn(missing_docs)]

mod common;
#[cfg(test)]
mod panic_tests;
mod proto;
mod reader;
mod schema;
mod writer;

use std::path::PathBuf;

use truelib_core::{
    Capabilities, ColorSupport, CueKindTag, Format, GridSupport, Limit, Location, LoopSupport,
    ReadOptions, TimingFrame, TruelibError, WriteMode, WriteOptions, WriteReport,
};
use truelib_model::{Codec, FormatId, Library};

pub use schema::{CREATE_DB_VERSION, SUPPORTED_DB_VERSIONS};

/// What Mixxx can store. See `docs/formats/mixxx.md` for the reasoning behind each limit.
static CAPS: Capabilities = Capabilities {
    read: true,
    write: true,
    hot_cues: common::HOT_CUES,
    // The one "main cue" of a track; saved loops do not count.
    memory_cues: Limit::Max(1),
    loops: LoopSupport::HotAndMemory {
        max_hot: common::HOT_CUES,
        shares_slots: true,
    },
    cue_kinds: &[CueKindTag::Cue, CueKindTag::Loop],
    max_cue_name_len: None,
    process_names: &["mixxx.exe", "Mixxx", "mixxx"],
    grid: GridSupport::VariableNoBars,
    cue_colors: ColorSupport::Rgb,
    // `cues.color` is NOT NULL in real databases.
    default_cue_colors: Some((common::DEFAULT_CUE_COLOR, common::DEFAULT_CUE_COLOR)),
    track_colors: ColorSupport::Rgb,
    cue_names: true,
    rating: true,
    play_count: true,
    folders: false,
    smart_playlists: false,
    writes_audio_files: false,
    requires_app_closed: true,
    write_modes: &[WriteMode::Create, WriteMode::Upsert, WriteMode::Replace],
};

/// The Mixxx format.
#[derive(Debug, Default, Clone, Copy)]
pub struct Mixxx;

impl Mixxx {
    /// Candidate database paths on this machine (not checked for existence).
    fn candidates() -> Vec<(PathBuf, &'static str)> {
        let mut v = Vec::new();
        let env = |k: &str| {
            std::env::var_os(k)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        };
        if let Some(local) = env("LOCALAPPDATA") {
            v.push((
                local.join("Mixxx").join("mixxxdb.sqlite"),
                "Mixxx (Windows)",
            ));
        }
        if let Some(home) = env("HOME").or_else(|| env("USERPROFILE")) {
            v.push((
                home.join("Library/Containers/org.mixxx.mixxx/Data/Library/Application Support/Mixxx/mixxxdb.sqlite"),
                "Mixxx (macOS, sandboxed)",
            ));
            v.push((
                home.join("Library/Application Support/Mixxx/mixxxdb.sqlite"),
                "Mixxx (macOS)",
            ));
            v.push((home.join(".mixxx/mixxxdb.sqlite"), "Mixxx (Linux)"));
        }
        v
    }
}

impl Format for Mixxx {
    fn id(&self) -> FormatId {
        FormatId::MIXXX
    }

    fn display_name(&self) -> &'static str {
        "Mixxx"
    }

    fn capabilities(&self) -> &Capabilities {
        &CAPS
    }

    fn detect(&self) -> Vec<Location> {
        Mixxx::candidates()
            .into_iter()
            .filter(|(p, _)| p.exists())
            .map(|(p, label)| Location::file(p).with_label(label))
            .collect()
    }

    fn read(&self, loc: &Location, opts: &ReadOptions) -> Result<Library, TruelibError> {
        reader::read(loc, opts)
    }

    fn files_touched(&self, _lib: &Library, loc: &Location) -> Vec<PathBuf> {
        let mut v = vec![loc.path.clone()];
        for s in ["-wal", "-shm"] {
            let mut p = loc.path.as_os_str().to_owned();
            p.push(s);
            let p = PathBuf::from(p);
            if p.exists() {
                v.push(p);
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
        let mut report = writer::write(lib, &loc.path, opts)?;
        if !opts.dry_run && opts.mode == WriteMode::Create {
            report.notes.push(
                "Created a new Mixxx database from TrueLibrary's own schema; it has not been \
                 verified against every Mixxx version. Prefer upserting into a database Mixxx \
                 created."
                    .into(),
            );
        }
        Ok(report)
    }

    fn timing_frame(&self, codec: Codec) -> TimingFrame {
        truelib_timing::frame_for(
            &FormatId::MIXXX,
            &truelib_timing::AudioProbe::unknown(codec),
        )
    }
}

/// Formats provided by this crate.
pub fn formats() -> Vec<Box<dyn Format>> {
    vec![Box::new(Mixxx)]
}
