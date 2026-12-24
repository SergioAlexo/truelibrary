//! Hercules DJUCED library format (`djuced`) for TrueLibrary.
//!
//! Status (T18 research spike, see `docs/formats/djuced.md`): the schema of DJUCED's own
//! `DJUCED.db` is **not publicly documented**, so this crate never touches it. Instead it uses
//! DJUCED's official exchange route, rekordbox XML:
//!
//! - **Write**: a rekordbox XML file (delegating to the `rekordbox-xml` writer) that the user
//!   opens in DJUCED 6.3.2+ (Rekordbox.xml category, right-click a playlist, Import).
//! - **Read**: a rekordbox XML file exported by DJUCED PRO/PRO+ (gear next to All Songs) is read
//!   by the `rekordbox-xml` reader, so `truelib convert --from rekordbox-xml=<file>` already
//!   covers it; `djuced` reads the same file itself (sniffing the `DJ_PLAYLISTS` root) and tags
//!   the library as coming from `djuced`. Reading `DJUCED.db` directly is not implemented and
//!   blocked on a real fixture (HUMAN H2).
//!
//! Owning tasks: T18 (research, skeleton), T24 (adapter).

#![warn(missing_docs)]

use std::path::{Path, PathBuf};

use truelib_core::model::{Codec, FormatId, Library};
use truelib_core::{
    Capabilities, ColorSupport, CueKindTag, Format, GridSupport, Limit, Location, LoopSupport,
    ReadOptions, TimingFrame, TruelibError, WriteMode, WriteOptions, WriteReport,
};

/// File name of DJUCED's library database (never read or written by this crate).
pub const DB_FILE: &str = "DJUCED.db";

/// The format ID of the reader/writer this format delegates to.
pub const DELEGATE_FORMAT: FormatId = FormatId::REKORDBOX_XML;

/// What the user must do after `truelib convert --to djuced=<file>.xml`.
pub const IMPORT_INSTRUCTIONS: &str = "DJUCED 6.3.2 or later reads this file as a rekordbox \
library: in DJUCED Settings > Browser enable the rekordbox XML option, open the Rekordbox.xml \
category, choose Import from rekordbox and pick the written XML file, then right-click a \
playlist and choose Import (or right-click tracks to import them into All Songs). Nothing in \
DJUCED's own DJUCED.db was changed.";

/// Capabilities of `djuced`: what the rekordbox-XML route carries into DJUCED (hot cues, loops,
/// playlists; the Hercules announcement also lists tags and beat grids). Claims are
/// conservative until the HUMAN H4 check confirms more.
pub static CAPABILITIES: Capabilities = Capabilities {
    read: true,
    write: true,
    hot_cues: 8,
    memory_cues: Limit::None,
    loops: LoopSupport::HotAndMemory {
        max_hot: 8,
        shares_slots: true,
    },
    cue_kinds: &[CueKindTag::Cue, CueKindTag::Loop],
    max_cue_name_len: None,
    process_names: &["DJUCED.exe", "DJUCED"],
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

/// The DJUCED format.
#[derive(Debug, Default, Clone, Copy)]
pub struct Djuced;

/// Default `DJUCED.db` candidates for a home directory (`Documents/DJUCED/DJUCED.db`).
pub fn default_db_candidates(home: &Path) -> Vec<PathBuf> {
    vec![home.join("Documents").join("DJUCED").join(DB_FILE)]
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

/// True if `path` is (or is inside) DJUCED's own library folder, which must not be written.
fn is_djuced_library(path: &Path) -> bool {
    let name_hit = path
        .file_name()
        .is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().ends_with(".db"))
        && path
            .components()
            .any(|c| c.as_os_str().eq_ignore_ascii_case("DJUCED"));
    name_hit
        || path
            .file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case(DB_FILE))
}

/// What a path to read looks like.
#[derive(Debug, PartialEq, Eq)]
enum Sniffed {
    /// XML with a `DJ_PLAYLISTS` root (rekordbox XML, as exported by DJUCED PRO/PRO+).
    RekordboxXml,
    /// A SQLite file or a file named like DJUCED's database.
    Database,
    /// Anything else (or unreadable).
    Unknown,
}

/// Looks at the file name and the first bytes only; never opens a database.
fn sniff(path: &Path) -> Sniffed {
    use std::io::Read;
    let mut head = Vec::new();
    if let Ok(f) = std::fs::File::open(path) {
        let _ = f.take(8192).read_to_end(&mut head);
    }
    if head.starts_with(b"SQLite format 3\0") {
        return Sniffed::Database;
    }
    let text = String::from_utf8_lossy(&head);
    if text.contains("<DJ_PLAYLISTS") {
        return Sniffed::RekordboxXml;
    }
    if is_djuced_library(path) {
        return Sniffed::Database;
    }
    Sniffed::Unknown
}

fn delegate() -> Option<Box<dyn Format>> {
    truelib_fmt_rekordbox::xml::formats()
        .into_iter()
        .find(|f| f.id() == DELEGATE_FORMAT)
}

fn check_write_target(loc: &Location, opts: &WriteOptions) -> Result<(), TruelibError> {
    if opts.mode != WriteMode::Create {
        return Err(TruelibError::Other(format!(
            "djuced: only --mode create is supported (DJUCED imports a rekordbox XML file; \
             TrueLibrary never edits DJUCED.db), got {:?}",
            opts.mode
        )));
    }
    if is_djuced_library(&loc.path) {
        return Err(TruelibError::Other(format!(
            "djuced: refusing to write into DJUCED's own library ({}). Give an XML file path \
             instead, e.g. --to djuced=~/Documents/truelib-for-djuced.xml",
            loc.path.display()
        )));
    }
    let is_xml = loc
        .path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("xml"));
    if !is_xml {
        return Err(TruelibError::Other(format!(
            "djuced: the write target must be an .xml file (DJUCED imports it as a rekordbox \
             library), got {}",
            loc.path.display()
        )));
    }
    Ok(())
}

impl Format for Djuced {
    fn id(&self) -> FormatId {
        FormatId::DJUCED
    }

    fn display_name(&self) -> &'static str {
        "Hercules DJUCED (via rekordbox XML import)"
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
            .map(|p| Location::file(p).with_label("DJUCED library"))
            .collect()
    }

    fn read(&self, loc: &Location, opts: &ReadOptions) -> Result<Library, TruelibError> {
        match sniff(&loc.path) {
            Sniffed::RekordboxXml => {
                let Some(xml) = delegate() else {
                    return Err(TruelibError::Other(
                        "djuced: reading needs the rekordbox-xml reader, which is not \
                         available in this build"
                            .into(),
                    ));
                };
                let mut lib = xml.read(&Location::file(loc.path.clone()), opts)?;
                lib.source.format = Some(FormatId::DJUCED);
                Ok(lib)
            }
            Sniffed::Database => Err(TruelibError::Other(format!(
                "djuced: reading DJUCED.db is not supported ({}): its schema is not publicly \
                 documented. In DJUCED PRO/PRO+ export the library as rekordbox XML (gear next \
                 to All Songs) and read that with `--from djuced=<file.xml>` (or \
                 `--from rekordbox-xml=<file.xml>`)",
                loc.path.display()
            ))),
            Sniffed::Unknown => Err(TruelibError::Other(format!(
                "djuced: {} is not a rekordbox XML export (no <DJ_PLAYLISTS> root). Export \
                 the library from DJUCED PRO/PRO+ as rekordbox XML and pass that file",
                loc.path.display()
            ))),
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
                "djuced: writing needs the rekordbox-xml writer, which is not available in \
                 this build"
                    .into(),
            ));
        };
        let target = Location::file(loc.path.clone());
        let mut report = xml.write(lib, &target, opts)?;
        report.notes.push(IMPORT_INSTRUCTIONS.to_string());
        // The file is rekordbox XML, so verify by reading it as that.
        report.verify_format = Some(xml.id());
        Ok(report)
    }

    fn timing_frame(&self, codec: Codec) -> TimingFrame {
        // The XML route uses rekordbox's frame; DJUCED's own positions are unverified (T26).
        delegate()
            .map(|d| d.timing_frame(codec))
            .unwrap_or(TimingFrame::Gapless)
    }
}

/// Formats provided by this crate: `djuced`.
pub fn formats() -> Vec<Box<dyn Format>> {
    vec![Box::new(Djuced)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_entry() {
        let f = formats();
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].id(), FormatId::DJUCED);
        let caps = f[0].capabilities();
        assert!(caps.write && caps.read);
        assert_eq!(caps.write_modes, &[WriteMode::Create]);
    }

    #[test]
    fn refuses_own_library_and_non_xml_targets() {
        let opts = WriteOptions::default();
        let lib = Library::default();
        for p in [
            "/home/me/Documents/DJUCED/DJUCED.db",
            "C:/Users/me/Documents/DJUCED/backup/DJUCED_back_2026_May_01.db",
            "/tmp/DJUCED.db",
            "/tmp/out.nml",
        ] {
            let e = Djuced.write(&lib, &Location::file(p), &opts).unwrap_err();
            assert!(e.to_string().starts_with("djuced: "), "{p}: {e}");
        }
        let upsert = WriteOptions {
            mode: WriteMode::Upsert,
            ..WriteOptions::default()
        };
        let e = Djuced
            .write(&lib, &Location::file("/tmp/out.xml"), &upsert)
            .unwrap_err();
        assert!(e.to_string().contains("--mode create"));
    }

    #[test]
    fn write_to_xml_adds_import_note() {
        let dir = std::env::temp_dir().join(format!("truelib-djuced-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("out.xml");
        let r = Djuced
            .write(
                &Library::default(),
                &Location::file(&out),
                &WriteOptions::default(),
            )
            .unwrap();
        assert!(r.notes.iter().any(|n| n.contains("Rekordbox.xml")));
        assert!(out.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_db_explains_alternative() {
        let e = Djuced
            .read(&Location::file("DJUCED.db"), &ReadOptions::default())
            .unwrap_err();
        assert!(e.to_string().contains("rekordbox"));
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("lib.bin");
        std::fs::write(&fake, b"SQLite format 3\0rest").unwrap();
        let e = Djuced
            .read(&Location::file(&fake), &ReadOptions::default())
            .unwrap_err();
        assert!(e.to_string().contains("not supported"), "{e}");
        let txt = dir.path().join("x.txt");
        std::fs::write(&txt, b"hello").unwrap();
        let e = Djuced
            .read(&Location::file(&txt), &ReadOptions::default())
            .unwrap_err();
        assert!(e.to_string().contains("DJ_PLAYLISTS"), "{e}");
    }

    #[test]
    fn candidates() {
        let c = default_db_candidates(Path::new("/home/x"));
        assert!(c[0].ends_with("Documents/DJUCED/DJUCED.db"));
        assert!(c.iter().all(|p| is_djuced_library(p)));
    }
}
