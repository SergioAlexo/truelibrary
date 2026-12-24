//! rekordbox master.db (`rekordbox-db`) reader (T16) and experimental writer (T21).
//!
//! `master.db` is a SQLCipher 4 database. It is never opened in place: rb-exp (MIT, the
//! owner's crate) decrypts a **temporary copy** page by page, which is read with plain
//! rusqlite and deleted again. Committed frames of a sibling `-wal` are replayed into that copy
//! (read only; the writer still refuses a non-empty `-wal`). A plain SQLite file (tests, exports) is copied the same way.
//! Beat grids come from the track's `ANLZ0000.DAT` (`PQTZ`), see [`anlz`]. Format notes live
//! in `docs/formats/rekordbox.md` ("master.db").

use std::path::{Path, PathBuf};

use truelib_core::model::{FormatId, Library};
use truelib_core::{
    Capabilities, ColorSupport, CueKindTag, Format, GridSupport, Limit, Location, LocationKind,
    LoopSupport, ReadOptions, TruelibError, WriteMode, WriteOptions, WriteReport,
};

use crate::common::{HOT_CUE_COLORS, TRACK_COLORS};

pub mod anlz;
mod dbio;
mod read;
pub mod smart;
mod write;

/// Capabilities of the master.db format. Writing is experimental (`--experimental`), upsert
/// and replace only; beat grids are read from ANLZ files but not written, so the grid
/// capability is `None` for the transform layer.
static CAPS: Capabilities = Capabilities {
    read: true,
    write: true,
    hot_cues: 16,
    memory_cues: Limit::Unlimited,
    loops: LoopSupport::HotAndMemory {
        max_hot: 16,
        shares_slots: true,
    },
    cue_kinds: &[CueKindTag::Cue, CueKindTag::Loop],
    max_cue_name_len: None,
    process_names: &["rekordbox.exe", "rekordbox"],
    grid: GridSupport::None,
    cue_colors: ColorSupport::Palette(&HOT_CUE_COLORS),
    default_cue_colors: None,
    track_colors: ColorSupport::Palette(&TRACK_COLORS),
    cue_names: true,
    rating: true,
    play_count: true,
    folders: true,
    smart_playlists: true,
    writes_audio_files: false,
    requires_app_closed: true,
    write_modes: &[WriteMode::Upsert, WriteMode::Replace],
};

/// The `rekordbox-db` format.
#[derive(Debug, Default, Clone, Copy)]
pub struct RekordboxDb;

/// The `master.db` file a location points at (a directory means `<dir>/master.db`).
fn db_path(loc: &Location) -> PathBuf {
    if loc.kind == LocationKind::Directory || loc.path.is_dir() {
        loc.path.join("master.db")
    } else {
        loc.path.clone()
    }
}

impl Format for RekordboxDb {
    fn id(&self) -> FormatId {
        FormatId::REKORDBOX_DB
    }

    fn display_name(&self) -> &'static str {
        "rekordbox database (master.db)"
    }

    fn capabilities(&self) -> &Capabilities {
        &CAPS
    }

    fn detect(&self) -> Vec<Location> {
        // Existence check only; the file is not opened.
        rb_exp::rekordbox::default_db_path()
            .map(|p| vec![Location::file(p).with_label("rekordbox master.db (default)")])
            .unwrap_or_default()
    }

    fn read(&self, loc: &Location, opts: &ReadOptions) -> Result<Library, TruelibError> {
        read::read_db(&db_path(loc), opts)
    }

    fn files_touched(&self, _lib: &Library, loc: &Location) -> Vec<PathBuf> {
        let db = db_path(loc);
        let mut v = vec![db.clone()];
        v.extend(dbio::sidecars(&db).into_iter().filter(|p| p.is_file()));
        v
    }

    fn write(
        &self,
        lib: &Library,
        loc: &Location,
        opts: &WriteOptions,
    ) -> Result<WriteReport, TruelibError> {
        write::write_db(lib, loc, opts)
    }
}

/// `true` if `path` starts with the plain SQLite magic (not SQLCipher).
pub(crate) fn is_plain_sqlite(path: &Path) -> std::io::Result<bool> {
    use std::io::Read;
    let mut head = [0u8; 16];
    let n = std::fs::File::open(path)?.read(&mut head)?;
    Ok(n == 16 && &head == b"SQLite format 3\0")
}

/// The `rekordbox-db` format.
pub fn formats() -> Vec<Box<dyn truelib_core::Format>> {
    vec![Box::new(RekordboxDb)]
}
