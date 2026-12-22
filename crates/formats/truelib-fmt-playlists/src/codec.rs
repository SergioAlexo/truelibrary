//! The per-file-format codec interface (M3U, PLS, XSPF) used by the shared reader/writer in
//! `files.rs`, and the three implementations.

use serde_json::Value;
use truelib_core::model::{Extras, FormatId, Track};
use truelib_paths::{m3u, pls, xspf, CanonicalPath, EntryMode};

use crate::common::{decode_text, display_text, read_display, Entry, Parsed};
use crate::xml;

/// One entry to write.
pub(crate) struct OutEntry<'a> {
    pub track: &'a Track,
    pub path: CanonicalPath,
}

/// One playlist file to write.
pub(crate) struct OutPlaylist<'a> {
    /// The playlist's real name.
    pub name: &'a str,
    /// The file stem it is stored under (sanitised, unique in its directory).
    pub stem: &'a str,
    /// Directory of the playlist file (for relative entries).
    pub dir: &'a CanonicalPath,
    pub mode: EntryMode,
    pub entries: &'a [OutEntry<'a>],
    pub extras: &'a Extras,
    /// Extension of the target when it is a single file the user named.
    pub requested_ext: Option<&'a str>,
}

/// Result of serialising one playlist.
pub(crate) struct Serialized {
    pub bytes: Vec<u8>,
    /// Replacement extension (M3U that needs UTF-8 becomes `.m3u8`).
    pub ext_override: Option<&'static str>,
    pub notes: Vec<String>,
}

pub(crate) trait Codec: Sync {
    fn id(&self) -> FormatId;
    fn display_name(&self) -> &'static str;
    /// Extensions (lower case) of files this codec reads; the first is the default for
    /// writing.
    fn extensions(&self) -> &'static [&'static str];
    /// True if the playlist's name is stored inside the file.
    fn stores_name(&self) -> bool;
    fn parse(
        &self,
        bytes: &[u8],
        ext: &str,
        dir: &CanonicalPath,
        warnings: &mut Vec<String>,
    ) -> Result<Parsed, String>;
    fn serialize(&self, pl: &OutPlaylist<'_>) -> Serialized;
}

fn secs(t: &Track) -> i64 {
    match t.file.duration_ms {
        Some(d) if d.0.is_finite() && d.0 > 0.0 => (d.0 / 1000.0).round() as i64,
        _ => -1,
    }
}

fn one_line(s: &str) -> String {
    s.replace(['\r', '\n'], " ")
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------------------------- M3U

pub(crate) struct M3uCodec;

const M3U_DIRECTIVES: &str = "m3u.directives";

impl Codec for M3uCodec {
    fn id(&self) -> FormatId {
        FormatId::M3U
    }
    fn display_name(&self) -> &'static str {
        "M3U / M3U8 playlist"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["m3u", "m3u8"]
    }
    fn stores_name(&self) -> bool {
        true
    }

    fn parse(
        &self,
        bytes: &[u8],
        ext: &str,
        dir: &CanonicalPath,
        warnings: &mut Vec<String>,
    ) -> Result<Parsed, String> {
        let text = decode_text(bytes, ext.eq_ignore_ascii_case("m3u8"));
        let mut out = Parsed::default();
        let mut extinf: Option<(i64, String)> = None;
        let mut artist: Option<String> = None;
        let mut directives: Vec<String> = Vec::new();
        for (n, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            if let Some(rest) = line.strip_prefix("#EXTINF:") {
                let (head, title) = rest.split_once(',').unwrap_or((rest, ""));
                let secs = head
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse::<f64>().ok())
                    .map_or(-1, |f| f.round() as i64);
                extinf = Some((secs, title.to_string()));
            } else if let Some(rest) = line.strip_prefix("#EXTART:") {
                artist = Some(rest.to_string());
            } else if let Some(rest) = line.strip_prefix("#PLAYLIST:") {
                out.name = Some(rest.trim().to_string()).filter(|s| !s.is_empty());
            } else if line.trim_end() == "#EXTM3U" {
                // header
            } else if line.starts_with('#') {
                directives.push(line.to_string());
            } else {
                let path = match m3u::decode(line, dir) {
                    Ok(p) => p,
                    Err(e) => {
                        warnings.push(format!("line {}: skipped entry {line:?}: {e}", n + 1));
                        extinf = None;
                        artist = None;
                        directives.clear();
                        continue;
                    }
                };
                let mut entry = Entry {
                    path: Some(path),
                    ..Entry::default()
                };
                if let Some((secs, text)) = extinf.take() {
                    let (a, t) = read_display(&text, artist.as_deref());
                    entry.artist = a;
                    entry.title = t;
                    if secs > 0 {
                        entry.duration_ms = Some(secs as f64 * 1000.0);
                    }
                }
                artist = None;
                if !directives.is_empty() {
                    entry.extras.insert(
                        M3U_DIRECTIVES.to_string(),
                        Value::from(std::mem::take(&mut directives)),
                    );
                }
                out.entries.push(entry);
            }
        }
        Ok(out)
    }

    fn serialize(&self, pl: &OutPlaylist<'_>) -> Serialized {
        let mut s = String::from("#EXTM3U\n");
        if pl.name != pl.stem && !pl.name.is_empty() {
            s.push_str(&format!("#PLAYLIST:{}\n", one_line(pl.name)));
        }
        for e in pl.entries {
            let (text, explicit) = display_text(
                e.track.tags.artist.as_deref(),
                e.track.tags.title.as_deref(),
            );
            s.push_str(&format!("#EXTINF:{},{text}\n", secs(e.track)));
            if let Some(a) = explicit {
                s.push_str(&format!("#EXTART:{}\n", one_line(&a)));
            }
            if let Some(v) = e.track.extras.get(M3U_DIRECTIVES) {
                for d in strings(v) {
                    s.push_str(&one_line(&d));
                    s.push('\n');
                }
            }
            s.push_str(&one_line(&m3u::encode(&e.path, pl.dir, pl.mode)));
            s.push('\n');
        }
        let mut notes = Vec::new();
        let mut ext_override = None;
        if !s.is_ascii()
            && pl
                .requested_ext
                .is_some_and(|e| e.eq_ignore_ascii_case("m3u"))
        {
            ext_override = Some("m3u8");
            notes.push(format!(
                "{}: contains non-ASCII text, written as UTF-8 .m3u8 instead of .m3u",
                pl.name
            ));
        }
        Serialized {
            bytes: s.into_bytes(),
            ext_override,
            notes,
        }
    }
}

// ----------------------------------------------------------------------------------- PLS

pub(crate) struct PlsCodec;

impl Codec for PlsCodec {
    fn id(&self) -> FormatId {
        FormatId::PLS
    }
    fn display_name(&self) -> &'static str {
        "PLS playlist"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["pls"]
    }
    fn stores_name(&self) -> bool {
        false
    }

    fn parse(
        &self,
        bytes: &[u8],
        _ext: &str,
        dir: &CanonicalPath,
        warnings: &mut Vec<String>,
    ) -> Result<Parsed, String> {
        use std::collections::BTreeMap;
        let text = decode_text(bytes, false);
        let mut in_playlist = false;
        let mut saw_header = false;
        // index -> key prefix -> value
        let mut items: BTreeMap<u32, BTreeMap<String, String>> = BTreeMap::new();
        for line in text.lines() {
            let l = line.trim_start();
            if l.starts_with('[') {
                in_playlist = l.trim_end().eq_ignore_ascii_case("[playlist]");
                saw_header |= in_playlist;
                continue;
            }
            if !in_playlist || l.is_empty() || l.starts_with(';') || l.starts_with('#') {
                continue;
            }
            let Some((k, v)) = l.split_once('=') else {
                continue;
            };
            let k = k.trim();
            let digits = k.chars().rev().take_while(char::is_ascii_digit).count();
            if digits == 0 || digits == k.len() {
                continue; // NumberOfEntries, Version, ...
            }
            let (prefix, num) = k.split_at(k.len() - digits);
            if let Ok(n) = num.parse::<u32>() {
                items
                    .entry(n)
                    .or_default()
                    .insert(prefix.to_ascii_lowercase(), v.to_string());
            }
        }
        if !saw_header {
            return Err("no [playlist] section".into());
        }
        let mut out = Parsed::default();
        for (n, mut kv) in items {
            let Some(file) = kv.remove("file") else {
                continue;
            };
            let path = match pls::decode(&file, dir) {
                Ok(p) => p,
                Err(e) => {
                    warnings.push(format!("File{n}: skipped entry {file:?}: {e}"));
                    continue;
                }
            };
            let mut entry = Entry {
                path: Some(path),
                ..Entry::default()
            };
            let (a, t) = read_display(
                kv.remove("title").as_deref().unwrap_or(""),
                kv.remove("artist").as_deref(),
            );
            entry.artist = a;
            entry.title = t;
            if let Some(secs) = kv
                .remove("length")
                .and_then(|l| l.trim().parse::<f64>().ok())
            {
                if secs > 0.0 {
                    entry.duration_ms = Some(secs.round() * 1000.0);
                }
            }
            for (k, v) in kv {
                entry.extras.insert(format!("pls.{k}"), Value::from(v));
            }
            out.entries.push(entry);
        }
        Ok(out)
    }

    fn serialize(&self, pl: &OutPlaylist<'_>) -> Serialized {
        let mut s = String::from("[playlist]\n");
        for (i, e) in pl.entries.iter().enumerate() {
            let n = i + 1;
            let (text, explicit) = display_text(
                e.track.tags.artist.as_deref(),
                e.track.tags.title.as_deref(),
            );
            s.push_str(&format!(
                "File{n}={}\n",
                one_line(&pls::encode(&e.path, pl.dir, pl.mode))
            ));
            s.push_str(&format!("Title{n}={text}\n"));
            if let Some(a) = explicit {
                s.push_str(&format!("Artist{n}={}\n", one_line(&a)));
            }
            s.push_str(&format!("Length{n}={}\n", secs(e.track)));
        }
        s.push_str(&format!(
            "NumberOfEntries={}\nVersion=2\n",
            pl.entries.len()
        ));
        Serialized {
            bytes: s.into_bytes(),
            ext_override: None,
            notes: Vec::new(),
        }
    }
}

// ---------------------------------------------------------------------------------- XSPF

pub(crate) struct XspfCodec;

/// Simple text elements kept in extras (playlist and track level).
const XSPF_KEPT: &[&str] = &["identifier", "info", "image"];
const XSPF_PL_KEPT: &[&str] = &["creator", "annotation", "info", "image", "date"];

impl Codec for XspfCodec {
    fn id(&self) -> FormatId {
        FormatId::XSPF
    }
    fn display_name(&self) -> &'static str {
        "XSPF playlist"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["xspf"]
    }
    fn stores_name(&self) -> bool {
        true
    }

    fn parse(
        &self,
        bytes: &[u8],
        _ext: &str,
        dir: &CanonicalPath,
        warnings: &mut Vec<String>,
    ) -> Result<Parsed, String> {
        let root = xml::parse(bytes)?;
        if root.name != "playlist" {
            return Err(format!(
                "root element is <{}>, expected <playlist>",
                root.name
            ));
        }
        let mut out = Parsed::default();
        for el in root.elements() {
            match el.name.as_str() {
                "title" => out.name = Some(el.text()).filter(|s| !s.is_empty()),
                n if XSPF_PL_KEPT.contains(&n) => {
                    out.extras
                        .insert(format!("xspf.{n}"), Value::from(el.text()));
                }
                "trackList" => {
                    for (i, track) in el.elements().filter(|t| t.name == "track").enumerate() {
                        if let Some(e) = parse_track(track, dir, i + 1, warnings) {
                            out.entries.push(e);
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }

    fn serialize(&self, pl: &OutPlaylist<'_>) -> Serialized {
        let mut s = String::from(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<playlist version=\"1\" xmlns=\"http://xspf.org/ns/0/\">\n",
        );
        s.push_str(&format!("  <title>{}</title>\n", xml::escape(pl.name)));
        for k in XSPF_PL_KEPT {
            if let Some(v) = pl.extras.get(&format!("xspf.{k}")).and_then(Value::as_str) {
                s.push_str(&format!("  <{k}>{}</{k}>\n", xml::escape(v)));
            }
        }
        s.push_str("  <trackList>\n");
        for e in pl.entries {
            let t = e.track;
            s.push_str("    <track>\n");
            s.push_str(&format!(
                "      <location>{}</location>\n",
                xml::escape(&xspf::encode(&e.path, pl.dir, pl.mode))
            ));
            if let Some(v) = t.extras.get("xspf.identifier").and_then(Value::as_str) {
                s.push_str(&format!(
                    "      <identifier>{}</identifier>\n",
                    xml::escape(v)
                ));
            }
            let mut elem = |name: &str, v: Option<&str>| {
                if let Some(v) = v.filter(|v| !v.is_empty()) {
                    s.push_str(&format!("      <{name}>{}</{name}>\n", xml::escape(v)));
                }
            };
            elem("title", t.tags.title.as_deref());
            elem("creator", t.tags.artist.as_deref());
            elem("annotation", t.tags.comment.as_deref());
            for k in ["info", "image"] {
                elem(
                    k,
                    t.extras.get(&format!("xspf.{k}")).and_then(Value::as_str),
                );
            }
            elem("album", t.tags.album.as_deref());
            if let Some(n) = t.tags.track_no {
                s.push_str(&format!("      <trackNum>{n}</trackNum>\n"));
            }
            if let Some(d) = t.file.duration_ms.filter(|d| d.0.is_finite() && d.0 > 0.0) {
                s.push_str(&format!(
                    "      <duration>{}</duration>\n",
                    d.0.round() as u64
                ));
            }
            s.push_str("    </track>\n");
        }
        s.push_str("  </trackList>\n</playlist>\n");
        Serialized {
            bytes: s.into_bytes(),
            ext_override: None,
            notes: Vec::new(),
        }
    }
}

fn parse_track(
    track: &xml::Element,
    dir: &CanonicalPath,
    n: usize,
    warnings: &mut Vec<String>,
) -> Option<Entry> {
    let mut e = Entry::default();
    let mut location_err: Option<String> = None;
    for el in track.elements() {
        let text = el.text();
        let nz = || Some(text.clone()).filter(|s| !s.is_empty());
        match el.name.as_str() {
            "location" if e.path.is_none() => match xspf::decode(&text, dir) {
                Ok(p) => e.path = Some(p),
                Err(err) => location_err = Some(format!("{text:?}: {err}")),
            },
            "title" => e.title = nz(),
            "creator" => e.artist = nz(),
            "album" => e.album = nz(),
            "annotation" => e.comment = nz(),
            "trackNum" => e.track_no = text.trim().parse().ok(),
            "duration" => {
                e.duration_ms = text.trim().parse::<f64>().ok().filter(|d| *d > 0.0);
            }
            k if XSPF_KEPT.contains(&k) => {
                e.extras.insert(format!("xspf.{k}"), Value::from(text));
            }
            _ => {}
        }
    }
    if e.path.is_none() {
        warnings.push(format!(
            "track {n}: skipped, {}",
            location_err.unwrap_or_else(|| "no <location>".to_string())
        ));
        return None;
    }
    Some(e)
}
