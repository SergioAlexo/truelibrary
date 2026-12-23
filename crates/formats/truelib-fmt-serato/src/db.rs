//! `database V2`, `.crate` and `.scrate` files: raw structure only (no model mapping).

use crate::tlv::{parse_fields, Field};

/// A parsed `database V2`.
#[derive(Debug, Default)]
pub struct Database {
    /// `vrsn` text.
    pub version: Option<String>,
    /// One entry per `otrk`.
    pub tracks: Vec<DbTrack>,
    /// Top-level fields other than `vrsn` / `otrk`, verbatim.
    pub other: Vec<(String, Vec<u8>)>,
    /// Problems found (truncated data, tracks without a path).
    pub warnings: Vec<String>,
}

/// One `otrk`: every nested field in file order.
#[derive(Debug, Default)]
pub struct DbTrack {
    /// `pfil`, the path relative to the drive root.
    pub path: String,
    /// All nested fields (tag, payload), `pfil` included.
    pub fields: Vec<(String, Vec<u8>)>,
}

impl DbTrack {
    /// First field with this tag.
    pub fn field(&self, tag: &str) -> Option<Field<'_>> {
        self.fields
            .iter()
            .find(|(t, _)| t == tag)
            .and_then(|(t, d)| {
                let b = t.as_bytes();
                (b.len() == 4).then(|| Field {
                    tag: [b[0], b[1], b[2], b[3]],
                    data: d.as_slice(),
                })
            })
    }
}

/// Parses `database V2`. Tolerant: truncated data ends the list with a warning.
pub fn parse_database(bytes: &[u8]) -> Database {
    let mut db = Database::default();
    let (fields, rest) = parse_fields(bytes);
    if rest > 0 {
        db.warnings.push(format!(
            "database V2 is truncated ({rest} trailing bytes ignored)"
        ));
    }
    for f in fields {
        match &f.tag {
            b"vrsn" => db.version = Some(f.text()),
            b"otrk" => {
                let (inner, rest) = parse_fields(f.data);
                if rest > 0 {
                    db.warnings
                        .push(format!("an otrk entry is truncated ({rest} bytes ignored)"));
                }
                let mut t = DbTrack::default();
                for i in inner {
                    if &i.tag == b"pfil" {
                        t.path = i.text();
                    }
                    t.fields.push((i.tag_str(), i.data.to_vec()));
                }
                if t.path.is_empty() {
                    db.warnings
                        .push("an otrk entry has no pfil; skipped".to_string());
                } else {
                    db.tracks.push(t);
                }
            }
            _ => db.other.push((f.tag_str(), f.data.to_vec())),
        }
    }
    db
}

/// A parsed `.crate` file.
#[derive(Debug, Default)]
pub struct CrateFile {
    /// `ptrk` paths in order.
    pub paths: Vec<String>,
    /// Every other top-level field (`vrsn`, `osrt`, `ovct`, ...), verbatim, in order.
    pub other: Vec<(String, Vec<u8>)>,
    /// Problems found.
    pub warnings: Vec<String>,
}

/// Parses a `.crate` file.
pub fn parse_crate(bytes: &[u8]) -> CrateFile {
    let mut c = CrateFile::default();
    let (fields, rest) = parse_fields(bytes);
    if rest > 0 {
        c.warnings.push(format!(
            "crate is truncated ({rest} trailing bytes ignored)"
        ));
    }
    for f in fields {
        if &f.tag == b"otrk" {
            let (inner, _) = parse_fields(f.data);
            match inner.iter().find(|i| &i.tag == b"ptrk") {
                Some(p) => c.paths.push(p.text()),
                None => c.warnings.push("a crate entry has no ptrk".to_string()),
            }
        } else {
            c.other.push((f.tag_str(), f.data.to_vec()));
        }
    }
    c
}

/// Crate name and folder path from a file stem: `Parent%%Child` -> `["Parent", "Child"]`.
pub fn crate_path(stem: &str) -> Vec<String> {
    stem.split("%%").map(str::to_string).collect()
}

/// Test/T20 helper: builds a crate file name stem from a folder path.
pub fn crate_stem(path: &[String]) -> String {
    path.join("%%")
}

/// Parses `neworder.pref` into crate names (`Parent%%Child`) in order.
pub fn parse_neworder(bytes: &[u8]) -> Vec<String> {
    let text = if bytes.contains(&0) {
        let b = bytes.strip_prefix(&[0xFE, 0xFF]).unwrap_or(bytes);
        crate::tlv::decode_utf16be(b)
    } else {
        String::from_utf8_lossy(bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes))
            .into_owned()
    };
    text.lines()
        .filter_map(|l| {
            let l = l.trim();
            let rest = l.strip_prefix('[')?;
            let (kind, name) = rest.split_once(']')?;
            matches!(kind, "crate" | "smartcrate").then(|| name.to_string())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tlv::{encode_utf16be, write_field};

    #[test]
    fn database_and_crate() {
        let mut inner = Vec::new();
        write_field(&mut inner, b"pfil", &encode_utf16be("Music/a.mp3"));
        write_field(&mut inner, b"tsng", &encode_utf16be("Title"));
        let mut file = Vec::new();
        write_field(
            &mut file,
            b"vrsn",
            &encode_utf16be("2.0/Serato Scratch LIVE Database"),
        );
        write_field(&mut file, b"otrk", &inner);
        write_field(&mut file, b"otrk", &[]);
        write_field(&mut file, b"zzzz", &[1, 2]);
        let db = parse_database(&file);
        assert_eq!(
            db.version.as_deref(),
            Some("2.0/Serato Scratch LIVE Database")
        );
        assert_eq!(db.tracks.len(), 1);
        assert_eq!(db.tracks[0].path, "Music/a.mp3");
        assert_eq!(
            db.tracks[0].field("tsng").map(|f| f.text()).as_deref(),
            Some("Title")
        );
        assert_eq!(db.other, vec![("zzzz".to_string(), vec![1, 2])]);
        assert_eq!(db.warnings.len(), 1);
        let t = parse_database(&file[..file.len() - 3]);
        assert!(!t.warnings.is_empty());
    }

    #[test]
    fn neworder_both_encodings() {
        let text = "[begin record]\n[crate]A\n[crate]A%%B\n[end record]\n";
        assert_eq!(parse_neworder(text.as_bytes()), vec!["A", "A%%B"]);
        let mut u16 = vec![0xFE, 0xFF];
        u16.extend(encode_utf16be(text));
        assert_eq!(parse_neworder(&u16), vec!["A", "A%%B"]);
        assert_eq!(crate_path("A%%B%%C"), vec!["A", "B", "C"]);
    }
}
