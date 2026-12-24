//! rekordbox USB/device export (`rekordbox-usb`), for CDJ/XDJ players.
//!
//! Owning task: T22.
//!
//! **Read**: `PIONEER/rekordbox/export.pdb` (DeviceSQL) for tracks, tags and
//! the playlist tree, and `PIONEER/USBANLZ/**/ANLZ0000.DAT|.EXT` per track for the beat grid
//! (`PQTZ`) and the cues (`PCOB`, and `PCO2` with names and colours), see [`anlz`]. The
//! newer `exportLibrary.db` (OneLibrary, SQLCipher) holds the same library as `export.pdb`
//! and is not read separately.
//!
//! **Write**: the device format is written by `baken-export` (MIT), the engine under rb-exp
//! (the owner's crate). It takes a rekordbox `collection.xml`, so [`write`] builds one from
//! the model, including grid (`TEMPO`) and cues (`POSITION_MARK`), which baken turns into
//! rekordbox-style analysis files for tracks rekordbox never analysed. Safety: only a
//! directory the caller names is touched, a fixed/system drive is refused, rekordbox's own
//! library folders are refused, baken copies audio and analysis first and replaces
//! `export.pdb` atomically last, and the result is re-read to verify it. Format notes
//! live in `docs/formats/rekordbox.md` ("USB / device export").

use std::path::{Path, PathBuf};

use truelib_core::model::{FormatId, Library, Rgb};
use truelib_core::{
    Capabilities, ColorSupport, CueKindTag, Format, GridSupport, Limit, Location, LocationKind,
    LoopSupport, ReadOptions, TruelibError, WriteMode, WriteOptions, WriteReport,
};

use crate::common::TRACK_COLORS;

pub mod anlz;
pub(crate) mod pdb;
mod read;
mod write;

/// The fifteen hot cue colours of rekordbox's menu (as rekordbox shows them, i.e. the XML
/// values) that a device stores as a colour code. Green `(40, 226, 20)` is left out: the
/// device default (no colour) is green, so a green and a colourless cue cannot be told apart
/// on the stick. Table of codes and colours: baken-export `anlz/cues.rs` (MIT), measured
/// there from rekordbox 7 exports; the two light-blue/cyan entries are unconfirmed.
pub const USB_HOT_CUE_COLORS: [Rgb; 15] = [
    Rgb(48, 90, 255),
    Rgb(80, 180, 255),
    Rgb(0, 224, 255),
    Rgb(31, 163, 146),
    Rgb(16, 177, 118),
    Rgb(165, 225, 22),
    Rgb(180, 190, 4),
    Rgb(195, 175, 4),
    Rgb(224, 100, 27),
    Rgb(230, 40, 40),
    Rgb(255, 18, 123),
    Rgb(222, 68, 207),
    Rgb(180, 50, 255),
    Rgb(170, 114, 255),
    Rgb(100, 115, 255),
];

/// `(colour code stored on the stick, XML colour)` of the sixteen menu colours.
pub(crate) const HOT_CUE_CODES: [(u8, Rgb); 16] = [
    (0x01, Rgb(48, 90, 255)),
    (0x05, Rgb(80, 180, 255)),
    (0x09, Rgb(0, 224, 255)),
    (0x0e, Rgb(31, 163, 146)),
    (0x12, Rgb(16, 177, 118)),
    (0x16, Rgb(40, 226, 20)),
    (0x1a, Rgb(165, 225, 22)),
    (0x1e, Rgb(180, 190, 4)),
    (0x20, Rgb(195, 175, 4)),
    (0x26, Rgb(224, 100, 27)),
    (0x2a, Rgb(230, 40, 40)),
    (0x2d, Rgb(255, 18, 123)),
    (0x31, Rgb(222, 68, 207)),
    (0x38, Rgb(180, 50, 255)),
    (0x3c, Rgb(170, 114, 255)),
    (0x3e, Rgb(100, 115, 255)),
];

/// The XML colour of a hot cue's stored colour `code` (nearest code); `None` for code `0`
/// (no colour: a player shows green, a loop orange).
pub(crate) fn hot_cue_rgb(code: u8, _bytes: [u8; 3]) -> Option<Rgb> {
    if code == 0 {
        return None;
    }
    HOT_CUE_CODES
        .iter()
        .min_by_key(|(c, _)| (i32::from(*c) - i32::from(code)).abs())
        .map(|(_, rgb)| *rgb)
}

static CAPS: Capabilities = Capabilities {
    read: true,
    write: true,
    // Hot cues A-H; memory cues and loops without limit; hot loops share the slots.
    hot_cues: 8,
    memory_cues: Limit::Unlimited,
    loops: LoopSupport::HotAndMemory {
        max_hot: 8,
        shares_slots: true,
    },
    cue_kinds: &[CueKindTag::Cue, CueKindTag::Loop],
    max_cue_name_len: None,
    process_names: &["rekordbox.exe", "rekordbox"],
    grid: GridSupport::Variable,
    cue_colors: ColorSupport::Palette(&USB_HOT_CUE_COLORS),
    default_cue_colors: None,
    track_colors: ColorSupport::Palette(&TRACK_COLORS),
    cue_names: true,
    rating: true,
    play_count: true,
    folders: true,
    smart_playlists: false,
    // Audio is copied onto the stick.
    writes_audio_files: true,
    requires_app_closed: false,
    write_modes: &[WriteMode::Create, WriteMode::Upsert, WriteMode::Replace],
};

/// A located stick: the drive root (or folder) that contains `PIONEER`.
#[derive(Debug, Clone)]
pub(crate) struct Stick {
    /// The directory holding the library folder.
    pub root: PathBuf,
    /// `true` when the folder is the hidden `.PIONEER`.
    pub hidden: bool,
}

impl Stick {
    /// Finds the stick a location designates: the drive root, the `PIONEER` folder itself,
    /// `PIONEER/rekordbox` or `export.pdb`. `None` if there is no library there.
    pub(crate) fn find(loc: &Location) -> Option<Stick> {
        let mut p = loc.path.clone();
        if p.is_file() {
            p = p.parent()?.to_path_buf();
        }
        let lower = |q: &Path| {
            q.file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default()
        };
        // `.../PIONEER/rekordbox` or `.../PIONEER` itself
        let mut up = p.clone();
        if lower(&up) == "rekordbox" {
            up = up.parent()?.to_path_buf();
        }
        let name = lower(&up);
        if name == "pioneer" || name == ".pioneer" {
            return Some(Stick {
                root: up.parent()?.to_path_buf(),
                hidden: name == ".pioneer",
            });
        }
        [false, true].into_iter().find_map(|hidden| {
            let s = Stick {
                root: p.clone(),
                hidden,
            };
            s.pdb_path().is_file().then_some(s)
        })
    }

    pub(crate) fn folder_name(&self) -> &'static str {
        if self.hidden {
            ".PIONEER"
        } else {
            "PIONEER"
        }
    }

    pub(crate) fn pdb_path(&self) -> PathBuf {
        self.root
            .join(self.folder_name())
            .join("rekordbox")
            .join("export.pdb")
    }
}

/// The `rekordbox-usb` format.
#[derive(Debug, Default, Clone, Copy)]
pub struct RekordboxUsb;

impl RekordboxUsb {
    /// Removable drives that hold a rekordbox library (Windows `D:`-`Z:`, `/Volumes/*`,
    /// `/media/*/*`, `/run/media/*/*`). Existence checks only, nothing is opened.
    fn drives() -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = Vec::new();
        if cfg!(windows) {
            roots.extend(('D'..='Z').map(|c| PathBuf::from(format!("{c}:\\"))));
        } else {
            for base in ["/Volumes", "/media", "/run/media"] {
                if let Ok(rd) = std::fs::read_dir(base) {
                    for e in rd.flatten() {
                        roots.push(e.path());
                        // /media/<user>/<label>
                        if let Ok(rd2) = std::fs::read_dir(e.path()) {
                            roots.extend(rd2.flatten().map(|e2| e2.path()));
                        }
                    }
                }
            }
        }
        roots
            .into_iter()
            .filter(|r| {
                [".PIONEER", "PIONEER"]
                    .iter()
                    .any(|f| r.join(f).join("rekordbox").join("export.pdb").is_file())
            })
            .collect()
    }
}

impl Format for RekordboxUsb {
    fn id(&self) -> FormatId {
        FormatId::REKORDBOX_USB
    }

    fn display_name(&self) -> &'static str {
        "rekordbox USB export (CDJ/XDJ)"
    }

    fn capabilities(&self) -> &Capabilities {
        &CAPS
    }

    fn detect(&self) -> Vec<Location> {
        Self::drives()
            .into_iter()
            .map(|p| Location::drive(p).with_label("rekordbox USB export"))
            .collect()
    }

    fn read(&self, loc: &Location, opts: &ReadOptions) -> Result<Library, TruelibError> {
        let stick = Stick::find(loc).ok_or_else(|| {
            TruelibError::NotFound(format!(
                "no PIONEER/rekordbox/export.pdb under {}",
                loc.path.display()
            ))
        })?;
        read::read_stick(&stick, opts)
    }

    fn files_touched(&self, _lib: &Library, loc: &Location) -> Vec<PathBuf> {
        let stick = Stick::find(loc).unwrap_or(Stick {
            root: write::root_of(loc),
            hidden: false,
        });
        let rb = stick.root.join(stick.folder_name()).join("rekordbox");
        vec![
            rb.join("export.pdb"),
            rb.join("exportLibrary.db"),
            stick.root.join(stick.folder_name()).join("USBANLZ"),
        ]
    }

    fn write(
        &self,
        lib: &Library,
        loc: &Location,
        opts: &WriteOptions,
    ) -> Result<WriteReport, TruelibError> {
        write::write_stick(lib, loc, opts)
    }
}

/// `true` if `loc` is a drive/volume root or was declared as a drive.
pub(crate) fn is_root_like(loc: &Location, path: &Path) -> bool {
    loc.kind == LocationKind::Drive || path.parent().is_none()
}

/// The `rekordbox-usb` format.
pub fn formats() -> Vec<Box<dyn truelib_core::Format>> {
    vec![Box::new(RekordboxUsb)]
}
