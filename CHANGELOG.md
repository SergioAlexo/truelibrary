# Changelog

All notable changes to this project are documented here. The format is based on
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

First pre-release content (v0.1.0 not tagged yet). Everything below is tested on synthetic
fixtures only; nothing has been verified against a real DJ app.

### Added

- `truelib` command line: `formats`, `detect`, `inspect`, `convert`, `sync`, `matrix`,
  `backup list|restore`, `validate`, with `--dry-run`, `--map-path`, `--strict`, `--report`.
- Readers and writers for rekordbox XML, rekordbox `master.db` (experimental write),
  rekordbox USB export (experimental write), Traktor NML, Serato (experimental write, tags in
  audio files), VirtualDJ, Engine DJ (experimental write), Mixxx (experimental write), djay
  and DJUCED via rekordbox XML, and M3U, PLS, XSPF and iTunes XML playlists.
- Canonical model, capability-based fitting with a per-pair loss report
  (`docs/CAPABILITIES.md`), path mapping, automatic backups with restore, running-app
  check, post-write verification.
- Timing model (frame table, MP3/AAC header probing); per-app offsets are **not calibrated**
  (all `Gapless`) except Mixxx against rekordbox for MP3, see `docs/TIMING.md`.
- User documentation: README, per-app pages in `docs/users/`, FAQ.
- Library embedding examples in `truelib-core` and `truelib-pipeline`.
- Release packaging configuration (`dist-workspace.toml`, `.github/workflows/release.yml`).

### Fixed

- Serato (and other targets without memory cues): memory cues and memory loops take free hot cue
  and loop slots instead of being dropped (`--fit promote-memory-cues=false` turns this off). On
  every target, one that repeats a hot cue or loop no longer takes a second slot.
- Serato: beat grids start on a downbeat. Serato counts bars from the first marker, so grids that
  started on beat 2, 3 or 4 showed bars on the wrong beat.
- Serato: `Markers2` tags are padded and track colours stored the way DJ Lite 5.2 does it, and text
  with trailing spaces is no longer reported as a mismatch after writing.
- Serato: WAV, M4A and Ogg tracks are written with Serato's own type names (`wave`, `quicktime`,
  `oggvorbis`); DJ Lite dropped new WAV tracks.
- Serato: a sync backs up only the files it changes, not every audio file with cues. Files it
  creates are recorded too, so restoring removes new crates, and files changed only because of
  `write_standard_tags` or `replace` are now backed up. To undo several syncs, restore the newest
  backup first. `Format::files_changed` is new.
- Verification no longer reports a cue and a loop in the same slot number with the same start as
  swapped.
- Mixxx: beat grids and cues of MP3 files tagged by LAME or without a header were 26 ms late when they came from
  rekordbox. The offset was measured on a real library (`docs/TIMING.md`).
- rekordbox database and USB: beat grids follow the beats rekordbox stores instead of its rounded
  BPM, which drifted by over 100 ms on some tracks, and keep a beat that restarts at the same tempo.
- Audio files whose names are stored decomposed (often copied from macOS, `и` + accent for `й`) are
  found on Windows and Linux, so their timing is corrected and new Mixxx tracks point to them.
- Mixxx: tracks whose tempo changes keep every beat; they used to get one average tempo and
  drift.
- Mixxx: memory cues after the first were dropped, and memory loops could not be seen. They now
  take free hot cue slots (`--fit promote-memory-cues=false` turns this off).
- Mixxx: `--cues fill-empty` could put a loop and a hot cue in the same slot; the main cue is now
  also written to `library.cuepoint`.
- Mixxx: `upsert` and `replace` work on real libraries. They were refused (`unsupported version
  unknown`) because the schema version was looked up under the wrong settings key, and would then
  have failed on foreign keys real databases cannot satisfy.
- Mixxx: a track keeps its main cue and all saved loops; they used to share one place, so any
  write dropped all but the earliest.
- Mixxx: writing keeps automatic intro/outro markers, key and grid details, playlist dates and
  full release dates, no longer duplicates tracks with decomposed Unicode names, updates the
  stored key everywhere, and changes nothing when run twice.
- `engine` and `mixxx` `create` no longer silently replace an existing library.
- VirtualDJ `replace` no longer follows directory symlinks out of `Folders/`.
- Deeply nested XML no longer overflows the stack in the VirtualDJ and rekordbox XML readers.

### Known issues

- Timing offsets uncalibrated (T26); MP3/AAC cues may be shifted by an encoder delay in some
  apps.
- No writer has been checked in the real app; see the checklist in `docs/plan/STATUS.md`.
- `cargo deny check advisories` reports an unmaintained `chrono` advisory and yanked `serde`
  patch releases (see `docs/plan/STATUS.md`).
