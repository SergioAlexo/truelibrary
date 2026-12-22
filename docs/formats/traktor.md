# traktor

Format ID `traktor`, crate `truelib-fmt-traktor` (task T11). Reads and writes Native
Instruments Traktor's `collection.nml` (Traktor Pro 3 = NML `VERSION="19"`, Traktor Pro 4 =
`VERSION="20"`) and exported playlist `.nml` files (same schema).

Status: **built from public descriptions and the synthetic fixture only.** No file written by
a real Traktor has been read yet; everything marked *unverified* below needs the HUMAN H2
fixtures and the H4 real-app check.

## Storage location per OS

| OS | Path |
|---|---|
| Windows | `%USERPROFILE%\Documents\Native Instruments\Traktor <version>\collection.nml` (the Documents known folder, so OneDrive-redirected Documents works) |
| macOS | `~/Documents/Native Instruments/Traktor <version>/collection.nml` |
| Linux | Traktor does not exist; `detect()` returns nothing |

`detect()` lists every `Traktor*` folder that contains a `collection.nml`, **newest version
first** (numeric compare of `3.11.1` vs `4.0.2`), and only checks that the files exist.
A directory `Location` is read as `<dir>/collection.nml`. Backups Traktor makes
(`Backup/collection_*.nml`) are ordinary NML files and can be read the same way.

Process names for the app-running check: `Traktor.exe` (Windows); `Traktor Pro 3`,
`Traktor Pro 4`, `Traktor` (macOS). The format has `requires_app_closed: true`: Traktor
keeps the collection in memory and rewrites the whole file on exit, so a file written while it
runs is overwritten.

## File format

UTF-8 XML, no namespaces. Traktor writes `<X ...></X>` for empty elements (never `<X/>`),
newline after each child element, no indentation. The writer produces the same layout, and
it re-reads Traktor's own layout byte-for-byte (a no-op upsert changes nothing, tested).

```xml
<?xml version="1.0" encoding="UTF-8" standalone="no" ?>
<NML VERSION="19"><HEAD COMPANY="www.native-instruments.com" PROGRAM="Traktor"></HEAD>
<MUSICFOLDERS></MUSICFOLDERS>
<COLLECTION ENTRIES="n">
 <ENTRY MODIFIED_DATE=".." MODIFIED_TIME=".." AUDIO_ID=".." TITLE=".." ARTIST="..">
  <LOCATION DIR="/:Music/:Sub/:" FILE="a.mp3" VOLUME="C:" VOLUMEID="C:"></LOCATION>
  <ALBUM TRACK="1" TITLE=".."></ALBUM>
  <MODIFICATION_INFO AUTHOR_TYPE="user"></MODIFICATION_INFO>
  <INFO BITRATE=".." GENRE=".." LABEL=".." COMMENT=".." KEY=".." PLAYCOUNT=".." PLAYTIME=".."
        PLAYTIME_FLOAT=".." RANKING=".." IMPORT_DATE=".." LAST_PLAYED=".." RELEASE_DATE=".."
        FLAGS=".." FILESIZE=".." COLOR=".." REMIXER=".." PRODUCER=".." COVERARTID=".."></INFO>
  <TEMPO BPM="128.000000" BPM_QUALITY="100.000000"></TEMPO>
  <LOUDNESS ...></LOUDNESS>
  <MUSICAL_KEY VALUE="0..23"></MUSICAL_KEY>
  <CUE_V2 NAME=".." DISPL_ORDER="0" TYPE="0..5" START="ms" LEN="ms" REPEATS="-1" HOTCUE="-1..7"></CUE_V2>
 </ENTRY>
</COLLECTION>
<SETS ENTRIES="0"></SETS>
<PLAYLISTS><NODE TYPE="FOLDER" NAME="$ROOT"><SUBNODES COUNT="n">
  <NODE TYPE="FOLDER" NAME="f"><SUBNODES COUNT="n"> ... </SUBNODES></NODE>
  <NODE TYPE="PLAYLIST" NAME="p"><PLAYLIST ENTRIES="n" TYPE="LIST" UUID="..">
     <ENTRY><PRIMARYKEY TYPE="TRACK" KEY="C:/:Music/:Sub/:a.mp3"></PRIMARYKEY></ENTRY>
  </PLAYLIST></NODE>
  <NODE TYPE="SMARTLIST" NAME="s"><SMARTLIST UUID=".."><SEARCH_EXPRESSION QUERY=".."></SEARCH_EXPRESSION></SMARTLIST></NODE>
</SUBNODES></NODE></PLAYLISTS>
<INDEXING></INDEXING>
</NML>
```

`PRIMARYKEY KEY` is `VOLUME + DIR + FILE` of the entry's `LOCATION`. Playlist entries are
resolved by that exact string first, then by decoded path.

## Fields → model mapping

Track (`ENTRY`):

| Native | Model | Notes |
|---|---|---|
| `ENTRY TITLE`, `ARTIST` | `tags.title`, `tags.artist` | empty = none |
| `LOCATION VOLUME/DIR/FILE` | `location.path` (via `truelib_paths::traktor`), `location.original` = key string, `location.volume` | Windows: `C:` + `/:a/:b/:`; macOS: `Macintosh HD` = `/`, any other volume `N` = `/Volumes/N`. UNC paths cannot be written (track skipped, reported). |
| `ALBUM TITLE`, `TRACK` | `tags.album`, `tags.track_no` | `OF_TRACKS` kept in extras |
| `INFO GENRE/LABEL/COMMENT/REMIXER` | `tags.genre/label/comment/remixer` | `PRODUCER` stays in extras |
| `INFO RELEASE_DATE` | `tags.year` | `y/m/d`; written as `y/1/1` |
| `INFO RANKING` | `rating` | 0-255 in steps of 51: `stars = round(RANKING / 51)` (0 = none); written `stars * 51` |
| `INFO PLAYCOUNT` | `play_count` | |
| `INFO IMPORT_DATE`, `LAST_PLAYED` | `date_added`, `last_played` | `y/m/d` without zero padding, read as midnight UTC (Traktor stores no time here) |
| `INFO COLOR` | `color` | 1-7, see palette |
| `INFO BITRATE` | `file.bitrate` | bit/s in the file, kbit/s in the model |
| `INFO FILESIZE` | `file.size` | KiB in the file (assumption from the fixture: 142 KiB for a 144,000-byte file) |
| `INFO PLAYTIME_FLOAT` / `PLAYTIME` | `file.duration_ms` | seconds; the float wins |
| `INFO KEY` | fallback for `key` | display text; kept in extras, only rewritten when the key changes |
| `TEMPO BPM` | `bpm` (and the BPM of every grid marker) | `BPM_QUALITY` kept in extras; new entries get `100.000000` |
| `MUSICAL_KEY VALUE` | `key` | see key table |
| `CUE_V2 TYPE=4` | `grid` markers | see Grid |
| `CUE_V2 TYPE=0,1,2,3,5` | `cues` | see Cues |
| everything else (`AUDIO_ID`, `MODIFIED_*`, `LOCK*`, `FLAGS`, `COVERARTID`, `VOLUMEID`, `LOUDNESS`, `MODIFICATION_INFO`, stems, unknown attributes and elements, cues of unknown type) | `extras` `traktor.attrs`, `traktor.elements` | `AUDIO_ID` is never invented: a track from another app has none and Traktor analyses it on first load |

`traktor.attrs` is `{ "ENTRY": [[name, value], ...], "LOCATION": [...], "ALBUM", "INFO",
"TEMPO" }` holding the attributes the reader did not map (plus mapped attributes whose value
could not be parsed, so they are not lost). `traktor.elements` is a list of XML strings.
`source_ids["traktor"]` is the `VOLUME+DIR+FILE` key. Library extras: `traktor.nml_attrs`
(root attributes, includes `VERSION`), `traktor.elements` (`HEAD`, `MUSICFOLDERS`, `SETS`,
`INDEXING`, anything else outside `COLLECTION`/`PLAYLISTS`), `traktor.read_warnings`.

### Key table (`MUSICAL_KEY VALUE`)

`0..11` = C, C#/Db, D, D#/Eb, E, F, F#/Gb, G, G#/Ab, A, A#/Bb, B major; `12..23` = the same
tonics minor. This is `Key::from_traktor_index` in the model: **no correction needed**. It
matches the fixture (21 = A minor, 17 = F minor, 0 = C) and the layout commonly described for
NML files, but the fixture was written from the same assumption, so it is only a consistency
check. Confirm with a real file in H2 (a track with a known key in each mode). `INFO KEY` is display text only (Open Key like `1m`/`8d` by default, or `Am`/`C`
depending on the user's preference); the reader uses it only if `MUSICAL_KEY` is missing.

### Track colour palette (`INFO COLOR`)

1 red, 2 orange, 3 yellow, 4 green, 5 blue, 6 violet, 7 magenta (`0`/missing = none).
`truelib_fmt_traktor::TRACK_COLORS` holds approximate screen RGB values
(`#E62828 #F5821F #F7DC1E #2EC84B #1E8CF0 #8C3CDC #E632AA`): *unverified*, Traktor's own RGB
is not documented. Writing snaps to the nearest entry (CIE Lab) and reports
`ColorApproximated`.

### Cues

`CUE_V2` attributes: `NAME`, `TYPE`, `START` (ms, float), `LEN` (ms), `HOTCUE`, `DISPL_ORDER`,
`REPEATS` (always `-1`, kept).

| `TYPE` | Model |
|---|---|
| 0 | `Cue` |
| 1 | `FadeIn` |
| 2 | `FadeOut` |
| 3 | `Load` |
| 4 | grid marker (not a cue) |
| 5 | `Loop`, `end = START + LEN` (a loop with `LEN <= 0` is kept in extras) |
| other | not understood: kept verbatim in `traktor.elements` |

`HOTCUE` `0..7` = `slot` 0..7 (any type, the attribute is generic); `-1` = memory cue
(`slot: None`). `NAME="n.n."` (Traktor's placeholder) and empty = no name; `None` is written as
`n.n.`. A hot loop and a hot cue share the 8 slots (`shares_slots: true`). Memory cues are
unlimited. Cue colours are not stored (`cue_colors: None`): Traktor 3 colours cues by type
and no colour attribute has been seen; Traktor 4 may differ (see Unknowns). `DISPL_ORDER` is
written as `0`.

Capabilities: 8 hot cues, unlimited memory cues, loops hot+memory, cue kinds Cue/Loop/Load/
FadeIn/FadeOut (Intro/Outro/Jump are converted by truelib-transform), names yes, colours no,
rating yes, play count yes, track colours palette(7), folders yes, smart playlists **no**
(see Playlists), grid `Constant`, `requires_app_closed`, write modes Create/Upsert/Replace.

### Grid

One `CUE_V2 TYPE=4` per marker (`NAME="AutoGrid"`, `START` = anchor); the tempo is the track's
single `TEMPO BPM`. On read every marker gets that BPM and `beat_in_bar = 1`. Traktor's grid
marker is a beat 1 (bars are counted from it), so on write a single marker with another
`beat_in_bar` is moved to the next downbeat. A model grid whose later markers have a different
tempo cannot be stored (one BPM per track); only the first tempo is written and `GridSimplified`
is reported. Because of this the capability is `Constant`: truelib-transform reduces variable
grids to one marker + drift report.

### Playlists

`NODE TYPE="FOLDER"` = `Node::Folder`, `PLAYLIST` = `Node::Playlist` (the `PLAYLIST UUID` is
`source_ids["traktor"]`, other `PLAYLIST` attributes in `traktor.attrs` of the node). The
`$ROOT` folder is not a model node (its children are the top level). `SMARTLIST` nodes are
read as `Node::Smart` with `rules.native = (traktor, "<SMARTLIST ...>xml")`, `canonical = None`
and an **empty** `materialized` list (the `SEARCH_EXPRESSION` query language is not
interpreted). A Smart node with Traktor-native rules is written back as a smartlist; any
other smart playlist is written as a plain playlist of its `materialized` entries
(`SmartPlaylistMaterialized`). New playlists get a UUID derived from their folder path and
name, so output is deterministic. Playlist entries are written in order, duplicates kept.
`_LOOPS`, `_RECORDINGS` and similar nodes (names starting with `_`) are never deleted by
`Replace`.

## Units/timing

All Traktor positions are milliseconds (floats, written with 6 decimals). On read, positions
are converted with `truelib_timing::frame_for(traktor, probe)` + `to_canonical` **only when the
audio file exists** (it is probed once per run via `ProbeCache`); for a missing file the stored
positions are used as they are and nothing else is guessed. On write the inverse is applied.
The built-in timing table currently says Gapless for every Traktor codec ("calibrated by
T26"): if T26 finds that Traktor shifts MP3 cues, only `timing.toml` changes, not this crate.
`Format::timing_frame(codec)` returns the table's answer for a probe that knows only the
codec. Probe warnings (unreadable file, delay guessed) are collected in
`extras["traktor.read_warnings"]` when reading and become `Loss`es when writing.

## Quirks

- **Upsert is an in-place XML edit.** Existing entries are matched by decoded canonical path
  (case-insensitive on Windows). A field is only touched when the model value differs from what
  the entry says, so unchanged entries, unknown attributes/elements (`AUDIO_ID`, loudness,
  stems, ...), unrelated tracks and playlists, `_LOOPS`, `SETS`, `MUSICFOLDERS` and `INDEXING`
  stay exactly as Traktor wrote them. A `None` in the model never erases a value.
- Cues: `CuePolicy::Overwrite` replaces the entry's understood cues (reusing an existing
  `CUE_V2` element, and so its unknown attributes, when type/slot/position match; an empty
  source list never wipes in Upsert but does in Replace); `FillEmpty` adds cues for free hot
  slots (and memory cues only if the entry has none); `Skip` leaves cues and the grid alone.
  Cues of unknown `TYPE` are always left in place.
- `Replace` also removes entries missing from the source and prunes their keys from every
  playlist, and removes playlists/folders missing from the source (except `_`-prefixed).
- `Create` writes `VERSION="19"` (readable by Traktor 3 and 4) unless the library came from an
  NML file with version 19 or 20 (then that version, via `traktor.nml_attrs`). Upsert refuses
  any `VERSION` other than 19/20 with `UnsupportedVersion` and leaves the file untouched;
  reading other versions works best-effort and adds a warning.
- A truncated file is read up to the cut (warning `the file is truncated`); writing into a
  truncated file is refused.
- New entries get `VOLUMEID = VOLUME` (as Traktor does on Windows, *unverified*), no
  `MODIFIED_DATE/TIME` and no `AUDIO_ID`. The track date is not invented (output is
  deterministic).
- Non-XML characters and attribute newlines are escaped/removed so the file stays valid.
- Duplicate paths in the source: the first is written, the rest reported as `TrackSkipped`.
- Cue `START` beyond the audio, `LEN` of loops, hot cue slot > 7: slots above 7 become memory
  cues (`HotCueDemotedToMemory`); unsupported kinds are dropped (`CueKindConverted`).

## Unknowns

1. **Real-app fixtures.** Nothing here was checked against a file written by Traktor (H2).
   Attribute order, the exact `FILESIZE` unit, `VOLUMEID` values on macOS, `MODIFIED_TIME`
   meaning, `LOCK` attributes.
2. **Grid marker `HOTCUE`.** The synthetic fixture and this writer use `HOTCUE="-1"` for the
   `AutoGrid` marker; some Traktor files may use `0`. The reader ignores `HOTCUE` on type 4.
3. **Variable grids.** Traktor 3.x beat grid markers may carry their own tempo somewhere the
   public descriptions do not mention (`TEMPO` has one `BPM`). Until a real multi-marker file
   is seen, all markers are given the track BPM.
4. **Cue colours (Traktor 4).** If `CUE_V2` has a colour attribute, `cue_colors` should become
   `Rgb` or a palette. Unknown attributes on a cue survive an Upsert when the cue is unchanged
   but are lost when it is rebuilt from the model (Create).
5. **Hot slot on non-`Cue`/`Loop` types** (a `Load` marker with `HOTCUE >= 0`) is written as is;
   Traktor's reaction is unknown.
6. **Smart playlist queries** (`SEARCH_EXPRESSION`) are not parsed, so a Traktor smartlist read
   by this crate has no `materialized` tracks and no canonical rules.
7. **Traktor 4 additions** (stems, `VERSION="20"` attributes) are preserved but not
   understood.
8. **Track colour RGB values** and the `MODIFIED_*` fields Traktor needs for its own change
   detection.
9. `RANKING` stars use 51-step rounding; values from other tools (for example 1-5 raw) read as
   `0`/1 star.

## Sources consulted

Facts (field names, units, structure) only; no code was copied or translated. In particular
no code from traktor-nml-utils (GPL-3) was used.

- Public format notes and community write-ups of the NML structure (`ENTRY`, `LOCATION`,
  `CUE_V2` types, `PRIMARYKEY`, `VOLUME`/`DIR` escaping with `/:`), as summarised in the T11 task
  brief.
- General public knowledge of the `MUSICAL_KEY` numbering (0-11 major, 12-23 minor, chromatic
  from C) as discussed in DJ-software community documentation. No web pages were fetched
  during T11, so this is cross-checked only against the synthetic fixture (see Unknowns 1).
- The synthetic fixture `tests/fixtures/synthetic/traktor/collection.nml` (hand-written by
  T03 from the same public knowledge).
