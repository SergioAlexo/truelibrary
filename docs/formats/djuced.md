# Hercules DJUCED

Format ID `djuced`. Research spike T18 (2026-12-22). Confidence tags: **[H]** several
independent sources, **[M]** one good source, **[L]** inference. Nothing was checked against a
real DJUCED library (none available to the agent).

## Decision

| Direction | Route | Status |
|---|---|---|
| Write | Write a **rekordbox XML** file (delegating to `rekordbox-xml`); the user imports it in DJUCED 6.3.2+. `DJUCED.db` is never written. | implemented (T18 skeleton, T24 tests) |
| Read | Read the XML that **DJUCED PRO/PRO+ exports** with the existing `rekordbox-xml` reader (`--from rekordbox-xml=<file>`). `DJUCED.db` is not read. | implemented (T24): `--from djuced=<file.xml>` sniffs the `DJ_PLAYLISTS` root, delegates to the `rekordbox-xml` reader and tags the library `djuced`. A `.db`/SQLite path gives an explanatory error |
| Direct DB read/write | **Not possible now**: the schema is not publicly documented. | blocked on a real fixture (H2) |

## Implementation status (T24)

- `Djuced.read`: XML with a `DJ_PLAYLISTS` root (first 8 KiB sniffed) or a DB (SQLite header or
  `DJUCED.db` name -> clear "not supported" error with the export route). `capabilities.read = true`
  describes the XML route; `detect()` still only finds `DJUCED.db`, so auto-detected locations
  will report the DB error until a DB reader exists.
- `Djuced.write`: Create only, `.xml` targets only, via the `rekordbox-xml` writer.
- Tests: synthetic fixture `tests/fixtures/synthetic/djuced/djuced-export.xml` (hand-written,
  `PRODUCT Name="DJUCED"` is a guess), insta snapshot, write/read round trip under DJUCED caps,
  proptest `arb_library -> fit -> write -> read -> equal`.
- **Blocked on fixtures (H2/H4)**: DB reader (schema, cue units, key encoding), real PRODUCT
  name/attributes of the DJUCED export, timing calibration (T26), raising capabilities
  (memory cues, colours, grid, rating) after checking what survives import.

## Storage location per OS

| OS | Path | Conf. |
|---|---|---|
| Windows, macOS | `~/Documents/DJUCED/DJUCED.db` (SQLite per community tools, see Unknowns) | H for the path (official help), M for "SQLite" |
| Backups | `Documents/DJUCED/backup/DJUCED_back_<YEAR>_<Month>_<DAY>.db` (since 6.0.4); restore = swap into `DJUCED.db` with DJUCED closed | H |
| Old versions | `Documents/DJUCED 40/`; "Reset audio library" keeps the old DB as `DJUCED.back` | M |

The library saves when DJUCED closes [H]. Analysis (BPM, key, energy, waveform overview,
auto-gain) is written to the DB; the manual says cue points are saved to the DB **and** into
MP3/AAC/M4A/WAV files (tags) [M]. "Clear Data" removes DJUCED-written data from files. So a
file-tag source exists too, format unknown.

## File format

Unknown. A third-party Python project (laceto/live_mixing, **unlicensed: no code or schema
copied**) reads `~/Documents/DJUCED/djuced.db` and mentions a `tracks` table with
`last_played` and a play count, per-track cues and beat grid by file path, and no play-log
table [L]. No public document gives table/column names, cue encoding, units or key encoding.

## Fields -> model mapping (via rekordbox XML only)

DJUCED's XML export (PRO/PRO+: Library, Playlists tab, gear next to All Songs, rekordbox.xml
export) carries the whole library, playlists, hot cues, BPM and key [M]. The XML schema is
rekordbox's (see `docs/formats/rekordbox.md`): mapping is whatever `rekordbox-xml` does. The
Hercules announcement says import brings playlists, tags, hot cues, loops and beat grids [M];
DJUCED's own help page says "playlists and tracks" and that DJUCED does not import everything
automatically (the user picks playlists/tracks) [M]. Capabilities are therefore conservative:
8 hot cues, pad loops sharing slots, cue names; no memory cues, colours, grid, rating, folders.

## Units/timing

Via the XML route: seconds, rekordbox's frame. DJUCED's help warns that **hot cue and grid
positions can differ** between DJUCED and rekordbox because of different audio decoding and
beat analysis [M]. Use rekordbox's frame (`Gapless` in the table) and let T26 calibrate with
click tracks.

## Official import/export routes

- rekordbox XML import: DJUCED and DJUCED PRO/PRO+, **6.3.2+**. Settings > Browser enable
  "rekordbox XML"; Rekordbox.xml category > "Import from rekordbox"; pick the file; right-click
  a playlist > Import (or tracks > into All Songs); a refresh button reloads the file [H].
- rekordbox XML export: **PRO/PRO+ only**, 6.3.2+; whole library, playlists, hot cues, BPM and
  key analysis [M].
- The XML holds no audio: import/export must happen on the same computer [M].
- DJUCED cannot read rekordbox USB keys [M].
- Serato/iTunes/Traktor import: **no public documentation** found [L]. DJ Conversion Utility
  (commercial, separate) converts to and from DJUCED via XML routes.

## Quirks

- Analysis is manual in DJUCED; imported tracks may show no BPM/key until analysed.
- Track playing and DB saving happen on exit; never read the DB while DJUCED runs.
- Check Library reports missing tracks; paths are absolute.

## Unknowns / fixtures wanted (HUMAN H2)

1. A copy of a real `DJUCED.db` (+ `sqlite_master` dump) from DJUCED 6.x with ~5 analysed
   tracks: hot cues 1..8, a loop, known key and BPM, a manual grid edit, a 2-level playlist
   tree, a smart playlist, ratings.
2. A DJUCED PRO export XML of the same library, and the XML of the same tracks from rekordbox,
   plus a screenshot of cue positions after import (timing frame, H4).
3. Whether memory cues, colours, ratings and folders survive XML import.
4. One MP3 with DJUCED-written tags (to see the file-tag cue storage).

## Sources consulted

Facts only; no code copied or read from any GPL or unlicensed project.

- djuced.com help: "About the Music Library" (location, backups, analysis, import).
- djuced.com help: rekordbox XML import/export article (versions, editions, steps, limits).
- DJUCED manual (cue points saved in files and DB).
- Hercules "DJUCED bridges the rekordbox gap" (search snippet only; page returned 403).
- laceto/live_mixing README (no licence): existence of `~/Documents/DJUCED/djuced.db` only.
