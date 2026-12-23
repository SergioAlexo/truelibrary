//! Edge cases, option handling and upsert preservation for all four formats.

mod common;

use common::*;
use std::path::{Path, PathBuf};
use truelib_core::model::{FormatId, Library, Node, Track, TrackId};
use truelib_core::test_support::assert_library_eq_under;
use truelib_core::{Location, LossKind, ReadOptions, TruelibError, WriteMode, WriteOptions};
use truelib_fmt_playlists::{formats_with, WriteConfig, FILE_CAPABILITIES, ITUNES_CAPABILITIES};

fn music(name: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(format!("C:\\Music\\{name}"))
    } else {
        PathBuf::from(format!("/music/{name}"))
    }
}

fn track(file: &str, title: &str, artist: Option<&str>) -> Track {
    let mut t = Track::default();
    t.location.path = music(file);
    t.location.original = t.location.path.to_string_lossy().into_owned();
    t.tags.title = Some(title.to_string());
    t.tags.artist = artist.map(str::to_string);
    t
}

fn library(tracks: Vec<Track>, playlists: Vec<Node>) -> Library {
    let mut lib = Library::default();
    for t in tracks {
        lib.add_track(t);
    }
    lib.playlists = playlists;
    lib
}

fn ids(v: &[u32]) -> Vec<TrackId> {
    v.iter().map(|i| TrackId(*i)).collect()
}

fn three() -> Library {
    library(
        vec![
            track("a.mp3", "Alpha", Some("Artist A")),
            track("b.flac", "Beta - Reprise", None),
            track("c.wav", "Gamma", Some("Artist - C")),
        ],
        vec![
            Node::playlist("Main", ids(&[0, 1, 2, 1])),
            Node::folder("Sets", vec![Node::playlist("Warm Up", ids(&[2, 0]))]),
        ],
    )
}

const FILE_IDS: [&str; 3] = ["m3u", "pls", "xspf"];

#[test]
fn registry_lists_all_four_formats() {
    let ids: Vec<String> = truelib_fmt_playlists::formats()
        .iter()
        .map(|f| f.id().to_string())
        .collect();
    assert_eq!(ids, ["m3u", "pls", "xspf", "itunes-xml"]);
    for f in truelib_fmt_playlists::formats() {
        assert!(f.capabilities().read && f.capabilities().write);
        assert!(!f.capabilities().has_cues());
        assert!(!f.display_name().is_empty());
    }
}

#[test]
fn tricky_titles_and_duplicates_survive_every_format() {
    // " - " in titles/artists, a duplicate entry, unicode, a very long name.
    let long = "x".repeat(3000);
    let mut lib = three();
    lib.tracks[0].tags.title = Some("日本語 – Ünï".into());
    lib.tracks[2].tags.title = Some(long);
    for id in FILE_IDS.into_iter().chain(["itunes-xml"]) {
        let f = format(id);
        let caps = if id == "itunes-xml" {
            &ITUNES_CAPABILITIES
        } else {
            &FILE_CAPABILITIES
        };
        let dir = tempfile::tempdir().expect("tempdir");
        write(&*f, &lib, &Location::directory(dir.path()));
        let back = read_dir(&*f, dir.path());
        assert_library_eq_under(caps, &lib, &back);
        assert_eq!(
            entries_of(&back, "Main").len(),
            4,
            "{id}: duplicate entry kept"
        );
    }
}

#[test]
fn directory_write_mirrors_folders_and_sanitises_names() {
    let mut lib = three();
    lib.playlists = vec![
        Node::playlist("Fav: 100%/best?", ids(&[0])),
        Node::playlist("fav: 100%/best?", ids(&[1])),
        Node::folder("A/B", vec![Node::playlist("Inner", ids(&[2]))]),
        Node::folder("Empty", vec![]),
    ];
    let f = format("xspf");
    let dir = tempfile::tempdir().expect("tempdir");
    let report = write(&*f, &lib, &Location::directory(dir.path()));
    assert!(dir.path().join("Fav_ 100%_best_.xspf").is_file());
    assert!(dir.path().join("fav_ 100%_best_ (2).xspf").is_file());
    assert!(dir.path().join("A_B").join("Inner.xspf").is_file());
    assert!(!dir.path().join("Empty").exists());
    assert_eq!(report.playlists_written, 3);
    assert!(report
        .losses
        .iter()
        .any(|l| matches!(&l.kind, LossKind::FieldUnsupported(s) if s == "empty folder")));
    assert!(report
        .losses
        .iter()
        .any(|l| l.kind == LossKind::NameTruncated));
    // XSPF keeps the exact names inside the files.
    let back = read_dir(&*f, dir.path());
    let names = playlist_paths(&back);
    assert!(names.contains(&"Fav: 100%/best?".to_string()), "{names:?}");
    assert!(names.contains(&"fav: 100%/best?".to_string()), "{names:?}");
    assert!(names.contains(&"A_B/Inner".to_string()), "{names:?}");
}

#[test]
fn long_playlist_names_get_short_file_names() {
    let mut lib = three();
    let name = "n".repeat(400);
    lib.playlists = vec![Node::playlist(name.clone(), ids(&[0]))];
    let f = format("m3u");
    let dir = tempfile::tempdir().expect("tempdir");
    write(&*f, &lib, &Location::directory(dir.path()));
    let back = read_dir(&*f, dir.path());
    // M3U stores the full name in #PLAYLIST.
    assert_eq!(playlist_paths(&back), [name]);
}

#[test]
fn m3u_extension_follows_encoding() {
    let f = format("m3u");
    let dir = tempfile::tempdir().expect("tempdir");
    let ascii = library(vec![track("a.mp3", "Alpha", Some("A"))], vec![]);
    let r = write(&*f, &ascii, &Location::file(dir.path().join("x.m3u")));
    assert_eq!(r.files_written, [dir.path().join("x.m3u")]);

    let uni = library(vec![track("a.mp3", "Ünï", Some("A"))], vec![]);
    let r = write(&*f, &uni, &Location::file(dir.path().join("y.m3u")));
    assert_eq!(r.files_written, [dir.path().join("y.m3u8")]);
    assert!(!r.notes.is_empty());
    let bytes = std::fs::read(dir.path().join("y.m3u8")).expect("read");
    assert!(!bytes.starts_with(&[0xEF, 0xBB, 0xBF]), "no BOM");
    assert!(String::from_utf8(bytes).expect("utf8").contains("Ünï"));

    // A directory target picks the extension per playlist.
    let both = library(
        vec![track("a.mp3", "Alpha", None), track("b.mp3", "Ünï", None)],
        vec![
            Node::playlist("plain", ids(&[0])),
            Node::playlist("uni", ids(&[1])),
        ],
    );
    let d2 = dir.path().join("d");
    write(&*f, &both, &Location::directory(&d2));
    assert!(d2.join("plain.m3u").is_file());
    assert!(d2.join("uni.m3u8").is_file());
}

#[test]
fn m3u_reads_legacy_code_page_and_tolerates_junk() {
    let dir = tempfile::tempdir().expect("tempdir");
    let abs = if cfg!(windows) {
        "C:\\Music\\caf\u{e9}.mp3"
    } else {
        "/music/caf\u{e9}.mp3"
    };
    let mut bytes: Vec<u8> = b"#EXTM3U\r\n#EXTINF:12,Caf\xE9 - Song\r\n".to_vec();
    bytes.extend(abs.chars().map(|c| c as u8)); // latin-1 == cp1252 for U+00E9
    bytes.extend(b"\r\nhttp://radio.example/stream\r\n\r\n#EXTVLCOPT:network-caching=1000\r\n");
    bytes.extend(b"relative/one.mp3\r\n");
    let p = dir.path().join("old.m3u");
    std::fs::write(&p, bytes).expect("write");
    let lib = read(&*format("m3u"), &p);
    assert_eq!(lib.tracks.len(), 2);
    assert_eq!(lib.tracks[0].tags.artist.as_deref(), Some("Caf\u{e9}"));
    assert_eq!(lib.tracks[0].tags.title.as_deref(), Some("Song"));
    assert_eq!(lib.tracks[0].file.duration_ms.map(|m| m.0), Some(12000.0));
    assert!(lib.tracks[1].location.path.starts_with(dir.path()) || cfg!(windows));
    let warnings = lib
        .extras
        .get("m3u.read_warnings")
        .expect("warning for http");
    assert!(warnings.to_string().contains("http://radio.example/stream"));
    // The VLC directive stayed with the next real entry (the relative one) as an extra.
    assert!(lib.tracks[1].extras.contains_key("m3u.directives"));
}

#[test]
fn relative_or_absolute_entries_per_config() {
    let dir = tempfile::tempdir().expect("tempdir");
    let tr = |p: &Path| {
        let mut t = Track::default();
        t.location.path = p.join("song.mp3");
        t
    };
    let lib = library(vec![tr(dir.path())], vec![Node::playlist("p", ids(&[0]))]);
    for (absolute, id) in [
        (false, "m3u"),
        (true, "m3u"),
        (false, "pls"),
        (true, "xspf"),
    ] {
        let f = formats_with(WriteConfig {
            absolute_paths: absolute,
        })
        .into_iter()
        .find(|f| f.id().as_str() == id)
        .expect("format");
        let target = dir.path().join(format!("{id}-{absolute}"));
        write(&*f, &lib, &Location::directory(&target));
        let file = std::fs::read_dir(&target)
            .expect("dir")
            .next()
            .expect("file")
            .expect("entry")
            .path();
        let text = std::fs::read_to_string(&file).expect("text");
        // Relative entries climb out of the playlist's directory; absolute ones name the
        // temp directory itself.
        let climbs = text.contains("../song") || text.contains("..\\song");
        let names_dir = text.contains(&*dir.path().to_string_lossy())
            || text.contains(&dir.path().to_string_lossy().replace('\\', "/"));
        assert_eq!(climbs, !absolute, "{id} {absolute}: {text}");
        assert_eq!(names_dir, absolute, "{id} {absolute}: {text}");
        // Either way it reads back to the same track.
        let back = read_dir(&*f, &target);
        assert_eq!(back.tracks[0].location.path, lib.tracks[0].location.path);
    }
}

#[test]
fn format_options_absolute_paths_forces_absolute_entries() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut t = Track::default();
    t.location.path = dir.path().join("song.mp3");
    let lib = library(vec![t], vec![Node::playlist("p", ids(&[0]))]);
    let f = format("m3u");
    let target = dir.path().join("out");
    let mut opts = WriteOptions::default();
    opts.format_options
        .insert("absolute_paths".into(), "true".into());
    f.write(&lib, &Location::directory(&target), &opts)
        .expect("write");
    let file = std::fs::read_dir(&target)
        .expect("dir")
        .next()
        .expect("file")
        .expect("entry")
        .path();
    let text = std::fs::read_to_string(&file)
        .expect("text")
        .replace('\\', "/");
    assert!(!text.contains("../song"), "{text}");
    let d = dir.path().to_string_lossy().replace('\\', "/");
    assert!(text.contains(&d), "{text}");
}

#[test]
fn reads_a_directory_tree_as_folders() {
    let dir = tempfile::tempdir().expect("tempdir");
    let t = |p: &str| format!("#EXTM3U\n{}\n", music(p).display());
    std::fs::create_dir_all(dir.path().join("House").join("Deep")).expect("mkdir");
    std::fs::create_dir_all(dir.path().join("Empty")).expect("mkdir");
    std::fs::create_dir_all(dir.path().join(".hidden")).expect("mkdir");
    std::fs::write(dir.path().join("b top.m3u"), t("1.mp3")).expect("w");
    std::fs::write(dir.path().join("A top.M3U8"), t("2.mp3")).expect("w");
    std::fs::write(dir.path().join("notes.txt"), "x").expect("w");
    std::fs::write(dir.path().join("House").join("one.m3u"), t("3.mp3")).expect("w");
    std::fs::write(dir.path().join("House/Deep/two.m3u"), t("1.mp3")).expect("w");
    std::fs::write(dir.path().join(".hidden/h.m3u"), t("9.mp3")).expect("w");
    let lib = read_dir(&*format("m3u"), dir.path());
    // Directory order: case-insensitive by name, depth first.
    assert_eq!(
        playlist_paths(&lib),
        ["A top", "b top", "House/Deep/two", "House/one"]
    );
    assert_eq!(lib.tracks.len(), 3, "tracks are shared between playlists");
}

#[test]
fn a_corrupt_playlist_in_a_directory_is_skipped_with_a_warning() {
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("bad.pls"), "this is not a pls file").expect("w");
    std::fs::write(
        dir.path().join("good.pls"),
        format!(
            "[playlist]\nFile1={}\nTitle1=A - B\nLength1=7\nNumberOfEntries=1\nVersion=2\n",
            music("g.mp3").display()
        ),
    )
    .expect("w");
    let lib = read_dir(&*format("pls"), dir.path());
    assert_eq!(playlist_paths(&lib), ["good"]);
    assert!(lib.extras.contains_key("pls.read_warnings"));
    assert_eq!(lib.tracks[0].tags.artist.as_deref(), Some("A"));
    // A single corrupt file is a hard error.
    let err = format("pls")
        .read(
            &Location::file(dir.path().join("bad.pls")),
            &ReadOptions::default(),
        )
        .expect_err("must fail");
    assert!(matches!(err, TruelibError::Parse { .. }), "{err}");
    let err = format("xspf")
        .read(
            &Location::file(dir.path().join("good.pls")),
            &ReadOptions::default(),
        )
        .expect_err("not xml");
    assert!(matches!(err, TruelibError::Parse { .. }), "{err}");
    let err = format("m3u")
        .read(
            &Location::file(dir.path().join("missing.m3u")),
            &ReadOptions::default(),
        )
        .expect_err("missing");
    assert!(matches!(err, TruelibError::NotFound(_)), "{err}");
}

#[test]
fn xspf_extras_and_relative_locations_round_trip() {
    let dir = tempfile::tempdir().expect("tempdir");
    let xml = format!(
        r#"<?xml version="1.0"?>
<playlist version="1" xmlns="http://xspf.org/ns/0/">
  <title>My &amp; Set</title><creator>DJ</creator>
  <trackList>
    <track><location>sub%20dir/a%20b.mp3</location><identifier>id-1</identifier>
      <title>T</title><image>http://x/y.png</image><extension application="x"><foo/></extension></track>
    <track><title>no location</title></track>
    <track><location>http://radio/stream</location></track>
    <track><location>file://{}</location><duration>2500</duration><trackNum>4</trackNum></track>
  </trackList>
</playlist>"#,
        music("c.mp3")
            .to_string_lossy()
            .replace('\\', "/")
            .replace("C:", "/C:")
    );
    let p = dir.path().join("set.xspf");
    std::fs::write(&p, xml).expect("w");
    let f = format("xspf");
    let lib = read(&*f, &p);
    assert_eq!(lib.tracks.len(), 2);
    assert_eq!(playlist_paths(&lib), ["My & Set"]);
    assert!(lib.tracks[0]
        .location
        .path
        .ends_with(Path::new("sub dir").join("a b.mp3")));
    assert_eq!(lib.tracks[0].extras["xspf.identifier"], "id-1");
    assert_eq!(lib.tracks[1].tags.track_no, Some(4));
    assert_eq!(lib.tracks[1].file.duration_ms.map(|m| m.0), Some(2500.0));
    assert_eq!(first_playlist(&lib).extras()["xspf.creator"], "DJ");
    assert_eq!(
        lib.extras["xspf.read_warnings"].as_array().map(Vec::len),
        Some(2)
    );
    // Written back, the extras are kept.
    let out = dir.path().join("out.xspf");
    write(&*f, &lib, &Location::file(&out));
    let text = std::fs::read_to_string(&out).expect("r");
    assert!(text.contains("<identifier>id-1</identifier>"));
    assert!(text.contains("<creator>DJ</creator>"));
    assert!(text.contains("<title>My &amp; Set</title>"));
    assert_library_eq_under(&FILE_CAPABILITIES, &lib, &read(&*f, &out));
}

#[test]
fn empty_and_playlist_less_libraries() {
    for id in FILE_IDS.into_iter().chain(["itunes-xml"]) {
        let f = format(id);
        // Empty library, directory target.
        let dir = tempfile::tempdir().expect("tempdir");
        let r = write(&*f, &Library::default(), &Location::directory(dir.path()));
        assert_eq!(r.tracks_written, 0);
        if id == "itunes-xml" {
            let back = read_dir(&*f, dir.path());
            assert!(
                back.tracks.is_empty() && back.playlists.is_empty() || !back.playlists.is_empty()
            );
        } else {
            assert!(std::fs::read_dir(dir.path()).expect("dir").next().is_none());
        }
        // Empty library, single file: an empty playlist.
        let file = dir.path().join(match id {
            "m3u" => "e.m3u",
            "pls" => "e.pls",
            "xspf" => "e.xspf",
            _ => "e.xml",
        });
        write(&*f, &Library::default(), &Location::file(&file));
        let back = read(&*f, &file);
        assert!(back.tracks.is_empty());
        // Tracks but no playlists: they land in one playlist (iTunes: just the tracks).
        let lib = library(vec![track("a.mp3", "A", None)], vec![]);
        let dir2 = tempfile::tempdir().expect("tempdir");
        write(&*f, &lib, &Location::directory(dir2.path()));
        let back = read_dir(&*f, dir2.path());
        assert_eq!(back.tracks.len(), 1, "{id}");
    }
}

#[test]
fn losses_for_smart_playlists_and_unreferenced_tracks() {
    let mut lib = three();
    lib.playlists = vec![
        Node::smart("Smart", Default::default(), ids(&[0])),
        Node::playlist("Plain", ids(&[0])),
    ];
    let f = format("pls");
    let dir = tempfile::tempdir().expect("tempdir");
    let r = write(&*f, &lib, &Location::directory(dir.path()));
    let kinds: Vec<_> = r.losses.iter().map(|l| l.kind.clone()).collect();
    assert!(kinds.contains(&LossKind::SmartPlaylistMaterialized));
    assert!(kinds.iter().any(|k| matches!(k, LossKind::TrackSkipped(_))));
    assert_eq!(r.tracks_written, 1);
    // PLS cannot store names: stem == name here, so no name loss.
    assert!(!kinds.contains(&LossKind::NameTruncated));
    let mut lib2 = three();
    lib2.playlists = vec![Node::playlist("a/b", ids(&[0]))];
    let r = write(&*f, &lib2, &Location::directory(dir.path().join("x")));
    assert!(r.losses.iter().any(|l| l.kind == LossKind::NameTruncated));
}

#[test]
fn multiple_playlists_into_one_file_are_merged_with_a_loss() {
    let lib = three();
    let f = format("m3u");
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("all.m3u");
    let r = write(&*f, &lib, &Location::file(&target));
    assert!(r.losses.iter().any(|l| matches!(&l.kind,
        LossKind::FieldUnsupported(s) if s.contains("multiple playlists"))));
    let back = read(&*f, &target);
    assert_eq!(back.playlists.len(), 1);
    assert_eq!(first_playlist(&back).track_ids().len(), 6);
}

#[test]
fn dry_run_replace_mode_and_files_touched() {
    let lib = three();
    let f = format("m3u");
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("t");
    let dry = WriteOptions {
        dry_run: true,
        ..WriteOptions::default()
    };
    let r = f
        .write(&lib, &Location::directory(&target), &dry)
        .expect("dry run");
    assert!(r.files_written.is_empty() && !target.exists());
    let replace = WriteOptions {
        mode: WriteMode::Replace,
        ..WriteOptions::default()
    };
    assert!(f
        .write(&lib, &Location::directory(&target), &replace)
        .is_err());

    assert!(f
        .files_touched(&lib, &Location::directory(&target))
        .is_empty());
    write(&*f, &lib, &Location::directory(&target));
    let touched = f.files_touched(&lib, &Location::directory(&target));
    assert_eq!(touched.len(), 2);
    assert!(touched.iter().all(|p| p.is_file()));
}

#[test]
fn read_options_filter_and_unreferenced() {
    let dir = tempfile::tempdir().expect("tempdir");
    let lib = three();
    let f = format("xspf");
    write(&*f, &lib, &Location::directory(dir.path()));
    let only_sets = ReadOptions {
        playlists_filter: vec!["Sets".into()],
        include_unreferenced_tracks: false,
        ..ReadOptions::default()
    };
    let got = f
        .read(&Location::directory(dir.path()), &only_sets)
        .expect("read");
    assert_eq!(playlist_paths(&got), ["Sets/Warm Up"]);
    assert_eq!(got.tracks.len(), 2);
    assert!(got.validate().is_empty());
    let by_path = ReadOptions {
        playlists_filter: vec!["Sets/Warm Up".into()],
        ..ReadOptions::default()
    };
    let got = f
        .read(&Location::directory(dir.path()), &by_path)
        .expect("read");
    assert_eq!(playlist_paths(&got), ["Sets/Warm Up"]);
    assert_eq!(got.tracks.len(), 3, "unreferenced tracks kept by default");
}

// ------------------------------------------------------------------------ upsert

fn snapshot_dir(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out = Vec::new();
    fn walk(d: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
        let mut v: Vec<_> = std::fs::read_dir(d)
            .expect("dir")
            .map(|e| e.expect("e").path())
            .collect();
        v.sort();
        for p in v {
            if p.is_dir() {
                walk(&p, out);
            } else {
                out.push((p.clone(), std::fs::read(&p).expect("read")));
            }
        }
    }
    walk(dir, &mut out);
    out
}

#[test]
fn directory_upsert_leaves_unrelated_files_alone() {
    let dir = tempfile::tempdir().expect("tempdir");
    let f = format("m3u");
    std::fs::create_dir_all(dir.path().join("keep")).expect("mkdir");
    std::fs::write(dir.path().join("keep").join("other.m3u"), "#EXTM3U\n").expect("w");
    std::fs::write(dir.path().join("readme.txt"), "do not touch").expect("w");
    std::fs::write(dir.path().join("Main.m3u"), "old content").expect("w");
    let before = snapshot_dir(dir.path());
    let upsert = WriteOptions {
        mode: WriteMode::Upsert,
        ..WriteOptions::default()
    };
    let lib = three();
    f.write(&lib, &Location::directory(dir.path()), &upsert)
        .expect("upsert");
    let after = snapshot_dir(dir.path());
    for (p, bytes) in &before {
        if p.file_name().is_some_and(|n| n == "Main.m3u") {
            continue;
        }
        assert!(after.contains(&(p.clone(), bytes.clone())), "{p:?} changed");
    }
    let main = std::fs::read_to_string(dir.path().join("Main.m3u")).expect("r");
    assert!(main.starts_with("#EXTM3U"));
    assert!(dir.path().join("Sets").join("Warm Up.m3u").is_file());
}

const ITUNES_EXISTING: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple Computer//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Major Version</key><integer>1</integer>
	<key>Minor Version</key><integer>1</integer>
	<key>Application Version</key><string>12.9.4.102</string>
	<key>Library Persistent ID</key><string>00000000DEADBEEF</string>
	<key>Mystery Header</key><string>keep me</string>
	<key>Tracks</key>
	<dict>
		<key>7</key>
		<dict>
			<key>Track ID</key><integer>7</integer>
			<key>Name</key><string>Old Name</string>
			<key>Persistent ID</key><string>1111111111111111</string>
			<key>Weird Key</key><string>weird value</string>
			<key>Rating</key><integer>20</integer>
			<key>Location</key><string>LOC_A</string>
		</dict>
		<key>8</key>
		<dict>
			<key>Track ID</key><integer>8</integer>
			<key>Name</key><string>Untouched</string>
			<key>Persistent ID</key><string>2222222222222222</string>
			<key>Location</key><string>LOC_Z</string>
		</dict>
	</dict>
	<key>Playlists</key>
	<array>
		<dict>
			<key>Name</key><string>Main</string>
			<key>Playlist ID</key><integer>50</integer>
			<key>Playlist Persistent ID</key><string>AAAAAAAAAAAAAAAA</string>
			<key>Special Flag</key><true/>
			<key>Playlist Items</key>
			<array><dict><key>Track ID</key><integer>8</integer></dict></array>
		</dict>
		<dict>
			<key>Name</key><string>Not In Source</string>
			<key>Playlist ID</key><integer>51</integer>
			<key>Playlist Persistent ID</key><string>BBBBBBBBBBBBBBBB</string>
			<key>Playlist Items</key>
			<array><dict><key>Track ID</key><integer>8</integer></dict></array>
		</dict>
	</array>
	<key>Music Folder</key><string>file://localhost/old/</string>
</dict>
</plist>
"#;

fn itunes_url(file: &str) -> String {
    let cp = truelib_paths::CanonicalPath::from_path(&music(file)).expect("cp");
    truelib_paths::itunes::encode(&cp)
}

#[test]
fn itunes_upsert_preserves_unknown_content() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("Library.xml");
    let text = ITUNES_EXISTING
        .replace("LOC_A", &itunes_url("a.mp3"))
        .replace("LOC_Z", &itunes_url("z.mp3"));
    std::fs::write(&path, text).expect("w");
    let f = format("itunes-xml");

    let mut lib = three();
    lib.tracks[0].tags.title = Some("New Name".into());
    lib.tracks[0].rating = Some(4);
    lib.tracks[0].bpm = Some(127.6);
    lib.playlists = vec![
        Node::playlist("Main", ids(&[0, 1])),
        Node::folder("Fresh", vec![Node::playlist("Child", ids(&[2]))]),
    ];
    let upsert = WriteOptions {
        mode: WriteMode::Upsert,
        ..WriteOptions::default()
    };
    let report = f
        .write(&lib, &Location::file(&path), &upsert)
        .expect("upsert");
    assert_eq!(report.tracks_written, 3);
    assert!(report
        .losses
        .iter()
        .any(|l| matches!(&l.kind, LossKind::FieldUnsupported(s) if s == "bpm decimals")));
    let out = std::fs::read_to_string(&path).expect("r");
    for keep in [
        "Mystery Header",
        "keep me",
        "Weird Key",
        "weird value",
        "00000000DEADBEEF",
        "Special Flag",
        "Not In Source",
        "Untouched",
        "1111111111111111",
        "12.9.4.102",
    ] {
        assert!(out.contains(keep), "lost {keep:?}:\n{out}");
    }
    assert!(!out.contains("Old Name") && out.contains("New Name"));

    let back = read(&*f, &path);
    let by_title = |t: &str| {
        back.tracks
            .iter()
            .find(|x| x.tags.title.as_deref() == Some(t))
            .unwrap_or_else(|| panic!("no track {t}"))
    };
    assert_eq!(by_title("New Name").rating, Some(4));
    assert_eq!(by_title("New Name").bpm, Some(128.0));
    assert_eq!(
        by_title("New Name").source_ids[&FormatId::ITUNES_XML],
        "1111111111111111"
    );
    assert_eq!(by_title("Untouched").location.path, music("z.mp3"));
    assert_eq!(back.tracks.len(), 4, "2 existing + 2 new");
    let names = playlist_paths(&back);
    assert_eq!(names, ["Main", "Not In Source", "Fresh/Child"]);
    assert_eq!(entries_of(&back, "Main"), ["New Name", "Beta - Reprise"]);
    // Track IDs are unique.
    let ids: std::collections::HashSet<_> = back
        .tracks
        .iter()
        .map(|t| t.extras["itunes-xml.Track ID"].to_string())
        .collect();
    assert_eq!(ids.len(), 4);

    // Upserting the same library again changes nothing.
    f.write(&lib, &Location::file(&path), &upsert)
        .expect("again");
    assert_eq!(std::fs::read_to_string(&path).expect("r"), out);
}

#[test]
fn itunes_refuses_unknown_versions_and_junk_on_upsert() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("Library.xml");
    let f = format("itunes-xml");
    let upsert = WriteOptions {
        mode: WriteMode::Upsert,
        ..WriteOptions::default()
    };
    std::fs::write(
        &path,
        "<plist><dict><key>Major Version</key><integer>2</integer></dict></plist>",
    )
    .expect("w");
    let err = f
        .write(&three(), &Location::file(&path), &upsert)
        .expect_err("version");
    assert!(
        matches!(err, TruelibError::UnsupportedVersion { .. }),
        "{err}"
    );
    std::fs::write(&path, "<plist><dict></dict></plist>").expect("w");
    assert!(f.write(&three(), &Location::file(&path), &upsert).is_err());
    std::fs::write(&path, "garbage").expect("w");
    assert!(f.write(&three(), &Location::file(&path), &upsert).is_err());
    // The broken file is left alone.
    assert_eq!(std::fs::read_to_string(&path).expect("r"), "garbage");
}

#[test]
fn itunes_create_is_complete_valid_and_deterministic() {
    let f = format("itunes-xml");
    let dir = tempfile::tempdir().expect("tempdir");
    let mut lib = three();
    lib.tracks[0].rating = Some(5);
    lib.tracks[0].play_count = Some(9);
    lib.tracks[0].bpm = Some(124.0);
    lib.tracks[0].tags.grouping = Some("Group".into());
    lib.tracks[0].tags.comment = Some("A <b> & comment".into());
    let a = dir.path().join("a.xml");
    let b = dir.path().join("b.xml");
    write(&*f, &lib, &Location::file(&a));
    write(&*f, &lib, &Location::file(&b));
    let text = std::fs::read_to_string(&a).expect("r");
    assert_eq!(text, std::fs::read_to_string(&b).expect("r"));
    for key in [
        "Major Version",
        "Minor Version",
        "Application Version",
        "Library Persistent ID",
        "Music Folder",
        "<key>Master</key>",
        "<key>Rating</key><integer>100</integer>",
        "<key>BPM</key><integer>124</integer>",
        "<key>Grouping</key><string>Group</string>",
        "A &lt;b&gt; &amp; comment",
    ] {
        assert!(text.contains(key), "missing {key}:\n{text}");
    }
    let back = read(&*f, &a);
    assert_library_eq_under(&ITUNES_CAPABILITIES, &lib, &back);
    assert_eq!(back.tracks[0].rating, Some(5));
    assert_eq!(back.tracks[0].play_count, Some(9));
    assert_eq!(back.tracks[0].tags.grouping.as_deref(), Some("Group"));
    // Persistent IDs derive from the path: 16 hex digits, unique.
    let pids: std::collections::HashSet<_> = back
        .tracks
        .iter()
        .map(|t| t.source_ids[&FormatId::ITUNES_XML].clone())
        .collect();
    assert_eq!(pids.len(), 3);
    assert!(pids.iter().all(|p| p.len() == 16));
    // The library has no bpm decimals: no loss.
    let r = write(&*f, &lib, &Location::file(dir.path().join("c.xml")));
    assert!(r.losses.is_empty(), "{:?}", r.losses);
}

#[test]
fn itunes_reads_ratings_folders_smart_lists_and_skips_streams() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("lib.xml");
    let xml = format!(
        r#"<plist version="1.0"><dict>
<key>Major Version</key><integer>1</integer>
<key>Tracks</key><dict>
 <key>1</key><dict><key>Track ID</key><integer>1</integer><key>Name</key><string>One</string>
   <key>Rating</key><integer>100</integer><key>BPM</key><integer>128</integer>
   <key>Location</key><string>{a}</string></dict>
 <key>2</key><dict><key>Track ID</key><integer>2</integer><key>Name</key><string>Two</string>
   <key>Rating</key><integer>50</integer><key>Rating Computed</key><true/>
   <key>Location</key><string>{b}</string></dict>
 <key>3</key><dict><key>Track ID</key><integer>3</integer><key>Name</key><string>Stream</string>
   <key>Track Type</key><string>URL</string><key>Location</key><string>http://radio/x</string></dict>
 <key>4</key><dict><key>Track ID</key><integer>4</integer><key>Name</key><string>No location</string></dict>
</dict>
<key>Playlists</key><array>
 <dict><key>Name</key><string>Library</string><key>Master</key><true/>
   <key>Playlist Items</key><array><dict><key>Track ID</key><integer>1</integer></dict></array></dict>
 <dict><key>Name</key><string>Music</string><key>Distinguished Kind</key><integer>4</integer>
   <key>Playlist Persistent ID</key><string>D1</string></dict>
 <dict><key>Name</key><string>Child</string><key>Playlist Persistent ID</key><string>C1</string>
   <key>Parent Persistent ID</key><string>F1</string>
   <key>Playlist Items</key><array>
     <dict><key>Track ID</key><integer>2</integer></dict>
     <dict><key>Track ID</key><integer>3</integer></dict>
     <dict><key>Track ID</key><integer>1</integer></dict></array></dict>
 <dict><key>Name</key><string>Folder</string><key>Playlist Persistent ID</key><string>F1</string>
   <key>Folder</key><true/></dict>
 <dict><key>Name</key><string>Smarty</string><key>Playlist Persistent ID</key><string>S1</string>
   <key>Smart Info</key><data>AQID</data><key>Smart Criteria</key><data>BAUG</data>
   <key>Playlist Items</key><array><dict><key>Track ID</key><integer>1</integer></dict></array></dict>
 <dict><key>Name</key><string>Orphan</string><key>Parent Persistent ID</key><string>NOPE</string>
   <key>Playlist Items</key><array/></dict>
</array></dict></plist>"#,
        a = itunes_url("a.mp3"),
        b = itunes_url("b.mp3")
    );
    std::fs::write(&path, xml).expect("w");
    let f = format("itunes-xml");
    let lib = read(&*f, &path);
    assert_eq!(lib.tracks.len(), 2);
    assert_eq!(lib.tracks[0].rating, Some(5));
    assert_eq!(lib.tracks[1].rating, Some(3), "50 rounds to 3 stars");
    assert_eq!(lib.tracks[0].bpm, Some(128.0));
    assert_eq!(
        playlist_paths(&lib),
        ["Folder/Child", "Smarty", "Orphan"],
        "master and distinguished lists are skipped"
    );
    let child = &lib.playlists[0];
    assert!(child.is_folder());
    assert_eq!(
        lib.all_playlists_flat()[0].1.track_ids(),
        &[TrackId(1), TrackId(0)],
        "stream entry dropped, order kept"
    );
    assert_eq!(
        lib.extras["itunes-xml.read_warnings"]
            .as_array()
            .map(Vec::len),
        Some(3)
    );
    assert!(matches!(&lib.playlists[1], Node::Smart { rules, .. } if rules.native.is_some()));

    // The smart rules survive a write/read cycle.
    let out = dir.path().join("out.xml");
    write(&*f, &lib, &Location::file(&out));
    let again = read(&*f, &out);
    assert!(matches!(&again.playlists[1], Node::Smart { rules, .. }
        if rules.native == Some((FormatId::ITUNES_XML, "AQID|BAUG".to_string()))));
    assert_library_eq_under(&ITUNES_CAPABILITIES, &lib, &again);
}

#[test]
fn itunes_dry_run_writes_nothing() {
    let lib = three();
    let f = format("itunes-xml");
    let dir = tempfile::tempdir().expect("tempdir");
    let target = dir.path().join("iTunes Music Library.xml");
    let dry = WriteOptions {
        dry_run: true,
        ..WriteOptions::default()
    };
    let r = f
        .write(&lib, &Location::file(&target), &dry)
        .expect("dry run");
    assert!(r.files_written.is_empty());
    assert!(!target.exists());
    // An existing file stays byte-identical too (Upsert dry run).
    write(&*f, &lib, &Location::file(&target));
    let before = std::fs::read(&target).expect("read");
    let upsert_dry = WriteOptions {
        mode: WriteMode::Upsert,
        dry_run: true,
        ..WriteOptions::default()
    };
    f.write(&lib, &Location::file(&target), &upsert_dry)
        .expect("dry upsert");
    assert_eq!(std::fs::read(&target).expect("read"), before);
}
