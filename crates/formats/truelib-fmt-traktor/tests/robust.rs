//! Tolerance: damaged input, other platforms, locations.

mod common;

use common::{env, read};
use truelib_core::{Format, Location, ReadOptions, TruelibError};
use truelib_fmt_traktor::Traktor;

fn warnings(lib: &truelib_core::model::Library) -> Vec<String> {
    lib.extras
        .get("traktor.read_warnings")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|s| s.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn nml(entries: &str, playlists: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"no\" ?>\n<NML VERSION=\"20\"><HEAD COMPANY=\"www.native-instruments.com\" PROGRAM=\"Traktor\"></HEAD>\n<COLLECTION ENTRIES=\"2\">{entries}</COLLECTION>\n<PLAYLISTS><NODE TYPE=\"FOLDER\" NAME=\"$ROOT\"><SUBNODES COUNT=\"1\">{playlists}</SUBNODES></NODE></PLAYLISTS>\n</NML>\n"
    )
}

#[test]
fn a_broken_entry_is_skipped_not_fatal() {
    let e = env();
    let good = "<ENTRY TITLE=\"Good\"><LOCATION DIR=\"/:Users/:me/:Music/:\" FILE=\"a.mp3\" VOLUME=\"Macintosh HD\"></LOCATION><TEMPO BPM=\"abc\"></TEMPO><INFO RANKING=\"x\" COLOR=\"99\" PLAYCOUNT=\"-1\"></INFO><CUE_V2 NAME=\"\" TYPE=\"0\" START=\"nan\" HOTCUE=\"0\"></CUE_V2></ENTRY>";
    let no_loc = "<ENTRY TITLE=\"No location\"></ENTRY>";
    let no_file =
        "<ENTRY TITLE=\"No file\"><LOCATION DIR=\"/:\" FILE=\"\" VOLUME=\"C:\"></LOCATION></ENTRY>";
    std::fs::write(&e.nml, nml(&format!("{no_loc}{good}{no_file}"), "")).unwrap();
    let lib = read(&e.nml);
    assert_eq!(lib.tracks.len(), 1);
    let t = &lib.tracks[0];
    assert_eq!(t.tags.title.as_deref(), Some("Good"));
    assert_eq!(
        (t.bpm, t.rating, t.play_count, t.color.is_none()),
        (None, None, None, true)
    );
    assert!(t.cues.is_empty() && t.grid.is_none());
    // What could not be understood stays in extras for a lossless write.
    let attrs = &t.extras["traktor.attrs"];
    assert_eq!(attrs["INFO"].as_array().unwrap().len(), 3);
    assert_eq!(attrs["TEMPO"][0][1], "abc");
    assert_eq!(t.extras["traktor.elements"].as_array().unwrap().len(), 1);
    assert_eq!(warnings(&lib).len(), 2, "{:?}", warnings(&lib));
}

#[test]
fn a_truncated_file_gives_the_entries_before_the_cut() {
    let e = env();
    let text = std::fs::read_to_string(&e.nml).unwrap();
    let cut = text.find("TITLE=\"Rock").unwrap();
    std::fs::write(&e.nml, &text[..cut + 10]).unwrap();
    let lib = read(&e.nml);
    assert!(!lib.tracks.is_empty());
    assert!(warnings(&lib).iter().any(|w| w.contains("truncated")));
}

#[test]
fn not_an_nml_is_an_error() {
    let e = env();
    for (text, what) in [
        ("", "empty"),
        ("hello", "text"),
        ("<other></other>", "root"),
    ] {
        std::fs::write(&e.nml, text).unwrap();
        let err = Traktor
            .read(&Location::file(&e.nml), &ReadOptions::default())
            .unwrap_err();
        assert!(matches!(err, TruelibError::Parse { .. }), "{what}: {err}");
    }
    let err = Traktor
        .read(
            &Location::file(e.tmp.path().join("missing.nml")),
            &ReadOptions::default(),
        )
        .unwrap_err();
    assert!(matches!(err, TruelibError::NotFound(_)));
}

#[test]
fn macos_volumes_become_posix_paths() {
    let e = env();
    let a = "<ENTRY TITLE=\"A\"><LOCATION DIR=\"/:Users/:me/:Music/:\" FILE=\"a.mp3\" VOLUME=\"Macintosh HD\" VOLUMEID=\"Macintosh HD\"></LOCATION></ENTRY>";
    let b = "<ENTRY TITLE=\"B\"><LOCATION DIR=\"/:DJ/:\" FILE=\"b.mp3\" VOLUME=\"USB STICK\"></LOCATION></ENTRY>";
    let pl = "<NODE TYPE=\"PLAYLIST\" NAME=\"P\"><PLAYLIST ENTRIES=\"3\" TYPE=\"LIST\" UUID=\"u\"><ENTRY><PRIMARYKEY TYPE=\"TRACK\" KEY=\"USB STICK/:DJ/:b.mp3\"></PRIMARYKEY></ENTRY><ENTRY><PRIMARYKEY TYPE=\"TRACK\" KEY=\"Macintosh HD/:Users/:me/:Music/:a.mp3\"></PRIMARYKEY></ENTRY><ENTRY><PRIMARYKEY TYPE=\"TRACK\" KEY=\"Macintosh HD/:gone.mp3\"></PRIMARYKEY></ENTRY></PLAYLIST></NODE>";
    std::fs::write(&e.nml, nml(&format!("{a}{b}"), pl)).unwrap();
    let lib = read(&e.nml);
    let p: Vec<_> = lib
        .tracks
        .iter()
        .map(|t| t.location.path.to_string_lossy().replace('\\', "/"))
        .collect();
    assert_eq!(p, ["/Users/me/Music/a.mp3", "/Volumes/USB STICK/DJ/b.mp3"]);
    // Playlist order follows the file; the key that is not in the collection is reported.
    assert_eq!(lib.playlists[0].track_ids().len(), 2);
    assert_eq!(lib.playlists[0].track_ids()[0].0, 1);
    assert!(warnings(&lib).iter().any(|w| w.contains("gone.mp3")));
    // And back to the same NML location.
    let out = e.tmp.path().join("mac.nml");
    Traktor
        .write(
            &lib,
            &Location::file(&out),
            &truelib_core::WriteOptions::default(),
        )
        .unwrap();
    let text = std::fs::read_to_string(&out).unwrap();
    assert!(text.contains("VOLUME=\"USB STICK\""), "{text}");
    assert!(text.contains("VOLUME=\"Macintosh HD\""));
    assert!(text.contains("KEY=\"USB STICK/:DJ/:b.mp3\""));
}

#[test]
fn missing_audio_keeps_positions_as_stored() {
    let e = env();
    let a = "<ENTRY TITLE=\"A\"><LOCATION DIR=\"/:nowhere/:\" FILE=\"a.mp3\" VOLUME=\"C:\"></LOCATION><TEMPO BPM=\"100.000000\"></TEMPO><CUE_V2 NAME=\"x\" TYPE=\"0\" START=\"1234.500000\" LEN=\"0\" HOTCUE=\"1\"></CUE_V2><CUE_V2 TYPE=\"5\" START=\"2000\" LEN=\"500\" HOTCUE=\"-1\"></CUE_V2></ENTRY>";
    std::fs::write(&e.nml, nml(a, "")).unwrap();
    let lib = read(&e.nml);
    let t = &lib.tracks[0];
    assert_eq!(t.cues[0].start.0, 1234.5);
    assert_eq!(t.cues[0].slot, Some(1));
    assert_eq!(t.cues[1].end.map(|m| m.0), Some(2500.0));
    assert!(
        t.grid.is_none(),
        "a tempo without a grid marker is only a BPM"
    );
    assert_eq!(t.bpm, Some(100.0));
}

#[test]
fn a_directory_location_means_its_collection_nml() {
    let e = env();
    let lib = Traktor
        .read(
            &Location::directory(e.nml.parent().unwrap()),
            &ReadOptions::default(),
        )
        .unwrap();
    assert_eq!(lib.tracks.len(), 3);
    assert_eq!(
        Traktor.files_touched(&lib, &Location::directory(e.nml.parent().unwrap())),
        vec![e.nml.clone()]
    );
}

#[test]
fn smart_playlists_are_kept_natively_and_other_formats_get_a_plain_list() {
    let e = env();
    let a = "<ENTRY TITLE=\"A\"><LOCATION DIR=\"/:nowhere/:\" FILE=\"a.mp3\" VOLUME=\"C:\"></LOCATION></ENTRY>";
    let sl = "<NODE TYPE=\"SMARTLIST\" NAME=\"Fast\"><SMARTLIST UUID=\"u1\"><SEARCH_EXPRESSION QUERY=\"$BPM &gt; 120\"></SEARCH_EXPRESSION></SMARTLIST></NODE>";
    std::fs::write(&e.nml, nml(a, sl)).unwrap();
    let lib = read(&e.nml);
    let truelib_core::model::Node::Smart { rules, .. } = &lib.playlists[0] else {
        panic!("smart list expected")
    };
    assert_eq!(
        rules.native.as_ref().unwrap().0,
        truelib_core::model::FormatId::TRAKTOR
    );
    let out = e.tmp.path().join("s.nml");
    let rep = Traktor
        .write(
            &lib,
            &Location::file(&out),
            &truelib_core::WriteOptions::default(),
        )
        .unwrap();
    assert!(rep.losses.is_empty());
    assert!(std::fs::read_to_string(&out)
        .unwrap()
        .contains("QUERY=\"$BPM &gt; 120\""));

    // Rules from another app cannot be written as a Traktor smartlist.
    let mut other = lib.clone();
    if let truelib_core::model::Node::Smart { rules, .. } = &mut other.playlists[0] {
        rules.native = Some(("virtualdj".to_string().into(), "bpm > 120".into()));
    }
    let rep = Traktor
        .write(
            &other,
            &Location::file(&out),
            &truelib_core::WriteOptions::default(),
        )
        .unwrap();
    assert_eq!(rep.losses.len(), 1);
    assert_eq!(read(&out).playlists[0].name(), "Fast");
}
