mod common;

use truelib_core::{Format, ReadOptions};
use truelib_fmt_virtualdj::VirtualDj;
use truelib_model::{CueKind, Library, Ms, Node, Rgb};

fn snapshot_value(lib: &Library, audio_root: &str) -> serde_json::Value {
    fn walk(v: &mut serde_json::Value, root: &str) {
        match v {
            serde_json::Value::String(s) => {
                *s = s.replace(root, "<AUDIO>").replace('\\', "/");
            }
            serde_json::Value::Array(a) => a.iter_mut().for_each(|x| walk(x, root)),
            serde_json::Value::Object(o) => o.values_mut().for_each(|x| walk(x, root)),
            _ => {}
        }
    }
    let mut v = serde_json::to_value(lib).expect("serialize");
    v["source"] = serde_json::json!({"format": "virtualdj", "app_version": lib.source.app_version});
    walk(&mut v, audio_root);
    v
}

#[test]
fn snapshot_of_the_synthetic_library() {
    let fx = common::fixture();
    let lib = common::read(&fx.loc());
    // Debug-escaped backslashes are handled by `walk` after the JSON string was unescaped,
    // so the root is the plain display string.
    let root = fx.audio.path().display().to_string();
    insta::assert_json_snapshot!("synthetic_library", snapshot_value(&lib, &root));
}

#[test]
fn units_and_mappings() {
    let fx = common::fixture();
    let lib = common::read(&fx.loc());
    assert_eq!(lib.tracks.len(), 3);
    assert_eq!(lib.source.app_version.as_deref(), Some("8.5"));
    let t = &lib.tracks[0];
    // Scan Bpm 0.5 s/beat = 120 BPM.
    assert!((t.bpm.unwrap() - 120.0).abs() < 1e-9);
    assert_eq!(t.rating, Some(3));
    assert_eq!(t.play_count, Some(2));
    assert_eq!(t.color.as_ref().map(|c| c.rgb), Some(Rgb(255, 0, 0)));
    assert_eq!(t.tags.mix_name.as_deref(), Some("Café Mix"));
    assert_eq!(t.tags.comment.as_deref(), Some("synthetic fixture"));
    assert_eq!(t.key.unwrap().to_musical_sharp(), "Am");
    let g = t.grid.as_ref().unwrap();
    assert_eq!(g.markers.len(), 1);
    assert!(g.markers[0].pos.approx_eq(Ms(500.0), 0.01));
    // Num 1..3 are slots 0..2, the cue without Num is a memory cue.
    let hot: Vec<_> = t
        .cues
        .iter()
        .filter(|c| c.kind == CueKind::Cue && c.slot.is_some())
        .map(|c| (c.slot.unwrap(), c.start.0))
        .collect();
    assert_eq!(hot, vec![(0, 500.0), (1, 2500.0), (2, 4500.0)]);
    let mem: Vec<_> = t.cues.iter().filter(|c| c.slot.is_none()).collect();
    assert_eq!(mem.len(), 2);
    let l = t.cues.iter().find(|c| c.is_loop()).unwrap();
    // Size is seconds: 2 s = 4 beats at 120 BPM.
    assert!(l.start.approx_eq(Ms(2500.0), 0.01));
    assert!(l.end.unwrap().approx_eq(Ms(4500.0), 0.01));
    assert_eq!(l.slot, None);
    // Tags that have no model field are kept.
    assert!(t.extras.contains_key("virtualdj.native"));
}

#[test]
fn playlists_follow_the_folder_tree() {
    let fx = common::fixture();
    let lib = common::read(&fx.loc());
    assert_eq!(lib.playlists.len(), 2);
    let Node::Folder { name, children, .. } = &lib.playlists[0] else {
        panic!("folder first");
    };
    assert_eq!(name, "Synthetic Folder");
    assert_eq!(children[0].name(), "Playlist A");
    assert_eq!(children[0].track_ids().len(), 3);
    let b = &lib.playlists[1];
    assert_eq!(b.name(), "Playlist B");
    let ids: Vec<u32> = b.track_ids().iter().map(|i| i.0).collect();
    // Track 3, track 1, track 3 again (order and duplicate kept).
    assert_eq!(ids.len(), 3);
    assert_eq!(ids[0], ids[2]);
    assert_ne!(ids[0], ids[1]);
}

#[test]
fn read_options_filter_and_unreferenced() {
    let fx = common::fixture();
    let opts = ReadOptions {
        playlists_filter: vec!["Playlist B".into()],
        include_unreferenced_tracks: false,
        ..ReadOptions::default()
    };
    let lib = VirtualDj.read(&fx.loc(), &opts).unwrap();
    assert_eq!(lib.playlists.len(), 1);
    assert_eq!(lib.tracks.len(), 2);
    assert!(lib.validate().is_empty());
    let nested = ReadOptions {
        playlists_filter: vec!["Synthetic Folder/Playlist A".into()],
        ..ReadOptions::default()
    };
    let lib = VirtualDj.read(&fx.loc(), &nested).unwrap();
    assert_eq!(lib.playlists.len(), 1);
    assert_eq!(lib.tracks.len(), 3);
}

#[test]
fn read_merged_adds_tracks_of_other_databases() {
    let fx = common::fixture();
    let other = tempfile::tempdir().unwrap();
    let extra = other.path().join("database.xml");
    let text = std::fs::read_to_string(fx.db()).unwrap();
    // Same first song (must not be duplicated) plus one new one.
    let new_song = " <Song FilePath=\"/elsewhere/new.mp3\" FileSize=\"1\">\n  <Tags Author=\"N\" Title=\"New\" />\n </Song>\n</VirtualDJ_Database>";
    std::fs::write(&extra, text.replace("</VirtualDJ_Database>", new_song)).unwrap();
    let lib = VirtualDj
        .read_merged(&fx.loc(), &[extra], &ReadOptions::default())
        .unwrap();
    assert_eq!(lib.tracks.len(), 4);
}

#[test]
fn truncated_database_reads_what_is_there() {
    let fx = common::fixture();
    let text = std::fs::read_to_string(fx.db()).unwrap();
    let cut = text.find(" <Song FilePath=\"").unwrap();
    let second = text[cut + 10..].find(" <Song FilePath=\"").unwrap() + cut + 10;
    std::fs::write(fx.db(), &text[..second + 40]).unwrap();
    let lib = common::read(&fx.loc());
    assert!(!lib.tracks.is_empty());
    assert!(lib.extras.contains_key("virtualdj.read_warnings"));
}

#[test]
fn virtual_songs_and_garbage_are_skipped_not_fatal() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("database.xml");
    std::fs::write(
        &db,
        r#"<VirtualDJ_Database Version="8.0">
 <Song FilePath="netsearch://abc"><Tags Title="x"/></Song>
 <Song><Tags Title="no path"/></Song>
 <Song FilePath="relative/a.mp3"/>
 <Song FilePath="/m/ok.mp3"><Scan Bpm="0" /><Poi Pos="nope" Type="cue" /><Poi Type="cue" /></Song>
</VirtualDJ_Database>"#,
    )
    .unwrap();
    let lib = common::read(&truelib_core::Location::file(db));
    assert_eq!(lib.tracks.len(), 1);
    assert_eq!(lib.tracks[0].bpm, None);
    assert!(lib.tracks[0].cues.is_empty());
}

#[test]
fn unsupported_version_and_missing_file() {
    let dir = tempfile::tempdir().unwrap();
    let missing = truelib_core::Location::file(dir.path().join("database.xml"));
    assert!(matches!(
        VirtualDj.read(&missing, &ReadOptions::default()),
        Err(truelib_core::TruelibError::NotFound(_))
    ));
    std::fs::write(dir.path().join("database.xml"), "<Other/>").unwrap();
    assert!(matches!(
        VirtualDj.read(&missing, &ReadOptions::default()),
        Err(truelib_core::TruelibError::Parse { .. })
    ));
}
