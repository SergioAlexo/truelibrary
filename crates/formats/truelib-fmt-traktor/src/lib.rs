//! Native Instruments Traktor (`collection.nml`) format for TrueLibrary.
//!
//! One [`Format`] with ID `traktor`. It reads and writes the NML XML of Traktor 3 (`VERSION`
//! 19) and Traktor 4 (`VERSION` 20); other versions are read best-effort and never written.
//! The same reader handles exported playlist `.nml` files.
//!
//! - Positions are converted to the canonical timeline with `truelib-timing` when the audio
//!   file exists; paths go through `truelib_paths::traktor`.
//! - Everything the model has no field for (`AUDIO_ID`, loudness, stems, unknown attributes,
//!   `MUSICFOLDERS`, ...) is kept in `extras` under `traktor.*` and written back.
//! - `Upsert` and `Replace` edit the existing file in place and leave what they do not change
//!   exactly as Traktor wrote it. Traktor must be closed.
//!
//! See `docs/formats/traktor.md`. Owning task: T11.

#![warn(missing_docs)]

mod map;
mod read;
mod write;
mod xml;

use std::path::{Path, PathBuf};

use truelib_core::model::{Codec, FormatId, Library};
use truelib_core::{
    Capabilities, ColorSupport, CueKindTag, Format, GridSupport, Limit, Location, LoopSupport,
    ReadOptions, TimingFrame, TruelibError, WriteMode, WriteOptions, WriteReport,
};

pub use map::TRACK_COLORS;

/// The `traktor` capabilities.
pub static CAPABILITIES: Capabilities = Capabilities {
    read: true,
    write: true,
    hot_cues: 8,
    memory_cues: Limit::Unlimited,
    loops: LoopSupport::HotAndMemory {
        max_hot: 8,
        shares_slots: true,
    },
    cue_kinds: &[
        CueKindTag::Cue,
        CueKindTag::Loop,
        CueKindTag::Load,
        CueKindTag::FadeIn,
        CueKindTag::FadeOut,
    ],
    max_cue_name_len: None,
    process_names: &["Traktor.exe", "Traktor", "Traktor Pro 3", "Traktor Pro 4"],
    grid: GridSupport::Constant,
    cue_colors: ColorSupport::None,
    default_cue_colors: None,
    track_colors: ColorSupport::Palette(&map::TRACK_COLORS),
    cue_names: true,
    rating: true,
    play_count: true,
    folders: true,
    smart_playlists: false,
    writes_audio_files: false,
    requires_app_closed: true,
    write_modes: &[WriteMode::Create, WriteMode::Upsert, WriteMode::Replace],
};

/// The Traktor NML format.
#[derive(Debug, Clone, Copy, Default)]
pub struct Traktor;

/// The format list of this crate (one entry: `traktor`).
pub fn formats() -> Vec<Box<dyn Format>> {
    vec![Box::new(Traktor)]
}

/// Version numbers in a folder name, for newest-first ordering (`Traktor 3.11.1` -> `[3, 11, 1]`).
fn version_key(name: &str) -> Vec<u32> {
    name.split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .flat_map(|part| part.split('.'))
        .filter_map(|n| n.parse().ok())
        .collect()
}

/// Traktor installs under `<documents>/Native Instruments/Traktor <version>/collection.nml`,
/// newest version first. Only checks that the files exist.
pub fn detect_in(documents: &Path) -> Vec<Location> {
    let ni = documents.join("Native Instruments");
    let Ok(rd) = std::fs::read_dir(&ni) else {
        return Vec::new();
    };
    let mut found: Vec<(Vec<u32>, String, PathBuf)> = rd
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let nml = e.path().join("collection.nml");
            (name.starts_with("Traktor") && nml.is_file()).then(|| (version_key(&name), name, nml))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    found
        .into_iter()
        .map(|(_, name, nml)| Location::file(nml).with_label(name))
        .collect()
}

impl Format for Traktor {
    fn id(&self) -> FormatId {
        FormatId::TRAKTOR
    }

    fn display_name(&self) -> &'static str {
        "Traktor (collection.nml)"
    }

    fn capabilities(&self) -> &Capabilities {
        &CAPABILITIES
    }

    fn detect(&self) -> Vec<Location> {
        if !cfg!(any(windows, target_os = "macos")) {
            return Vec::new();
        }
        directories::UserDirs::new()
            .and_then(|u| u.document_dir().map(Path::to_path_buf))
            .map(|d| detect_in(&d))
            .unwrap_or_default()
    }

    fn read(&self, loc: &Location, opts: &ReadOptions) -> Result<Library, TruelibError> {
        let path = write::target_file(loc);
        if !path.is_file() {
            return Err(TruelibError::NotFound(format!(
                "Traktor collection {}",
                path.display()
            )));
        }
        let bytes = std::fs::read(&path)?;
        let text = String::from_utf8_lossy(&bytes);
        read::read_nml(&text, &path, opts)
    }

    fn files_touched(&self, _lib: &Library, loc: &Location) -> Vec<PathBuf> {
        vec![write::target_file(loc)]
    }

    fn write(
        &self,
        lib: &Library,
        loc: &Location,
        opts: &WriteOptions,
    ) -> Result<WriteReport, TruelibError> {
        let path = write::target_file(loc);
        write::write_nml(lib, &path, opts)
    }

    fn timing_frame(&self, codec: Codec) -> TimingFrame {
        truelib_timing::frame_for(
            &FormatId::TRAKTOR,
            &truelib_timing::AudioProbe::unknown(codec),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detect_lists_newest_version_first() {
        let tmp = tempfile::tempdir().unwrap();
        for v in [
            "Traktor 2.11.3",
            "Traktor 3.11.1",
            "Traktor 3.5.0",
            "Traktor 4.0.2",
            "Other",
        ] {
            let d = tmp.path().join("Native Instruments").join(v);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("collection.nml"), "").unwrap();
        }
        // A version folder without a collection is not listed.
        std::fs::create_dir_all(tmp.path().join("Native Instruments/Traktor 9.9")).unwrap();
        let labels: Vec<_> = detect_in(tmp.path())
            .into_iter()
            .filter_map(|l| l.label)
            .collect();
        assert_eq!(
            labels,
            [
                "Traktor 4.0.2",
                "Traktor 3.11.1",
                "Traktor 3.5.0",
                "Traktor 2.11.3"
            ]
        );
        assert!(detect_in(&tmp.path().join("nothing")).is_empty());
    }

    #[test]
    fn registry_shape() {
        let f = formats();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].id(), FormatId::TRAKTOR);
        assert!(f[0].capabilities().requires_app_closed);
    }
}
