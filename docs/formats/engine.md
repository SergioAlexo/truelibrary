# Engine DJ (`engine`)

Crate: `crates/formats/truelib-fmt-engine` (task T14). Format id `engine`. One format; a
`Location` is an `Engine Library` folder.

**Status: written from public descriptions only and tested against synthetic libraries.
Nothing here has been verified against a real Engine DJ library yet** (HUMAN H2 supplies
fixtures, H4 the real-app check). Items that are guesses are marked **(unverified)**.

## Storage locations

| OS | Library folder |
|---|---|
| Windows | `%USERPROFILE%\Music\Engine Library\` |
| macOS | `~/Music/Engine Library/` |
| Linux | none (no desktop app) |
| USB / SD / drive | `<drive root>/Engine Library/` (also detected under `/Volumes/*`, `/media/$USER/*`, `/run/media/$USER/*`, and drive letters D: to Z:) |

The folder holds `Database2/` with `m.db` (the main SQLite database: tracks, playlists,
and in current versions the performance data), and sometimes `hm.db` (history, ignored),
`p.db` (performance data of Engine Prime 1.x, **not read**; see Unknowns), `sm.db`/`sp.db`
(mirrors, ignored). `detect()` only checks that `Database2/m.db` exists.

A `Location` may be the `Engine Library` folder, a folder or drive root containing it, or
`m.db` itself.

## Schema (as modelled)

Detected by introspection (`PRAGMA table_info`), not hard-coded per version, so unknown extra
columns are tolerated.

`Information`: `id, uuid, schemaVersionMajor, schemaVersionMinor, schemaVersionPatch,
currentPlayedIndicator, ...`. Writing is allowed only for **major 2 or 3** and only if
`Track`, `Playlist`, `PlaylistEntity` and a performance-data location exist and have the
columns this crate needs; otherwise `UnsupportedVersion`. Reading is best effort for any
version.

`Track` (columns used; all others are left alone):

| Column | Type | Maps to |
|---|---|---|
| `id` | int | `source_ids["engine"]` |
| `path` | text, relative to the `Engine Library` folder, `/`-separated (`../Music/a.mp3`), or absolute | `location` via `truelib_paths::engine` |
| `filename`, `fileType` | text | derived from the path / codec |
| `title artist album genre comment label composer remixer` | text | `tags.*` |
| `year` | int | `tags.year` |
| `key` | int 0-23 | `key` (table below) |
| `rating` | int 0,20,...,100 (120 also seen = 5 stars) | `rating` = value / 20 (capped at 5) |
| `bpmAnalyzed` | real | `bpm` (preferred); `bpm` (int, from file tags) is the fallback |
| `length` | int seconds (rounded up) | fallback for `file.duration_ms` |
| `bitrate`, `fileBytes` | int | `file.bitrate`, `file.size` |
| `timeLastPlayed`, `dateAdded`, `dateCreated` | unix seconds | `last_played`, `date_added` |
| `isAnalyzed`, `isBeatGridLocked` | bool | written (see below), not read |
| everything else except row references | scalars | `extras["engine.columns"]` (object) |

Row-reference and bookkeeping columns (`albumArtId`, `idAlbumArt`, `albumArt`,
`originDatabaseUuid`, `originTrackId`, `pdbImportKey`, `lastEditTime`, `playedIndicator`, ...)
are never copied between databases.

Performance data lives in columns of `Track` (`trackData`, `overviewWaveFormData`,
`beatData`, `quickCues`, `loops`) if `Track.beatData` exists, otherwise in a
`PerformanceData` table keyed by `trackId` (or `id`).

`Playlist` (`id, title, parentListId, isPersisted, nextListId, lastEditTime,
isExplicitlyExported`): a tree. `parentListId = 0` is the root. The siblings of one parent
form a **linked list** through `nextListId` (0 = last). A playlist with children is a
folder.

`PlaylistEntity` (`id, listId, trackId, databaseUuid, nextEntityId, membershipReference`):
the entries of one list form a linked list through `nextEntityId` (0 = last); duplicates are
allowed. `databaseUuid` is the `Information.uuid` of the library.

Legacy `Crate`, `CrateParentList`, `CrateTrackList` tables are read (read-only fallback when
there are no `Playlist` tables); they are never written.

## Blobs

Every blob is a 4-byte big-endian uncompressed length followed by a zlib stream (Qt
`qCompress`). A blob without that shape is treated as raw. Positions are **samples** at the
track's sample rate. Because the sources disagree on byte order, decoders try the expected
order and fall back to the other, and accept the first whose values are plausible. The
writer always uses the "expected" order below. **(unverified)**

| Blob | Layout (expected order) |
|---|---|
| `trackData` | sample rate f64 BE, length in samples i64 BE, average loudness f64 BE, key u32 BE |
| `beatData` | sample rate f64 BE, length in samples f64 BE, flag u8 (1), then two grids (default, adjusted). Each: marker count u64 LE; per marker: sample offset f64 LE, beat number i64 LE, beats until next marker u32 LE, unknown u32 LE |
| `quickCues` | slot count u64 BE (8); per slot: label length u8, label (UTF-8), position f64 BE in samples (-1 = unset), colour `A R G B`; then main cue f64 BE, "main cue overridden" u8, default main cue f64 BE |
| `loops` | slot count u64 LE (8); per slot: label length u8, label, start f64 LE, end f64 LE (-1 unset), start-set u8, end-set u8, colour `A R G B` |

Whether `loops` is compressed depends on the source (older descriptions say raw, newer ones
compressed); both are read, the writer compresses. **(unverified)**

### Beat grid

The grid is a list of markers; the segment between two consecutive markers has the tempo
`bpm = sample_rate * 60 * (beat2 - beat1) / (offset2 - offset1)`. Engine's first marker is
beat -4 (before the track starts) and the last is past the end; they only delimit the first
and last segment. Reading converts every segment but the last into a model `GridMarker`
(`beat_in_bar = beat mod 4 + 1`, beat 0 being a downbeat); a first marker before sample 0 is
moved forward to the first beat inside the track; our own lead-in marker (see below) is
dropped. The adjusted grid wins over the default grid.

Writing emits `[lead-in, marker 0, ..., marker n, end]`: the lead-in is marker 0 extended
backwards by 4 beats (so beat numbers start at -4..-1), the end marker lies past the track
duration (or 4 beats after the last marker when the duration is unknown). Default and
adjusted grid are written identical and `isBeatGridLocked` is set so Engine does not replace
the grid.

### Cues

- 8 hot cues (`quickCues`) -> model hot cues, slot 0-7, with label and colour.
- 8 saved loops (`loops`) -> model loops with a slot (own slot numbering, independent of the
  hot cues: `shares_slots = false`).
- Engine has no memory cues: memory cues, memory loops and other cue kinds are dropped with
  a `Loss` on write.
- The **main cue** (where the track is cued on load) has no model equivalent that survives
  fitting for a target without memory cues, so it is kept in `extras["engine.main_cue"]`
  and preserved on upsert.
- Labels have a one-byte length; names are limited to 63 characters (always fits), longer
  ones are truncated with a `NameTruncated` loss.
- Colours are stored as ARGB. All-zero means "no colour"; the model colour `None` is written
  as all-zero, a colour as `FF RR GG BB`.

### Key mapping

`key` (and `trackData`) use index `0..=23` = `2n + minor`, where `n` is the number of steps
clockwise on the circle of fifths from C. So `0` = C major (8B), `1` = A minor (8A), `2` = G
major (9B), `3` = E minor (9A), ..., `14` = Db major (3B), `22` = F major (7B), `23` = D minor
(7A). The table from the public Mixxx wiki page was used and is covered by a unit test.

## Timing

Positions are samples; they are converted to milliseconds with the track's sample rate
(`trackData`, else `beatData`, else the audio file, else 44100) and then through
`truelib_timing` with frame `frame_for("engine", probe)` (currently `Gapless` for every codec
until T26 calibrates it). If the audio file does not exist the positions are kept as stored
and one aggregated warning is added to `extras["engine.read_warnings"]` of the library.
Corrupt or truncated rows/blobs are skipped with a warning; one bad track never fails a read.

## What the writer does

- **Create**: builds a new database from a built-in template schema (version 3.0.0
  **(unverified)**; the template follows the column names published for the 3.x schema) in a
  temp file next to the target and renames it over `Database2/m.db`.
  `Information.uuid` is derived deterministically from the folder.
- **Upsert**: one `BEGIN IMMEDIATE` transaction on the existing `m.db`. Tracks are matched by
  the stored Engine id (`source_ids["engine"]`), else by canonical path. Matched rows are
  updated column by column (only fields the model has a value for); nothing the model lacks
  is cleared; unknown columns, tables and rows are never touched; tracks and playlists that
  are not in the library are kept. New rows get all `NOT NULL` columns this crate does not
  know filled with neutral values (0 / empty) so unknown schema additions do not break
  inserts. Stored blobs that already equal the model's data (grid, cues, loops) are **not**
  rewritten. `CuePolicy`: `Skip` never touches cues, `FillEmpty` only fills empty slots,
  `Overwrite` replaces both cue blobs when the model track has any cue (a track with no cues
  never wipes the target's).
- **Replace**: like Upsert, then deletes tracks (with performance rows and playlist entries)
  and playlists that are not in the library.
- **Playlists**: matched by folder path + name within one parent (or by stored list id).
  Entries of a matched playlist are replaced when they differ. All rows are inserted with
  their final links (ids are pre-allocated), siblings are re-linked with a single update per
  changed `nextListId`; no row is inserted with a dangling pointer. Smart playlists are
  written as plain playlists (loss), because no smart-list table is modelled. An empty folder
  cannot be told from an empty playlist and is written as an empty playlist (loss).
- **New tracks**: `isAnalyzed = 0` and no waveform, so Engine analyses them; grid, cues and
  loops are still written (grid locked). `PerformanceData` gets a row per new track.
- **Triggers**: the crate never disables triggers. All inserts carry their final values and
  update only `nextListId`; whether Engine's own triggers (which may maintain
  `lastEditTime` or links) interact with that is **unverified**; H2 fixtures with a real
  `m.db` must be inspected (`SELECT sql FROM sqlite_master WHERE type='trigger'`).
- `WriteOptions::path_map` is applied by the pipeline, not here. `dry_run` runs the whole
  write on a scratch copy and reports without touching the target.
- Engine must be closed while writing (`requires_app_closed`).

## Capabilities

8 hot cues, no memory cues, 8 loops with own slots, cue kinds `Cue` and `Loop`, names
(63 chars), RGB cue colours, no track colours, variable beat grid, rating, no play count
(Engine stores a played indicator, not a count), folders, no native smart playlists, write
modes Create / Upsert / Replace.

## Unknowns / to verify with real libraries

1. Exact schema versions of Engine DJ 2.x / 3.x / 4.x, and which of them keep performance data
   in `Track` vs a `PerformanceData` table (both handled; the template uses the table).
2. Byte order and compression of each blob (read tolerantly; the writer's choice is a guess).
3. The unknown `u32` in beat markers and `membershipReference`, `isPersisted`,
   `isExplicitlyExported`, `thirdPartySourceId`, `activeOnLoadLoops` semantics.
4. Whether `p.db` (Engine Prime 1.x) matters: not read.
5. Whether Engine tolerates a library created from the template (version stamp, missing
   `AlbumArt` row 1, views such as `PlaylistPath`).
6. Triggers and views in real `m.db` files.
7. Smart playlists (`Smartlist`?), history lists and prepare lists are ignored.
8. Whether the beat grid we write survives Engine's re-analysis (we set `isBeatGridLocked`).
9. Timing frames per codec (T26).

## Owner decision: the `Create` template schema (T28b)

The built-in template in `crates/formats/truelib-fmt-engine/src/db.rs` already uses plain
`TEXT`/`INTEGER`/`REAL`/`NUMERIC` types, but its `Track` column order and names (including the
misspelled `isPerfomanceDataOfPackedTrackChanged`) follow the public descriptions. It was
**left unchanged on purpose**: Denon's third-party-tools note says the schema must not be
edited, Engine validates the schema version and tables on open, and we cannot verify without a
real Engine library which columns or ordering it requires. Reader and writer are column-aware
and never depend on the order. Owner decision (H2): either accept the template as is (names
are facts; the order is the only resemblance) or replace it with a minimal schema after
checking that Engine opens it.

## Sources consulted (clean room)

Facts only (table/column names, byte layouts, units); **no code from libdjinterop (LGPL-3)
or any other copyleft project was read or translated**.

- Mixxx wiki, "Engine library format" (community write-up of the Engine Prime database:
  tables, blob layouts, key table, rating scale):
  <https://github.com/mixxxdj/mixxx/wiki/Engine%20library%20format>
- Denon DJ support article "Engine DJ v3.0: support for third-party database tools" (schema
  must not be edited, do not run alongside Engine DJ, natural keys, extension data):
  <https://support.denondj.com/en/support/solutions/articles/69000834165-engine-dj-v3-0-support-for-third-party-database-tools>
- The `endjine` crate documentation on docs.rs (MPL-2.0; only the published table and column
  names of `Track`, `Playlist`, `PlaylistEntity` and `PerformanceData` were read; no code was
  used).
- Engine DJ community forum threads on database structure (names of tables only).
- The task brief (`docs/plan/tasks/T14-engine.md`), itself derived from libdjinterop's public
  documentation, for blob layouts and linked-list playlists; where it differs from the Mixxx
  wiki (byte order, compression of `loops`), the reader accepts both.
