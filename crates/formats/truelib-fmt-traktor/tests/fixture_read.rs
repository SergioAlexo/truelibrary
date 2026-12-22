//! Reads the synthetic fixture and checks what it means.

mod common;

use common::{env, read};
use truelib_core::model::{CueKind, Key, Library, Node};

/// Library as JSON with every machine-specific string replaced.
fn scrubbed(lib: &Library, e: &common::Env) -> String {
    let mut v = serde_json::to_value(lib).expect("json");
    fn walk(v: &mut serde_json::Value, e: &common::Env) {
        match v {
            serde_json::Value::String(s) => {
                let tmp = e.tmp.path().to_string_lossy().into_owned();
                let mut x = s.replace(&tmp, "<TMP>");
                if x.starts_with("<TMP>") {
                    x = x.replace('\\', "/");
                }
                x = x.replace(&e.dir, "<DIR>");
                if x.starts_with(&e.volume) {
                    x = x.replacen(&e.volume, "<VOL>", 1);
                }
                *s = x;
            }
            serde_json::Value::Array(a) => a.iter_mut().for_each(|x| walk(x, e)),
            serde_json::Value::Object(o) => o.values_mut().for_each(|x| walk(x, e)),
            _ => {}
        }
    }
    walk(&mut v, e);
    v["source"]["read_at"] = serde_json::Value::Null;
    serde_json::to_string_pretty(&v).expect("pretty")
}

#[test]
fn snapshot_of_the_synthetic_fixture() {
    let e = env();
    let lib = read(&e.nml);
    insta::assert_snapshot!(scrubbed(&lib, &e));
}

#[test]
fn fixture_means_what_the_brief_says() {
    let e = env();
    let lib = read(&e.nml);
    assert!(lib.validate().is_empty(), "{:?}", lib.validate());
    assert_eq!(lib.tracks.len(), 3);
    assert_eq!(lib.source.app_version.as_deref(), Some("19"));
    assert!(!lib.extras.contains_key("traktor.read_warnings"));

    let t = &lib.tracks[0];
    assert_eq!(t.tags.title.as_deref(), Some("Ñandú Señor (Café Mix)"));
    assert_eq!(t.rating, Some(3));
    assert_eq!(t.play_count, Some(2));
    assert_eq!(
        t.color.as_ref().map(|c| c.rgb),
        Some(truelib_fmt_traktor::TRACK_COLORS[0])
    );
    // MUSICAL_KEY 21 = A minor, 17 = F minor, 0 = C major.
    assert_eq!(t.key, Key::parse("Am").ok());
    assert_eq!(lib.tracks[1].key, Key::parse("Fm").ok());
    assert_eq!(lib.tracks[2].key, Key::parse("C").ok());
    assert_eq!(t.bpm, Some(120.0));
    let g = t.grid.as_ref().expect("grid");
    assert_eq!(g.markers.len(), 1);
    assert_eq!(g.markers[0].pos.0, 500.0);
    // 3 hot cues + 1 memory cue + 1 loop; the grid marker is not a cue.
    assert_eq!(t.cues.len(), 5);
    let hot: Vec<_> = t.cues.iter().filter_map(|c| c.slot).collect();
    assert_eq!(hot, [0, 1, 2]);
    assert_eq!(t.cues[1].name.as_deref(), Some("Build"));
    assert_eq!(t.cues[3].name, None, "n.n. is the unnamed cue");
    let lp = t
        .cues
        .iter()
        .find(|c| matches!(c.kind, CueKind::Loop))
        .expect("loop");
    assert_eq!((lp.start.0, lp.end.map(|m| m.0)), (2500.0, Some(4500.0)));
    assert_eq!(t.extras["traktor.attrs"]["INFO"][0][0], "FLAGS");

    // Folder with one playlist, one top-level playlist; duplicates are kept.
    assert_eq!(lib.playlists.len(), 2);
    let Node::Folder { children, .. } = &lib.playlists[0] else {
        panic!("folder first")
    };
    assert_eq!(children[0].track_ids().len(), 3);
    assert_eq!(lib.playlists[1].track_ids().len(), 3);
    assert_eq!(
        lib.playlists[1].track_ids()[0],
        lib.playlists[1].track_ids()[2]
    );
    assert_eq!(
        lib.playlists[1]
            .source_ids()
            .get(&truelib_core::model::FormatId::TRAKTOR)
            .map(String::as_str),
        Some("8b2e1d4f0c3e5f7a9b1c2d3e4f5a6b7c")
    );
}

#[test]
fn read_options_filter_playlists_and_unreferenced_tracks() {
    use truelib_core::{Format, Location, ReadOptions};
    let e = env();
    let opts = ReadOptions {
        playlists_filter: vec!["Playlist B".into()],
        include_unreferenced_tracks: false,
        ..ReadOptions::default()
    };
    let lib = truelib_fmt_traktor::Traktor
        .read(&Location::file(&e.nml), &opts)
        .expect("read");
    assert_eq!(lib.playlists.len(), 1);
    assert_eq!(lib.playlists[0].name(), "Playlist B");
    assert_eq!(
        lib.tracks.len(),
        2,
        "track 3 appears in B, track 2 does not"
    );
    assert!(lib.validate().is_empty());

    let folder_path = ReadOptions {
        playlists_filter: vec!["Synthetic Folder/Playlist A".into()],
        ..ReadOptions::default()
    };
    let lib = truelib_fmt_traktor::Traktor
        .read(&Location::file(&e.nml), &folder_path)
        .expect("read");
    assert_eq!(lib.tracks.len(), 3);
    assert_eq!(lib.playlists.len(), 1);
    assert!(lib.playlists[0].is_folder());
}
