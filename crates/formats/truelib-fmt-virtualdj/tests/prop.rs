mod common;

use std::collections::BTreeSet;

use proptest::prelude::*;
use truelib_core::test_support::library_diffs_under;
use truelib_core::{Format, Location, WriteOptions};
use truelib_fmt_virtualdj::VirtualDj;
use truelib_model::arb::arb_library;
use truelib_model::{FormatId, GridMarker, Library, Node, SmartRules};
use truelib_transform::{fit, satisfies, FitPolicy};

/// VirtualDJ lists siblings folders-first, sorted by name, and uses the name as a file name:
/// make the generated tree something it can represent.
fn normalize(nodes: Vec<Node>) -> Vec<Node> {
    let mut used = BTreeSet::new();
    let mut out: Vec<Node> = nodes
        .into_iter()
        .map(|mut n| {
            let mut name = n.name().trim().to_string();
            let up = name.to_ascii_uppercase();
            let reserved = matches!(up.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                || ((up.starts_with("COM") || up.starts_with("LPT")) && up.len() == 4);
            if name.is_empty() || reserved {
                name = format!("x{name}");
            }
            while !used.insert(name.to_lowercase()) {
                name.push('x');
            }
            *n.name_mut() = name.clone();
            match &mut n {
                Node::Folder { children, .. } => {
                    *children = normalize(std::mem::take(children));
                }
                Node::Smart {
                    rules,
                    materialized,
                    ..
                } => {
                    *rules = SmartRules {
                        canonical: None,
                        native: Some((FormatId::VIRTUALDJ, format!("filter {name}"))),
                    };
                    materialized.clear();
                }
                Node::Playlist { .. } => {}
            }
            n
        })
        .collect();
    out.sort_by_key(|n| {
        (
            !n.is_folder(),
            n.name().to_lowercase(),
            n.name().to_string(),
        )
    });
    out
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn fit_write_read_is_equal_under_caps(lib in arb_library(5)) {
        let keys: BTreeSet<String> = lib
            .tracks
            .iter()
            .map(|t| t.location.path.display().to_string().to_lowercase())
            .collect();
        prop_assume!(keys.len() == lib.tracks.len());

        let caps = VirtualDj.capabilities();
        let (mut fitted, _) = fit(&lib, caps, &FitPolicy::default());
        fitted.playlists = normalize(std::mem::take(&mut fitted.playlists));
        // VirtualDJ anchors the grid at a downbeat (bar phase is not stored): `fit` keeps a
        // single marker as is, so move it to the first downbeat here (see STATUS.md requests).
        for t in &mut fitted.tracks {
            if let Some(g) = &mut t.grid {
                if g.markers.len() == 1 && g.markers[0].beat_in_bar != 1 {
                    let (pos, bpm, _) = g.anchor_bpm().unwrap();
                    g.markers[0] = GridMarker::new(pos, bpm, 1);
                }
            }
        }
        prop_assert!(satisfies(&fitted, caps));

        let dir = tempfile::tempdir().unwrap();
        let loc = Location::file(dir.path().join("database.xml"));
        VirtualDj.write(&fitted, &loc, &WriteOptions::default()).unwrap();
        let back: Library = common::read(&loc);
        let diffs = library_diffs_under(caps, &fitted, &back);
        prop_assert!(diffs.is_empty(), "{}", diffs.join("\n"));
    }
}
