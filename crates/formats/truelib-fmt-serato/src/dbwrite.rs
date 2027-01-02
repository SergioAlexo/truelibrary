//! Encoders for `database V2`, `.crate` and `neworder.pref` (the write side of [`crate::db`]).
//!
//! These replace the test-only writer of T15. Only layouts documented in
//! `docs/formats/serato.md` are produced.

use truelib_model::{Codec, Track};

use crate::palette::stored_track_color;
use crate::tlv::{encode_utf16be, write_field};

/// `vrsn` of a database this crate creates and is willing to rewrite.
pub const DB_VERSION: &str = "2.0/Serato Scratch LIVE Database";
/// `vrsn` of a crate this crate creates.
pub const CRATE_VERSION: &str = "1.0/Serato ScratchLive Crate";

/// `true` if `vrsn` is a database version this crate may rewrite.
pub fn db_version_supported(v: &str) -> bool {
    v.trim() == DB_VERSION
}

/// Serato's `ttyp` for a codec. These are container names, not extensions: DJ Lite 5.2 drops
/// tracks with a type it does not know (`type 'wav' is not supported`).
pub fn codec_type(c: &Codec) -> String {
    match c {
        Codec::Mp3 => "mp3".to_string(),
        Codec::Aac | Codec::Alac => "quicktime".to_string(),
        Codec::Flac => "flac".to_string(),
        Codec::Wav => "wave".to_string(),
        Codec::Aiff => "aiff".to_string(),
        Codec::Ogg => "oggvorbis".to_string(),
        Codec::Opus => "opus".to_string(),
        Codec::Other(s) => s.to_ascii_lowercase(),
    }
}

/// The codec of a `ttyp` (inverse of [`codec_type`]; extensions are understood too).
pub fn codec_from_type(ty: &str) -> Codec {
    match ty.trim().to_ascii_lowercase().as_str() {
        // May also be ALAC, which cannot be told apart here.
        "quicktime" => Codec::Aac,
        "oggvorbis" => Codec::Ogg,
        other => Codec::from_extension(other),
    }
}

/// Milliseconds to `mm:ss.cc` (the `tlen` text; minutes are not wrapped at 60).
pub fn format_length(ms: f64) -> String {
    let cs = (ms.max(0.0) / 10.0).round() as u64;
    let (mins, rest) = (cs / 6000, cs % 6000);
    format!("{:02}:{:02}.{:02}", mins, rest / 100, rest % 100)
}

fn text(s: &str) -> Vec<u8> {
    encode_utf16be(s)
}

/// The `otrk` fields this crate derives from the model, as `(tag, payload)` in the order
/// they are written for a *new* entry. A field is present only when the model has a value.
///
/// `existing_ulbl` is the raw `ulbl` of an entry being updated (its high byte is kept).
pub fn model_fields(t: &Track, existing_ulbl: Option<u32>) -> Vec<(&'static str, Vec<u8>)> {
    let mut out: Vec<(&'static str, Vec<u8>)> = Vec::new();
    let mut txt = |tag: &'static str, v: Option<&str>| {
        if let Some(v) = v.filter(|v| !v.trim().is_empty()) {
            out.push((tag, text(v)));
        }
    };
    let codec = t.file.codec.as_ref().map(codec_type);
    txt("ttyp", codec.as_deref());
    txt("tsng", t.tags.title.as_deref());
    txt("tart", t.tags.artist.as_deref());
    txt("talb", t.tags.album.as_deref());
    txt("tgen", t.tags.genre.as_deref());
    let len = t.file.duration_ms.map(|m| format_length(m.0));
    txt("tlen", len.as_deref());
    let bitrate = t.file.bitrate.map(|b| format!("{b}.0kbps"));
    txt("tbit", bitrate.as_deref());
    let rate = t.file.sample_rate.map(|hz| {
        if hz % 100 == 0 {
            format!("{:.1}k", f64::from(hz) / 1000.0)
        } else {
            format!("{:.3}k", f64::from(hz) / 1000.0)
        }
    });
    txt("tsmp", rate.as_deref());
    let bpm = t
        .bpm
        .filter(|b| b.is_finite() && *b > 0.0)
        .map(|b| format!("{b:.2}"));
    txt("tbpm", bpm.as_deref());
    let key = t.key.map(|k| k.to_musical_sharp());
    txt("tkey", key.as_deref());
    txt("tcom", t.tags.comment.as_deref());
    txt("tgrp", t.tags.grouping.as_deref());
    txt("tlbl", t.tags.label.as_deref());
    txt("tcmp", t.tags.composer.as_deref());
    let year = t.tags.year.filter(|y| *y > 0).map(|y| y.to_string());
    txt("ttyr", year.as_deref());
    if let Some(d) = t.date_added {
        if let Ok(secs) = u32::try_from(d.timestamp()) {
            out.push(("uadd", secs.to_be_bytes().to_vec()));
        }
    }
    if let Some(c) = &t.color {
        let high = existing_ulbl
            .filter(|v| *v != 0 && *v != u32::MAX)
            // DJ Lite 5.2 writes `00RRGGBB`.
            .map_or(0, |v| v & 0xFF00_0000);
        let v = high | stored_track_color(c.rgb).to_u32();
        out.push(("ulbl", v.to_be_bytes().to_vec()));
    }
    out
}

/// Serializes one `otrk` from its nested fields.
pub fn otrk_bytes(fields: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut inner = Vec::new();
    for (tag, data) in fields {
        // Tags are always four ASCII bytes (they were read from a file or are literals).
        let b = tag.as_bytes();
        if b.len() == 4 {
            write_field(&mut inner, &[b[0], b[1], b[2], b[3]], data);
        }
    }
    let mut out = Vec::new();
    write_field(&mut out, b"otrk", &inner);
    out
}

/// The fields of a new `otrk`: `pfil` (after `ttyp`), the model fields, then `extra`
/// (raw fields kept from the source, e.g. `serato.otrk_unmapped`, never duplicating a tag
/// already written).
pub fn new_otrk(stored_path: &str, t: &Track, extra: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut fields: Vec<(String, Vec<u8>)> = Vec::new();
    let model = model_fields(t, None);
    for (tag, data) in &model {
        fields.push(((*tag).to_string(), data.clone()));
        if *tag == "ttyp" {
            fields.push(("pfil".to_string(), text(stored_path)));
        }
    }
    if !fields.iter().any(|(t, _)| t == "pfil") {
        fields.insert(0, ("pfil".to_string(), text(stored_path)));
    }
    for (tag, data) in extra {
        if !fields.iter().any(|(t, _)| t == tag) {
            fields.push((tag.clone(), data.clone()));
        }
    }
    otrk_bytes(&fields)
}

/// Minimal fields of a new crate when the source had none (`vrsn`, `osrt`).
///
/// UNVERIFIED against a real Serato crate: real files also carry `ovct` column entries,
/// which Serato fills in itself when it first opens the crate.
pub fn default_crate_fields() -> Vec<(String, Vec<u8>)> {
    let mut osrt = Vec::new();
    write_field(&mut osrt, b"tvcn", &text("track"));
    write_field(&mut osrt, b"brev", &[0]);
    vec![
        ("vrsn".to_string(), text(CRATE_VERSION)),
        ("osrt".to_string(), osrt),
    ]
}

/// Serializes a crate: `fields` (everything except `otrk`) in order, then one `otrk{ptrk}`
/// per path.
pub fn crate_bytes(fields: &[(String, Vec<u8>)], paths: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    for (tag, data) in fields {
        let b = tag.as_bytes();
        if b.len() == 4 && b != b"otrk" {
            write_field(&mut out, &[b[0], b[1], b[2], b[3]], data);
        }
    }
    for p in paths {
        let mut inner = Vec::new();
        write_field(&mut inner, b"ptrk", &text(p));
        write_field(&mut out, b"otrk", &inner);
    }
    out
}

/// A `neworder.pref` text file, decoded; keeps what is needed to write it back the same way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewOrder {
    /// The file was UTF-16BE (with BOM).
    pub utf16: bool,
    /// Line ending used (`"\r\n"` or `"\n"`).
    pub eol: &'static str,
    /// All lines, without line endings.
    pub lines: Vec<String>,
}

impl NewOrder {
    /// A new file (UTF-8, `\n`).
    pub fn new() -> NewOrder {
        NewOrder {
            utf16: false,
            eol: "\n",
            lines: vec!["[begin record]".to_string(), "[end record]".to_string()],
        }
    }

    /// Decodes an existing file.
    pub fn parse(bytes: &[u8]) -> NewOrder {
        let utf16 = bytes.contains(&0);
        let text = if utf16 {
            crate::tlv::decode_utf16be(bytes.strip_prefix(&[0xFE, 0xFF]).unwrap_or(bytes))
        } else {
            String::from_utf8_lossy(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes))
                .into_owned()
        };
        let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
        NewOrder {
            utf16,
            eol,
            lines: text.lines().map(str::to_string).collect(),
        }
    }

    /// The crate names listed, in order.
    pub fn crates(&self) -> Vec<String> {
        self.lines
            .iter()
            .filter_map(|l| {
                let rest = l.trim().strip_prefix('[')?;
                let (kind, name) = rest.split_once(']')?;
                matches!(kind, "crate" | "smartcrate").then(|| name.to_string())
            })
            .collect()
    }

    /// Removes every `[crate]` line whose name is not in `keep`.
    pub fn retain_crates(&mut self, keep: &[String]) {
        self.lines
            .retain(|l| match l.trim().strip_prefix("[crate]") {
                Some(name) => keep.iter().any(|k| k == name),
                None => true,
            });
    }

    /// Adds `[crate]name` lines for names not yet listed (before `[end record]` if present).
    pub fn add_crates(&mut self, names: &[String]) {
        let have = self.crates();
        let at = self
            .lines
            .iter()
            .rposition(|l| l.trim() == "[end record]")
            .unwrap_or(self.lines.len());
        let mut i = at;
        for n in names {
            if !have.contains(n) {
                self.lines.insert(i, format!("[crate]{n}"));
                i += 1;
            }
        }
    }

    /// Serializes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut text = self.lines.join(self.eol);
        text.push_str(self.eol);
        if self.utf16 {
            let mut out = vec![0xFE, 0xFF];
            out.extend(encode_utf16be(&text));
            out
        } else {
            text.into_bytes()
        }
    }
}

impl Default for NewOrder {
    fn default() -> Self {
        NewOrder::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::parse_database;
    use crate::track::track_from_db;
    use truelib_model::{Key, Ms, Rgb, TrackColor};

    fn sample() -> Track {
        let mut t = Track::default();
        t.tags.title = Some("Tïtle 日本".into());
        t.tags.artist = Some("Artist".into());
        t.tags.year = Some(1999);
        t.bpm = Some(124.0);
        t.key = Some(Key::parse("Am").unwrap());
        t.file.duration_ms = Some(Ms(330_120.0));
        t.file.bitrate = Some(320);
        t.file.sample_rate = Some(44_100);
        t.file.codec = Some(Codec::Mp3);
        t.color = Some(TrackColor {
            rgb: Rgb(1, 2, 3),
            name: None,
        });
        t.date_added = chrono::DateTime::from_timestamp(1_700_000_000, 0);
        t
    }

    #[test]
    fn length_format() {
        assert_eq!(format_length(330_120.0), "05:30.12");
        assert_eq!(format_length(0.0), "00:00.00");
        assert_eq!(format_length(4_500_000.0), "75:00.00");
    }

    #[test]
    fn new_otrk_reads_back_to_the_same_track() {
        let t = sample();
        let mut file = Vec::new();
        write_field(&mut file, b"vrsn", &text(DB_VERSION));
        file.extend(new_otrk("Music/a.mp3", &t, &[]));
        let db = parse_database(&file);
        assert!(db.warnings.is_empty(), "{:?}", db.warnings);
        assert_eq!(db.tracks.len(), 1);
        let back = track_from_db(&db.tracks[0], "/Music/a.mp3".into());
        assert_eq!(back.tags.title, t.tags.title);
        assert_eq!(back.tags.year, t.tags.year);
        assert_eq!(back.bpm, t.bpm);
        assert_eq!(back.key, t.key);
        assert_eq!(back.file.duration_ms, t.file.duration_ms);
        assert_eq!(back.file.bitrate, Some(320));
        assert_eq!(back.file.sample_rate, Some(44_100));
        assert_eq!(back.date_added, t.date_added);
        assert_eq!(back.color.as_ref().map(|c| c.rgb), Some(Rgb(1, 2, 3)));
        assert_eq!(model_fields(&back, None), model_fields(&t, None));
    }

    #[test]
    fn file_types_use_serato_names() {
        for (codec, ty) in [
            (Codec::Mp3, "mp3"),
            (Codec::Aac, "quicktime"),
            (Codec::Flac, "flac"),
            (Codec::Wav, "wave"),
            (Codec::Aiff, "aiff"),
            (Codec::Ogg, "oggvorbis"),
        ] {
            assert_eq!(codec_type(&codec), ty);
            assert_eq!(codec_from_type(ty), codec);
        }
        assert_eq!(codec_from_type("wav"), Codec::Wav);
    }

    #[test]
    fn ulbl_keeps_the_existing_high_byte() {
        let t = sample();
        let f = model_fields(&t, Some(0x7F11_2233));
        let (_, v) = f.iter().find(|(t, _)| *t == "ulbl").unwrap();
        assert_eq!(v, &0x7F01_0203u32.to_be_bytes().to_vec());
    }

    #[test]
    fn neworder_edit_keeps_style() {
        let mut n = NewOrder::parse(b"[begin record]\r\n[crate]A\r\n[end record]\r\n");
        n.add_crates(&["A".to_string(), "B".to_string()]);
        assert_eq!(
            n.to_bytes(),
            b"[begin record]\r\n[crate]A\r\n[crate]B\r\n[end record]\r\n"
        );
        let mut u = vec![0xFE, 0xFF];
        u.extend(encode_utf16be("[begin record]\n[crate]A\n[end record]\n"));
        let mut n = NewOrder::parse(&u);
        assert!(n.utf16);
        n.add_crates(&["B".to_string()]);
        n.retain_crates(&["B".to_string()]);
        assert_eq!(n.crates(), vec!["B"]);
        let back = NewOrder::parse(&n.to_bytes());
        assert_eq!(back, n);
    }
}
