# Mixxx

Format ID `mixxx`. Crate `truelib-fmt-mixxx` (task T13). Confidence tags: **[M]** from the
task brief / public documentation, **[L]** hypothesis that must be checked against a real
`mixxxdb.sqlite` (HUMAN H2/H4). **No real Mixxx database was available**: every test uses a
synthetic database built in `tests/common/mod.rs`, so the tests prove self-consistency only.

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

* `settings (name, value, ...)`: `mixxx.db.version` is the schema version.
* `track_locations`: `id, location, filename, directory, filesize, fs_deleted, needs_verification`.
* `library`: one row per track (see mapping), `location` is a foreign key to `track_locations.id`,
  `mixxx_deleted = 1` marks removed tracks.
* `cues`: `id, track_id, type, position, length, hotcue, label, color, source`.
* `Playlists (id, name, position, hidden, ...)`, `PlaylistTracks (playlist_id, track_id, position, ...)`.
  `hidden`: 0 normal, 1 Auto DJ, 2 history/set log [M].
* `crates (id, name, ...)`, `crate_tracks (crate_id, track_id)`: unordered.

**The `Create` DDL is deliberately minimal** (T28b clean-room hardening): it declares only the
tables and columns this crate reads or writes (names are facts), with plain `TEXT`/`INTEGER`/
`REAL`/`BLOB` affinities, our own column order, no declared widths and no defaults. Mixxx's own
schema declares more columns; whether Mixxx adds missing columns when it migrates or opens a
database is **not verifiable from the public documentation we consulted**, so it is an Unknown
for H2 (item 3 below). Do not rely on a `Create`-d file opening in Mixxx; let Mixxx create the
database and use Upsert.

Schema versions: reading is best effort. Upsert/Replace writes require `mixxx.db.version` in
`30..=45` ([L]: the range is a guess, tighten it with real databases) and fail with
`UnsupportedVersion` otherwise (the database is left byte-identical). `Create` writes our own
DDL stamped version 40 ([L]). A Create-d database is **not verified against real Mixxx**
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
| `library.key` (text), `key_id` (1..12 major C..B, 13..24 minor) | `key` | text parsed first; written as sharps + id [L] |
| `rating` 0-5 | `rating` | |
| `timesplayed` | `play_count` | |
| `datetime_added`, `last_played_at` | `date_added`, `last_played` | ISO text, taken as UTC |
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
| type 6 / 7, `length` > 0 | `Intro` / `Outro` with end |
| `label`, `color` | `name`, `color` (RGB int; alpha bits ignored) |

Capabilities: 36 hot cues, memory cues `Max(1)` (counted together with memory loops by
truelib-transform), cue kinds Cue and Loop, names, RGB colours. Intro/Outro are read and
written when present (no hot slot) but are not claimed in the capabilities, so the fitter
turns them into memory cues for other targets. The writer keeps one main cue (extras are
reported as `MemoryCueDropped`), one intro, one outro, and rejects slots >= 36 or duplicate
slots with losses. Positions of kinds Mixxx cannot store (Load, Fade, Jump) are dropped with
`CueKindConverted`.

### Beat grid

`library.beats` is a protobuf blob, `beats_version` says which message [M]:

* `BeatGrid-2.0`: BPM + first beat. Mapped to a constant grid, `beat_in_bar = 1`.
* `BeatMap-1.0`: list of beat positions. Mapped with `BeatGrid::from_beats` (variable grid).

The decoder (`src/proto.rs`) is a generic hand-written protobuf wire reader. Layouts used [L]:
`BeatGrid { 1: Bpm { 1: double }, 2: FramePos { 1: int32 } }` (a double position is also
accepted), `BeatMap { 1 (repeated): Beat { 1: uint32 frame } }`. Positions are in **frames**.
Garbage or unknown versions never fail a read; the blob goes to extras.

The writer always emits `BeatGrid-2.0` (grid support is `Constant`; a variable grid is
reduced to its first marker by truelib-transform, or by the writer with a `GridSimplified`
loss). Mixxx knows no bars: `beat_in_bar != 1` is lost (reported). A BeatMap track whose grid
is rewritten becomes BeatGrid-2.0. The `keys` blob is never written; Mixxx will re-analyse.

## Units/timing

Cue `position`/`length` are **samples counting both channels**: `ms = samples / 2 / samplerate
* 1000` [M]. The writer rounds to whole frames (always even sample counts). The sample rate
is taken from `library.samplerate`, else the audio probe, else 44100 Hz (guess, reported as a
loss on write).

Mixxx plays the decoded stream, so positions may be shifted for MP3 (encoder delay). The
conversion goes through `truelib_timing::frame_for("mixxx", probe)` +
`to_canonical`/`from_canonical`; the built-in table is currently all `Gapless` ("calibrated
by T26"). If the audio file does not exist, positions are used as stored.

## Writing

* `Create`: fresh database from our DDL in a sibling temp file, one transaction, then an atomic
  rename over the target (stale `-wal`/`-shm` removed). `dry_run` builds it in a temp dir.
* `Upsert`: one `BEGIN IMMEDIATE` transaction (`with_sqlite_tx`). Tracks are matched by
  `track_locations.location` (case-insensitive for Windows paths), updated column by column
  (only fields the model has; unknown columns, `keys`, `x_` columns, unmapped cue types, hidden
  playlists and unrelated tracks/playlists are untouched). Cues follow `CuePolicy`
  (Overwrite replaces only mapped cue types and skips the rewrite if nothing changed). Playlists
  and crates are matched by name and their entries replaced; new ones appended. `dry_run`
  works on a temp copy.
* `Replace`: as Upsert, plus tracks not in the source get `mixxx_deleted = 1` (soft delete, Mixxx
  purges later) and visible playlists/crates not in the source are deleted. Hidden playlists
  (Auto DJ, history) are never touched.
* Folders are flattened to `Folder / Playlist` names (loss reported). Smart playlists are
  written as plain playlists (loss reported).
* `path_map` is applied by the pipeline, not by this writer.

## Quirks

* The app must be closed (`requires_app_closed`); process names `mixxx.exe`, `Mixxx`, `mixxx`.
* New cues are written with `source = 2` [L]. A `NOT NULL` `cues.color` column gets red
  (0xFF0000) for cues without colour, which reads back as red.
* `header_parsed` is 1 only for tracks inserted with a known sample rate and duration; Mixxx
  re-reads tags of tracks with `header_parsed = 0`.
* The same track listed twice in a playlist is kept; in a crate it is stored once.

## Unknowns (need a real database)

1. Exact protobuf field layouts of `beats` (this is the biggest risk for the writer).
2. `cues.source` values and the `cues.color` default; whether alpha bits are used.
3. Schema version range and whether Mixxx accepts a database created from our minimal DDL (and
   whether it adds the columns we omit on migration; not verifiable from the docs).
4. `datetime_added` time zone (assumed UTC) and `key` text notation per user setting.
5. Intro/outro representation (single row with `length` assumed).
6. Whether the MP3 timing frame needs an offset (T26).

## Sources consulted

Clean room: Mixxx is GPL-2+; **no Mixxx source code, SQL migration files or `.proto` files
were read or translated.** Facts came from the T13 task brief (itself written from public
community documentation), the Mixxx manual (settings directory / library chapters) and the
protobuf public encoding specification. Table and column names are public facts; the DDL and
all code are original. Real-database verification is pending (HUMAN H2/H4).
