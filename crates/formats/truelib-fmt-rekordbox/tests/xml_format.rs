//! rekordbox XML: fixture snapshot, round trip, upsert preservation and edge cases.

mod common;

use std::collections::BTreeMap;

use common::{fixture, read, read_with, write, xml_format};
use serde_json::{json, Value};
use truelib_core::model::{
    BeatGrid, Codec, Cue, CueKind, Library, Ms, Node, Rgb, Track, TrackColor, TrackId,
};
use truelib_core::test_support::assert_library_eq_under;
use truelib_core::{
    CuePolicy, Location, LossKind, ReadOptions, TruelibError, WriteMode, WriteOptions,
};

/// Replaces machine-specific strings so snapshots are stable.
fn redact(v: &mut Value, audio: &str, url: &str) {
    match v {
        Value::String(s) => {
            if s.contains(audio) || s.contains(url) {
                // The URL first: on Unix its path is the same text as the plain path.
                *s = s
                    .replace(
                        &format!("file://localhost{url}"),
                        "file://localhost<AUDIO_URL>",
                    )
                    .replace(audio, "<AUDIO>")
                    .replace('\\', "/");
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|x| redact(x, audio, url)),
        Value::Object(o) => o.values_mut().for_each(|x| redact(x, audio, url)),
        _ => {}
    }
}

#[test]
fn snapshot_of_synthetic_fixture() {
    let fx = fixture();
    let lib = read(&fx.xml);
    let mut v = serde_json::to_value(&lib).unwrap();
    v["source"]["read_at"] = Value::Null;
    v["source"]["path"] = Value::Null;
    let audio = fx.audio.path().to_string_lossy().replace('\\', "\\\\");
    let audio_native = fx.audio.path().to_string_lossy().to_string();
    let cp = truelib_paths::CanonicalPath::from_path(fx.audio.path()).unwrap();
    let url = truelib_paths::rekordbox::encode(&cp)
        .strip_prefix("file://localhost")
        .unwrap()
        .to_string();
    for a in [audio, audio_native] {
        redact(&mut v, &a, &url);
    }
    insta::assert_json_snapshot!("synthetic_fixture", v);
}

#[test]
fn fixture_maps_fields() {
    let fx = fixture();
    let lib = read(&fx.xml);
    assert_eq!(lib.tracks.len(), 3);
    let t = &lib.tracks[0];
    assert_eq!(t.tags.title.as_deref(), Some("Ñandú Señor (Café Mix)"));
    assert_eq!(t.tags.artist.as_deref(), Some("Zoë Ångström"));
    assert_eq!(t.tags.composer, None);
    assert_eq!(t.tags.year, Some(2026));
    assert_eq!(t.bpm, Some(120.0));
    assert_eq!(t.rating, Some(3));
    assert_eq!(t.play_count, Some(2));
    assert_eq!(t.key.map(|k| k.to_camelot()), Some("8A".to_string()));
    assert_eq!(t.color.as_ref().map(|c| c.rgb), Some(Rgb(255, 0, 0)));
    assert_eq!(t.file.codec, Some(Codec::Mp3));
    let g = t.grid.as_ref().unwrap();
    assert_eq!(g.markers.len(), 1);
    assert!(g.markers[0].pos.approx_eq(Ms(500.0), 0.01));
    // Hot cues A-C, one memory cue, one memory loop.
    let hot: Vec<_> = t.cues.iter().filter_map(|c| c.slot).collect();
    assert_eq!(hot, vec![0, 1, 2]);
    let lp = t.cues.iter().find(|c| c.is_loop()).unwrap();
    assert_eq!(lp.slot, None);
    assert!(lp.end.unwrap().approx_eq(Ms(4500.0), 0.01));
    assert_eq!(t.cues[0].name.as_deref(), Some("Start"));
    assert_eq!(t.cues[0].color, Some(Rgb(40, 226, 20)));
    // Playlists: folder with one list, then a list with a duplicate entry.
    assert_eq!(lib.playlists.len(), 2);
    match &lib.playlists[1] {
        Node::Playlist { name, entries, .. } => {
            assert_eq!(name, "Playlist B");
            assert_eq!(entries, &[TrackId(2), TrackId(0), TrackId(2)]);
        }
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(lib.source.app_version.as_deref(), Some("6.8.5"));
}

#[test]
fn round_trip_create() {
    let fx = fixture();
    let fmt = xml_format();
    let a = read(&fx.xml);
    let out = tempfile::tempdir().unwrap();
    let path = out.path().join("out.xml");
    let report = write(&a, &path, WriteMode::Create);
    assert_eq!(report.tracks_written, 3);
    assert_eq!(report.playlists_written, 2);
    assert_eq!(report.files_written, vec![path.clone()]);
    assert!(!report.notes.is_empty());
    let b = read(&path);
    assert_library_eq_under(fmt.capabilities(), &a, &b);
    // Writing again is byte-identical (deterministic).
    let path2 = out.path().join("out2.xml");
    write(&b, &path2, WriteMode::Create);
    assert_eq!(
        std::fs::read(&path).unwrap(),
        std::fs::read(&path2).unwrap()
    );
}

#[test]
fn created_file_shape() {
    let fx = fixture();
    let a = read(&fx.xml);
    let out = tempfile::tempdir().unwrap();
    let path = out.path().join("out.xml");
    write(&a, &path, WriteMode::Create);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
    assert!(text.contains("<DJ_PLAYLISTS Version=\"1.0.0\">"));
    assert!(text.contains("<PRODUCT Name=\"TrueLibrary\""));
    assert!(text.contains("<COLLECTION Entries=\"3\">"));
    assert!(text.contains("Rock &amp; Roll #1 (100% Mix)"));
    assert!(text.contains("<NODE Type=\"0\" Name=\"ROOT\" Count=\"2\">"));
    assert!(text.contains("KeyType=\"0\""));
    insta::assert_snapshot!("created_attribute_order", {
        // First TRACK element opening tag with the machine-specific Location removed.
        let start = text.find("<TRACK ").unwrap();
        let end = text[start..].find('>').unwrap() + start;
        let tag = &text[start..=end];
        let loc = tag.find("Location=\"").unwrap();
        let loc_end = tag[loc + 10..].find('"').unwrap() + loc + 10;
        format!("{}Location=\"<LOC>\"{}", &tag[..loc], &tag[loc_end + 1..])
    });
}

#[test]
fn empty_library_round_trips() {
    let fmt = xml_format();
    let out = tempfile::tempdir().unwrap();
    let path = out.path().join("nested").join("empty.xml");
    let report = fmt
        .write(
            &Library::default(),
            &Location::file(&path),
            &WriteOptions::default(),
        )
        .unwrap();
    assert_eq!(report.tracks_written, 0);
    let back = read(&path);
    assert!(back.tracks.is_empty() && back.playlists.is_empty());
}

fn track(path: &str, title: &str) -> Track {
    let mut t = Track::default();
    t.location.path = path.into();
    t.tags.title = Some(title.to_string());
    t
}

#[cfg(windows)]
const ROOT: &str = "C:\\Music\\";
#[cfg(not(windows))]
const ROOT: &str = "/music/";

#[test]
fn unicode_long_names_and_duplicates() {
    let fmt = xml_format();
    let long = "x".repeat(5000);
    let mut lib = Library::default();
    let mut a = track(
        &format!("{ROOT}日本語 ünï & <b> \"q\" 'a'.mp3"),
        "Ωmega <&> \"x\" 'y'\ttab",
    );
    a.tags.artist = Some(long.clone());
    a.tags.comment = Some("line1\nline2".into());
    let id = lib.add_track(a);
    lib.add_track(track(&format!("{ROOT}b.flac"), "B"));
    lib.playlists = vec![
        Node::playlist("dup", vec![id, id, TrackId(1)]),
        Node::playlist("empty", vec![]),
        Node::folder("F/G", vec![Node::playlist("日本", vec![TrackId(1)])]),
    ];
    let out = tempfile::tempdir().unwrap();
    let path = out.path().join("u.xml");
    write(&lib, &path, WriteMode::Create);
    let back = read(&path);
    assert_library_eq_under(fmt.capabilities(), &lib, &back);
    assert_eq!(back.tracks[0].tags.artist.as_deref(), Some(long.as_str()));
    assert_eq!(back.tracks[0].tags.comment.as_deref(), Some("line1\nline2"));
    assert_eq!(
        back.tracks[0].tags.title.as_deref(),
        Some("Ωmega <&> \"x\" 'y'\ttab")
    );
}

#[test]
fn tracks_without_cues_or_grid() {
    let fmt = xml_format();
    let mut lib = Library::default();
    lib.add_track(track(&format!("{ROOT}plain.mp3"), "Plain"));
    let out = tempfile::tempdir().unwrap();
    let path = out.path().join("p.xml");
    write(&lib, &path, WriteMode::Create);
    let back = read(&path);
    assert!(back.tracks[0].grid.is_none() && back.tracks[0].cues.is_empty());
    assert_library_eq_under(fmt.capabilities(), &lib, &back);
}

#[test]
fn unsupported_things_are_reported() {
    let mut lib = Library::default();
    let mut t = track(&format!("{ROOT}a.mp3"), "A");
    t.grid = Some(BeatGrid::constant(Ms(100.0), 128.0, 1));
    t.cues = vec![
        Cue::new(CueKind::Intro, Ms(0.0)),
        Cue {
            slot: Some(9),
            ..Cue::new(CueKind::Cue, Ms(10.0))
        },
        Cue {
            kind: CueKind::Loop,
            start: Ms(5.0),
            end: None,
            ..Cue::default()
        },
    ];
    t.color = Some(TrackColor {
        rgb: Rgb(1, 2, 3),
        name: None,
    });
    lib.add_track(t);
    lib.playlists = vec![Node::smart("S", Default::default(), vec![TrackId(0)])];
    lib.add_track(track("relative/path.mp3", "R"));
    let out = tempfile::tempdir().unwrap();
    let report = write(&lib, &out.path().join("l.xml"), WriteMode::Create);
    let kinds: Vec<&LossKind> = report.losses.iter().map(|l| &l.kind).collect();
    assert!(kinds.contains(&&LossKind::CueKindConverted("Intro".into())));
    assert!(kinds.contains(&&LossKind::HotCueDropped));
    assert!(kinds.contains(&&LossKind::LoopDropped));
    assert!(kinds.contains(&&LossKind::ColorApproximated));
    assert!(kinds.contains(&&LossKind::SmartPlaylistMaterialized));
    assert!(kinds.iter().any(|k| matches!(k, LossKind::TrackSkipped(_))));
    assert_eq!(report.tracks_written, 1);
}

#[test]
fn dry_run_writes_nothing() {
    let out = tempfile::tempdir().unwrap();
    let path = out.path().join("d.xml");
    let mut lib = Library::default();
    lib.add_track(track(&format!("{ROOT}a.mp3"), "A"));
    let report = xml_format()
        .write(
            &lib,
            &Location::file(&path),
            &WriteOptions {
                dry_run: true,
                ..WriteOptions::default()
            },
        )
        .unwrap();
    assert!(!path.exists());
    assert!(report.files_written.is_empty());
    assert_eq!(report.tracks_written, 1);
}

// ---------------------------------------------------------------------------------------
// Reader tolerance
// ---------------------------------------------------------------------------------------

fn read_str(xml: &str) -> Result<Library, TruelibError> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.xml");
    std::fs::write(&path, xml).unwrap();
    xml_format().read(&Location::file(&path), &ReadOptions::default())
}

#[test]
fn reader_is_tolerant() {
    let lib = read_str(&format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<DJ_PLAYLISTS Version="1.0.0" Future="yes">
  <PRODUCT Name="rekordbox" Version="7.1.3" Company="AlphaTheta"/>
  <Unknown Foo="bar"><Inner/></Unknown>
  <COLLECTION Entries="4">
    <TRACK TrackID="1" Name="Stream" Location="tidal:track:123"/>
    <TRACK TrackID="2" Name="Odd" NewAttr="v" Kind="Mystery File" Tonality="???" Colour="0x00FF00"
           Location="file://localhost/{p}/odd.mp3" Rating="999">
      <TEMPO Inizio="0.000" Bpm="120.00" Metro="3/4" Battito="1"/>
      <TEMPO Inizio="oops" Bpm="1"/>
      <POSITION_MARK Name="" Type="9" Start="1.0" Num="-1"/>
      <POSITION_MARK Name="" Type="4" Start="2.0" Num="0"/>
      <POSITION_MARK Name="ok" Type="0" Start="3.0" Num="0" Red="1" Green="2" Blue="3"/>
      <FutureChild A="1"/>
    </TRACK>
    <TRACK TrackID="3" Name="Broken" Location="file://localhost/{p}/b.mp3" TotalTime="x" Year="abc"/>
  </COLLECTION>
  <PLAYLISTS>
    <NODE Type="0" Name="ROOT" Count="1">
      <NODE Name="L" Type="1" KeyType="0" Entries="3" Extra="e">
        <TRACK Key="1"/><TRACK Key="2"/><TRACK Key="404"/>
      </NODE>
    </NODE>
  </PLAYLISTS>
</DJ_PLAYLISTS>"#,
        p = ROOT.trim_matches(['\\', '/']).replace('\\', "/")
    ))
    .unwrap();
    // Streaming track is skipped but kept in extras.
    assert_eq!(lib.tracks.len(), 2);
    assert!(lib.extras.contains_key("rekordbox-xml.streaming_tracks"));
    assert!(lib.extras.contains_key("rekordbox-xml.root_children"));
    assert!(lib.extras.contains_key("rekordbox-xml.read_warnings"));
    let t = &lib.tracks[0];
    assert_eq!(t.rating, Some(5));
    assert_eq!(t.extras["rekordbox-xml.kind"], json!("Mystery File"));
    assert_eq!(t.extras["rekordbox-xml.tonality"], json!("???"));
    assert_eq!(t.extras["rekordbox-xml.metro"], json!("3/4"));
    assert_eq!(t.extras["rekordbox-xml.attrs"], json!([["NewAttr", "v"]]));
    assert_eq!(
        t.cues.len(),
        1,
        "unknown type and endless loop are not cues"
    );
    assert!(t.extras.contains_key("rekordbox-xml.marks"));
    assert!(t.extras.contains_key("rekordbox-xml.children"));
    assert_eq!(t.grid.as_ref().unwrap().markers.len(), 1);
    // Entries that do not resolve to a local track are dropped.
    match &lib.playlists[0] {
        Node::Playlist {
            entries, extras, ..
        } => {
            assert_eq!(entries, &[TrackId(0)]);
            assert!(extras.contains_key("rekordbox-xml.attrs"));
        }
        other => panic!("unexpected {other:?}"),
    }
    // Garbage values on the third track do not fail the library.
    assert_eq!(lib.tracks[1].tags.year, None);
}

#[test]
fn reader_errors() {
    assert!(matches!(
        read_str("<nope/>"),
        Err(TruelibError::Parse { .. })
    ));
    assert!(matches!(
        read_str("<DJ_PLAYLISTS><COLLECTION>"),
        Err(TruelibError::Parse { .. })
    ));
    let missing = xml_format().read(
        &Location::file("definitely/not/here.xml"),
        &ReadOptions::default(),
    );
    assert!(matches!(missing, Err(TruelibError::NotFound(_))));
}

#[test]
fn tempo_per_beat_collapses() {
    let mut s = String::new();
    for i in 0..16 {
        let t = 0.25 + f64::from(i) * 0.5; // 120 BPM
        s.push_str(&format!(
            "<TEMPO Inizio=\"{t:.3}\" Bpm=\"120.00\" Metro=\"4/4\" Battito=\"{}\"/>",
            i % 4 + 1
        ));
    }
    let p = ROOT.replace('\\', "/");
    let lib = read_str(&format!(
        "<DJ_PLAYLISTS Version=\"1.0.0\"><COLLECTION><TRACK TrackID=\"1\" Location=\"file://localhost/{}x.mp3\">{s}</TRACK></COLLECTION></DJ_PLAYLISTS>",
        p.trim_start_matches('/')
    ))
    .unwrap();
    let g = lib.tracks[0].grid.as_ref().unwrap();
    assert_eq!(g.markers.len(), 1, "{g:?}");
    assert!((g.markers[0].bpm - 120.0).abs() < 0.01);
}

#[test]
fn playlist_filter_and_unreferenced() {
    let fx = fixture();
    let lib = read_with(
        &fx.xml,
        &ReadOptions {
            playlists_filter: vec!["Synthetic Folder/Playlist A".into()],
            ..ReadOptions::default()
        },
    );
    assert_eq!(lib.playlists.len(), 1);
    assert_eq!(lib.playlists[0].name(), "Synthetic Folder");
    assert_eq!(lib.tracks.len(), 3);
    let lib = read_with(
        &fx.xml,
        &ReadOptions {
            playlists_filter: vec!["nothing".into()],
            include_unreferenced_tracks: false,
            ..ReadOptions::default()
        },
    );
    assert!(lib.playlists.is_empty() && lib.tracks.is_empty());
}

// ---------------------------------------------------------------------------------------
// Upsert
// ---------------------------------------------------------------------------------------

fn elem_text(xml: &str, needle: &str) -> String {
    let start = xml
        .find(needle)
        .unwrap_or_else(|| panic!("{needle} not found"));
    let end = xml[start..].find("/>").unwrap() + start + 2;
    xml[start..end].to_string()
}

#[test]
fn upsert_preserves_unrelated_content() {
    let fx = fixture();
    let mut text = std::fs::read_to_string(&fx.xml).unwrap();
    // Unknown attribute on a matched track, unknown elements, an unrelated track and playlist.
    text = text.replacen(
        "<TRACK TrackID=\"1\" ",
        "<TRACK TrackID=\"1\" Future=\"keep-me\" ",
        1,
    );
    text = text.replace(
        "  </COLLECTION>",
        "    <TRACK TrackID=\"99\" Name=\"Other\" Location=\"file://localhost/elsewhere/o.mp3\" Weird=\"1\"><TEMPO Inizio=\"0.000\" Bpm=\"100.00\" Metro=\"4/4\" Battito=\"1\"/></TRACK>\n  </COLLECTION>",
    );
    text = text.replace(
        "</PLAYLISTS>",
        "<NODE Type=\"0\" Name=\"Untouched\" Count=\"0\"/></PLAYLISTS><Custom Key=\"v\"/>",
    );
    text = text.replace(
        "<NODE Name=\"Playlist B\"",
        "<NODE Name=\"Mine\" Type=\"1\" KeyType=\"1\" Entries=\"0\" Flag=\"x\"/><NODE Name=\"Playlist B\"",
    );
    std::fs::write(&fx.xml, &text).unwrap();

    // The library a user would convert from another app: same tracks (matched by path), one
    // changed rating, one new track, one new playlist.
    let mut lib = read(&fx.xml);
    lib.tracks
        .retain(|t| t.tags.title.as_deref() != Some("Other"));
    let kept: Vec<Track> = lib.tracks.clone();
    lib.tracks = Vec::new();
    for t in kept {
        lib.add_track(t);
    }
    lib.tracks[0].rating = Some(1);
    lib.tracks[0].extras.clear();
    lib.tracks[0].source_ids = BTreeMap::new();
    let new_id = lib.add_track(track(&format!("{ROOT}brand-new.mp3"), "Brand New"));
    lib.playlists = vec![
        Node::playlist("New List", vec![TrackId(0), new_id]),
        Node::folder(
            "Synthetic Folder",
            vec![Node::playlist("Playlist A", vec![new_id])],
        ),
    ];
    let report = write(&lib, &fx.xml, WriteMode::Upsert);
    assert_eq!(report.tracks_written, 4);

    let after = std::fs::read_to_string(&fx.xml).unwrap();
    // Unrelated content is byte-for-byte what it was (modulo indentation, so compare parsed
    // attributes via the element text).
    assert!(after.contains("Future=\"keep-me\""));
    assert!(after.contains("Weird=\"1\""));
    assert!(after.contains("<Custom Key=\"v\"/>"));
    assert!(after.contains("Name=\"Untouched\""));
    assert!(after.contains("Name=\"Mine\""));
    assert!(after.contains("Flag=\"x\""));
    assert!(after.contains("<TEMPO Inizio=\"0.000\" Bpm=\"100.00\" Metro=\"4/4\" Battito=\"1\"/>"));
    assert!(after.contains("Name=\"Playlist B\""));
    assert!(after.contains("Brand New"));
    // The matched track keeps its TrackID and unknown attribute but takes the new rating.
    let first = after.find("<TRACK TrackID=\"1\"").unwrap();
    let tag_end = after[first..].find('>').unwrap() + first;
    let tag = &after[first..tag_end];
    assert!(tag.contains("Rating=\"51\""), "{tag}");
    assert!(tag.contains("Future=\"keep-me\""));
    assert!(tag.contains("Name=\"Ñandú Señor (Café Mix)\""));
    // Playlist A was replaced with the new entries (the new track has TrackID 100).
    let a = after.find("Name=\"Playlist A\"").unwrap();
    let a_end = after[a..].find("</NODE>").unwrap() + a;
    assert!(
        after[a..a_end].contains("<TRACK Key=\"100\"/>"),
        "{}",
        &after[a..a_end]
    );
    assert!(!after[a..a_end].contains("Key=\"2\""));
    let _ = elem_text(&after, "<TRACK Key=\"100\"");

    // And the whole file still reads back with every original track present.
    let back = read(&fx.xml);
    assert_eq!(back.tracks.len(), 5);
    // Counts are consistent.
    assert!(after.contains("<COLLECTION Entries=\"5\">"));
}

#[test]
fn replace_removes_what_the_source_lacks() {
    let fx = fixture();
    let mut lib = read(&fx.xml);
    lib.tracks.truncate(1);
    lib.playlists = vec![Node::playlist("Only", vec![TrackId(0)])];
    write(&lib, &fx.xml, WriteMode::Replace);
    let back = read(&fx.xml);
    assert_eq!(back.tracks.len(), 1);
    assert_eq!(back.playlists.len(), 1);
    assert_eq!(back.playlists[0].name(), "Only");
}

#[test]
fn cue_policy_in_upsert() {
    let fx = fixture();
    let fmt = xml_format();
    let base = read(&fx.xml);
    let mut lib = base.clone();
    lib.tracks[0].cues = vec![
        Cue {
            slot: Some(0),
            name: Some("Changed".into()),
            ..Cue::new(CueKind::Cue, Ms(100.0))
        },
        Cue {
            slot: Some(5),
            ..Cue::new(CueKind::Cue, Ms(200.0))
        },
    ];
    let run = |policy: CuePolicy| {
        let copy = tempfile::tempdir().unwrap();
        let path = copy.path().join("r.xml");
        std::fs::copy(&fx.xml, &path).unwrap();
        fmt.write(
            &lib,
            &Location::file(&path),
            &WriteOptions {
                mode: WriteMode::Upsert,
                cue_policy: policy,
                ..WriteOptions::default()
            },
        )
        .unwrap();
        let out = read(&path);
        (copy, out.tracks[0].cues.clone())
    };
    let (_g, skip) = run(CuePolicy::Skip);
    assert_eq!(skip, base.tracks[0].cues);
    let (_g, over) = run(CuePolicy::Overwrite);
    assert_eq!(over.len(), 2);
    assert_eq!(over[0].name.as_deref(), Some("Changed"));
    let (_g, fill) = run(CuePolicy::FillEmpty);
    // Slots A-C and the memory cue/loop exist; only slot F is new.
    assert_eq!(fill.len(), base.tracks[0].cues.len() + 1);
    assert_eq!(fill[0].name.as_deref(), Some("Start"));
    assert!(fill.iter().any(|c| c.slot == Some(5)));
}

#[test]
fn upsert_refuses_unknown_versions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v.xml");
    std::fs::write(
        &path,
        "<DJ_PLAYLISTS Version=\"2.0.0\"><COLLECTION/></DJ_PLAYLISTS>",
    )
    .unwrap();
    let err = xml_format()
        .write(
            &Library::default(),
            &Location::file(&path),
            &WriteOptions {
                mode: WriteMode::Upsert,
                ..WriteOptions::default()
            },
        )
        .unwrap_err();
    assert!(
        matches!(err, TruelibError::UnsupportedVersion { .. }),
        "{err}"
    );
    // The file is untouched.
    assert!(std::fs::read_to_string(&path).unwrap().contains("2.0.0"));
    // Reading still works best-effort.
    assert!(xml_format()
        .read(&Location::file(&path), &ReadOptions::default())
        .is_ok());
}

#[test]
fn upsert_into_missing_file_creates_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("new.xml");
    let mut lib = Library::default();
    lib.add_track(track(&format!("{ROOT}a.mp3"), "A"));
    write(&lib, &path, WriteMode::Upsert);
    assert_eq!(read(&path).tracks.len(), 1);
}

#[test]
fn format_metadata() {
    let f = xml_format();
    assert_eq!(f.id().as_str(), "rekordbox-xml");
    let caps = f.capabilities();
    assert_eq!(caps.hot_cues, 8);
    assert!(!caps.smart_playlists && caps.folders);
    assert!(caps.process_names.contains(&"rekordbox.exe"));
    // detect() only looks at the file system and must not panic.
    let _ = f.detect();
    let dir = tempfile::tempdir().unwrap();
    let files = f.files_touched(&Library::default(), &Location::directory(dir.path()));
    assert_eq!(files, vec![dir.path().join("rekordbox.xml")]);
}
