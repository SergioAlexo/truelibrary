# rekordbox

Three formats share this document: `rekordbox-xml` (T10, below), `rekordbox-db` (`master.db`,
T16/T21) and `rekordbox-usb` (`export.pdb`, T22). T16/T21/T22 add their own subsections under
each heading; everything below is about **rekordbox XML** unless a subsection says otherwise.

## Storage location per OS

### rekordbox XML

There is no fixed location: the file is whatever the user exported (File > Export Collection in
xml format) or points rekordbox at under Preferences > Advanced > Database > rekordbox xml >
*Imported Library*. `detect()` looks for the conventional spot and only checks that the file
exists:

| OS | Path |
|---|---|
| Windows | `%USERPROFILE%\Documents\rekordbox\rekordbox.xml` |
| macOS | `~/Documents/rekordbox/rekordbox.xml` |
| Linux | none (rekordbox does not run there); `$HOME/Documents/rekordbox/rekordbox.xml` is still checked |

Process names for the app-running check: `rekordbox.exe` (Windows), `rekordbox` (macOS). The XML
writer does not need the app closed (`requires_app_closed: false`): rekordbox only reads the
file when the user triggers an import.

### rekordbox master.db (`rekordbox-db`, T16 read, T21 write)

| OS | Path |
|---|---|
| Windows | `%APPDATA%\Pioneer\rekordbox\master.db` |
| macOS | `~/Library/Pioneer/rekordbox/master.db` |
| Linux | none |

Analysis files live next to it: `<rekordbox dir>/share/PIONEER/USBANLZ/<xxx>/<yyyyyyyy>/ANLZ0000.DAT|.EXT|.2EX`;
`djmdContent.AnalysisDataPath` is relative to `share` (it starts with `/PIONEER/...`). `detect()`
only checks that `master.db` exists (via `rb_exp::rekordbox::default_db_path`). Process names
`rekordbox.exe` / `rekordbox`. Reading works on a **temporary copy** (rekordbox may stay open,
`requires_app_closed: false` for reading). Writing (T21, experimental) needs rekordbox closed
(`requires_app_closed: true`); the capabilities are shared, so the CLI treats the format as
"app must be closed".

## File format

### rekordbox XML

```xml
<DJ_PLAYLISTS Version="1.0.0">
  <PRODUCT Name="rekordbox" Version="6.8.5" Company="AlphaTheta"/>
  <COLLECTION Entries="N">
    <TRACK TrackID="1" Name="" Artist="" ... Location="file://localhost/C:/Music/a%20b.mp3" ... Colour="0xFF0000">
      <TEMPO Inizio="0.500" Bpm="120.00" Metro="4/4" Battito="1"/>
      <POSITION_MARK Name="" Type="0" Start="0.500" Num="0" Red="40" Green="226" Blue="20"/>
      <POSITION_MARK Name="" Type="4" Start="2.500" End="4.500" Num="-1"/>
    </TRACK>
  </COLLECTION>
  <PLAYLISTS>
    <NODE Type="0" Name="ROOT" Count="2">
      <NODE Type="0" Name="Folder" Count="1">
        <NODE Name="List" Type="1" KeyType="0" Entries="2"><TRACK Key="1"/>...</NODE>
      </NODE>
    </NODE>
  </PLAYLISTS>
</DJ_PLAYLISTS>
```

- UTF-8, XML 1.0. `Version="1.0.0"` is the only version seen. The reader accepts any version
  (best effort, a different one is kept in `extras["rekordbox-xml.version"]`); the writer in
  Upsert/Replace mode refuses an existing file whose `Version` does not start with `1.`
  (`UnsupportedVersion`) and never modifies it.
- `Location` is `file://localhost/` + percent-encoded absolute path (`/C:/Music/...` on Windows,
  `/Users/...` on macOS). All encoding and decoding goes through `truelib_paths::rekordbox`.
- Playlist `NODE`s: `Type="0"` folder, `Type="1"` playlist. `KeyType="0"` entries are
  `TrackID`s, `KeyType="1"` entries are `Location`s. The top `ROOT` node is not a model node;
  its children are `Library::playlists`.
- rekordbox XML has no smart playlists.

### rekordbox master.db

`master.db` is SQLCipher 4 (page size 4096, 80 reserved bytes). It is decrypted page by page by
rb-exp (`rb_exp::rekordbox::with_plain_db`, MIT, pinned git dependency) into a temp file that is
deleted afterwards, then read with plain rusqlite. A plain SQLite file (tests, exports) is copied to
a temp dir the same way. The original is never opened for writing. Tables are read with
`SELECT *`, so unknown columns and missing optional tables are tolerated.

**Write-ahead log (T16b).** rekordbox keeps `master.db-wal` next to the database while it runs, and
recent changes can live only there. rb-exp (rev `6be8ef6`) replays the **committed** frames of the
encrypted `-wal` (each frame is HMAC-checked; header magic `0x377f0682/3`, 4096-byte pages, matching
salts, a frame with a non-zero db size commits) into the decrypted temp copy, so a read sees them and
no warning is raised. An uncommitted tail, an incomplete last frame and frames with stale salts are
dropped. A damaged frame that a later commit depends on is an error ("close rekordbox and try
again"). Neither the database nor the `-wal` is modified by a read. Plain SQLite files used in
tests are copied without a `-wal`. **Writes still refuse** a non-empty `-wal` and need rekordbox
closed (see "master.db write").

## Fields → model mapping

### rekordbox XML

`TRACK` attributes (an empty string reads as `None`; `0` reads as `None` for the numeric fields
marked *0=none*):

| Attribute | Type / unit | Model field |
|---|---|---|
| `TrackID` | integer string | `source_ids["rekordbox-xml"]`; also the key playlists use |
| `Name` | text | `tags.title` |
| `Artist`, `Composer`, `Album`, `Grouping`, `Genre` | text | `tags.*` |
| `Remixer`, `Label` | text | `tags.remixer`, `tags.label` |
| `Mix` | text | `tags.mix_name` |
| `Comments` | text | `tags.comment` |
| `Kind` | `"MP3 File"`, `"M4A File"`, ... | `file.codec` (unrecognised text kept in `extras["rekordbox-xml.kind"]`; codec then guessed from the extension) |
| `Size` | bytes, *0=none* | `file.size` |
| `TotalTime` | whole seconds, *0=none* | `file.duration_ms` (seconds x 1000, so only second accuracy) |
| `DiscNumber`, `TrackNumber`, `Year` | integer, *0=none* | `tags.disc_no`, `tags.track_no`, `tags.year` |
| `AverageBpm` | decimal, *0=none* | `bpm` (written with 2 decimals, more only when 2 would be off by more than 0.0004) |
| `DateAdded` | `yyyy-mm-dd` | `date_added` (midnight UTC) |
| `BitRate` | kbit/s, *0=none* | `file.bitrate` |
| `SampleRate` | Hz, *0=none* | `file.sample_rate` |
| `PlayCount` | integer | `play_count` |
| `Rating` | `0,51,102,153,204,255` | `rating` 0-5 (`round(x/51)`, capped at 5; written as `stars*51`) |
| `Location` | file URL | `location.path` + `location.original` |
| `Tonality` | `Am`, `Bbm`, `F#`, ... | `key` (parsed with `Key::parse`, so Camelot/Open Key spellings work too; unparsable text kept in `extras["rekordbox-xml.tonality"]`). Written with rekordbox's spelling: `C Db D Eb E F F# G Ab A Bb B`, `Cm C#m Dm Ebm Em Fm F#m Gm G#m Am Bbm Bm` |
| `Colour` | `0xRRGGBB` | `color.rgb` (`color.name` is filled when it is one of the 8 track colours); omitted when the track has no colour |
| anything else | | `extras["rekordbox-xml.attrs"]` (ordered `[name, value]` pairs) |

Child elements:

- `TEMPO` (`Inizio` seconds, `Bpm`, `Metro`, `Battito` beat in bar 1-4): one `GridMarker`
  each (`pos`, `bpm`, `beat_in_bar`). Exports with **one TEMPO per beat** are collapsed with
  `BeatGrid::from_beats_with_phase`; otherwise a marker that merely restates the previous
  marker's tempo (same BPM within 0.005, on a beat of it within 1 ms, consistent bar count) is
  dropped. A `Metro` other than `4/4` is kept in `extras["rekordbox-xml.metro"]` and written
  back; the model has no time signature. Capability: `GridSupport::Variable`.
- `POSITION_MARK` (`Name`, `Type`, `Start` seconds, `End` seconds for loops, `Num`, optional
  `Red`/`Green`/`Blue`): one `Cue`.

  | `Type` | `CueKind` |
  |---|---|
  | 0 | `Cue` |
  | 1 | `FadeIn` |
  | 2 | `FadeOut` |
  | 3 | `Load` |
  | 4 | `Loop` (`End` required and after `Start`, otherwise skipped with a warning) |
  | other | not mapped: the raw element is kept in `extras["rekordbox-xml.marks"]` and written back |

  `Num` -1 = memory cue (`slot: None`), `Num` 0-7 = hot cue / hot loop A-H (`slot: Some(Num)`).
  Hot cues and hot loops share the 8 slots (`shares_slots`). Memory cues are unlimited. Colour
  attributes go to `Cue::color` for any cue that has them. `Intro`, `Outro` and `Jump` cues are
  not storable: the writer drops them and reports `CueKindConverted` (truelib-transform's `fit`
  turns them into memory cues first).
- Any other child of `TRACK` is kept in `extras["rekordbox-xml.children"]` and written back.

Playlists: `NODE` `Name`, `Type`, `KeyType`, `Count`/`Entries` (recomputed on write). Unknown
attributes and child elements are kept in the node's `extras` under the same keys as for tracks.

Library level: the `PRODUCT` `Version` is `source.app_version`; unknown children of
`DJ_PLAYLISTS` go to `extras["rekordbox-xml.root_children"]` (written back by Create).
`extras["rekordbox-xml.read_warnings"]` lists everything the reader skipped or could not
resolve (missing audio files, bad `TEMPO`/`POSITION_MARK`, playlist entries without a track);
it is never written.

**Streaming and unreadable tracks.** A `TRACK` whose `Location` is not a `file:` URL (Beatport
LINK, TIDAL, SoundCloud, ...) or cannot be decoded is **not** part of the library; its raw
element is kept in `extras["rekordbox-xml.streaming_tracks"]` and a warning is recorded. Create
mode does not write these back (playlist entries that pointed at them are gone); Upsert leaves
them in the file untouched. Playlist entries that do not resolve to a library track are
dropped with a warning.

### Capabilities declared

`hot_cues: 8`, memory cues unlimited, loops hot + memory (shared slots), cue kinds `Cue, Loop,
Load, FadeIn, FadeOut`, cue names yes (no length limit known), cue colours
`ColorSupport::Palette(HOT_CUE_COLORS)` (16), track colours `Palette(TRACK_COLORS)` (8), rating,
play count, folders yes, smart playlists no, variable grid, write modes Create / Upsert /
Replace.

### Colours

`crate::common` holds both palettes.

- Track colours (8, `TRACK/@Colour`): Pink `0xFF007F`, Red `0xFF0000`, Orange `0xFFA500`,
  Yellow `0xFFFF00`, Green `0x00FF00`, Aqua `0x25FDE9`, Blue `0x0000FF`, Purple `0x660099`.
- Hot cue colours (16): **one table**, `common::HOT_CUE_TABLE` (`(ColorTableIndex, RGB)`, menu
  order); `HOT_CUE_COLORS` is derived from it. T21 reconciled two earlier lists: the XML-only
  guess in `common.rs` (placeholders collected from write-ups, no index) and the table in
  `db/read.rs` that came from baken-export via rb-exp (MIT). **The rb-exp table is trusted**
  because each RGB is tied to the `ColorTableIndex` rekordbox itself stores, and its authors
  checked it against a real library; the old list agreed on 9 of 16 RGBs and could not be
  tied to any index. The three fixture colours (40,226,20 / 48,90,255 / 230,40,40) are in
  both. Changed for XML: `(255,255,0)`, `(100,255,180)`, `(25,253,233)`, `(0,200,200)`,
  `(100,70,255)`, `(255,0,127)`, `(255,155,155)` are no longer palette colours. Still
  unverified against a real rekordbox 7 export (HUMAN H2/H4).
- rekordbox writes no colour on memory cues. The writer still emits `Red/Green/Blue` when a
  memory cue has a colour, so a Create/read round trip keeps it; rekordbox is expected to
  ignore them.

### rekordbox master.db mapping (T16)

`djmdContent` (rows with `rb_local_deleted <> 0` or without `FolderPath` are skipped):

| Native | Model |
|---|---|
| `ID` | `source_ids["rekordbox-db"]` |
| `FolderPath` (full path incl. file name, forward slashes) | `location` (via `CanonicalPath::parse`; `file://` URLs decoded) |
| `Title`, `Commnt`, `ReleaseYear`, `TrackNo`, `DiscNo` | `tags.title/comment/year/track_no/disc_no` |
| `ArtistID`, `ComposerID`, `RemixerID`, `OrgArtistID` -> `djmdArtist.Name` | `tags.artist/composer/remixer/original_artist` |
| `AlbumID` -> `djmdAlbum.Name`, `.AlbumArtistID` -> `djmdArtist.Name` | `tags.album`, `tags.album_artist` |
| `GenreID`, `LabelID` | `tags.genre`, `tags.label` |
| `KeyID` -> `djmdKey.ScaleName` (`Am`, `F#`, ...) | `key` (via `tonality_to_key`) |
| `BPM` (integer, BPM x 100; 0 = not analysed) | `bpm` |
| `Length` (seconds) | `file.duration_ms` |
| `BitRate`, `SampleRate`, `FileSize` | `file.bitrate/sample_rate/size` |
| `Rating` (0..5; values > 5 are read on the XML 0..255 scale) | `rating` |
| `DJPlayCount` (text) | `play_count` |
| `StockDate`, else `DateCreated` | `date_added` |
| `ColorID` 1..8 | `color` (`TRACK_COLORS[ColorID-1]`, same order as the XML palette) |
| `AnalysisDataPath` | beat grid / cue fallback (below) |
| every other non-NULL, non-blob column | `extras["rekordbox-db.columns"]` (object) |

`djmdCue` (deleted rows skipped; cues of unknown tracks ignored):

- **Kind**: `0` = memory cue; `1-3` = hot cue A-C (slot 0-2); `4` = the memory loop rekordbox
  marks as *Active Loop* (memory, `active_loop = true`); `5-9` = hot cue D-H (slot 3-7); `10-17`
  = hot cue I-P (slot 8-15). Mapping taken from rb-exp (checked there against a real rekordbox 7
  library); a kind outside 0-17 is kept as an object in `extras["rekordbox-db.unmapped_cues"]`.
- **Position**: `InMsec` (integer ms). `CueMicrosec` is used instead when present and within 1 ms
  of `InMsec` (sub-millisecond precision); the frame fields (`InFrame`, `InMpegFrame`, ...) are
  not read. Loop end = `OutMsec` when greater than `InMsec` (NULL / -1 / 0 = no loop). A cue with
  an end is a `Loop`, otherwise a `Cue`.
- **Colour**: hot cues use `ColorTableIndex` (0 = none), mapped to the nearest of rekordbox's 16
  menu colours (table from baken-export via rb-exp); memory cues use `Color` 0..7 (pink, red,
  orange, yellow, green, aqua, blue, purple = `TRACK_COLORS`), -1/255 = none.
- `Comment` = name. `ActiveLoop <> 0` on a loop also sets `active_loop`.
- If a track has **no** cue rows at all, the `PCOB` list of its `.DAT` is used (hot cue number
  `n` = slot `n-1`, 0 = memory). `PCO2`/`.EXT` is not read.

`djmdPlaylist` / `djmdSongPlaylist`: tree by `ParentID` (`root` or empty = top level) ordered by
`Seq`; `Attribute` 0 = playlist, 1 = folder, 4 = smart playlist (other values are read as a plain
playlist, the raw value goes to `extras["rekordbox-db.attribute"]`). Entries are ordered by
`TrackNo`, duplicates kept, entries of missing/deleted tracks dropped (one aggregated warning).
Other columns (e.g. `ImagePath`) go to the node's `extras["rekordbox-db.columns"]`; the
rekordbox ID is in `source_ids`.

Smart playlists: `SmartList` is XML (`NODE LogicalOperator` 1 = all / 2 = any, `CONDITION
PropertyName/Operator/ValueUnit/ValueLeft/ValueRight`). The XML is **always** kept in
`rules.native`. `rules.canonical` is set when every condition is translatable: text properties
`genre, artist, name, comments, label` with operators 1 (is), 2 (is not), 8 (contains), 9 (does not
contain), 10 (starts with); numbers `bpm` (real BPM, not x100), `rating`, `year`, `counter` with
1-5; `stockDate`/`dateCreated` with 1-4 or 6 (in the last N days/months); `key` with 1/2. Any
other rule (`myTag`, `fileName`, ends-with, "not in the last", nested groups, ...) leaves
`canonical = None` and a reason in `extras["rekordbox-db.smart_note"]`. When canonical rules
exist the matching tracks are evaluated at read time into `materialized`.

Beat grid (`PQTZ` in the `.DAT`; big-endian; entries at offset `0x18`, 8 bytes each: beat-in-bar
`u16`, tempo x 100 `u16`, time ms `u32`): one `GridMarker` is created at the first beat and again
wherever the tempo changes, the beat-in-bar sequence breaks, or a beat is more than 2 ms from
where the tempo puts it (a grid can restart at the same tempo). The stored tempo is rounded to
0.01 BPM, on a real library up to 350 ms off at the end of a track, so it is used only if it puts
every beat within 1 ms; otherwise the tempo is taken from the beats. A missing or unreadable `.DAT` leaves `grid = None`
(counted in one warning).

Timing: all positions (cues, grid) pass through `truelib_timing` with format id `rekordbox-db`
(probe only when the audio file exists, otherwise Gapless and positions as stored). The table is
still all Gapless (T26).

Not read: `djmdHistory`, `djmdSampler`, `djmdMyTag`/`djmdSongMyTag`, `djmdRelatedTracks`, `.EXT`
(`PQT2`, `PCO2`), `.2EX`, waveforms, artwork, `contentFile`/cloud tables.

## Units/timing

### rekordbox XML

All positions (`Inizio`, `Start`, `End`) are **seconds with three decimals** (millisecond
resolution; the writer rounds to the nearest millisecond). They are converted at the boundary
with `truelib_timing`: on read `to_canonical(secs * 1000, frame_for("rekordbox-xml", probe))`,
on write `from_canonical`. The audio file is probed only if it exists; for a missing file the
positions are kept as stored (gapless) and the read warning / write `Loss`
(`FieldUnsupported("timing")`) says so. `timing.toml` currently maps `rekordbox-xml` to Gapless
for every codec (placeholder until T26 calibrates it against real exports), so today no
positions are shifted. The synthetic fixture positions are canonical seconds.

## Quirks

### rekordbox XML

- Attribute order is rekordbox's (`TrackID, Name, Artist, Composer, Album, Grouping, Genre,
  Kind, Size, TotalTime, DiscNumber, TrackNumber, Year, AverageBpm, DateAdded, BitRate,
  SampleRate, Comments, PlayCount, Rating, Location, Remixer, Tonality, Label, Mix, Colour`),
  unknown attributes follow. Output is indented with two spaces and deterministic: writing a
  library that was just read gives byte-identical output.
- Attribute values escape `& < > " '`; tab, CR and LF are written as character references so a
  conforming parser reads them back unchanged. Characters XML 1.0 cannot represent are dropped.
- New tracks get numeric `TrackID`s: the source's `rekordbox-xml` id when it is a free positive
  number, otherwise the next free number above the highest one in use.
- Create writes `<PRODUCT Name="TrueLibrary" Version="<crate version>" Company="TrueLibrary"/>`;
  Upsert keeps the existing `PRODUCT`.
- The writer adds a note to `WriteReport::notes` with the import steps (Preferences > Advanced
  > Database > rekordbox xml > Imported Library, then the "rekordbox xml" node in the tree).
- `AverageBpm` is only written from `Track::bpm`; a track with a grid but no `bpm` gets
  `AverageBpm="0.00"` (fill `bpm` before writing if you want rekordbox to show a tempo).
- Hot loops and hot cues use the same `Num`; a model library with a hot loop and a hot cue in
  the same slot loses the second one (`HotCueDropped`); `fit` normally prevents this.
- Off-palette colours are written as they are but reported as `ColorApproximated`.

### Write modes

- **Create**: a fresh file (parent directories are created), atomic via
  `truelib_core::io::atomic_write`.
- **Upsert**: the existing file is parsed into a tree. `TRACK`s are matched by the canonical
  form of `Location`. A matched track keeps its `TrackID`, `Location`, unknown attributes and
  children; every field the model has is updated, fields the model lacks are left alone. Cues
  follow `CuePolicy`: Overwrite replaces all `POSITION_MARK`s of types 0-4; FillEmpty adds hot
  cues for free slots and memory cues only if the track has none; Skip leaves cues untouched.
  The grid is replaced unless FillEmpty meets an existing grid. New tracks are appended with
  fresh ids. Playlists are matched by name and kind at each level: a matched playlist gets its
  entries replaced (`KeyType="0"`), a matched folder is merged recursively, new nodes are
  appended, everything else (other playlists, unknown nodes, unknown root elements) stays.
  `Count`/`Entries` are recomputed for touched nodes and `COLLECTION/@Entries`.
- **Replace**: like Upsert, then tracks (that have a decodable `Location`) and playlist nodes
  that are not in the source are removed.
- A missing target file turns Upsert/Replace into Create. Dry runs produce the report only.
- Matching is by path only; mapping paths between machines is the pipeline's job
  (`--map-path`), applied before the library reaches the writer.

### rekordbox master.db

- Everything above was checked only against **synthetic** fixtures built from public descriptions
  plus rb-exp's field notes; no real `master.db` was available (HUMAN H2).
- Cue `Kind` 4 (Active Loop) and 10-17 (hot cues I-P) follow rb-exp; whether `Kind` 4 can also be a
  hot loop and whether older rekordbox 6 versions differ is unknown.
- Whether `CueMicrosec` really is the start in microseconds (and whether it can disagree with
  `InMsec` for MP3 offsets) is a hypothesis; frame fields could be more precise for MP3s.
- `Rating`: stored as 0..5 in recent versions per rb-exp; the >5 fallback is a guess.
- Smart list `bpm` rule values are assumed to be real BPM (rb-exp assumption, unconfirmed), the
  numeric and date properties follow pyrekordbox but have not been seen in a real list.
- The 16 hot-cue menu colours differ slightly from `HOT_CUE_COLORS` in `common.rs` (written for
  the XML format, unverified); see STATUS requests.
- `FolderPath` of tracks on external drives and of streaming tracks (Beatport, SoundCloud...) is
  unverified; streaming rows without a usable path are skipped with a warning.
- Version detection: `djmdProperty.DBVersion` (if present) is stored in `source.app_version`;
  reading is best effort for every version, writing (T21) must refuse unknown versions.

### rekordbox master.db write (T21, experimental)

Needs `WriteOptions::experimental` (CLI `--experimental`) and `--mode upsert|replace`
(`Create` is refused: rekordbox builds its own database). Without the flag the writer returns
an error that points at `rekordbox-xml`. rekordbox must be closed; the pipeline checks the
process names and backs up `files_touched` (`master.db`, and `-wal`/`-shm` if present).

**Procedure** (all in `src/db/write.rs`, plumbing in `src/db/dbio.rs`):

1. Refuse a non-empty `master.db-wal` (rekordbox did not exit cleanly or is still running; its
   newest data is only in the log). Reads replay the WAL (see "master.db" above); the writer
   deliberately does **not**: it needs the app closed and no `-wal` left.
2. Decrypt a **temp copy** with rb-exp (`decrypt_database`, plain SQLite files are copied).
3. Check `djmdProperty.DBVersion`: only `6.*` and `7.*` are written, anything else (or none) is
   `UnsupportedVersion`. Check that `djmdContent/djmdCue/djmdPlaylist/djmdSongPlaylist` have the
   columns the writer needs.
4. Edit the copy in **one** `BEGIN IMMEDIATE` transaction (`with_sqlite_tx_conn`). Rolled back on
   any error. Before commit the number of dangling references (cue/entry -> missing content or
   playlist, playlist -> missing parent) must not exceed the number before.
5. `PRAGMA integrity_check` on the copy; re-encrypt with rb-exp using the original salt into
   `master.db.<pid>.truelib-tmp` next to the target; decrypt it again (HMAC check) and run
   `integrity_check`; re-read it with the reader and verify that every written track and playlist
   is there (and, for Upsert, that no track disappeared).
6. Rename over `master.db`. Any failure before this leaves the original untouched and removes
   the temp files. `dry_run` stops before the rename.

**Only known columns, only if present.** Every insert/update goes through a column filter built
from `PRAGMA table_info`; a table with a NOT NULL column without default that the writer does not
supply aborts the write. Unknown columns, tables and rows are never modified.

**Sync bookkeeping** (hypothesis from pyrekordbox's description of rekordbox's sync fields; not
verified against rekordbox itself, see Unknowns). New rows: `UUID` (v4-shaped, derived
deterministically from table+id), `rb_data_status = 0`, `rb_local_data_status = 0`,
`rb_local_deleted = 0`, `rb_local_synced = 0`, `usn = NULL`, `rb_local_usn = ++counter`,
`created_at = updated_at = now` (`YYYY-MM-DD HH:MM:SS.mmm +00:00`, UTC). Changed rows: only the
columns that actually differ, plus `rb_local_usn = ++counter` and `updated_at`. The counter is
`agentRegistry.int_1` where `registry_id = 'localUpdateCount'`; it is read at the start, every
stamped row takes the next value, and the final value is written back (never lower). If the
content table has `rb_local_usn` but the counter row is missing the write is refused. New IDs
are 28-bit numbers derived from a hash of the row's key (looks random like rekordbox's cloud-safe
ids, but is reproducible), probed for collisions against all existing IDs of the table.

**Mapping on write** (inverse of the reader table):

| Model | Column | Notes |
|---|---|---|
| path | `FolderPath` (new rows only), `FileNameL` | forward slashes (`C:/Music/a.mp3`); rows are matched by canonical path (`CanonicalPath::match_key`), existing rows keep their path |
| `tags.title/comment/year/track_no/disc_no` | `Title`, `Commnt`, `ReleaseYear`, `TrackNo`, `DiscNo` | |
| `tags.artist/remixer/composer/original_artist` | `ArtistID`, `RemixerID`, `ComposerID`, `OrgArtistID` | `djmdArtist` row reused by exact `Name` (alive rows) else inserted |
| `tags.album` + `album_artist` | `AlbumID` (+ `djmdAlbum.AlbumArtistID`) | reused by (name, album artist) |
| `tags.genre`, `tags.label`, `key` | `GenreID`, `LabelID`, `KeyID` | `djmdKey.ScaleName` in rekordbox's spelling (`Am`, `Bbm`, `F#`) |
| `bpm` (or first grid marker) | `BPM` x100 | **not** changed on tracks that have `AnalysisDataPath` (their BPM belongs to the ANLZ grid) |
| `file.duration_ms`, `bitrate`, `sample_rate`, `size` | `Length` (s), `BitRate`, `SampleRate`, `FileSize` | probe of the audio file fills gaps |
| `rating` | `Rating` | stars 0..5; if the existing row uses the 0/51..255 scale that scale is kept |
| `play_count` | `DJPlayCount` | |
| `color` | `ColorID` 1..8 | nearest of the 8 track colours, `ColorApproximated` if not exact |
| codec | `FileType` (new rows) | MP3 1, M4A/ALAC 4, FLAC 5, WAV 11, AIFF 12 (values from the fixtures / pyrekordbox docs); other codecs: track skipped (`TrackSkipped`) |
| `date_added` | `StockDate`; `DateCreated` = now | new rows only |

`grouping`, `mix_name`, `isrc` have no column known to the writer: `FieldUnsupported` per track.
`last_played`, `mtime` are not written (no loss reported).

**Cues -> `djmdCue`**: hot cue slot `s` -> `Kind` `s+1` (A-C) or `s+2` (D-P), memory cue 0.
`InMsec`/`OutMsec` (`OutMsec = -1` for plain cues) from the canonical position through
`truelib_timing::from_canonical` with the track's `rekordbox-db` frame; `CueMicrosec` is written
consistent with `InMsec`; frame columns (`InFrame`, `InMpegFrame`, ...) are **not** written
(unknown semantics). Hot cue colour = nearest `HOT_CUE_TABLE` entry as `ColorTableIndex`
(`ColorApproximated` if not exact), `Color = -1`; memory cue colour = index into the 8 track
colours in `Color` when the colour is exactly one of them (else `Color = -1`); the nearest hot-cue palette index is *also* written to `ColorTableIndex` (`ColorApproximated` only when the colour is in neither palette) so every palette colour survives a TrueLibrary round trip; rekordbox is expected to ignore it. The reader takes a memory cue colour from `Color`, else from `ColorTableIndex`.
`Comment` = name, `ActiveLoop = 1` for loops with `active_loop` (Kind 4 is never written, but
read as the same thing). `ContentUUID` is filled when the column exists. Slots above 15, a second
cue in the same slot: `HotCueDropped`; Fade/Load/Intro/Outro/Jump cues become plain cues
(`CueKindConverted`).

Cue policy on a track that already exists: `Overwrite` replaces the mapped cue rows (kinds 0-17)
by **soft-deleting** them (`rb_local_deleted = 1`) and inserting the source's, but only when the
source track has at least one cue and the sets differ; rows of unknown kinds stay.
`FillEmpty` adds hot cues for free slots and memory cues only if the target has none. `Skip`
touches nothing. New tracks always get their cues.

**Playlists**: matched by name and kind (folder / not folder) under the same parent, new nodes
get `Seq = max sibling + 1`, `ParentID = 'root'` or the folder's `ID`, folders `Attribute = 1`.
`Upsert` only **adds** missing entries at the end (`TrackNo` after the highest; duplicates are
counted, so a track listed twice gets two rows); `Replace` makes the list equal to the source's
(extra rows soft-deleted, order rewritten only if different). A smart playlist whose
`rules.native` is rekordbox's own XML is written natively (`Attribute = 4`, `SmartList` with the
`NODE Id` set to the playlist's ID, no entries); any other smart playlist is written as a plain
playlist of its materialised tracks (`SmartPlaylistMaterialized`). A plain playlist is never turned
into a smart one and vice versa (reported).

**Replace** additionally soft-deletes tracks (and their cue and entry rows) that have a usable
`FolderPath` but are not in the source, and playlists/folders that are not in the source. Nothing
is physically deleted by any mode (with a schema without `rb_local_deleted` the row would be
`DELETE`d; no such rekordbox schema is known).

**What is not written**: beat grids, waveforms and ANLZ files (new tracks are unanalysed;
`grid` capability is `None` so truelib-transform drops grids; a model grid yields a
`FieldUnsupported("beat grid")` loss), artwork, history, sampler, `djmdSongMyTag`, anything else.
`WriteReport::notes` says so.

## Unknowns

### rekordbox XML

- The 16 hot cue colours (see Colours). Whether rekordbox 7 imports `Type` 1/2/3 marks and
  memory-cue colours, and what it does with `Colour` values outside its 8 colours.
- Per-codec position offsets of rekordbox XML (T26): MP3 positions in rekordbox exports are
  believed to include the decoder/encoder delay, which is not applied yet.
- Whether other `Metro` values (3/4, ...) round-trip through rekordbox.
- Whether `AverageBpm` with more than 2 decimals is accepted on import (the writer only uses
  more decimals when 2 would be off by more than 0.0004 BPM).
- rekordbox 7 added features (e.g. cue `Hotcue` colour index, key names) that may not show up in
  XML at all; real exports from HUMAN H2 take precedence over this document.

### rekordbox master.db write

- Everything is verified only on **synthetic** databases (`tests/fixtures/synthetic/rekordbox-db/`);
  whether rekordbox 6/7 accepts the written file is HUMAN H4.
- The sync columns' semantics (`rb_data_status`, `rb_local_data_status`, `rb_local_synced`, `usn`
  vs `rb_local_usn`) follow pyrekordbox's description; rekordbox with cloud sync enabled may need
  other values. Do not use the writer on a library that is synced with rekordbox cloud.
- What rekordbox does with cues of an **unanalysed** track is unknown. If it discards them when
  it analyses the track, they must be written into new ANLZ files (PQTZ/PCOB) instead; this
  writer does not (no ANLZ writer exists). Check in H4 and, if cues vanish, file a task.
- `SearchStr` and other denormalised search columns are not filled, so rekordbox's search may
  not find new rows until it rebuilds them (unknown).
- `DBVersion` strings of rekordbox 7: only the `6.`/`7.` prefix is checked. The real values
  have not been seen.
- Whether a missing `-wal` can be assumed to mean "clean shutdown" (rekordbox may not use WAL at
  all) is unverified; a non-empty `-wal` is always refused for **writes**.
- The `djmdKey` reuse by `ScaleName` assumes the 24 key rows exist (rekordbox pre-populates them).

## Sources consulted

### rekordbox XML

- The T10 task brief (`docs/plan/tasks/T10-rekordbox-xml.md`), which summarises the public
  rekordbox XML format description and community write-ups. No external documents were
  fetched or read while implementing; everything not in the brief or the fixture is marked
  unverified above.
- The synthetic fixture `tests/fixtures/synthetic/rekordbox-xml/rekordbox.xml` (T03).

No GPL/LGPL/AGPL/EPL or unlicensed code was read or translated.

### rekordbox master.db (T16)

- The T16 task brief and `_FORMAT_COMMON.md`.
- rb-exp (MIT, the owner's crate, https://github.com/SergioAlexo/rb-exp): SQLCipher handling,
  `djmd*` queries, cue `Kind` mapping, colour tables, smart-list property/operator numbers
  (see `THIRD_PARTY.md`).
- Public descriptions of the ANLZ `PQTZ`/`PCOB` layouts and of pyrekordbox's table docs (MIT) as
  summarised in the brief; no code from GPL/LGPL/EPL projects (Mixxx, crate-digger,
  RekordBuddy, libdjinterop) was read or translated.

## USB / device export (`rekordbox-usb`, T22)

**Verification and moved tracks (T26b):** the export copies audio to `Contents/...`, so every track path changes by design. `WriteReport::path_map` lists `(path in the written library, path on the stick)` (tracks paired by file name; equal names in order) and the pipeline rewrites the track paths of the fitted library through it before comparing, so `convert --to rekordbox-usb` no longer reports every track as missing.

**Location**: the drive root (or any folder) that contains `PIONEER/` (`.PIONEER/` on HFS+
sticks for CDJ-3000). `Location` may also point at `PIONEER`, `PIONEER/rekordbox` or
`export.pdb`. `detect()` lists `D:`-`Z:` (Windows) and `/Volumes/*`, `/media/*/*`,
`/run/media/*/*` that hold `PIONEER/rekordbox/export.pdb` (existence checks only).

**Files**: `PIONEER/rekordbox/export.pdb` (DeviceSQL), `exportLibrary.db` (OneLibrary, SQLCipher,
CDJ-3000X/XDJ-AZ/OPUS-QUAD; same content, written but not read separately), `exportExt.pdb`
(My Tags, not read), `PIONEER/USBANLZ/Pxxx/xxxxxxxx/ANLZ0000.DAT|.EXT|.2EX`, `Contents/` audio.

### Read
- `export.pdb`: 4096-byte pages; file header table pointers; rows via the per-page row directory
  (deleted rows have their presence bit cleared and are skipped). Tables used: tracks (0),
  genres (1), artists (2), albums (3), labels (4), keys (5), playlist tree (7), playlist
  entries (8). Track row fields (offsets in `src/usb/pdb.rs`): tempo = BPM x 100, rating 0-5,
  colour id 1-8 (`TRACK_COLORS`), duration seconds, 21 string offsets (title 17, comment 16,
  mix name 12, analysis path 14, date added 15, file path 20).
- Analysis: `.DAT` `PQTZ` gives per-beat grid (read like the database's), `.EXT` `PCO2`
  gives all hot cues (A-H), memory cues and loops with names, hot-cue colour code and memory
  colour index; `.DAT` `PCOB` status 4 marks the Active Loop. Without `.EXT` the `.DAT`/`.EXT`
  `PCOB` lists are used (no names/colours).
- Colours: hot cue code -> the 16 rekordbox menu colours (`USB_HOT_CUE_COLORS` + green). Code 0
  (what rekordbox writes for "no colour" and for green) reads as **no colour**; hence green is
  not in the capability palette. Memory-cue colour index 1-8 -> `TRACK_COLORS`.
- Everything else (file type, sample depth, release date, analysis path) goes to
  `extras["rekordbox-usb.native"]`.

### Write
Wraps the engine under rb-exp: `baken-export` (MIT). rb-exp's own `export::run` builds the XML
from rekordbox's `master.db` and cannot take cues/grids from elsewhere, so TrueLibrary builds
the `collection.xml` itself (tags, `TEMPO` grid, `POSITION_MARK` cues; memory-cue colour and
Active Loop via the `[red]`/`[active]` name markers baken defines) and calls
`baken_export::plan` / `export`. For tracks rekordbox never analysed, baken **generates**
`PQTZ` grid, `PCOB`/`PCO2` cues and waveforms from the audio, so foreign tracks (Traktor,
Serato, ...) need no rb-exp change. Whether players accept the generated waveforms is exactly
HUMAN H4.

Modes: `Create` (refuses if the target already holds a library), `Upsert` (reads the stick's
library, merges: our tracks replace matching ones by file name+size, our playlists replace
same-path playlists, the rest stays), `Replace` (rebuilds `export.pdb` from the model; audio is
left unless `prune=true`).
Format options: `onelibrary` (default true), `artwork` (false), `device_name`, `prune`
(removable drives only), `allow_fixed_drive`.

Limits and losses: only tracks in a playlist are exported (others: `TrackSkipped`); hot cues
A-H, one per slot; cue kinds Cue/Loop only; smart playlists are materialised; hot-cue colours
snap to the 15 menu colours; memory cue colours must be one of the eight track colours.

### Safety
Only the directory named by the caller is touched; it must exist and be absolute. Refused: the
system drive/root, system folders, the home folder, any folder with `master.db` or
rekordbox's own data folder, and a drive root that the OS does not report as removable (unless
`allow_fixed_drive=true`; the system drive never). The analysis index is pointed at an empty
temp folder (never rekordbox's own `share`). baken copies audio/analysis first and replaces
`export.pdb` atomically last; afterwards the result is re-read and the track count verified.

### Unknowns (need HUMAN H2/H4)
Real USB fixture (the reader was checked on baken-written files only); album subtype `0x84`
offset; whether date strings 10 vs 15 are creation vs added; whether CDJ/XDJ accept generated
waveforms; behaviour on exFAT/HFS+ sticks; memory-cue colour encoding on rekordbox 6 sticks;
`exportExt.pdb`/History/My Tags are ignored.

### Sources consulted
`baken-export` 4.x source (MIT; row layouts, `PCO2` layout, colour code table; THIRD_PARTY.md),
rb-exp (MIT). Deep-Symmetry's public analysis write-up was known from the brief as prose; no
crate-digger (EPL) code was read or used.

### rekordbox master.db write (T21)

- The T21 task brief; pyrekordbox's documentation (MIT) as remembered by the task author for the
  sync columns, `agentRegistry.localUpdateCount` and file type codes; rb-exp (MIT) for SQLCipher
  encrypt/decrypt. No pyrekordbox code was copied or translated and no GPL/LGPL/EPL project was
  consulted. No real `master.db` was available.
