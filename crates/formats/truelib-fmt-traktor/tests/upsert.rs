//! Upsert and Replace into an existing collection: everything the model does not own must
//! survive.

mod common;

use common::{env, read, Env};
use truelib_core::model::{Cue, CueKind, Library, Ms, Node, Rgb, TrackId};
use truelib_core::{CuePolicy, Format, Location, TruelibError, WriteMode, WriteOptions};
use truelib_fmt_traktor::Traktor;

fn upsert_with(lib: &Library, path: &std::path::Path, mode: WriteMode, policy: CuePolicy) {
    let opts = WriteOptions {
        mode,
        cue_policy: policy,
        ..WriteOptions::default()
    };
    Traktor
        .write(lib, &Location::file(path), &opts)
        .expect("write");
}

/// The fixture with things Traktor wrote that the model has no field for: an unknown entry
/// attribute, a loudness element, a custom cue attribute, one more track, `_LOOPS` and an
/// unrelated playlist.
fn busy_target(e: &Env) -> String {
    let text = std::fs::read_to_string(&e.nml).unwrap();
    let extra_entry = format!(
        "<ENTRY MODIFIED_DATE=\"2020/1/1\" MODIFIED_TIME=\"1\" AUDIO_ID=\"AAAA\" TITLE=\"Unrelated\" ARTIST=\"Nobody\">\
<LOCATION DIR=\"{dir}\" FILE=\"click.wav\" VOLUME=\"{vol}\" VOLUMEID=\"{vol}\"></LOCATION>\n\
<STEMS FLAG=\"x\"><STEM NAME=\"drums\"></STEM>\n</STEMS>\n\
<INFO BITRATE=\"1411200\" PLAYCOUNT=\"7\"></INFO>\n\
<TEMPO BPM=\"100.000000\" BPM_QUALITY=\"90.000000\"></TEMPO>\n\
</ENTRY>\n",
        dir = e.dir,
        vol = e.volume
    );
    let key = format!("{}{}click.wav", e.volume, e.dir);
    let extra_nodes = format!(
        "<NODE TYPE=\"PLAYLIST\" NAME=\"_LOOPS\"><PLAYLIST ENTRIES=\"0\" TYPE=\"LIST\" UUID=\"aaaa\"></PLAYLIST>\n</NODE>\n\
<NODE TYPE=\"PLAYLIST\" NAME=\"Keep Me\"><PLAYLIST ENTRIES=\"1\" TYPE=\"LIST\" UUID=\"bbbb\"><ENTRY><PRIMARYKEY TYPE=\"TRACK\" KEY=\"{key}\"></PRIMARYKEY>\n</ENTRY>\n</PLAYLIST>\n</NODE>\n\
<NODE TYPE=\"SMARTLIST\" NAME=\"Smart\"><SMARTLIST UUID=\"cccc\"><SEARCH_EXPRESSION QUERY=\"$BPM &gt; 120\"></SEARCH_EXPRESSION>\n</SMARTLIST>\n</NODE>\n"
    );
    let out = text
        .replace(
            "<ENTRY MODIFIED_DATE=\"2026/12/8\" MODIFIED_TIME=\"21600\" TITLE=\"Ñandú",
            "<ENTRY CUSTOM_ATTR=\"keep\" MODIFIED_DATE=\"2026/12/8\" MODIFIED_TIME=\"21600\" TITLE=\"Ñandú",
        )
        .replace(
            "<MUSICAL_KEY VALUE=\"21\">",
            "<LOUDNESS PEAK_DB=\"-1.5\" PERCEIVED_DB=\"-2.0\" ANALYZED_DB=\"-2.0\"></LOUDNESS>\n<MUSICAL_KEY VALUE=\"21\">",
        )
        .replace(
            "NAME=\"Build\" DISPL_ORDER=\"0\"",
            "NAME=\"Build\" COLOR=\"#FF0000\" DISPL_ORDER=\"0\"",
        )
        .replace("<COLLECTION ENTRIES=\"3\">", "<COLLECTION ENTRIES=\"4\">")
        .replace("NAME=\"$ROOT\"><SUBNODES COUNT=\"2\">", "NAME=\"$ROOT\"><SUBNODES COUNT=\"5\">")
        .replace("</COLLECTION>", &format!("{extra_entry}</COLLECTION>"))
        .replace(
            "</SUBNODES>\n</NODE>\n</PLAYLISTS>",
            &format!("{extra_nodes}</SUBNODES>\n</NODE>\n</PLAYLISTS>"),
        );
    assert_ne!(out, text);
    assert!(out.contains("CUSTOM_ATTR") && out.contains("Keep Me") && out.contains("LOUDNESS"));
    assert!(out.contains("COLOR=\"#FF0000\""));
    out
}

fn entry_text(doc: &str, title: &str) -> String {
    let start = doc.find(&format!("TITLE=\"{title}\"")).expect("entry");
    let start = doc[..start].rfind("<ENTRY ").expect("entry start");
    let end = doc[start..].find("</ENTRY>\n").expect("entry end") + "</ENTRY>\n".len();
    doc[start..start + end].to_string()
}

#[test]
fn a_no_op_upsert_is_byte_identical() {
    let e = env();
    let before = std::fs::read(&e.nml).unwrap();
    let lib = read(&e.nml);
    upsert_with(&lib, &e.nml, WriteMode::Upsert, CuePolicy::Overwrite);
    assert_eq!(
        String::from_utf8(before).unwrap(),
        std::fs::read_to_string(&e.nml).unwrap()
    );

    let busy = busy_target(&e);
    std::fs::write(&e.nml, &busy).unwrap();
    let lib = read(&e.nml);
    upsert_with(&lib, &e.nml, WriteMode::Upsert, CuePolicy::Overwrite);
    assert_eq!(busy, std::fs::read_to_string(&e.nml).unwrap());
}

#[test]
fn upsert_changes_what_changed_and_keeps_the_rest() {
    let e = env();
    let source_lib = read(&e.nml);
    let target = busy_target(&e);
    std::fs::write(&e.nml, &target).unwrap();

    let mut lib = source_lib;
    lib.tracks[0].tags.title = Some("Renamed".into());
    lib.tracks[0].rating = Some(5);
    lib.tracks[0].bpm = Some(121.5);
    lib.tracks[0].grid.as_mut().unwrap().markers[0].bpm = 121.5;
    // New hot cue in slot 6, plus a memory cue at 9 s (the old cues stay in the list).
    let mut hot = Cue::new(CueKind::Cue, Ms(3000.0));
    hot.slot = Some(6);
    hot.name = Some("New".into());
    lib.tracks[0].cues.push(hot);
    // Track 1: nothing changes.
    // A new track and a new playlist.
    let mut nt = lib.tracks[2].clone();
    nt.location.path = e.tmp.path().join("click.flac");
    nt.tags.title = Some("Fresh".into());
    nt.extras.clear();
    let nid = lib.add_track(nt);
    lib.playlists
        .push(Node::playlist("Fresh list", vec![nid, TrackId(0)]));
    upsert_with(&lib, &e.nml, WriteMode::Upsert, CuePolicy::Overwrite);

    let out = std::fs::read_to_string(&e.nml).unwrap();
    // Unrelated and untouched entries are verbatim.
    assert_eq!(
        entry_text(&out, "Unrelated"),
        entry_text(&target, "Unrelated")
    );
    assert_eq!(
        entry_text(&out, "東京の夜"),
        entry_text(&target, "東京の夜"),
        "an unchanged track is byte-identical"
    );
    assert_eq!(
        entry_text(&out, "Rock &amp; Roll #1 (100% Mix)"),
        entry_text(&target, "Rock &amp; Roll #1 (100% Mix)")
    );
    // The edited entry keeps its unknown parts and the custom attribute of an unchanged cue.
    let edited = entry_text(&out, "Renamed");
    assert!(edited.contains("CUSTOM_ATTR=\"keep\""));
    assert!(edited.contains("<LOUDNESS PEAK_DB=\"-1.5\""));
    assert!(edited.contains("COLOR=\"#FF0000\""), "{edited}");
    assert!(edited.contains("RANKING=\"255\""));
    assert!(edited.contains("<TEMPO BPM=\"121.500000\" BPM_QUALITY=\"100.000000\">"));
    assert!(edited.contains("NAME=\"New\""));
    // Unrelated playlists and the smart list are still there.
    for needle in [
        "Keep Me",
        "_LOOPS",
        "SEARCH_EXPRESSION QUERY=\"$BPM &gt; 120\"",
        "Fresh list",
    ] {
        assert!(out.contains(needle), "{needle}");
    }
    let back = read(&e.nml);
    assert_eq!(back.tracks.len(), 5, "3 + unrelated + fresh");
    assert!(back.validate().is_empty());
    assert!(out.contains("<COLLECTION ENTRIES=\"5\">"));
    let fresh = back
        .tracks
        .iter()
        .find(|t| t.tags.title.as_deref() == Some("Fresh"))
        .unwrap();
    assert_eq!(fresh.cues.len(), 5);
    assert!(back
        .playlists
        .iter()
        .any(|n| matches!(n, Node::Smart { rules, .. } if rules.native.as_ref().is_some_and(|(_, x)| x.contains("$BPM &gt; 120")))));
}

#[test]
fn cue_policies() {
    let e = env();
    let target = busy_target(&e);
    let make = |policy: CuePolicy, mode: WriteMode| -> Library {
        std::fs::write(&e.nml, &target).unwrap();
        let mut lib = read(&e.nml);
        let t = &mut lib.tracks[0];
        t.cues.clear();
        let mut a = Cue::new(CueKind::Cue, Ms(100.0));
        a.slot = Some(0);
        a.name = Some("Mine A".into());
        let mut b = Cue::new(CueKind::Cue, Ms(200.0));
        b.slot = Some(5);
        b.name = Some("Mine F".into());
        t.cues = vec![a, b, Cue::new(CueKind::Cue, Ms(300.0))];
        upsert_with(&lib, &e.nml, mode, policy);
        read(&e.nml)
    };
    let names = |lib: &Library| -> Vec<(Option<u8>, Option<String>)> {
        let mut v: Vec<_> = lib.tracks[0]
            .cues
            .iter()
            .map(|c| (c.slot, c.name.clone()))
            .collect();
        v.sort();
        v
    };

    let skip = make(CuePolicy::Skip, WriteMode::Upsert);
    assert_eq!(skip.tracks[0].cues.len(), 5, "untouched");
    assert!(skip.tracks[0]
        .cues
        .iter()
        .all(|c| c.name.as_deref() != Some("Mine A")));

    let over = make(CuePolicy::Overwrite, WriteMode::Upsert);
    assert_eq!(names(&over).len(), 3);
    assert!(names(&over).contains(&(Some(5), Some("Mine F".into()))));

    let fill = make(CuePolicy::FillEmpty, WriteMode::Upsert);
    let n = names(&fill);
    assert_eq!(n.len(), 6, "5 existing + slot 5 from the source: {n:?}");
    assert!(n.contains(&(Some(5), Some("Mine F".into()))));
    assert!(
        n.contains(&(Some(0), Some("Start".into()))),
        "slot 0 kept: {n:?}"
    );
    assert!(!n.iter().any(|(_, name)| name.as_deref() == Some("Mine A")));
}

#[test]
fn empty_source_cues_do_not_wipe_in_upsert_but_do_in_replace() {
    let e = env();
    let target = busy_target(&e);
    std::fs::write(&e.nml, &target).unwrap();
    let mut lib = read(&e.nml);
    lib.tracks[0].cues.clear();
    upsert_with(&lib, &e.nml, WriteMode::Upsert, CuePolicy::Overwrite);
    assert_eq!(read(&e.nml).tracks[0].cues.len(), 5);
    upsert_with(&lib, &e.nml, WriteMode::Replace, CuePolicy::Overwrite);
    assert_eq!(read(&e.nml).tracks[0].cues.len(), 0);
}

#[test]
fn replace_removes_what_the_source_lacks_but_keeps_traktors_own_nodes() {
    let e = env();
    let source_lib = read(&e.nml);
    let target = busy_target(&e);
    std::fs::write(&e.nml, &target).unwrap();
    upsert_with(
        &source_lib,
        &e.nml,
        WriteMode::Replace,
        CuePolicy::Overwrite,
    );
    let out = std::fs::read_to_string(&e.nml).unwrap();
    assert!(
        !out.contains("Unrelated"),
        "the track the source lacks is gone"
    );
    assert!(!out.contains("Keep Me"), "so is the playlist");
    assert!(out.contains("_LOOPS"), "Traktor's own nodes stay");
    assert!(out.contains("<COLLECTION ENTRIES=\"3\">"));
    let back = read(&e.nml);
    assert!(back.validate().is_empty());
    assert!(!out.contains("click.wav"), "no dangling playlist keys");
}

#[test]
fn replace_prunes_playlist_entries_of_removed_tracks() {
    let e = env();
    let target = busy_target(&e);
    std::fs::write(&e.nml, &target).unwrap();
    // Source has only track 1 and no playlists: the others go, and the playlists that
    // referenced them are removed or emptied of them.
    let mut lib = read(&e.nml);
    lib.tracks.truncate(1);
    lib.playlists = vec![Node::playlist("Keep Me", vec![TrackId(0)])];
    upsert_with(&lib, &e.nml, WriteMode::Replace, CuePolicy::Overwrite);
    let back = read(&e.nml);
    assert_eq!(back.tracks.len(), 1);
    assert!(back.validate().is_empty());
    let keep = back
        .playlists
        .iter()
        .find(|n| n.name() == "Keep Me")
        .unwrap();
    assert_eq!(keep.track_ids(), [TrackId(0)]);
}

#[test]
fn unknown_versions_are_read_but_never_written() {
    let e = env();
    let text = std::fs::read_to_string(&e.nml)
        .unwrap()
        .replace("VERSION=\"19\"", "VERSION=\"21\"");
    std::fs::write(&e.nml, &text).unwrap();
    let lib = read(&e.nml);
    assert_eq!(lib.tracks.len(), 3);
    assert!(lib.extras.contains_key("traktor.read_warnings"));
    let opts = WriteOptions {
        mode: WriteMode::Upsert,
        ..WriteOptions::default()
    };
    let err = Traktor
        .write(&lib, &Location::file(&e.nml), &opts)
        .unwrap_err();
    assert!(
        matches!(err, TruelibError::UnsupportedVersion { ref found, .. } if found == "21"),
        "{err}"
    );
    assert_eq!(
        std::fs::read_to_string(&e.nml).unwrap(),
        text,
        "file untouched"
    );

    // Version 20 (Traktor 4) is fine and keeps its version.
    let v20 = text.replace("VERSION=\"21\"", "VERSION=\"20\"");
    std::fs::write(&e.nml, &v20).unwrap();
    let lib = read(&e.nml);
    upsert_with(&lib, &e.nml, WriteMode::Upsert, CuePolicy::Overwrite);
    assert_eq!(std::fs::read_to_string(&e.nml).unwrap(), v20);
    let out = e.tmp.path().join("v20.nml");
    upsert_with(&lib, &out, WriteMode::Create, CuePolicy::Overwrite);
    assert!(std::fs::read_to_string(&out)
        .unwrap()
        .contains("<NML VERSION=\"20\">"));
}

#[test]
fn upsert_into_a_missing_file_creates_it() {
    let e = env();
    let lib = read(&e.nml);
    let out = e.tmp.path().join("new.nml");
    let opts = WriteOptions {
        mode: WriteMode::Upsert,
        ..WriteOptions::default()
    };
    let rep = Traktor.write(&lib, &Location::file(&out), &opts).unwrap();
    assert!(out.is_file());
    assert_eq!(rep.notes.len(), 1);
}

#[test]
fn colours_and_unknown_cue_types_survive() {
    let e = env();
    // A cue of a type this crate does not know stays in the entry.
    let text = std::fs::read_to_string(&e.nml).unwrap().replace(
        "</ENTRY>\n<ENTRY MODIFIED_DATE=\"2026/12/8\" MODIFIED_TIME=\"21600\" TITLE=\"Rock",
        "<CUE_V2 NAME=\"Weird\" DISPL_ORDER=\"0\" TYPE=\"9\" START=\"1.000000\" LEN=\"0.000000\" REPEATS=\"-1\" HOTCUE=\"-1\"></CUE_V2>\n</ENTRY>\n<ENTRY MODIFIED_DATE=\"2026/12/8\" MODIFIED_TIME=\"21600\" TITLE=\"Rock",
    );
    assert!(text.contains("Weird"));
    std::fs::write(&e.nml, &text).unwrap();
    let mut lib = read(&e.nml);
    assert_eq!(lib.tracks[0].cues.len(), 5, "the unknown type is not a cue");
    lib.tracks[0].cues[0].color = Some(Rgb(1, 2, 3));
    lib.tracks[0].cues.push(Cue::new(CueKind::Cue, Ms(7000.0)));
    upsert_with(&lib, &e.nml, WriteMode::Upsert, CuePolicy::Overwrite);
    assert!(std::fs::read_to_string(&e.nml).unwrap().contains("Weird"));
    // Create from the model keeps it too, via extras.
    let out = e.tmp.path().join("c.nml");
    upsert_with(&lib, &out, WriteMode::Create, CuePolicy::Overwrite);
    assert!(std::fs::read_to_string(&out).unwrap().contains("Weird"));
}
