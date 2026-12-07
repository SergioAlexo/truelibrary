# T15: Serato read
Wave 1 · Depends on: T02 · Size L · Suggested: Sonnet (careful) · Read `_FORMAT_COMMON.md`

## Format ID: `serato` (this task: read side + format-level `write` returns a clear "not implemented yet (T20)" error, `write: false` in caps until T20)
Locations: `~/Music/_Serato_/` (home library) and `<drive>/_Serato_/` on every external drive (each holds the tracks of that drive). detect() lists all; a Location may be one `_Serato_` folder or the home one with `ReadOptions` flag to include all drive libraries.

## Data you must parse (verify! Holzhaus/serato-tags (MIT) docs are the main source; may be ported with attribution)
1. `_Serato_/database V2`: binary sequence of fields: 4-byte ASCII tag + u32 BE length + payload. Strings are UTF-16BE. `vrsn` version string; `otrk` = one track (nested fields): `pfil` path (relative to drive root), `tsng` title, `tart` artist, `talb` album, `tgen` genre, `tbpm` bpm text, `tkey` key, `tcom` comment, `tlbl` label, `tgrp` grouping, `tadd` date added, `tlen` length, `tbit`, `tsmp`, `tcmp`, `ttyr` year, `uadd`/`utme` timestamps, `bhrt`, `bmis` (missing), `bply` played, `bcrt` corrupt, `ulbl` colour (u32), etc. Unknown tags → extras.
2. `_Serato_/Subcrates/*.crate`: same TLV; `vrsn`, `osrt/tvcn/brev` sort info, `ovct` column info, `otrk` → `ptrk` path. **Folder hierarchy is in the file name**: `Parent%%Child%%Crate.crate`. Crate order: `_Serato_/neworder.pref` if present.
3. `_Serato_/SmartCrates/*.scrate`: rules (`rurt`… fields): parse into `SmartRules.native` (raw bytes base64) and map common rules (BPM range, genre contains, etc.) to `RuleSet` where certain.
4. **Per-file GEOB tags** (cues/grid/colour live in the audio file, not the DB):
   - MP3/AIFF/WAV: ID3v2 `GEOB` frames with descriptions `Serato Markers2`, `Serato Markers_`, `Serato BeatGrid`, `Serato Autotags`, `Serato Overview`, `Serato Analysis`.
   - FLAC/Ogg: Vorbis comments `SERATO_MARKERS_V2`, `SERATO_BEATGRID`, … containing base64 of (MIME + description + payload).
   - MP4/M4A: freeform atoms `----:com.serato.dj:markersv2`, `:beatgrid`, `:autotags` (base64 payload).
   - `Serato Markers2`: header `01 01`, then base64 (line-wrapped, padding quirks!) of `01 01` + entries: `CUE` (index u8, position ms u32, colour RGB, name), `LOOP` (index, start ms, end ms, colour, locked, name), `COLOR` (track colour), `BPMLOCK`. Up to 8 hot cues (Serato DJ Pro supports 16? verify) and 8 saved loops; no memory cues.
   - `Serato BeatGrid`: version, count, non-terminal markers (position f32 seconds + beats-to-next u32), terminal marker (position f32 + BPM f32), footer byte.
   - `Serato Markers_` (legacy): use only if Markers2 absent.
   - `Serato Autotags`: BPM / auto gain / gain as text.
5. Use `lofty` (MIT/Apache) to read raw frames/atoms/comments; decode payloads yourself.

## Timing
Serato positions are ms in its own decode timeline; calibrate via T26 (`frame_for("serato", probe)`).

## Colours
Serato hot-cue colours are stored as RGB but the UI uses a fixed palette (and track colours are a different palette with a stored-vs-displayed mapping). Put both palettes in this crate; document stored↔displayed mapping.

## Tests
Hand-craft GEOB payloads from the spec for unit tests (each entry type, base64 padding edge cases, empty markers); synthetic `database V2` + crates built by a test helper writer (keep it in `tests/` for now; T20 will promote it).
