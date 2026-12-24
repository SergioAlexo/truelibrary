//! rekordbox XML (`rekordbox-xml`) reader and writer.
//!
//! Owning task: T10. The file is parsed into a small order-preserving tree (`dom`), which
//! the reader maps to the canonical model and the writer builds or edits (upsert keeps every
//! attribute and element the model has no field for). Format notes live in
//! `docs/formats/rekordbox.md`.

use std::path::PathBuf;

use truelib_core::model::{FormatId, Library};
use truelib_core::{
    Capabilities, ColorSupport, CueKindTag, Format, GridSupport, Limit, Location, LoopSupport,
    ReadOptions, TruelibError, WriteMode, WriteOptions, WriteReport,
};

use crate::common::{HOT_CUE_COLORS, TRACK_COLORS};

mod dom;
mod read;
mod write;

/// Capabilities of the XML export/import format.
static CAPS: Capabilities = Capabilities {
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
    process_names: &["rekordbox.exe", "rekordbox"],
    grid: GridSupport::Variable,
    cue_colors: ColorSupport::Palette(&HOT_CUE_COLORS),
    default_cue_colors: None,
    track_colors: ColorSupport::Palette(&TRACK_COLORS),
    cue_names: true,
    rating: true,
    play_count: true,
    folders: true,
    smart_playlists: false,
    writes_audio_files: false,
    requires_app_closed: false,
    write_modes: &[WriteMode::Create, WriteMode::Upsert, WriteMode::Replace],
};

/// The `rekordbox-xml` format.
#[derive(Debug, Default, Clone, Copy)]
pub struct RekordboxXml;

impl RekordboxXml {
    /// Where rekordbox's own "Imported Library" XML usually lives on this machine.
    fn default_paths() -> Vec<PathBuf> {
        let mut homes = Vec::new();
        for var in ["USERPROFILE", "HOME"] {
            if let Some(h) = std::env::var_os(var).filter(|h| !h.is_empty()) {
                let h = PathBuf::from(h);
                if !homes.contains(&h) {
                    homes.push(h);
                }
            }
        }
        homes
            .into_iter()
            .map(|h| h.join("Documents").join("rekordbox").join("rekordbox.xml"))
            .collect()
    }
}

impl Format for RekordboxXml {
    fn id(&self) -> FormatId {
        FormatId::REKORDBOX_XML
    }

    fn display_name(&self) -> &'static str {
        "rekordbox XML"
    }

    fn capabilities(&self) -> &Capabilities {
        &CAPS
    }

    fn detect(&self) -> Vec<Location> {
        Self::default_paths()
            .into_iter()
            .filter(|p| p.is_file())
            .map(|p| Location::file(p).with_label("rekordbox XML (default)"))
            .collect()
    }

    fn read(&self, loc: &Location, opts: &ReadOptions) -> Result<Library, TruelibError> {
        let path = write::target_path(loc);
        if !path.is_file() {
            return Err(TruelibError::NotFound(format!(
                "rekordbox XML file {}",
                path.display()
            )));
        }
        let bytes = std::fs::read(&path)?;
        let text = String::from_utf8_lossy(&bytes);
        read::read_text(&text, &path, opts)
    }

    fn files_touched(&self, _lib: &Library, loc: &Location) -> Vec<PathBuf> {
        vec![write::target_path(loc)]
    }

    fn write(
        &self,
        lib: &Library,
        loc: &Location,
        opts: &WriteOptions,
    ) -> Result<WriteReport, TruelibError> {
        write::write_library(lib, loc, opts)
    }
}

/// The `rekordbox-xml` format.
pub fn formats() -> Vec<Box<dyn truelib_core::Format>> {
    vec![Box::new(RekordboxXml)]
}
