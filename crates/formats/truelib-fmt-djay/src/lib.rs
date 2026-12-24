//! Algoriddim djay Pro library format (`djay`) for TrueLibrary.
//!
//! Status (T17 research spike, see `docs/formats/djay.md`):
//!
//! - **Write** goes through djay's own import route: TrueLibrary writes a rekordbox XML file
//!   (delegating to the `rekordbox-xml` writer) and the user adds it in djay under
//!   *External apps → rekordbox*. djay's `MediaLibrary.db` is never written.
//!   [`IMPORT_INSTRUCTIONS`] is the message to show the user.
//! - **Read** of `MediaLibrary.db` (YapDatabase on SQLite, TSAF blobs) is an experimental
//!   prototype behind the cargo feature `djay-experimental`. Without the feature,
//!   [`Format::read`] returns an error.
//! - [`tsaf`] is a standalone codec for djay's TSAF object archive.
//!
//! Still blocked on a real djay library (HUMAN H2/H4): the reader stays experimental, the
//! capabilities stay conservative, and the `djay` timing frame stays `Gapless` (T26). See
//! `docs/formats/djay.md`, section "Status of T23".
//!
//! Owning tasks: T17 (research, prototype), T23 (adapter).

#![warn(missing_docs)]

use std::path::{Path, PathBuf};

use truelib_core::model::{Codec, FormatId, Library};
use truelib_core::{
    Capabilities, ColorSupport, CueKindTag, Format, GridSupport, Limit, Location, LoopSupport,
    LossKind, ReadOptions, TimingFrame, TruelibError, WriteMode, WriteOptions, WriteReport,
};

pub mod tsaf;

#[cfg(feature = "djay-experimental")]
pub mod reader;

/// File name of djay's library database.
pub const DB_FILE: &str = "MediaLibrary.db";

/// The format ID of the writer this format delegates to.
pub const DELEGATE_FORMAT: FormatId = FormatId::REKORDBOX_XML;

/// What the user must do after `truelib convert --to djay=<file>.xml`.
pub const IMPORT_INSTRUCTIONS: &str = "djay Pro reads this file as a rekordbox library: in \
djay Pro 5.4 or later open the sidebar, click External apps, choose rekordbox, press \
Configure and point it at the written XML file. djay imports playlists, hot cues and loops; \
it re-analyses beat grids itself. Nothing in djay's own MediaLibrary.db was changed.";

/// Capabilities of the `djay` format: what survives the rekordbox-XML import route into djay
/// (8 pads, cues and pad loops with names). Claims are conservative until the HUMAN H4
/// real-app check confirms more (memory cues, colours, folders, ratings).
pub static CAPABILITIES: Capabilities = Capabilities {
    read: cfg!(feature = "djay-experimental"),
    write: true,
    hot_cues: 8,
    memory_cues: Limit::None,
    loops: LoopSupport::HotAndMemory {
        max_hot: 8,
        shares_slots: true,
    },
    cue_kinds: &[CueKindTag::Cue, CueKindTag::Loop],
    max_cue_name_len: None,
    process_names: &["djayApp.exe", "djay Pro", "djay Pro AI", "djay"],
    grid: GridSupport::None,
    cue_colors: ColorSupport::None,
    default_cue_colors: None,
    track_colors: ColorSupport::None,
    cue_names: true,
    rating: false,
    play_count: false,
    folders: false,
    smart_playlists: false,
    writes_audio_files: false,
    requires_app_closed: false,
    write_modes: &[WriteMode::Create],
};

/// The djay Pro format.
#[derive(Debug, Default, Clone, Copy)]
pub struct Djay;

/// Default `MediaLibrary.db` candidates for a home directory (current djay Pro 5 layout,
/// then djay Pro 2 on macOS).
pub fn default_db_candidates(home: &Path) -> Vec<PathBuf> {
    let music = home.join("Music");
    vec![
        // macOS, djay Pro 3/4/5 ("djay Pro AI")
        music
            .join("djay")
            .join("djay Media Library.djayMediaLibrary")
            .join("MediaLibrary.db"),
        // Windows, djay Pro 5 (Microsoft Store)
        music
            .join("djay")
            .join("djay Media Library")
            .join("MediaLibrary.db"),
        // macOS, djay Pro 2 (NSKeyedArchiver blobs, not TSAF: not readable by this crate)
        music
            .join("djay Pro 2")
            .join("djay Media Library.djayMediaLibrary")
            .join("MediaLibrary.db"),
    ]
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

/// True if `path` is (or is inside) djay's own library, which TrueLibrary must not write.
fn is_djay_library(path: &Path) -> bool {
    path.components().any(|c| {
        let s = c.as_os_str().to_string_lossy().to_ascii_lowercase();
        s.ends_with(".djaymedialibrary") || s == "djay media library"
    }) || path.file_name().is_some_and(|n| {
        let n = n.to_string_lossy().to_ascii_lowercase();
        n == DB_FILE.to_ascii_lowercase()
            || n.starts_with(&format!("{}-", DB_FILE.to_ascii_lowercase()))
            || n.ends_with(".djaymetadata")
    })
}

/// True if the directory that would receive the file already holds a djay database.
fn parent_holds_djay_db(path: &Path) -> bool {
    path.parent()
        .filter(|d| !d.as_os_str().is_empty())
        .is_some_and(|d| d.join(DB_FILE).exists())
}

fn delegate() -> Option<Box<dyn Format>> {
    truelib_fmt_rekordbox::xml::formats()
        .into_iter()
        .find(|f| f.id() == DELEGATE_FORMAT)
}

fn check_write_target(loc: &Location, opts: &WriteOptions) -> Result<(), TruelibError> {
    if opts.mode != WriteMode::Create {
        return Err(TruelibError::Other(format!(
            "djay: only --mode create is supported (djay imports a rekordbox XML file; \
             TrueLibrary never edits djay's MediaLibrary.db), got {:?}",
            opts.mode
        )));
    }
    if is_djay_library(&loc.path) {
        return Err(TruelibError::Other(format!(
            "djay: refusing to write into djay's own library ({}). Give an XML file path \
             instead, e.g. --to djay=~/Music/truelib-for-djay.xml",
            loc.path.display()
        )));
    }
    if parent_holds_djay_db(&loc.path) {
        return Err(TruelibError::Other(format!(
            "djay: refusing to write next to a {DB_FILE} ({}). Choose a folder that is not \
             part of djay's library, e.g. ~/Music/truelib-for-djay.xml",
            loc.path.display()
        )));
    }
    let is_xml = loc
        .path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("xml"));
    if !is_xml {
        return Err(TruelibError::Other(format!(
            "djay: the write target must be an .xml file (djay imports it as a rekordbox \
             library), got {}",
            loc.path.display()
        )));
    }
    Ok(())
}

impl Format for Djay {
    fn id(&self) -> FormatId {
        FormatId::DJAY
    }

    fn display_name(&self) -> &'static str {
        "djay Pro (via rekordbox XML import)"
    }

    fn capabilities(&self) -> &Capabilities {
        &CAPABILITIES
    }

    fn detect(&self) -> Vec<Location> {
        let Some(home) = home_dir() else {
            return Vec::new();
        };
        default_db_candidates(&home)
            .into_iter()
            .filter(|p| p.is_file())
            .map(|p| Location::file(p).with_label("djay Pro media library"))
            .collect()
    }

    fn read(&self, loc: &Location, opts: &ReadOptions) -> Result<Library, TruelibError> {
        #[cfg(feature = "djay-experimental")]
        {
            reader::read_library(loc, opts)
        }
        #[cfg(not(feature = "djay-experimental"))]
        {
            let _ = (loc, opts);
            Err(TruelibError::Other(
                "djay: reading MediaLibrary.db is experimental; rebuild with the cargo \
                 feature `djay-experimental`"
                    .into(),
            ))
        }
    }

    fn files_touched(&self, _lib: &Library, loc: &Location) -> Vec<PathBuf> {
        vec![loc.path.clone()]
    }

    fn write(
        &self,
        lib: &Library,
        loc: &Location,
        opts: &WriteOptions,
    ) -> Result<WriteReport, TruelibError> {
        check_write_target(loc, opts)?;
        let Some(xml) = delegate() else {
            return Err(TruelibError::Other(
                "djay: writing needs the rekordbox-xml writer, which is not available in this \
                 build yet (T10)"
                    .into(),
            ));
        };
        let target = Location::file(loc.path.clone());

        // djay re-analyses beat grids itself and does not import them, so none are written.
        // (The brief's "no grid" expectation; a stray grid in the XML could only confuse.)
        let mut prepared;
        let mut lib = lib;
        let with_grid: Vec<_> = lib.tracks.iter().filter(|t| t.grid.is_some()).collect();
        let grid_losses: Vec<_> = with_grid.iter().map(|t| t.id).collect();
        if !grid_losses.is_empty() {
            prepared = lib.clone();
            for t in &mut prepared.tracks {
                t.grid = None;
            }
            lib = &prepared;
        }

        let mut report = xml.write(lib, &target, opts)?;
        for id in grid_losses {
            report.push_loss(
                Some(id),
                None,
                LossKind::FieldUnsupported("grid".into()),
                "djay does not import beat grids from rekordbox XML and analyses them itself",
            );
        }
        // The delegate's notes explain the rekordbox import; the user is going to djay.
        report.notes = vec![
            IMPORT_INSTRUCTIONS.to_owned(),
            "Cue and loop times are written with rekordbox's timing frame; djay's own frame \
             is not calibrated yet (T26). After importing, check one MP3 and one FLAC: cues \
             that sit a few tens of milliseconds off point to the MP3 encoder delay."
                .to_owned(),
        ];
        // The file is rekordbox XML, which djay's own reader cannot re-read.
        report.verify_format = Some(xml.id());
        Ok(report)
    }

    fn timing_frame(&self, codec: Codec) -> TimingFrame {
        // The XML route uses rekordbox's frame; djay's own positions are unverified (T26).
        delegate()
            .map(|d| d.timing_frame(codec))
            .unwrap_or(TimingFrame::Gapless)
    }
}

/// Formats provided by this crate: `djay`.
pub fn formats() -> Vec<Box<dyn Format>> {
    vec![Box::new(Djay)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_entry() {
        let f = formats();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].id(), FormatId::DJAY);
        let caps = f[0].capabilities();
        assert!(caps.write);
        assert_eq!(caps.read, cfg!(feature = "djay-experimental"));
        assert_eq!(caps.write_modes, &[WriteMode::Create]);
    }

    #[test]
    fn refuses_djay_library_and_non_xml_targets() {
        let opts = WriteOptions::default();
        let lib = Library::default();
        for p in [
            "/Users/me/Music/djay/djay Media Library.djayMediaLibrary/MediaLibrary.db",
            "C:/Users/me/Music/djay/djay Media Library/out.xml",
            "/tmp/MediaLibrary.db",
            "/tmp/out.nml",
        ] {
            let e = Djay.write(&lib, &Location::file(p), &opts).unwrap_err();
            assert!(e.to_string().starts_with("djay: "), "{p}: {e}");
        }
        let upsert = WriteOptions {
            mode: WriteMode::Upsert,
            ..WriteOptions::default()
        };
        let e = Djay
            .write(&lib, &Location::file("/tmp/out.xml"), &upsert)
            .unwrap_err();
        assert!(e.to_string().contains("--mode create"));
    }

    #[test]
    fn xml_target_delegates_or_explains() {
        let lib = Library::default();
        let r = Djay.write(
            &lib,
            &Location::file("/nonexistent-dir/out.xml"),
            &WriteOptions {
                dry_run: true,
                ..WriteOptions::default()
            },
        );
        if delegate().is_none() {
            assert!(r.unwrap_err().to_string().contains("rekordbox-xml"));
        }
    }

    #[test]
    fn candidates_cover_both_layouts() {
        let c = default_db_candidates(Path::new("/home/x"));
        assert!(c[0].ends_with("djay/djay Media Library.djayMediaLibrary/MediaLibrary.db"));
        assert!(c[1].ends_with("djay/djay Media Library/MediaLibrary.db"));
        assert!(c.iter().all(|p| is_djay_library(p)));
    }

    #[cfg(not(feature = "djay-experimental"))]
    #[test]
    fn read_without_feature_explains() {
        let e = Djay
            .read(&Location::file("x.db"), &ReadOptions::default())
            .unwrap_err();
        assert!(e.to_string().contains("djay-experimental"));
    }
}
