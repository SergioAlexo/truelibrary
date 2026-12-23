//! Reader for `PIONEER/rekordbox/export.pdb` (DeviceSQL).
//!
//! Layout (public knowledge: Deep-Symmetry's "rekordbox export analysis" write-up, plus
//! the MIT-licensed `baken-export` row layouts it was cross-checked against): a 4096-byte
//! page file. The file header lists the tables (`u32` count at `0x08`, then 16-byte
//! pointers from `0x1c`: type, empty candidate, first page, last page). Each data page has
//! a 40-byte header, rows growing up from `0x28` and a row directory growing down from the
//! end in groups of 16 (`u16` presence bits at `base - 4`, row offsets from `base - 6`,
//! `base = 4096 - 36 * group`). Rows a player deleted keep their bytes but lose their
//! presence bit, so only live rows are returned. Strings are DeviceSQL strings.
//!
//! Everything is read defensively: a damaged page or row is skipped, never a panic.

use std::collections::HashMap;

use baken_export::pdb::string::decode;

const PAGE: usize = 4096;
const HEAP: usize = 0x28;

pub(crate) const T_TRACKS: u32 = 0;
pub(crate) const T_GENRES: u32 = 1;
pub(crate) const T_ARTISTS: u32 = 2;
pub(crate) const T_ALBUMS: u32 = 3;
pub(crate) const T_LABELS: u32 = 4;
pub(crate) const T_KEYS: u32 = 5;
pub(crate) const T_PLAYLISTS: u32 = 7;
pub(crate) const T_ENTRIES: u32 = 8;

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

/// One live row of `table`, following the page chain from the file header. Pages outside
/// the file end the walk; a repeated page (a cycle) too.
fn live_rows(pdb: &[u8], table: u32) -> Vec<&[u8]> {
    let mut rows = Vec::new();
    let Some(tables) = u32_at(pdb, 0x08) else {
        return rows;
    };
    let Some((first, last)) = (0..(tables as usize).min(64)).find_map(|i| {
        let o = 0x1c + 16 * i;
        (u32_at(pdb, o)? == table).then(|| Some((u32_at(pdb, o + 8)?, u32_at(pdb, o + 12)?)))?
    }) else {
        return rows;
    };
    let mut index = first as usize;
    let mut seen = std::collections::HashSet::new();
    while seen.insert(index) {
        let Some(page) = index
            .checked_mul(PAGE)
            .and_then(|s| pdb.get(s..s.checked_add(PAGE)?))
        else {
            break;
        };
        // Bit 0x40 of byte 0x1b marks an index page; data pages of other tables are skipped.
        if page[0x1b] & 0x40 == 0 && u32_at(page, 0x08) == Some(table) {
            let n = usize::from(u16_at(page, 0x18).unwrap_or(0) & 0x1fff);
            for r in 0..n {
                let Some(base) = PAGE.checked_sub((r / 16) * 36) else {
                    break;
                };
                let present = base
                    .checked_sub(4)
                    .and_then(|a| u16_at(page, a))
                    .is_some_and(|bits| bits >> (r % 16) & 1 == 1);
                if !present {
                    continue;
                }
                let off = base
                    .checked_sub(6 + 2 * (r % 16))
                    .and_then(|a| u16_at(page, a));
                if let Some(row) = off.and_then(|o| page.get(HEAP + usize::from(o)..)) {
                    rows.push(row);
                }
            }
        }
        if index == last as usize {
            break;
        }
        match u32_at(page, 0x0c) {
            Some(next) => index = next as usize,
            None => break,
        }
    }
    rows
}

/// A `tracks` row (subtype `0x24`).
#[derive(Debug, Clone, Default)]
#[allow(dead_code)] // native columns kept for completeness
pub(crate) struct TrackRow {
    pub id: u32,
    pub sample_rate: u32,
    pub composer_id: u32,
    pub file_size: u32,
    pub master_content_id: u32,
    pub key_id: u32,
    pub label_id: u32,
    pub remixer_id: u32,
    pub bitrate: u32,
    pub track_number: u32,
    /// BPM times 100.
    pub tempo: u32,
    pub genre_id: u32,
    pub album_id: u32,
    pub artist_id: u32,
    pub disc_number: u16,
    pub play_count: u16,
    pub year: u16,
    pub sample_depth: u16,
    pub duration_seconds: u16,
    pub color_id: u8,
    pub rating: u8,
    pub file_type: u16,
    pub date_created: String,
    pub release_date: String,
    pub mix_name: String,
    pub analyze_path: String,
    pub date_added: String,
    pub comment: String,
    pub title: String,
    pub filename: String,
    pub file_path: String,
}

fn track_row(r: &[u8]) -> Option<TrackRow> {
    if u16_at(r, 0)? != 0x24 {
        return None;
    }
    let s = |k: usize| -> String {
        u16_at(r, 0x5e + 2 * k)
            .and_then(|o| decode(r, usize::from(o)))
            .map(|d| d.0)
            .unwrap_or_default()
    };
    Some(TrackRow {
        sample_rate: u32_at(r, 0x08)?,
        composer_id: u32_at(r, 0x0c)?,
        file_size: u32_at(r, 0x10)?,
        master_content_id: u32_at(r, 0x14)?,
        key_id: u32_at(r, 0x20)?,
        label_id: u32_at(r, 0x28)?,
        remixer_id: u32_at(r, 0x2c)?,
        bitrate: u32_at(r, 0x30)?,
        track_number: u32_at(r, 0x34)?,
        tempo: u32_at(r, 0x38)?,
        genre_id: u32_at(r, 0x3c)?,
        album_id: u32_at(r, 0x40)?,
        artist_id: u32_at(r, 0x44)?,
        id: u32_at(r, 0x48)?,
        disc_number: u16_at(r, 0x4c)?,
        play_count: u16_at(r, 0x4e)?,
        year: u16_at(r, 0x50)?,
        sample_depth: u16_at(r, 0x52)?,
        duration_seconds: u16_at(r, 0x54)?,
        color_id: *r.get(0x58)?,
        rating: *r.get(0x59)?,
        file_type: u16_at(r, 0x5a)?,
        date_created: s(10),
        release_date: s(11),
        mix_name: s(12),
        analyze_path: s(14),
        date_added: s(15),
        comment: s(16),
        title: s(17),
        filename: s(19),
        file_path: s(20),
    })
}

/// A `playlist_tree` row.
#[derive(Debug, Clone)]
pub(crate) struct PlaylistRow {
    pub parent: u32,
    pub sort_order: u32,
    pub id: u32,
    pub is_folder: bool,
    pub name: String,
}

/// An `export.pdb`, as far as the reader needs it.
#[derive(Debug, Default)]
pub(crate) struct Pdb {
    pub tracks: Vec<TrackRow>,
    pub genres: HashMap<u32, String>,
    /// Artists, also used for composer and remixer.
    pub artists: HashMap<u32, String>,
    /// `(artist id, name)`.
    pub albums: HashMap<u32, (u32, String)>,
    pub labels: HashMap<u32, String>,
    pub keys: HashMap<u32, String>,
    pub playlists: Vec<PlaylistRow>,
    /// `(entry index, track id, playlist id)`.
    pub entries: Vec<(u32, u32, u32)>,
    /// Rows that could not be decoded.
    pub skipped_rows: usize,
}

/// Parses `export.pdb`. An empty or non-PDB file gives an error.
pub(crate) fn parse(pdb: &[u8]) -> Result<Pdb, String> {
    if pdb.len() < PAGE || u32_at(pdb, 0x04) != Some(PAGE as u32) {
        return Err("not a rekordbox export.pdb (page size is not 4096)".into());
    }
    let mut out = Pdb::default();
    for r in live_rows(pdb, T_TRACKS) {
        match track_row(r) {
            Some(t) => out.tracks.push(t),
            None => out.skipped_rows += 1,
        }
    }
    let named = |table| -> HashMap<u32, String> {
        live_rows(pdb, table)
            .into_iter()
            .filter_map(|r| Some((u32_at(r, 0)?, decode(r, 4)?.0)))
            .collect()
    };
    out.genres = named(T_GENRES);
    out.labels = named(T_LABELS);
    out.keys = live_rows(pdb, T_KEYS)
        .into_iter()
        .filter_map(|r| Some((u32_at(r, 0)?, decode(r, 8)?.0)))
        .collect();
    // Artists: subtype 0x60 has a one-byte name offset at 9, 0x64 a two-byte one at 0x0a.
    out.artists = live_rows(pdb, T_ARTISTS)
        .into_iter()
        .filter_map(|r| {
            let off = match u16_at(r, 0)? {
                0x60 => usize::from(*r.get(9)?),
                0x64 => usize::from(u16_at(r, 0x0a)?),
                _ => return None,
            };
            Some((u32_at(r, 4)?, decode(r, off)?.0))
        })
        .collect();
    // Albums: 0x80 has a one-byte offset at 0x15, 0x84 a two-byte one at 0x16.
    out.albums = live_rows(pdb, T_ALBUMS)
        .into_iter()
        .filter_map(|r| {
            let off = match u16_at(r, 0)? {
                0x80 => usize::from(*r.get(0x15)?),
                0x84 => usize::from(u16_at(r, 0x16)?),
                _ => return None,
            };
            Some((u32_at(r, 0x0c)?, (u32_at(r, 8)?, decode(r, off)?.0)))
        })
        .collect();
    out.playlists = live_rows(pdb, T_PLAYLISTS)
        .into_iter()
        .filter_map(|r| {
            Some(PlaylistRow {
                parent: u32_at(r, 0)?,
                sort_order: u32_at(r, 8)?,
                id: u32_at(r, 12)?,
                is_folder: u32_at(r, 16)? != 0,
                name: decode(r, 20)?.0,
            })
        })
        .collect();
    out.entries = live_rows(pdb, T_ENTRIES)
        .into_iter()
        .filter_map(|r| Some((u32_at(r, 0)?, u32_at(r, 4)?, u32_at(r, 8)?)))
        .collect();
    Ok(out)
}
