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
- Hot cue colours (16, `POSITION_MARK` RGB): **UNVERIFIED best guess**. The three colours in
  the synthetic fixture (40,226,20 / 48,90,255 / 230,40,40) are certain to be real rekordbox
  defaults; the rest are placeholders from public descriptions and must be replaced by values
  from a real export (HUMAN H2). Until then `fit` snaps imported colours to this list and
  rekordbox then snaps again on import, so cue colours can change slightly.
- rekordbox writes no colour on memory cues. The writer still emits `Red/Green/Blue` when a
  memory cue has a colour, so a Create/read round trip keeps it; rekordbox is expected to
  ignore them.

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

## Sources consulted

### rekordbox XML

- The T10 task brief (`docs/plan/tasks/T10-rekordbox-xml.md`), which summarises the public
  rekordbox XML format description and community write-ups. No external documents were
  fetched or read while implementing; everything not in the brief or the fixture is marked
  unverified above.
- The synthetic fixture `tests/fixtures/synthetic/rekordbox-xml/rekordbox.xml` (T03).

No GPL/LGPL/AGPL/EPL or unlicensed code was read or translated.
