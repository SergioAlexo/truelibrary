//! Property tests: arbitrary library -> fit to the format's capabilities -> write -> read ->
//! equal under the capabilities.
//!
//! What a directory of playlist files cannot hold is normalised away first (and documented in
//! `docs/formats/playlists.md`): tracks in no playlist, empty folders, node order (directory
//! listings are sorted), names that differ only by case or surrounding spaces. iTunes needs
//! only whole-number BPM.

mod common;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use common::*;
use proptest::prelude::*;
use truelib_core::model::arb::arb_library;
use truelib_core::model::{Library, Node, TrackId};
use truelib_core::test_support::assert_library_eq_under;
use truelib_core::{Capabilities, Location};
use truelib_fmt_playlists::{FILE_CAPABILITIES, ITUNES_CAPABILITIES};
use truelib_transform::{fit, FitPolicy};

fn unique_paths(lib: &mut Library) {
    for (i, t) in lib.tracks.iter_mut().enumerate() {
        let name = t
            .location
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let dir = t
            .location
            .path
            .parent()
            .map(PathBuf::from)
            .unwrap_or_default();
        t.location.path = dir.join(format!("{i}_{name}"));
        t.location.original = t.location.path.to_string_lossy().into_owned();
    }
}

fn is_reserved(lower: &str) -> bool {
    matches!(lower, "con" | "prn" | "aux" | "nul")
        || (lower.len() == 4
            && (lower.starts_with("com") || lower.starts_with("lpt"))
            && lower.as_bytes()[3].is_ascii_digit())
}

/// Trims names, makes them unique (case-insensitively) per kind and level, drops empty
/// folders, sorts like a directory listing.
fn dir_nodes(nodes: Vec<Node>) -> Vec<Node> {
    let mut out: Vec<Node> = Vec::new();
    let mut used_dirs = HashSet::new();
    let mut used_files = HashSet::new();
    for mut n in nodes {
        if let Node::Folder { children, .. } = &mut n {
            *children = dir_nodes(std::mem::take(children));
            if children.is_empty() {
                continue;
            }
        }
        let mut name = n.name().trim().to_string();
        if name.is_empty() || is_reserved(&name.to_lowercase()) {
            name.push('x');
        }
        let used = if n.is_folder() {
            &mut used_dirs
        } else {
            &mut used_files
        };
        let mut candidate = name.clone();
        let mut k = 1;
        while !used.insert(candidate.to_lowercase()) {
            candidate = format!("{name}{k}");
            k += 1;
        }
        *n.name_mut() = candidate;
        out.push(n);
    }
    out.sort_by_key(|n| {
        (
            n.name().to_lowercase(),
            !n.is_folder(),
            n.name().to_string(),
        )
    });
    out
}

fn prune_unreferenced(lib: &mut Library) {
    let mut used = HashSet::new();
    for (_, n) in lib.all_playlists_flat() {
        used.extend(n.track_ids().iter().copied());
    }
    let mut map: HashMap<TrackId, TrackId> = HashMap::new();
    let mut kept = Vec::new();
    for t in std::mem::take(&mut lib.tracks) {
        if used.contains(&t.id) {
            let new = TrackId(kept.len() as u32);
            map.insert(t.id, new);
            let mut t = t;
            t.id = new;
            kept.push(t);
        }
    }
    lib.tracks = kept;
    fn remap(nodes: &mut [Node], map: &HashMap<TrackId, TrackId>) {
        for n in nodes {
            match n {
                Node::Folder { children, .. } => remap(children, map),
                Node::Playlist { entries, .. } => {
                    *entries = entries.iter().filter_map(|i| map.get(i).copied()).collect()
                }
                Node::Smart { materialized, .. } => {
                    *materialized = materialized
                        .iter()
                        .filter_map(|i| map.get(i).copied())
                        .collect()
                }
            }
        }
    }
    remap(&mut lib.playlists, &map);
}

fn check(id: &str, caps: &Capabilities, lib: Library) -> Result<(), TestCaseError> {
    let f = format(id);
    let (mut fitted, _) = fit(&lib, caps, &FitPolicy::default());
    unique_paths(&mut fitted);
    let dir = tempfile::tempdir().expect("tempdir");
    if id == "itunes-xml" {
        for t in &mut fitted.tracks {
            t.bpm = t.bpm.map(f64::round);
        }
    } else {
        fitted.playlists = dir_nodes(std::mem::take(&mut fitted.playlists));
        prune_unreferenced(&mut fitted);
    }
    prop_assert!(fitted.validate().is_empty(), "{:?}", fitted.validate());
    f.write(
        &fitted,
        &Location::directory(dir.path()),
        &Default::default(),
    )
    .expect("write");
    let back = f
        .read(&Location::directory(dir.path()), &Default::default())
        .expect("read");
    let diffs = truelib_core::library_diffs_under(caps, &fitted, &back);
    prop_assert!(diffs.is_empty(), "{}", diffs.join("\n"));
    assert_library_eq_under(caps, &fitted, &back);
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(40))]

    #[test]
    fn m3u_round_trip(lib in arb_library(5)) {
        check("m3u", &FILE_CAPABILITIES, lib)?;
    }

    #[test]
    fn pls_round_trip(lib in arb_library(5)) {
        check("pls", &FILE_CAPABILITIES, lib)?;
    }

    #[test]
    fn xspf_round_trip(lib in arb_library(5)) {
        check("xspf", &FILE_CAPABILITIES, lib)?;
    }

    #[test]
    fn itunes_round_trip(lib in arb_library(5)) {
        check("itunes-xml", &ITUNES_CAPABILITIES, lib)?;
    }

    /// Upserting the same library twice gives the same iTunes file as upserting it once.
    #[test]
    fn itunes_upsert_is_idempotent(lib in arb_library(5)) {
        let f = format("itunes-xml");
        let (mut fitted, _) = fit(&lib, &ITUNES_CAPABILITIES, &FitPolicy::default());
        unique_paths(&mut fitted);
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("lib.xml");
        let upsert = truelib_core::WriteOptions {
            mode: truelib_core::WriteMode::Upsert,
            ..Default::default()
        };
        f.write(&fitted, &Location::file(&path), &upsert).expect("first");
        let once = std::fs::read(&path).expect("read");
        f.write(&fitted, &Location::file(&path), &upsert).expect("second");
        prop_assert_eq!(once, std::fs::read(&path).expect("read"));
    }
}
