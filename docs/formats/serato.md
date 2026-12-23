# serato

Format ID `serato` (`truelib-fmt-serato`). **Read side only (T15)**; `write` returns "not implemented yet (T20)" and `Capabilities.write` is `false`. Nothing here was verified against a real Serato library: the byte layouts below come from public write-ups and are the *starting hypothesis* (see "Unknowns"). The reader never opens an audio file or a Serato file for writing.

## Storage location per OS

| Where | Path |
|---|---|
| Home library, Windows | `C:\Users\<you>\Music\_Serato_` |
| Home library, macOS | `~/Music/_Serato_` |
| External drive (all OS) | `<drive root>\_Serato_` (`/Volumes/<name>/_Serato_`, `/media/...`, `/run/media/...`) |

Each `_Serato_` folder holds the tracks that live on *its* drive; every `pfil` / `ptrk` path is relative to the root of that drive (`truelib_paths::serato`). `Serato::detect()` returns the home folder and every drive folder; `Location` may be the `_Serato_` folder, the folder that contains it, a drive root, or the `database V2` file. `Serato::read_merged(loc, &[other _Serato_ dirs], opts)` merges several folders (tracks by path, crates by name); `ReadOptions` has no "include drives" flag, so the CLI should call `detect_drives()` itself (see STATUS requests). `Serato::with_drive_root(p)` pins the drive root (tests, relocated libraries).

```
_Serato_/
  database V2            track list (TLV)
  Subcrates/*.crate      playlists; folders in the file name: Parent%%Child.crate
  SmartCrates/*.scrate   smart crates
  neworder.pref          crate order
  (Serato Autotags, Overview, Analysis, ... live in the audio files)
```

## File format

### TLV container (`database V2`, `.crate`, `.scrate`)
Sequence of fields: 4 ASCII tag bytes, `u32` big-endian payload length, payload. First tag letter = type: `v`/`t`/`p` UTF-16BE text (no terminator), `u` u32 BE, `s` u16, `b` one byte bool, `o`/`r` nested fields. Truncated tails are ignored with a warning. Module `tlv.rs`.

### `database V2`
`vrsn` (e.g. `2.0/Serato Scratch LIVE Database`), then one `otrk` per track containing the fields below. Unknown top-level fields go to `library.extras["serato.db_other"]`.

### `.crate`
`vrsn`, `osrt` (sort info), `ovct` (column info), `otrk{ptrk}` entries. Everything except `otrk` is kept in the node's `extras["serato.crate_fields"]` (`[{tag, b64}]`) so T20 can write it back. The file name stem is split at `%%` into a folder path.

### `.scrate`
Not decoded: the raw file is stored base64 in `SmartRules.native = ("serato", base64)`, `canonical = None`, `materialized = []`. I could not confirm the rule field layout (`rurt`, ...) from a source I trust, so no canonical rule mapping is claimed.

### `neworder.pref`
Text lines `[crate]Parent%%Child` (UTF-8, or UTF-16BE with BOM). Crates listed come first in that order, the rest alphabetically. Tree nodes are created in that order; folders appear at the position of their first listed crate.

### Per-file tags (the bodies of ID3 `GEOB` frames; `geob.rs`, encode + decode)
| Tag | Layout |
|---|---|
| `Serato Markers2` | `01 01` + base64 text. Decoded: `01 01`, entries `name\0 u32len payload`, final `\0`. `CUE` payload: `00 idx pos_ms(u32) 00 R G B 00 00 name\0`. `LOOP`: `00 idx start(u32) end(u32) FF FF FF FF 00 R G B 00 locked name\0`. `COLOR`: `00 R G B`. `BPMLOCK`: 1 byte. Other entries (`FLIP`, ...) kept verbatim in `extras["serato.markers2_unknown"]`. |
| `Serato BeatGrid` | `01 00`, `u32` marker count, non-terminal markers (`f32` position in seconds, `u32` beats to next), terminal marker (`f32` position, `f32` BPM), 1 footer byte. |
| `Serato Autotags` | `01 01`, then `bpm\0 autogain\0 gain\0` as ASCII (2/3/3 decimals). |
| `Serato Markers_` | legacy, used only when Markers2 is absent: `02 05`, `u32` count, 22-byte entries (7-bit-per-byte positions and colours), 4-byte track colour. Decode only; layout is the least certain of all. |
| `Serato Overview`, `Serato Analysis` | ignored (waveform / analysis version). |

Base64 quirks handled by `decode_serato_base64`: ASCII whitespace/newlines and NUL padding are ignored, `=` padding is optional, and a length of 4n+1 characters (Serato cuts the final `A==`) is completed with `A`. Encoding writes unpadded base64 in 72-character lines (unverified).

Containers: MP3/AIFF/WAV use `GEOB` frames (description = tag name, MIME `application/octet-stream`); FLAC/Ogg Vorbis use Vorbis comments `SERATO_MARKERS_V2`, `SERATO_BEATGRID`, `SERATO_AUTOTAGS`, `SERATO_MARKERS` whose value is base64 of `mime\0 filename\0 description\0 payload` (`unwrap_container` / `wrap_container`); MP4/M4A use freeform atoms `----:com.serato.dj:markersv2|beatgrid|autotags|markers` with base64 (the wrapper is stripped if present). Files are read with `lofty` (read only).

## Fields → model mapping

| Native | Type | Model |
|---|---|---|
| `pfil` / `ptrk` | UTF-16 path rel. to drive root | `location.path` (via `truelib_paths::serato`), `location.original` = stored string |
| `tsng` `tart` `talb` `tgen` `tcom` `tlbl` `tgrp` `tcmp` | text | `tags.title/artist/album/genre/comment/label/grouping/composer` (empty → `None`) |
| `ttyr` | text | `tags.year` |
| `tbpm` | text `124.00` | `bpm` (≤0 ignored) |
| `tkey` | text | `key` via `Key::parse` (unparsable → extras) |
| `tlen` | text `mm:ss.cc` | `file.duration_ms` |
| `tbit` / `tsmp` / `ttyp` | `320.0kbps` / `44.1k` / `mp3` | `file.bitrate` / `file.sample_rate` / `file.codec` |
| `uadd` (else `tadd` as unix seconds) | u32 | `date_added` |
| `ulbl` | u32 `0xAARRGGBB` | `color` (0 and `0xFFFFFFFF` = none); else Markers2 `COLOR`; if both exist and differ the Markers2 one goes to `extras["serato.markers2_color"]` |
| everything else in `otrk` (`tsiz`, `ufsb`, `utme`, `bmis`, `bply`, ...) | raw | `extras["serato.otrk_unmapped"]` = `[{tag, b64}]` in file order |
| Markers2 `CUE` | | `Cue{kind: Cue, slot: Some(index), color, name}` |
| Markers2 `LOOP` | | `Cue{kind: Loop, slot: Some(index), end, locked, color, name}` (loop slots are numbered separately from cue slots) |
| Markers2 `BPMLOCK` | | `extras["serato.bpmlock"]` |
| BeatGrid | | `grid.markers`: non-terminal marker i has `bpm = 60·beats / (next.pos − pos)`, terminal marker its own BPM; `beat_in_bar` = running beat count mod 4 + 1 (Serato stores no bar information, so the first marker is assumed to be a downbeat) |
| Autotags | | `bpm` fallback when `tbpm` is missing; `extras["serato.autotags"]` |
| crate | | `Node::Playlist`, folder nodes from `%%`. A crate that is also a folder: empty own crate → folder; with tracks → a same-named child playlist first (`extras["serato.folder_crate"]`) |

Capabilities: 8 hot cues, no memory cues, loops with their own 8 slots, kinds Cue+Loop, variable grid, cue colours = 18-colour palette (`palette::CUE_COLORS`), track colours RGB, cue names, folders, smart playlists (native only), no rating/play count, `writes_audio_files: true` (for T20), `requires_app_closed`. Serato DJ Pro may support more than 8 cues (verify); the reader accepts any slot index.

## Units/timing
All tag positions are milliseconds (`CUE`/`LOOP`) or seconds as `f32` (BeatGrid). They are converted through `truelib_timing::to_canonical` with the frame from `frame_for("serato", probe)`. `timing.toml` has no serato rows yet (T26), so the frame is currently `Gapless`. If the audio file is missing or unprobeable, positions are used as stored (and a warning is added to `extras["serato.read_warnings"]`). BeatGrid positions are `f32`, so they carry ~0.06 ms error at 10 minutes.

## Colours
Cue/loop colours are stored as plain RGB. The UI offers 18 preset colours (`CUE_COLORS`, hue steps of the `0xCC`-saturated rainbow); default loop colour `0x27AAE1`. `snap_cue_color` picks the nearest preset (perceptual). **Track colours:** stored vs displayed values reportedly differ for the presets; the mapping is unknown, so `displayed_track_color` / `stored_track_color` are identity hooks and the stored RGB is read as is.

## Quirks
- One `_Serato_` per drive; a crate on a USB stick only lists tracks of that drive.
- Crates may reference paths missing from `database V2`; they are added as bare tracks.
- Folder crates (`Parent.crate` plus `Parent%%Child.crate`) are ambiguous in Serato; see mapping above.
- Reading needs the audio file for cues/grid/colour: libraries on unmounted drives yield tracks without cues (one aggregated warning).

## Unknowns
1. Everything above is from public write-ups, no real library was seen: exact `LOOP` and legacy `Markers_` entry layouts, Markers2 base64 line length and padding on *write*, the BeatGrid footer byte, the `ulbl` value range, `tadd` vs `uadd` semantics, `tlen`/`tbit`/`tsmp` text formats.
2. Whether `COLOR` in Markers2 and `ulbl` use the same value; the stored↔displayed track colour table.
3. `.scrate` rule encoding (needed to fill `RuleSet`).
4. Hot cue count of current Serato DJ Pro (8 vs more) and whether memory cues exist in 3.x.
5. Timing frame per codec (T26).
6. Serato writes extra GEOB frames (`Serato Overview`, `Serato Analysis`, `Serato Offsets_`) that T20 must preserve when rewriting tags.

## Sources consulted
Public write-ups only, no code copied: Holzhaus/serato-tags docs (MIT: GEOB layouts, base64 quirk, container wrappers) and Serato's public support pages on library structure and crates. Mixxx's Serato importer (GPL-2+) was **not** consulted. See `THIRD_PARTY.md`.
