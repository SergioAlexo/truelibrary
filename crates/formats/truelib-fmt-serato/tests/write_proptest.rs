//! Property test: arbitrary library → `fit` for Serato → write → read → equal under the
//! Serato capabilities, with real (synthetic, committed) audio files behind every track.
//!
//! The strategy generates libraries the format can represent after the documented
//! normalisations (see `normalise`): Serato cannot store bar information, trims tag text,
//! creates no smart crates from canonical rules, and keeps beat counts whole.

mod common;

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;

use common::audio;
use proptest::prelude::*;
use truelib_core::test_support::assert_library_eq_under;
use truelib_core::{Format, Location, ReadOptions, WriteOptions};
use truelib_fmt_serato::palette::DEFAULT_LOOP_COLOR;
use truelib_fmt_serato::tagplan::DEFAULT_CUE_COLOR;
use truelib_fmt_serato::Serato;
use truelib_model::arb::arb_library;
use truelib_model::{BeatGrid, CueKind, GridMarker, Library, Node};
use truelib_transform::{fit, FitPolicy};

fn fixture_bytes() -> &'static HashMap<&'static str, Vec<u8>> {
    static M: OnceLock<HashMap<&'static str, Vec<u8>>> = OnceLock::new();
    M.get_or_init(|| {
        [
            ("mp3", "click_lame_cbr.mp3"),
            ("flac", "click.flac"),
            ("m4a", "click.m4a"),
            ("wav", "click.wav"),
            ("aiff", "click.aiff"),
        ]
        .into_iter()
        .map(|(ext, f)| (ext, fs::read(audio(f)).unwrap()))
        .collect()
    })
}

fn clean(s: &mut Option<String>) {
    if let Some(v) = s {
        let t = v.replace('\0', "").trim().to_string();
        *s = (!t.is_empty()).then_some(t);
    }
}

fn rename(nodes: &mut [Node], counter: &mut usize) {
    for n in nodes {
        *counter += 1;
        *n.name_mut() = format!("node {counter}");
        if let Node::Folder { children, .. } = n {
            rename(children, counter);
        }
    }
}

fn plainify(nodes: Vec<Node>) -> Vec<Node> {
    nodes
        .into_iter()
        .map(|n| match n {
            // Serato cannot create a smart crate from canonical rules; it is written as a
            // plain crate of the materialized tracks.
            Node::Smart {
                name,
                materialized,
                source_ids,
                extras,
                ..
            } => Node::Playlist {
                name,
                entries: materialized,
                source_ids,
                extras,
            },
            Node::Folder {
                name,
                children,
                source_ids,
                extras,
            } => Node::Folder {
                name,
                children: plainify(children),
                source_ids,
                extras,
            },
            other => other,
        })
        .collect()
}

/// Serato folders exist only through the crates inside them: empty ones vanish.
fn prune_empty(nodes: Vec<Node>) -> Vec<Node> {
    nodes
        .into_iter()
        .filter_map(|n| match n {
            Node::Folder {
                name,
                children,
                source_ids,
                extras,
            } => {
                let children = prune_empty(children);
                (!children.is_empty()).then_some(Node::Folder {
                    name,
                    children,
                    source_ids,
                    extras,
                })
            }
            other => Some(other),
        })
        .collect()
}

/// Applies what Serato cannot store to the expected library.
fn normalise(lib: &mut Library, dir: &std::path::Path) {
    for (i, t) in lib.tracks.iter_mut().enumerate() {
        let ext = t
            .location
            .path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("mp3")
            .to_string();
        t.location.path = dir.join(format!("t{i}.{ext}"));
        t.location.original = String::new();
        for s in [
            &mut t.tags.title,
            &mut t.tags.artist,
            &mut t.tags.album,
            &mut t.tags.genre,
            &mut t.tags.comment,
            &mut t.tags.label,
            &mut t.tags.grouping,
            &mut t.tags.composer,
        ] {
            clean(s);
        }
        // Constant grid only (a variable one needs whole beats, covered by a unit test), and
        // Serato has no bar information.
        if let Some(g) = &mut t.grid {
            let first = g.markers[0];
            *g = BeatGrid {
                markers: vec![GridMarker::new(first.pos, first.bpm, 1)],
            };
            if t.bpm.is_none() {
                t.bpm = Some(first.bpm);
            }
        }
        for c in &mut t.cues {
            clean(&mut c.name);
            if c.color.is_none() {
                c.color = Some(if c.kind == CueKind::Loop {
                    DEFAULT_LOOP_COLOR
                } else {
                    DEFAULT_CUE_COLOR
                });
            }
        }
    }
    let mut n = 0;
    rename(&mut lib.playlists, &mut n);
    lib.playlists = prune_empty(plainify(std::mem::take(&mut lib.playlists)));
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: 12,
        max_shrink_iters: 0,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn arbitrary_library_survives_fit_write_read(lib in arb_library(3)) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("drive");
        let music = root.join("Music");
        fs::create_dir_all(&music).unwrap();
        let fmt = Serato::with_drive_root(&root);
        let caps = fmt.capabilities();

        let (mut fitted, _losses) = fit(&lib, caps, &FitPolicy::default());
        normalise(&mut fitted, &music);
        for t in &fitted.tracks {
            let ext = t.location.path.extension().unwrap().to_str().unwrap();
            fs::write(&t.location.path, &fixture_bytes()[ext]).unwrap();
        }
        let loc = Location::directory(root.join("_Serato_"));
        let rep = fmt.write(&fitted, &loc, &WriteOptions::default()).unwrap();
        // Nothing may be skipped: every audio file exists and is writable.
        let skipped: Vec<_> = rep
            .losses
            .iter()
            .filter(|l| matches!(l.kind, truelib_core::LossKind::TrackSkipped(_)))
            .collect();
        prop_assert!(skipped.is_empty(), "{skipped:?}");
        let back = fmt.read(&loc, &ReadOptions::default()).unwrap();
        let diffs = truelib_core::test_support::library_diffs_under(caps, &fitted, &back);
        prop_assert!(diffs.is_empty(), "{}", diffs.join("\n"));
        assert_library_eq_under(caps, &fitted, &back);
        let _: PathBuf = root;
    }
}
