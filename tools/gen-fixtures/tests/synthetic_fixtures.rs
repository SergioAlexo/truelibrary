//! Sanity checks for the hand-written synthetic library files in `tests/fixtures/synthetic/`:
//! XML is well-formed, and every audio path behind a placeholder exists in the audio dir.

use std::fs;
use std::path::{Path, PathBuf};

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures")
}

fn files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            files(&p, out);
        } else if p.extension().is_some_and(|x| x != "md") {
            out.push(p);
        }
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap();
            out.push(u8::from_str_radix(hex, 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

fn xml_unescape(s: &str) -> String {
    s.replace("&amp;", "&").replace("&#38;", "&")
}

/// Paths (relative to the audio dir) referenced after `placeholder` in `text`.
fn referenced(text: &str, placeholder: &str) -> Vec<String> {
    text.match_indices(placeholder)
        // Mentions in comments ("{{X}} is replaced ...") are not references.
        .filter(|(i, _)| {
            !text[i + placeholder.len()..].starts_with([' ', ',', ')', '\t', '\n', '\r'])
        })
        .map(|(i, _)| {
            let rest = &text[i + placeholder.len()..];
            let end = rest.find(['"', '<', '\n', '\r']).unwrap_or(rest.len());
            rest[..end].to_string()
        })
        .collect()
}

#[test]
fn synthetic_files_are_well_formed_and_resolve() {
    let audio = fixtures().join("audio");
    let mut all = Vec::new();
    files(&fixtures().join("synthetic"), &mut all);
    assert!(all.len() >= 9, "{all:?}");
    let mut resolved = 0;
    for f in &all {
        let text = fs::read_to_string(f).unwrap();
        let ext = f.extension().unwrap().to_str().unwrap();
        if matches!(ext, "xml" | "nml" | "vdjfolder" | "xspf") {
            let mut r = quick_xml::Reader::from_str(&text);
            loop {
                match r.read_event() {
                    Ok(quick_xml::events::Event::Eof) => break,
                    Ok(_) => {}
                    Err(e) => panic!("{}: {e}", f.display()),
                }
            }
        }
        let mut rels: Vec<String> = Vec::new();
        for r in referenced(&text, "{{FIXTURE_AUDIO}}") {
            rels.push(if ext == "m3u" || ext == "m3u8" || ext == "pls" {
                r
            } else {
                xml_unescape(&r)
            });
        }
        for r in referenced(&text, "{{FIXTURE_AUDIO_URL}}") {
            rels.push(percent_decode(&xml_unescape(&r)));
        }
        // Traktor: KEY="{{VOLUME}}{{DIR}}sub/:file" and DIR="{{DIR}}sub/:" FILE="file".
        for r in referenced(&text, "{{FIXTURE_AUDIO_NML_DIR}}") {
            let r = xml_unescape(&r).replace("/:", "/");
            if !r.is_empty() && !r.ends_with('/') {
                rels.push(format!("/{r}"));
            }
        }
        for rel in rels {
            let p = rel
                .trim_start_matches('/')
                .split('/')
                .fold(audio.clone(), |p, c| p.join(c));
            assert!(
                p.exists(),
                "{}: {rel} -> {} missing",
                f.display(),
                p.display()
            );
            resolved += 1;
        }
    }
    assert!(resolved >= 30, "only {resolved} references resolved");
}
