# virtualdj

Format ID `virtualdj`; crate `truelib-fmt-virtualdj`. VirtualDJ (8 and the 20xx releases).
No real VirtualDJ fixture exists yet (HUMAN H2): everything marked **unverified** is
derived from public documentation and forum posts and is covered only by tests built from
those same assumptions.

## Storage location per OS

| What | Windows | macOS |
|---|---|---|
| Home database | `Documents\VirtualDJ\database.xml` | `~/Documents/VirtualDJ/database.xml` |
| Playlists / virtual folders | `Documents\VirtualDJ\Folders\**\*.vdjfolder` | `~/Documents/VirtualDJ/Folders/**/*.vdjfolder` |
| Smart folders | `...\Folders\**\*.vdjfilter` | same |
| External drive database | `<drive>:\VirtualDJ\database.xml` | `/Volumes/<drive>/VirtualDJ/database.xml` |

VirtualDJ does not exist for Linux. `detect()` only checks that the files exist (it lists
the home database and every drive database it finds). A `Location` may be the file, the
`VirtualDJ` directory, or a drive root (`<drive>/VirtualDJ/database.xml`).
`VirtualDj::read_merged(loc, &[drive databases], opts)` reads the home library and adds the
tracks of the drive databases (same path = first wins; playlists only come from `loc`);
`ReadOptions` is frozen, so there is no flag for it yet.

VirtualDJ 2024 reportedly moved lists to `Documents/VirtualDJ/MyLists/` (and the VDJPedia
page calls them "Lists"). This crate reads and writes the `Folders/` layout from the brief
only. **Unverified / not supported: `MyLists`.**

## File format

```xml
<VirtualDJ_Database Version="8.5">
 <Song FilePath="C:\Music\a.mp3" FileSize="123" Flag="1">
  <Tags Author="" Title="" Genre="" Album="" Composer="" Remix="" Remixer="" Year="" Label=""
        TrackNumber="" Grouping="" Stars="0..5" Flag="" User1="" User2="" Key="" Bpm="" />
  <Infos SongLength="seconds" FirstSeen="unix" FirstPlay="" LastPlay="unix" PlayCount=""
         Bitrate="" Cover="" Color="" UserColor="" Gain="" Corrupted="" />
  <Comment>text</Comment>
  <Scan Version="801" Bpm="0.468750" AltBpm="" Volume="" Key="Am" Flag="" />
  <Poi Pos="1.000" Type="beatgrid" />
  <Poi Name="" Pos="1.000" Num="1" Color="" Type="cue" />
  <Poi Pos="" Size="" Num="" Name="" Type="loop" />
  <Poi Pos="" Type="automix" Point="fadeStart|fadeEnd|realStart|realEnd|cutStart|cutEnd|tempoStart|tempoEnd" />
  <Poi Type="remix" ... /> <Poi Type="action" ... /> <Link ... /> <CustomMix ... />
 </Song>
</VirtualDJ_Database>
```

`Folders/**/*.vdjfolder`:

```xml
<VirtualFolder noDuplicates="no">
 <song path="C:\Music\a.mp3" size="" songlength="" bpm="" key="" artist="" title="" idx="0" />
</VirtualFolder>
```

Root attributes of the 2024 list format are `noDuplicates`, `singleDrive`, `ordered`; only
`path` is required in a `<song>`, `size` is recommended so VirtualDJ can match the database
entry. The reader accepts any attributes; the writer emits the ones above.

## Fields → model mapping

| Native | Type / unit | Model |
|---|---|---|
| `Song/@FilePath` | native absolute path (`truelib_paths::virtualdj`) | `location.path` / `location.original` |
| `Song/@FileSize` | bytes | `file.size` |
| `Song/@Flag`, other `Song` attrs | | `extras["virtualdj.native"].song` |
| `Tags/@Author` | text | `tags.artist` |
| `Tags/@Title`, `Genre`, `Album`, `Composer`, `Label`, `Grouping` | text | same-named tag |
| `Tags/@Remix` | text (mix name, "Café Mix") | `tags.mix_name` |
| `Tags/@Remixer` | text | `tags.remixer` |
| `Tags/@Year`, `TrackNumber` | integer (`3/12` reads as 3) | `tags.year`, `tags.track_no` |
| `Tags/@Stars` | 0..5 | `rating` (**unverified scale**; values above 5 are clamped) |
| `Tags/@Key`, `Scan/@Key` | musical key (`Am`, `F#m`); Scan first | `key` (written as sharp notation to `Scan/@Key`, and to `Tags/@Key` when it exists) |
| `Comment` text | text | `tags.comment` |
| `Scan/@Bpm` | **seconds per beat** (`0.5` = 120 BPM), `BPM = 60 / value` (VDJPedia) | `bpm` |
| `Infos/@SongLength` | seconds (float) | `file.duration_ms` |
| `Infos/@Bitrate` | kbit/s | `file.bitrate` |
| `Infos/@PlayCount` | integer | `play_count` |
| `Infos/@FirstSeen`, `LastPlay` | unix seconds | `date_added`, `last_played` |
| `Infos/@UserColor`, else `Color` | colour (see below) | `color` (RGB; no palette name) |
| `Poi Type="beatgrid"` `@Pos` (+ optional `@Bpm` = s/beat) | seconds | `grid` marker (`beat_in_bar` 1) |
| `Poi` with `Num`, no `Size` (Type `cue` or absent) | `Num` 1-based | hot cue, slot = `Num - 1` |
| `Poi` without a positive `Num` | | memory cue |
| `Poi` with `Size` (Type `loop`, or absent) | `Pos`, `Size` seconds | loop; slot from `Num` as for cues |
| `Poi Name`, `Poi Color` | text, colour | cue name, cue colour |
| `Poi Type="automix"` `Point="fadeStart"` + `"fadeEnd"` | seconds | one `Outro` cue (start, end) |
| every other `Poi` (`remix`, `action`, other automix points, ...), `Link`, `CustomMix`, unknown attributes | | `extras["virtualdj.native"]` |
| `Folders` directories | | `Node::Folder` (`X.subfolder(s)` directories lose the suffix) |
| `*.vdjfolder` | `<song path idx>` | `Node::Playlist`, entries ordered by `idx` |
| `*.vdjfilter` | whole file text | `Node::Smart`, `rules.native = (virtualdj, file text)`, `materialized` empty |

`extras["virtualdj.native"]` holds `{song, tags, infos, scan: [[attr, value]..], other:
[element..]}` for each track; the library keeps `virtualdj.root_attrs`, `virtualdj.root_other`
(e.g. `FavoriteFolder`) and `virtualdj.read_warnings`. Playlist nodes keep the root
attributes in `virtualdj.folder_attrs`. Writing a library that was read from VirtualDJ
(`Create`) restores all of it.

Colours: parsed from `0xAARRGGBB`, `#AARRGGBB`, `0xRRGGBB`, `#RRGGBB` or a decimal
(also signed 32-bit) ARGB value; `0` and fully transparent black mean "no colour". Written as
`0xFFRRGGBB`. **Unverified** which form VirtualDJ itself uses and whether `UserColor` or
`Color` is the track colour the UI shows.

## Playlist names and smart playlists

A `/` in a playlist or folder name (for example a flattened `Folder / Playlist`) is written to
the file name as U+2215 (DIVISION SLASH) and mapped back when reading, so it round-trips; the
other characters illegal in file names become `_` and are reported as `NameTruncated`.
Smart folders (`.vdjfilter`) are only written for rules native to VirtualDJ; `fit` (policy
`target` set by the pipeline) materializes every other smart playlist (another app's rules, or
canonical rules only) into a plain list and records `SmartPlaylistMaterialized`.

## Capabilities

`hot_cues` 128 (the real limit is unverified; most controllers show 8), memory cues
unlimited, loops hot+memory sharing slots, cue kinds Cue and Loop, cue names and RGB colours,
track RGB colour, rating, play count, folders and (native) smart folders, grid `Constant`.
Process names `VirtualDJ.exe` / `VirtualDJ`. The app must be closed while writing.

## Units/timing

All positions are seconds from the start of the audio. They are converted with
`truelib_timing` (`frame_for(virtualdj, probe)` per track, currently `Gapless` for every
codec, calibration is T26). If the audio file cannot be probed (missing), positions are used
as stored and the writer reports one `FieldUnsupported("timing")` loss for the library.

Written numbers: positions and sizes with six decimals, `Bpm` attributes as the shortest
exact decimal of `60 / BPM` (so BPM round-trips within 1e-9), colours `0xFFRRGGBB`.

## Writing

* `Create`: a new `database.xml` (`Version="8.0"` unless the source library carried root
  attributes) and the `Folders` tree. Files that are not playlist files are not touched.
* `Upsert`: the existing `database.xml` is parsed into a DOM and edited in place. Tracks are
  matched by canonical path (`match_key`); unknown elements/attributes, unrelated songs and
  playlist files not in the source are preserved. A field that is `None` in the model is
  left alone; so are the grid (`None`) and the cues (empty list). A group (tags, grid, cues)
  is only rewritten when it differs from what is stored, so an unchanged upsert is
  byte-identical. `CuePolicy`: `Overwrite` replaces the song's cue `Poi`s, `FillEmpty` adds
  cues for free hot slots (all cues if the song has none), `Skip` leaves cues of existing
  songs alone.
* `Replace`: like `Upsert`, then songs not in the source are removed, and playlist files and
  now-empty directories under `Folders` that were not written are deleted.
* Refuses (`UnsupportedVersion`) to write into a database whose `Version` is not `8.x` or
  `20xx`, and refuses to edit a damaged (truncated) database. Reading never refuses.
* Atomic (`truelib_core::io::atomic_write`), deterministic output (library order, stable
  attribute order, one-space indentation, `\n`).
* Playlist names become file names: forbidden characters are replaced, names are cut to 100
  characters, duplicates get ` (2)`, ... (reported as `NameTruncated`). Siblings are listed
  folders first, then by name (case-insensitive); other orders are not stored (loss
  `FieldUnsupported("playlist order")`).
* A smart playlist whose native rules are not VirtualDJ's is written as a plain list of its
  materialized tracks (`SmartPlaylistMaterialized`).
* Not stored by VirtualDJ (reported as `FieldUnsupported`): album artist, original artist,
  ISRC, disc number. Variable grids are reduced to the first downbeat and its tempo
  (`GridSimplified`).

## Quirks

* VirtualDJ rewrites `database.xml` on exit: edit it only while the app is closed.
* The reader accepts a database whose last tags are cut off (it keeps everything before the
  damage and reports a warning in `virtualdj.read_warnings`).
* `FilePath` values that are not local paths (`netsearch://`, `digitalaudio://`, relative
  paths) are skipped with a warning on read; an `Upsert` leaves them in the file.
* Playlist entries naming files that are not in `database.xml` are added to the library as
  minimal tracks (path, size, length, artist, title, key).
* Old databases may not be UTF-8: invalid UTF-8 is read as Latin-1; output is always UTF-8.
* An `Outro` cue (automix fade pair) cannot carry a hot cue slot, so it is not advertised in
  the capabilities; transform converts such cues to memory cues before writing.

## Unknowns

1. Unit of loop `Size`: seconds is assumed (all other VirtualDJ time values are seconds); the
   T03 fixture guessed beats and was changed. A beats reading would give loops 2x too long
   (at 120 BPM) with no way to detect it.
2. Whether a cue without `Num` is a memory cue, and the `Type` VirtualDJ writes for saved
   loops (`loop` assumed, a `Size` without `Type` is read as a loop too).
3. `Num` base (1 assumed: `Num="1"` is the first hot cue) and the real slot limit.
4. Colour attribute and encoding (`UserColor` vs `Color`; ARGB hex vs decimal).
5. `Stars` scale (0..5 assumed).
6. Whether VirtualDJ honours several `beatgrid` anchors with `Bpm` (variable tempo) and how
   it stores the bar phase (it is not written; the anchor is moved to a downbeat).
7. Meaning of the automix points; only `fadeStart`+`fadeEnd` are mapped (to `Outro`).
8. `.vdjfilter` content and the 2024 `MyLists` layout.
9. MP3 encoder-delay behaviour (T26).

## Sources consulted

Facts only (clean room); no code from any other project was used.

* VDJPedia, "VDJ database": element/attribute names, `Scan Bpm` = seconds between beats,
  `BPM = 60 / Bpm`. <https://virtualdj.com/wiki/VDJ_database.html>
* VDJPedia, "Lists": `VirtualFolder` root attributes and `<song>` attributes.
  <https://virtualdj.com/wiki/Lists.html>
* VirtualDJ forum threads (positions as decimal seconds, `Type="cue"` with `Num`/`Name`,
  `Num="-1"` workaround for hidden automix/remix points).
* VirtualDJ manual, POI editor (saved loops live in the hot cue pads).
* The T12 task brief and the T03 synthetic fixture.
