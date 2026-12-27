//! Pieces shared by the four formats: library building, read options, audio tags, text
//! decoding and file-name sanitising.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use truelib_core::model::{Codec, Extras, FormatId, Key, Library, Node, Track, TrackId};
use truelib_core::{ReadOptions, TruelibError};
use truelib_paths::CanonicalPath;

/// One playlist entry as parsed from a file.
#[derive(Debug, Clone, Default)]
pub(crate) struct Entry {
    pub path: Option<CanonicalPath>,
    pub artist: Option<String>,
    pub title: Option<String>,
    pub album: Option<String>,
    pub comment: Option<String>,
    pub track_no: Option<u32>,
    pub duration_ms: Option<f64>,
    pub extras: Extras,
}

/// One parsed playlist file.
#[derive(Debug, Clone, Default)]
pub(crate) struct Parsed {
    /// Name stored inside the file (XSPF `<title>`, M3U `#PLAYLIST:`), if any.
    pub name: Option<String>,
    pub entries: Vec<Entry>,
    pub extras: Extras,
}

/// Collects tracks (deduplicated by canonical path) and playlists into a [`Library`].
pub(crate) struct Builder {
    pub lib: Library,
    index: HashMap<String, TrackId>,
    pub warnings: Vec<String>,
    format: FormatId,
}

impl Builder {
    pub fn new(format: FormatId, path: &Path) -> Builder {
        let mut lib = Library::default();
        lib.source.format = Some(format.clone());
        lib.source.path = Some(path.to_path_buf());
        lib.source.read_at = Some(chrono::Utc::now());
        Builder {
            lib,
            index: HashMap::new(),
            warnings: Vec::new(),
            format,
        }
    }

    /// The track for an entry, created on first sight; later sights only fill empty fields.
    pub fn track_for(&mut self, e: &Entry, path: &CanonicalPath) -> TrackId {
        if let Some(&id) = self.index.get(path.as_str()) {
            if let Some(t) = self.lib.track_mut(id) {
                fill_missing(t, e);
            }
            return id;
        }
        let mut t = Track::default();
        t.location.path = path.to_disk_path();
        t.location.original = path.original().to_string();
        t.file.codec = path.extension().map(Codec::from_extension);
        fill_missing(&mut t, e);
        let id = self.lib.add_track(t);
        self.index.insert(path.as_str().to_string(), id);
        id
    }

    /// Adds a fully built track unless one with this path exists; returns the id of the track
    /// that stands for `path`.
    pub fn add_full(&mut self, t: Track, path: &CanonicalPath) -> TrackId {
        if let Some(&id) = self.index.get(path.as_str()) {
            return id;
        }
        let id = self.lib.add_track(t);
        self.index.insert(path.as_str().to_string(), id);
        id
    }

    pub fn finish(mut self, opts: &ReadOptions) -> Library {
        if !self.warnings.is_empty() {
            self.lib.extras.insert(
                format!("{}.read_warnings", self.format),
                serde_json::Value::from(self.warnings),
            );
        }
        finish_library(self.lib, opts)
    }
}

fn fill_missing(t: &mut Track, e: &Entry) {
    fn fill<T: Clone>(slot: &mut Option<T>, v: &Option<T>) {
        if slot.is_none() {
            slot.clone_from(v);
        }
    }
    fill(&mut t.tags.title, &e.title);
    fill(&mut t.tags.artist, &e.artist);
    fill(&mut t.tags.album, &e.album);
    fill(&mut t.tags.comment, &e.comment);
    fill(&mut t.tags.track_no, &e.track_no);
    if t.file.duration_ms.is_none() {
        t.file.duration_ms = e.duration_ms.map(truelib_core::model::Ms);
    }
    for (k, v) in &e.extras {
        t.extras.entry(k.clone()).or_insert_with(|| v.clone());
    }
}

/// Applies the read options (audio tags, playlist filter, unreferenced tracks).
pub(crate) fn finish_library(mut lib: Library, opts: &ReadOptions) -> Library {
    if opts.read_audio_tags {
        for t in &mut lib.tracks {
            fill_from_audio(t);
        }
    }
    if !opts.playlists_filter.is_empty() {
        let filter = &opts.playlists_filter;
        lib.playlists = filter_nodes(std::mem::take(&mut lib.playlists), "", false, filter);
    }
    if !opts.include_unreferenced_tracks {
        prune_unreferenced(&mut lib);
    }
    lib
}

fn filter_nodes(nodes: Vec<Node>, prefix: &str, selected: bool, filter: &[String]) -> Vec<Node> {
    let mut out = Vec::new();
    for n in nodes {
        let path = if prefix.is_empty() {
            n.name().to_string()
        } else {
            format!("{prefix}/{}", n.name())
        };
        let hit = selected || filter.iter().any(|f| *f == path || f == n.name());
        match n {
            Node::Folder {
                name,
                children,
                source_ids,
                extras,
            } => {
                let children = filter_nodes(children, &path, hit, filter);
                if !children.is_empty() {
                    out.push(Node::Folder {
                        name,
                        children,
                        source_ids,
                        extras,
                    });
                }
            }
            other if hit => out.push(other),
            _ => {}
        }
    }
    out
}

/// Removes tracks no playlist refers to and renumbers the ids.
pub(crate) fn prune_unreferenced(lib: &mut Library) {
    let mut used = vec![false; lib.tracks.len()];
    for (_, n) in lib.all_playlists_flat() {
        for id in n.track_ids() {
            if let Some(u) = used.get_mut(id.index()) {
                *u = true;
            }
        }
    }
    let mut map = vec![None; lib.tracks.len()];
    let mut kept = Vec::new();
    for (i, t) in std::mem::take(&mut lib.tracks).into_iter().enumerate() {
        if used[i] {
            // Invariant: the library holds fewer than u32::MAX tracks.
            map[i] = Some(TrackId(u32::try_from(kept.len()).unwrap_or(u32::MAX)));
            let mut t = t;
            t.id = map[i].unwrap_or_default();
            kept.push(t);
        }
    }
    lib.tracks = kept;
    fn remap(nodes: &mut [Node], map: &[Option<TrackId>]) {
        for n in nodes {
            match n {
                Node::Folder { children, .. } => remap(children, map),
                Node::Playlist { entries, .. } => {
                    *entries = entries
                        .iter()
                        .filter_map(|id| map.get(id.index()).copied().flatten())
                        .collect();
                }
                Node::Smart { materialized, .. } => {
                    *materialized = materialized
                        .iter()
                        .filter_map(|id| map.get(id.index()).copied().flatten())
                        .collect();
                }
            }
        }
    }
    remap(&mut lib.playlists, &map);
}

/// Fills empty fields of a track from the audio file (probe + tags). Errors are ignored: a
/// missing or unreadable file just leaves the fields as they are.
pub(crate) fn fill_from_audio(t: &mut Track) {
    use lofty::prelude::*;
    let path = t.location.path.clone();
    if !path.is_file() {
        return;
    }
    if t.file.size.is_none() {
        t.file.size = std::fs::metadata(&path).ok().map(|m| m.len());
    }
    if let Ok(p) = truelib_timing::probe(&path) {
        t.file.codec.get_or_insert(p.codec);
        t.file.sample_rate = t.file.sample_rate.or(p.sample_rate);
        t.file.channels = t.file.channels.or(p.channels);
        t.file.bitrate = t.file.bitrate.or(p.bitrate_kbps);
        if let Some(d) = p.duration {
            // The audio file is more exact than EXTINF seconds.
            t.file.duration_ms = Some(d);
        }
    }
    if t.file.codec.is_none() {
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            t.file.codec = Some(Codec::from_extension(ext));
        }
    }
    let Ok(tagged) = lofty::read_from_path(&path) else {
        return;
    };
    let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) else {
        return;
    };
    let text = |s: Option<std::borrow::Cow<'_, str>>| {
        s.map(|s| s.into_owned()).filter(|s| !s.trim().is_empty())
    };
    let tags = &mut t.tags;
    tags.title = tags.title.take().or_else(|| text(tag.title()));
    tags.artist = tags.artist.take().or_else(|| text(tag.artist()));
    tags.album = tags.album.take().or_else(|| text(tag.album()));
    tags.genre = tags.genre.take().or_else(|| text(tag.genre()));
    tags.comment = tags.comment.take().or_else(|| text(tag.comment()));
    tags.year = tags.year.or_else(|| tag.date().map(|d| i32::from(d.year)));
    tags.track_no = tags.track_no.or_else(|| tag.track());
    tags.disc_no = tags.disc_no.or_else(|| tag.disk());
    if t.bpm.is_none() {
        t.bpm = tag
            .get_string(lofty::tag::ItemKey::Bpm)
            .or_else(|| tag.get_string(lofty::tag::ItemKey::IntegerBpm))
            .and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|b| b.is_finite() && *b > 0.0);
    }
    if t.key.is_none() {
        t.key = tag
            .get_string(lofty::tag::ItemKey::InitialKey)
            .and_then(|s| Key::parse(s.trim()).ok());
    }
}

/// Decodes the text of a playlist file. UTF-8 (BOM stripped) when valid; otherwise, unless
/// `utf8_only`, Windows-1252 (the usual legacy `.m3u` code page); invalid bytes in UTF-8 only
/// mode become U+FFFD.
pub(crate) fn decode_text(bytes: &[u8], utf8_only: bool) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) if utf8_only => String::from_utf8_lossy(bytes).into_owned(),
        Err(_) => bytes.iter().map(|&b| cp1252(b)).collect(),
    }
}

fn cp1252(b: u8) -> char {
    const HIGH: [char; 32] = [
        '\u{20AC}', '\u{81}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}',
        '\u{2021}', '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{8D}',
        '\u{017D}', '\u{8F}', '\u{90}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}', '\u{2022}',
        '\u{2013}', '\u{2014}', '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}', '\u{0153}',
        '\u{9D}', '\u{017E}', '\u{0178}',
    ];
    match b {
        0x80..=0x9F => HIGH[usize::from(b - 0x80)],
        _ => char::from(b),
    }
}

/// Splits a display string `"<artist> - <title>"` at the first `" - "`.
pub(crate) fn split_display(text: &str) -> (Option<String>, Option<String>) {
    let nz = |s: &str| (!s.is_empty()).then(|| s.to_string());
    match text.split_once(" - ") {
        Some((a, t)) => (nz(a), nz(t)),
        None => (None, nz(text)),
    }
}

/// The display string a writer stores for a track and, only when reading that string back
/// would not give the same artist and title, the explicit artist to store next to it
/// (`Some("")` = explicitly no artist).
pub(crate) fn display_text(artist: Option<&str>, title: Option<&str>) -> (String, Option<String>) {
    let clean = |s: &str| s.replace(['\r', '\n'], " ");
    let artist = artist.map(clean).filter(|s| !s.is_empty());
    let title = title.map(clean).filter(|s| !s.is_empty());
    let text = match (&artist, &title) {
        (Some(a), Some(t)) => format!("{a} - {t}"),
        (Some(a), None) => format!("{a} - "),
        (None, Some(t)) => t.clone(),
        (None, None) => String::new(),
    };
    let (ra, rt) = split_display(&text);
    let explicit = if ra == artist && rt == title {
        None
    } else {
        Some(artist.unwrap_or_default())
    };
    (text, explicit)
}

/// Reads the artist and title from a display string plus an optional explicit artist.
pub(crate) fn read_display(
    text: &str,
    explicit_artist: Option<&str>,
) -> (Option<String>, Option<String>) {
    match explicit_artist {
        None => split_display(text),
        Some(a) => {
            let artist = (!a.is_empty()).then(|| a.to_string());
            let title = match &artist {
                Some(a) => text
                    .strip_prefix(&format!("{a} - "))
                    .or_else(|| text.strip_prefix(&format!("{a} -")))
                    .unwrap_or(text),
                None => text,
            };
            (artist, (!title.is_empty()).then(|| title.to_string()))
        }
    }
}

/// A file or directory name for a playlist or folder: characters Windows/macOS/Linux forbid
/// become `_`, surrounding whitespace and trailing dots are removed, reserved device names
/// are prefixed, and the length is limited to 100 bytes.
pub(crate) fn sanitize_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    // File systems limit names to 255 bytes (and Windows paths to 260 characters).
    let mut cut = s.len().min(100);
    while !s.is_char_boundary(cut) {
        cut -= 1;
    }
    let s = s[..cut].trim().trim_end_matches('.').trim().to_string();
    if s.is_empty() {
        return "playlist".to_string();
    }
    let stem = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        format!("_{s}")
    } else {
        s
    }
}

/// Picks a name not yet in `used` (compared case-insensitively) by appending ` (2)`, ...
pub(crate) fn unique_name(base: &str, used: &mut std::collections::HashSet<String>) -> String {
    let mut candidate = base.to_string();
    let mut n = 2;
    while !used.insert(candidate.to_lowercase()) {
        candidate = format!("{base} ({n})");
        n += 1;
    }
    candidate
}

/// An absolute version of `p` (without touching the file system).
pub(crate) fn absolute(p: &Path) -> PathBuf {
    std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf())
}

/// `TruelibError::Parse` for a file.
pub(crate) fn parse_err(format: &FormatId, file: &Path, msg: impl Into<String>) -> TruelibError {
    TruelibError::Parse {
        format: format.clone(),
        file: Some(file.to_path_buf()),
        line: None,
        msg: msg.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_round_trips_even_when_ambiguous() {
        let cases = [
            (Some("A"), Some("T")),
            (None, Some("a - b")),
            (Some("a - b"), Some("c")),
            (Some("A-"), Some("- b")),
            (Some("A "), Some(" ")),
            (None, None),
            (Some("A"), None),
        ];
        for (a, t) in cases {
            let (text, explicit) = display_text(a, t);
            let got = read_display(&text, explicit.as_deref());
            assert_eq!(
                got,
                (a.map(str::to_string), t.map(str::to_string)),
                "{a:?} {t:?} -> {text:?} {explicit:?}"
            );
        }
    }

    #[test]
    fn sanitize_and_unique() {
        assert_eq!(sanitize_name("a/b:c "), "a_b_c");
        assert_eq!(sanitize_name("  "), "playlist");
        assert_eq!(sanitize_name("con"), "_con");
        assert_eq!(sanitize_name("x."), "x");
        let mut used = std::collections::HashSet::new();
        assert_eq!(unique_name("A", &mut used), "A");
        assert_eq!(unique_name("a", &mut used), "a (2)");
    }

    #[test]
    fn decodes_utf8_and_cp1252() {
        assert_eq!(decode_text("\u{FEFF}é".as_bytes(), false), "é");
        assert_eq!(decode_text(&[0x63, 0x61, 0x66, 0xE9, 0x80], false), "café€");
        assert_eq!(decode_text(&[0x61, 0xE9], true), "a\u{FFFD}");
    }
}
