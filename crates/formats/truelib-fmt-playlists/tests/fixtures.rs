//! Snapshot and round-trip tests on the synthetic fixtures (copied to temp dirs first).

mod common;

use common::*;
use truelib_core::test_support::assert_library_eq_under;
use truelib_core::{Location, ReadOptions};
use truelib_fmt_playlists::{FILE_CAPABILITIES, ITUNES_CAPABILITIES};

#[test]
fn snapshot_m3u() {
    let (audio, lists) = prepare("m3u");
    let f = format("m3u");
    let lib = normalize(read(&*f, &lists.path().join("playlist.m3u")), audio.path());
    insta::assert_json_snapshot!("m3u", lib);
    assert!(lib.validate().is_empty());
}

#[test]
fn snapshot_m3u8() {
    let (audio, lists) = prepare("m3u");
    let f = format("m3u");
    let lib = normalize(read(&*f, &lists.path().join("playlist.m3u8")), audio.path());
    insta::assert_json_snapshot!("m3u8", lib);
}

#[test]
fn snapshot_m3u_directory_reads_both_files() {
    let (audio, lists) = prepare("m3u");
    let f = format("m3u");
    let lib = normalize(read_dir(&*f, lists.path()), audio.path());
    assert_eq!(playlist_paths(&lib), ["playlist", "playlist"]);
    // The two files share the Rock & Roll track: 3 + 3 entries over 5 distinct tracks.
    assert_eq!(lib.tracks.len(), 5);
}

#[test]
fn snapshot_m3u8_with_audio_tags() {
    let (audio, lists) = prepare("m3u");
    let f = format("m3u");
    let opts = ReadOptions {
        read_audio_tags: true,
        ..ReadOptions::default()
    };
    let lib = f
        .read(&Location::file(lists.path().join("playlist.m3u8")), &opts)
        .expect("read");
    let mp3 = &lib.tracks[0];
    assert_eq!(mp3.file.codec, Some(truelib_core::model::Codec::Mp3));
    assert!(mp3.file.duration_ms.is_some());
    assert!(mp3.file.size.is_some());
    let mut lib = normalize(lib, audio.path());
    // Encoder-dependent values stay out of the snapshot.
    for t in &mut lib.tracks {
        t.file.size = None;
        t.file.duration_ms = None;
        t.file.bitrate = None;
    }
    insta::assert_json_snapshot!("m3u8_audio_tags", lib);
}

#[test]
fn snapshot_pls() {
    let (audio, lists) = prepare("pls");
    let f = format("pls");
    let lib = normalize(read(&*f, &lists.path().join("playlist.pls")), audio.path());
    insta::assert_json_snapshot!("pls", lib);
}

#[test]
fn snapshot_xspf() {
    let (audio, lists) = prepare("xspf");
    let f = format("xspf");
    let lib = normalize(read(&*f, &lists.path().join("playlist.xspf")), audio.path());
    insta::assert_json_snapshot!("xspf", lib);
}

#[test]
fn snapshot_itunes_xml() {
    let (audio, lists) = prepare("itunes-xml");
    let f = format("itunes-xml");
    let lib = normalize(
        read(&*f, &lists.path().join("iTunes Library.xml")),
        audio.path(),
    );
    insta::assert_json_snapshot!("itunes_xml", lib);
    assert_eq!(
        playlist_paths(&lib),
        ["Synthetic Folder/Playlist A", "Playlist B"]
    );
    // The folder holds only Playlist A; the folder's own items are ignored.
    assert_eq!(lib.tracks[0].rating, Some(3));
    assert_eq!(lib.tracks[0].play_count, Some(2));
    assert_eq!(lib.tracks[0].bpm, Some(120.0));
}

/// read -> write(Create) -> read for every fixture, in directory and single-file mode.
#[test]
fn round_trip_every_fixture() {
    let cases = [
        ("m3u", "playlist.m3u8", &FILE_CAPABILITIES),
        ("pls", "playlist.pls", &FILE_CAPABILITIES),
        ("xspf", "playlist.xspf", &FILE_CAPABILITIES),
        ("itunes-xml", "iTunes Library.xml", &ITUNES_CAPABILITIES),
    ];
    for (id, file, caps) in cases {
        let (_audio, lists) = prepare(id);
        let f = format(id);
        let a = read(&*f, &lists.path().join(file));
        let out = tempfile::tempdir().expect("tempdir");

        // single file
        let target = out.path().join(file);
        write(&*f, &a, &Location::file(&target));
        assert_library_eq_under(caps, &a, &read(&*f, &target));

        // directory (iTunes: the file inside it)
        let dir = out.path().join("tree");
        write(&*f, &a, &Location::directory(&dir));
        assert_library_eq_under(caps, &a, &read_dir(&*f, &dir));
    }
}

#[test]
fn detect_never_panics_and_playlists_have_no_default_location() {
    for f in truelib_fmt_playlists::formats() {
        let found = f.detect();
        if f.id().as_str() != "itunes-xml" {
            assert!(found.is_empty());
        }
    }
}
