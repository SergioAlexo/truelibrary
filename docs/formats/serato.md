# serato

Format ID `serato` (`truelib-fmt-serato`). Read side (T15) and write side (T20). **The writer modifies audio files** (it writes the Serato tags into them), so read "Writing" and "Audio safety" before changing anything. Nothing here was verified against a real Serato library: the byte layouts below come from public write-ups and are the *starting hypothesis* (see "Unknowns"). Real-app check: HUMAN H4 (Serato DJ Lite), see the hand-off in `docs/plan/STATUS.md`.

## Storage location per OS

| Where | Path |
|---|---|
| Home library, Windows | `C:\Users\<you>\Music\_Serato_` |
| Home library, macOS | `~/Music/_Serato_` |
| External drive (all OS) | `<drive root>\_Serato_` (`/Volumes/<name>/_Serato_`, `/media/...`, `/run/media/...`) |

Each `_Serato_` folder holds the tracks that live on *its* drive; every `pfil` / `ptrk` path is relative to the root of that drive (`truelib_paths::serato`). `Serato::detect()` returns the home folder and every drive folder; `Location` may be the `_Serato_` folder, the folder that contains it, a drive root, or the `database V2` file. `Serato::read_merged(loc, &[other _Serato_ dirs], opts)` merges several folders (tracks by path, crates by name); `ReadOptions::include_drive_databases` does the same with every folder `detect_drives()` finds. `Serato::with_drive_root(p)` pins the drive root (tests, relocated libraries).

```
_Serato_/
  database V2            track list (TLV)
  Subcrates/*.crate      playlists; folders in the file name: Parent%%Child.crate
  SmartCrates/*.scrate   smart crates
  neworder.pref          crate order
  (Serato Autotags, Overview, Analysis, ... live in the audio files)
```

### SQLite library (DJ Lite 5.2)
DJ Lite 5.2 keeps its own library in `%LOCALAPPDATA%\Serato\Library` (`master.sqlite`, `root.sqlite`) and exports `_Serato_` from it. `root.sqlite` stores the MD5 of `database V2`, `neworder.pref` and every crate (`last_seen_dbv2_library`); when they differ at startup Serato imports `_Serato_` again. Writing the files described here is therefore enough. Seen on Windows with DJ Lite 5.2.0 (2027-01-01).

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

Base64 quirks handled by `decode_serato_base64`: ASCII whitespace/newlines and NUL padding are ignored, `=` padding is optional, and a length of 4n+1 characters (Serato cuts the final `A==`) is completed with `A`. Encoding writes unpadded base64 in 72-character lines, then NUL padding up to 470 bytes (as in files written by DJ Lite 5.2).

Containers: MP3/AIFF/WAV use `GEOB` frames (description = tag name, MIME `application/octet-stream`); FLAC/Ogg Vorbis use Vorbis comments `SERATO_MARKERS_V2`, `SERATO_BEATGRID`, `SERATO_AUTOTAGS`, `SERATO_MARKERS` whose value is base64 of `mime\0 filename\0 description\0 payload` (`unwrap_container` / `wrap_container`); MP4/M4A use freeform atoms `----:com.serato.dj:markersv2|beatgrid|autotags|markers` with base64 (the wrapper is stripped if present). Files are read with `lofty` (read only).

## Writing (T20)

Entry point: `Format::write`. Everything is **planned in memory first** (an unsupported or damaged existing file aborts before anything is touched), then audio files are written one by one (guarded), then the Serato files with `truelib_core::io::atomic_write`. `dry_run` stops after planning (the report lists the files that would be written).

### Modes
| Mode | Behaviour |
|---|---|
| `Create` | Fresh `database V2`, crates, `neworder.pref`. **Refuses** (`TruelibError::Other`) if a `database V2` already exists in the target folder; use Upsert/Replace. |
| `Upsert` | Existing `database V2` is rewritten field-by-field: every `otrk` of a track that is not in the library, every unknown top-level field and every unknown `otrk` field stays byte-identical. Crates with the same name are rewritten (their non-`otrk` fields kept, their entries = the library's); other crates are never touched. New crates are appended to an existing `neworder.pref` (an existing one is never reordered; if the file is absent nothing is created). |
| `Replace` | Upsert, plus: tracks of the database and `.crate` / `.scrate` files that are not in the library are deleted (listed in `WriteReport.notes`), `neworder.pref` is reduced to this run's crates, and cues are removed from files when the library has none. |

An existing `database V2` whose `vrsn` is not `2.0/Serato Scratch LIVE Database`, has no `vrsn`, or is truncated is refused (`UnsupportedVersion` / `Parse`) without touching anything.

### `database V2`
* Tracks are matched by `pfil` (decoded against the drive root, case rules of `truelib_paths`). New entries get: `ttyp`, `pfil`, then (when the model has a value) `tsng tart talb tgen tlen tbit tsmp tbpm tkey tcom tgrp tlbl tcmp ttyr uadd ulbl`, then any raw fields from `extras["serato.otrk_unmapped"]`. Serato adds its own analysis fields when it first scans a file; the minimal set above is a hypothesis (no real entry was available).
* **Existing entries**: only user-facing metadata is updated and only when it *differs* from what the entry already says (`tsng tart talb tgen tcom tlbl tgrp tcmp ttyr tbpm tkey ulbl`); a model field with no value never deletes a database field. File facts (`ttyp tlen tbit tsmp uadd`) are Serato's own and are never rewritten or added to an existing entry.
* `ttyp` is a container name, not an extension: `mp3`, `wave`, `aiff`, `flac`, `quicktime` (M4A/MP4), `oggvorbis`, the names DJ Lite 5.2 lists next to its `database V2` code. It drops a track whose type it does not know. Extensions are understood when reading.
* `tkey` is written in musical sharp notation (`C#m`), `tbpm` with 2 decimals, `tlen` as `mm:ss.cc`, `tbit` as `320.0kbps`, `tsmp` as `44.1k`, `ulbl` as `0x00RRGGBB`, as DJ Lite 5.2 does (an existing entry keeps its own high byte).
* Tracks on another drive go to `<drive root>/_Serato_` (created if missing, same `vrsn` header); paths are relative to *that* drive's root (`truelib_paths::serato`). A crate is written on every drive where it has tracks (the primary `_Serato_` always gets it, even if empty). `Serato::with_extra_drive(root, serato_dir)` overrides the folder for a drive root (tests, relocated libraries).
* `WriteOptions::path_map` rewrites a track's path before the file is looked up and before the stored path is computed.

### Crates
One `.crate` per playlist; folders become `Parent%%Child.crate`. A folder that came from a "crate that is also a folder" (`extras["serato.folder_crate"]`) is written back as `Parent.crate`. Crate names are made file-name safe (`<>:"/\|?*` and control characters become `_`, `%%` inside a name becomes `%_`, trailing dots/spaces are dropped) and reported as `FieldUnsupported("crate name")`; two crates that end up with the same name: the second is skipped with a loss. Empty folders cannot be represented (`FieldUnsupported("empty folder")`). A new crate starts with the fields from `extras["serato.crate_fields"]`, else `vrsn` + `osrt` (UNVERIFIED minimal set; real crates also carry `ovct` column entries that Serato fills in).
Smart playlists: a Serato-native smart crate (`SmartRules.native = ("serato", base64)`) is written back byte-for-byte as `SmartCrates/<name>.scrate` (never over an existing file in Upsert); any other smart playlist is materialized into a plain crate (`SmartPlaylistMaterialized`).

### Tags in audio files
Written with `lofty`, container by container (always through the guard below):

| Container | Where | Notes |
|---|---|---|
| MP3, AIFF, WAV | ID3v2 `GEOB` frames `Serato Markers2`, `Serato BeatGrid` (Latin-1, MIME `application/octet-stream`, no file name) | An ID3v2.3 tag is written back as v2.3, v2.4 as v2.4; ID3v2.2 files are skipped. |
| FLAC, Ogg Vorbis | Vorbis comments `SERATO_MARKERS_V2`, `SERATO_BEATGRID`: base64 (padded, one line) of `application/octet-stream\0\0<description>\0<payload>` | |
| MP4 / M4A | freeform atoms `com.serato.dj:markersv2`, `:beatgrid`: base64 of the bare payload; if the existing atom uses the wrapped form, the wrapped form is kept | |

Only the items named above are replaced. **Everything else in the tag is carried through and verified**: after saving, the work copy is re-read (lofty `Strict` parsing) and every other frame / comment / atom, picture included, must compare equal to what was read before; otherwise the file is skipped with a loss. A tag that is not strictly parseable is skipped too. Never touched: `Serato Autotags` (Serato's own analysis result), `Serato Overview`, `Serato Analysis`, `Serato Offsets_`, legacy `Serato Markers_` (a note says when it may now disagree with `Markers2`), and unknown `Markers2` entries.

`Serato Markers2` (merged into the existing one):
* `CUE` / `LOOP` entries follow `CuePolicy`: **Overwrite** replaces all existing cue/loop entries with the library's hot cues and loops (if the library has none the existing ones stay, except in `Replace` mode); **FillEmpty** writes them only if the file has none; **Skip** never touches them. Cues are sorted by slot, then loops by slot; a cue without colour gets `DEFAULT_CUE_COLOR` (`#CC0000`, unverified), a loop `#27AAE1`. Serato cannot store a cue without a colour, so `Capabilities::default_cue_colors` says so and `fit` fills these colours in first (the loop colour is then snapped to the preset palette): a colourless cue from another app reads back with the default, which is what the chain tests compare against. An explicit `#CC0000` cue is read as `#CC0000`, not as colourless.
* `COLOR` is replaced by the track colour when the model has one (appended if absent); `BPMLOCK` by `extras["serato.bpmlock"]` when present; every other entry (`FLIP`, unknown ones) stays where it is; unknown entries from `extras["serato.markers2_unknown"]` that the file lacks are appended.
* Memory cues and loops are given free slots by `fit` before they get here (`promote-memory-cues`).
* Dropped with a loss: memory cues still without a slot (`MemoryCueDropped`), hot cues / loops in slots ≥ 8 or duplicated slots (`HotCueDropped` / `LoopDropped`), loops without end or slot (`LoopDropped`), other cue kinds (`FieldUnsupported("cue kind ...")`), negative or huge positions (`PositionClamped`).
* Positions go through `truelib_timing::from_canonical` with the frame of `frame_for("serato", probe)`; if the file cannot be probed they are written as they are and a note says so.

`Serato BeatGrid`: a single model marker (constant grid) = one terminal marker; a variable grid = non-terminal markers (position, whole beats to the next marker, `round((next - this) * bpm / 60)`) + the terminal marker (position, BPM). A segment shorter than one beat is dropped and a tempo that changes by more than 0.05 BPM because the beat count must be whole is reported, both as `GridSimplified`; Serato has no bar information so `fit` moves the start of the grid to the first downbeat (`GridSupport::VariableFromDownbeat`). The footer byte of an existing tag is kept. Nothing is written when the tag already holds the same grid.

Standard tags (`TBPM`/`TKEY`, `BPM`/`INITIALKEY`, `tmpo`/`com.apple.iTunes:initialkey`) are written **only** with `WriteOptions::format_options["write_standard_tags"] = "true"` (default off).

A file whose tags already say what the library says is **not rewritten at all**.

### Audio safety (the payload guard)
Implemented in `audio::payload` (hashing, independent of lofty), `audio::guard` (protocol), `audio::tagwrite` (lofty). Every audio modification follows the same protocol (`guarded_rewrite`):

1. hash the audio payload of the original (SHA-256); a file that cannot be hashed (unknown/damaged container, symlink, read-only) is never touched and becomes a `TrackSkipped` loss;
2. copy the original to `*.truelib-bak-<pid>` (the own backup) and to `*.truelib-tmp-<pid>` (work copy) next to it;
3. edit **the work copy** only; verify it re-reads with the intended tags and unchanged other items;
4. hash the work copy; if the payload differs delete it, the original was never modified;
5. atomic rename of the work copy over the original, hash again; on any mismatch the original is restored from the backup copy (itself an atomic rename; the backup is kept if even that fails and its path is in the error);
6. delete the backup.

What "audio payload" means per container (what the hash covers / ignores):

| Container | Hashed | Ignored |
|---|---|---|
| MP3 | everything between the ID3v2 tag(s) and the ID3v1 / `TAG+` tag | ID3v2, ID3v1 |
| AIFF / WAV | all chunks (id, size, data, pad) except `ID3 ` / `id3 `, trailing bytes after the FORM/RIFF | the ID3 chunk, container size |
| FLAC | all metadata blocks except padding / Vorbis comment / picture, then all frames | those three blocks, leading ID3v2 |
| Ogg Vorbis | identification + setup header packets and every audio packet (single logical stream only) | comment header, page layout / CRC |
| MP4 / M4A | `ftyp`, every `mdat`, all of `moov` except `udta`, every chunk offset *relative to its `mdat`* (so a shifted `mdat` that lofty re-pointed correctly passes, a wrong `stco` fails) | `udta` (`meta/ilst`), `free` / `skip` |

`Format::files_touched` returns every audio file that has cues, loops, grid or a colour (standard tags are opt-in, so a bpm/key alone does not count) plus, for every involved `_Serato_` folder, `database V2`, `neworder.pref` and all existing crates, without looking at what is in them. The pipeline's backup uses `Format::files_changed` instead: it runs the same planning step as `write` and returns only the files that are created, modified or deleted.

### Real-app check (HUMAN H4)
See STATUS hand-off: write into a *copy* of a small test library, open it in Serato DJ Lite, compare cues/grid/colour/crates.

## Fields → model mapping

| Native | Type | Model |
|---|---|---|
| `pfil` / `ptrk` | UTF-16 path rel. to drive root | `location.path` (via `truelib_paths::serato`), `location.original` = stored string |
| `tsng` `tart` `talb` `tgen` `tcom` `tlbl` `tgrp` `tcmp` | text | `tags.title/artist/album/genre/comment/label/grouping/composer` (empty → `None`) |
| `ttyr` | text | `tags.year` |
| `tbpm` | text `124.00` | `bpm` (≤0 ignored) |
| `tkey` | text | `key` via `Key::parse` (unparsable → extras) |
| `tlen` | text `mm:ss.cc` | `file.duration_ms` |
| `tbit` / `tsmp` / `ttyp` | `320.0kbps` / `44.1k` / `mp3`, `wave`, ... | `file.bitrate` / `file.sample_rate` / `file.codec` |
| `uadd` (else `tadd` as unix seconds) | u32 | `date_added` |
| `ulbl` | u32 `0xAARRGGBB` | `color` (0 and `0xFFFFFFFF` = none); else Markers2 `COLOR`; if both exist and differ the Markers2 one goes to `extras["serato.markers2_color"]` |
| everything else in `otrk` (`tsiz`, `ufsb`, `utme`, `bmis`, `bply`, ...) | raw | `extras["serato.otrk_unmapped"]` = `[{tag, b64}]` in file order |
| Markers2 `CUE` | | `Cue{kind: Cue, slot: Some(index), color, name}` |
| Markers2 `LOOP` | | `Cue{kind: Loop, slot: Some(index), end, locked, color, name}` (loop slots are numbered separately from cue slots) |
| Markers2 `BPMLOCK` | | `extras["serato.bpmlock"]` |
| BeatGrid | | `grid.markers`: non-terminal marker i has `bpm = 60·beats / (next.pos − pos)`, terminal marker its own BPM; `beat_in_bar` = running beat count mod 4 + 1 (Serato stores no bar information, so the first marker is assumed to be a downbeat) |
| Autotags | | `bpm` fallback when `tbpm` is missing; `extras["serato.autotags"]` |
| crate | | `Node::Playlist`, folder nodes from `%%`. A crate that is also a folder: empty own crate → folder; with tracks → a same-named child playlist first (`extras["serato.folder_crate"]`) |

Capabilities: `write: true` (modes Create, Upsert, Replace), 8 hot cues, no memory cues, loops with their own 8 slots, kinds Cue+Loop, variable grid, cue colours = 18-colour palette (`palette::CUE_COLORS`), track colours RGB, cue names, folders, smart playlists (native `.scrate` bytes only), no rating/play count, `writes_audio_files: true`, `requires_app_closed: true`. Serato DJ Pro may support more than 8 cues (verify); the reader accepts any slot index.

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
Everything not marked "verified" is from public write-ups; no real library was seen. T20 keeps the writer conservative around these: unknown existing bytes are preserved, only the documented layout is written, and uncertain choices are listed here.
1. Exact `LOOP` and legacy `Markers_` entry layouts; Markers2 base64 line length / padding on *write* (this crate: unpadded, 72-char lines, NUL padding to 470 bytes); the BeatGrid footer byte; the `ulbl` value range; `tadd` vs `uadd` semantics; `tlen` / `tbit` / `tsmp` text formats.
2. Whether `COLOR` in Markers2 and `ulbl` use the same value; the stored↔displayed track colour table (identity hook in `palette.rs`); default hot-cue colour per slot (`#CC0000` used).
3. `.scrate` rule encoding (needed to fill `RuleSet`, and to create smart crates).
4. Hot cue count of current Serato DJ Pro (8 vs more) and whether memory cues exist in 3.x.
5. Timing frame per codec (T26); the writer uses the same `frame_for("serato", ...)` as the reader.
6. Serato writes extra GEOB frames (`Serato Overview`, `Serato Analysis`, `Serato Offsets_`); the writer carries them through unchanged (tested for every container), but whether Serato rebuilds them when `Markers2` / `BeatGrid` change underneath is unknown.
7. Write-side layouts that were guessed: the minimal `otrk` field set for new tracks (real Serato writes more), the minimal `.crate` (`vrsn` + `osrt`, no `ovct`), the `neworder.pref` text format for a *new* file (`[begin record]` / `[crate]Name` / `[end record]`, UTF-8, LF; existing files keep their encoding and line endings), `tkey` notation (`C#m`).
8. Whether Serato DJ Pro still reads a stale legacy `Serato Markers_` next to a new `Markers2` (it is left alone; the writer does not generate `Markers_`, no fixture shows Serato needs it).
9. Vorbis-comment / MP4 payload wrapping on *write*: Vorbis uses the wrapped form, MP4 the bare payload unless the atom is already wrapped. Real files may differ (the reader accepts both).
10. `Serato Autotags` is never written (Serato's own analysis); a new file therefore has none and Serato will analyse it.

## Sources consulted
Public write-ups only, no code copied: Holzhaus/serato-tags docs (MIT: GEOB layouts, base64 quirk, container wrappers) and Serato's public support pages on library structure and crates. The lofty crate documentation (MIT/Apache-2.0) for the tag-writing API. Mixxx's Serato importer (GPL-2+) was **not** consulted. See `THIRD_PARTY.md`.
