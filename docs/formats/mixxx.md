# Mixxx

Format ID `mixxx`. Crate `truelib-fmt-mixxx` (task T13). Confidence tags: **[M]** from the
task brief / public documentation, **[R]** seen in a real `mixxxdb.sqlite` (schema version 40,
Windows, 4,913 tracks, checked 2026-12-26), **[L]** hypothesis still to be checked. The automated
tests use a synthetic database (`tests/common/mod.rs`) modelled on the real one. Upsert and
Replace were run on copies of the real database; **no result has been opened in Mixxx itself**.

## Storage location per OS

| OS | Path | Conf. |
|---|---|---|
| Windows | `%LOCALAPPDATA%\Mixxx\mixxxdb.sqlite` | M |
| macOS | `~/Library/Application Support/Mixxx/mixxxdb.sqlite`, or sandboxed `~/Library/Containers/org.mixxx.mixxx/Data/Library/Application Support/Mixxx/mixxxdb.sqlite` | M |
| Linux | `~/.mixxx/mixxxdb.sqlite` | M |

`detect()` only checks that these paths exist. The file may have `-wal`/`-shm` siblings while
Mixxx runs; the reader copies all three to a temp directory and reads the copy.

## File format

SQLite. Tables used (names as documented; the crate discovers the real columns with
`PRAGMA table_info` and only reads/writes columns that exist):

* `settings (name, value, ...)`: `mixxx.schema.version` is the schema version [R]; next to it
  `mixxx.schema.min_compatible_version` (3) and `mixxx.schema.last_used_version` (40).
* `track_locations`: `id, location, filename, directory, filesize, fs_deleted, needs_verification`.
* `library`: one row per track (see mapping), `location` is a foreign key to `track_locations.id`,
  `mixxx_deleted = 1` marks removed tracks.
* `cues`: `id, track_id, type, position, length, hotcue, label, color`; version 40 has no
  `source` column [R] (written only if present).
* `Playlists (id, name, position, hidden, ...)`, `PlaylistTracks (playlist_id, track_id, position, ...)`.
  `hidden`: 0 normal, 1 Auto DJ, 2 history/set log [M].
* `crates (id, name, ...)`, `crate_tracks (crate_id, track_id)`: unordered.

Real databases declare foreign keys that cannot hold [R]: `cues`, `PlaylistTracks` and
`crate_tracks` point at a table `library_old` that no longer exists, and `library.location` (an
id) at `track_locations.location` (a path). The writer therefore turns `foreign_keys` off; our
SQLite build has it on by default and every write would fail.

**The `Create` DDL is deliberately minimal** (T28b clean-room hardening): it declares only the
tables and columns this crate reads or writes (names are facts), with plain `TEXT`/`INTEGER`/
`REAL`/`BLOB` affinities, our own column order, no declared widths and no defaults. Mixxx's own
schema declares more columns; whether Mixxx adds missing columns when it migrates or opens a
database is **not verifiable from the public documentation we consulted**, so it is an Unknown
for H2 (item 3 below). Do not rely on a `Create`-d file opening in Mixxx; let Mixxx create the
database and use Upsert.

Schema versions: reading is best effort. Upsert/Replace writes require `mixxx.schema.version`
in `30..=45` (40 is [R], the rest of the range is a guess) and fail with
`UnsupportedVersion` otherwise (the database is left byte-identical). `Create` writes our own
DDL stamped version 40, with the two companion settings. A Create-d database is **not verified against real Mixxx**
(Mixxx may try to migrate or validate it). Recommended workflow: let Mixxx create the
database, close Mixxx, then Upsert.

## Fields -> model mapping

| Native | Model | Notes |
|---|---|---|
| `library.title/artist/album/album_artist/composer/genre/grouping/comment` | `tags.*` | empty text = none |
| `library.year` (text) | `tags.year` | leading 4 digits |
| `library.tracknumber` (text) | `tags.track_no` | leading digits (`3/12` -> 3) |
| `library.duration` (s) | `file.duration_ms` | x1000 |
| `bitrate` (kbps), `samplerate` (Hz), `channels`, `filetype` | `file.*` | |
| `track_locations.filesize` | `file.size` | |
| `track_locations.location` | `location.path` | `/` separators, via `truelib_paths::mixxx` |
| `library.bpm` | `bpm` | 0 = unknown; then the grid BPM is used |
| `library.key` (text), `key_id` (1..12 major C..B, 13..24 minor) | `key` | text parsed first; written in Mixxx's own spelling (`Dbm`, `F#m`, `Abm`) + id + `keys` blob [R] |
| `rating` 0-5 | `rating` | |
| `timesplayed` | `play_count` | |
| `datetime_added`, `last_played_at` | `date_added`, `last_played` | UTC. `datetime_added` is `2025-12-24T17:53:57.648Z`, `last_played_at` is `2026-09-27 22:32:41` [R] |
| `color` (int 0xRRGGBB, NULL = none) | `color.rgb` | |
| `beats` + `beats_version` | `grid` | see below |
| `replaygain`, `bpm_lock`, `url` | `extras["mixxx.<name>"]` | written back on Create only |
| `cues` | `cues` | see below |
| unmapped cue rows | `extras["mixxx.raw_cues"]` | restored on Create; left in place on Upsert |
| unknown beats version / undecodable blob | `extras["mixxx.beats_version"]`, `["mixxx.beats_hex"]` | |
| Playlists (hidden = 0) | `Node::Playlist` | name only; folder paths are not split |
| crates | `Node::Playlist` + `extras["mixxx.kind"] = "crate"` | written back as crates; entries ordered by track id; a crate holds a track once |
| db schema version | `library.extras["mixxx.db_version"]`, `source.app_version` | |
| read warnings | `library.extras["mixxx.read_warnings"]` | one bad row never fails the read |

### Cues

`cues.type` [M, brief]: 1 hot cue, 2 main cue, 4 saved loop, 6 intro, 7 outro; 0 invalid,
3 beat, 5 jump, 8 N60dB are *not* mapped. `hotcue` is the 0-based slot (-1 = none); Mixxx
has 36 hot cue slots [M]. Hot loops use the same index space as hot cues (`shares_slots`).

| Native | Model |
|---|---|
| type 1, hotcue n | `Cue` hot slot n |
| type 2 | `Cue` memory cue (Mixxx has exactly one main cue) |
| type 4, `length` > 0 | `Loop` (`end = start + length`), hot if `hotcue >= 0` else memory loop |
| type 6 / 7, `position` >= 0 and `length` > 0 | `Intro` / `Outro` with end |
| type 6 with `length` 0 (start only), type 7 with `position` -1 (end only, `length` = end position) | kept in `extras["mixxx.raw_cues"]`; this is how every automatic intro/outro is stored [R] |
| `label`, `color` | `name`, `color` (RGB int; alpha bits ignored) |

Capabilities: 36 hot cues, memory cues `Max(1)` (the main cue; saved loops do not
count), cue kinds Cue and Loop, names, RGB colours. Intro/Outro are read and
written when present (no hot slot) but are not claimed in the capabilities, so the fitter
turns them into memory cues for other targets. The fitter moves memory cues after the earliest,
and all memory loops, to free hot cue slots (fit policy `promote-memory-cues`): Mixxx has one
main cue, and real databases never hold more than one loop without a slot per track [R]. The
main cue is also written to `library.cuepoint`, which always agrees with it [R]. The writer
keeps one main cue (extras are reported as `MemoryCueDropped`), one intro, one outro, and rejects slots >= 36 or duplicate
slots with losses. Positions of kinds Mixxx cannot store (Load, Fade, Jump) are dropped with
`CueKindConverted`.

### Beat grid

`library.beats` is a protobuf blob, `beats_version` says which message. `BeatGrid-2.0` is [R]
(all 120 grids seen decode, and their BPM equals `library.bpm`), and so is `BeatMap-1.0` (what
Mixxx stores for most tracks imported from a rekordbox USB drive):

* `BeatGrid-2.0`: BPM + first beat. Mapped to a constant grid, `beat_in_bar = 1`.
* `BeatMap-1.0`: list of beat positions. Mapped with `BeatGrid::from_beats` (variable grid).

The decoder (`src/proto.rs`) is a generic hand-written protobuf wire reader. Layouts used [L]:
`BeatGrid { 1: Bpm { 1: double }, 2: FramePos { 1: int32 } }` (a double position is also
accepted), `BeatMap { 1 (repeated): Beat { 1: uint32 frame } }`. Positions are in **frames**.
Garbage or unknown versions never fail a read; the blob goes to extras.

The writer emits `BeatGrid-2.0` for a constant tempo and `BeatMap-1.0`, every beat up to the
track length, when the tempo changes (grid support is `VariableNoBars`). Without a known track
length a variable grid is reduced to one average tempo by truelib-transform (`GridSimplified`
loss). Mixxx knows no bars: positions in the bar are lost (reported). A BeatMap track that gets
a constant grid becomes BeatGrid-2.0. A stored grid that already says the same (to one frame,
or to 1 ms for each beat) is left alone, including its `beats_sub_version`.

### Key blob

`library.keys` with `keys_version = KeyMap-1.0` [R]: `{ 1: key id, 2: key text, 3 (repeated): key
change, 4: source }`; source is 0 for Mixxx's own analysis, 1 for nearly all other keys. When the
key changes, the writer replaces the blob together with `key` and `key_id`, with source 1.

## Units/timing

Cue `position`/`length` are **samples counting both channels**: `ms = samples / 2 / samplerate
* 1000` [M]. Real positions can be fractional [R]. The writer rounds to whole frames (always even sample counts). The sample rate
is taken from `library.samplerate`, else the audio probe, else 44100 Hz (guess, reported as a
loss on write).

Mixxx plays the decoded stream, so positions may be shifted for MP3 (encoder delay). The
conversion goes through `truelib_timing::frame_for("mixxx", probe)` +
`to_canonical`/`from_canonical`. In MP3 files tagged by LAME, Mixxx positions are one MP3 frame
(26.12 ms) before rekordbox's [R]; see `docs/TIMING.md`. AAC is not calibrated. If the audio
file does not exist, positions are used as stored. A cue that the correction would move before
the start of the file is written at 0 (`PositionClamped`), because negative positions mean "not
set"; a grid anchor moves on by whole bars instead.

## Writing

* `Create`: fresh database from our DDL in a sibling temp file, one transaction, then an atomic
  rename over the target (stale `-wal`/`-shm` removed). `dry_run` builds it in a temp dir.
* `Upsert`: one `BEGIN IMMEDIATE` transaction (`with_sqlite_tx`). Tracks are matched by
  `track_locations.location` (case-insensitive for Windows paths, and regardless of composed or
  decomposed Unicode: real libraries hold both), updated column by column
  (only values that differ, so a second run leaves the file byte-identical; only fields the model has; unknown columns, `x_` columns, unmapped cue types, hidden
  playlists and unrelated tracks/playlists are untouched). Cues follow `CuePolicy`
  (Overwrite replaces only rows of mapped cue types that differ; start-only intros and end-only
  outros stay unless the source has its own). Playlists and crates are matched by name and their
  entries replaced if they differ, keeping `pl_datetime_added` and the entries of hidden tracks;
  new ones appended. `dry_run`
  works on a temp copy.
* `Replace`: as Upsert, plus tracks not in the source get `mixxx_deleted = 1` (soft delete, Mixxx
  purges later) and visible playlists/crates not in the source are deleted. Hidden playlists
  (Auto DJ, history) are never touched.
* Folders are flattened to `Folder / Playlist` names (loss reported). Smart playlists are
  written as plain playlists (loss reported).
* `path_map` is applied by the pipeline, not by this writer.

## Quirks

* The app must be closed (`requires_app_closed`); process names `mixxx.exe`, `Mixxx`, `mixxx`.
* A `NOT NULL` `cues.color` column gets orange (0xFF8000, what Mixxx gives its own main cue
  [R]) for cues without colour, which reads back as orange.
* New tracks get a composed (NFC) path. If the file name on disk is decomposed, Mixxx will not
  find the file; the path type does not keep the original spelling. Existing tracks are fine.
* `header_parsed` is 1 only for tracks inserted with a known sample rate and duration; Mixxx
  re-reads tags of tracks with `header_parsed = 0`.
* The same track listed twice in a playlist is kept; in a crate it is stored once.

## Unknowns

1. ~~The `BeatMap-1.0` layout.~~ Confirmed 2026-12-27.
2. What Mixxx does when `library.bpm` changes but the stored grid does not (source without grid).
3. Schema version range and whether Mixxx accepts a database created from our minimal DDL (and
   whether it adds the columns we omit on migration; not verifiable from the docs).
4. `key` text notation per user setting.
5. Whether Mixxx accepts the written files at all (none opened in the app yet).
6. The AAC timing frame, and MP3 files with a LAME `Xing` header or at 48 kHz (T26).

## Sources consulted

Clean room: Mixxx is GPL-2+; **no Mixxx source code, SQL migration files or `.proto` files
were read or translated.** Facts came from the T13 task brief (itself written from public
community documentation), the Mixxx manual (settings directory / library chapters) and the
protobuf public encoding specification. Table and column names are public facts; the DDL and
all code are original. Facts marked [R] were
read from a copy of a real database; checking in the app is pending (HUMAN H2/H4).
