# T24: DJUCED adapter
Wave 2 · Depends on: T18 (merged), T10 (rekordbox XML), T05 · Size S-M · Suggested: Sonnet

Read `docs/formats/djuced.md` first (evidence), then the T23 brief for the twin structure.

## Goal
Ship format ID `djuced` in `crates/formats/truelib-fmt-djuced/`:
1. **Write** = rekordbox XML for DJUCED's import (Settings > Browser > rekordbox XML). Skeleton
   done by T18; polish and test it.
2. **Read** = the DJUCED PRO/PRO+ XML export read through `rekordbox-xml`. Optional: make
   `djuced` read accept such an XML (delegate) and mark `capabilities.read = true`.
3. **DB read** (`DJUCED.db`) only when a real fixture (HUMAN H2) exists. Without it, no code.
   Direct DB write stays out of scope.

## State left by T18
- `src/lib.rs`: `Djuced` format, capabilities (8 hot cues, pad loops, names; conservative),
  `detect()` = existence of `Documents/DJUCED/DJUCED.db`, write delegating to `rekordbox-xml`
  (Create only; refuses targets that are DJUCED's own DB or not `.xml`), `IMPORT_INSTRUCTIONS`
  pushed into `WriteReport.notes`; `read` returns an explanatory error.

## Tasks
1. Tests: with T10 merged, `Djuced.write` output reads back with `rekordbox-xml` with the same
   tracks, hot cues (<=8), loops, flattened playlists; proptest through
   `truelib_transform::fit(djuced caps)`; insta snapshot of the fixture write.
2. Timing: use `truelib_timing` frame; add a `djuced` row in the timing table when T26 calibrates.
3. Read: delegate XML reading (sniff root `DJ_PLAYLISTS`), keep the DB error with guidance.
4. If a real `DJUCED.db` arrives in `tests/fixtures/real/djuced/`: introspect with
   `PRAGMA table_info`, copy-on-read (db + wal), map tracks, cues (unit!), loops, grid, key
   encoding, playlists; byte/unit tests against the known values; update djuced.md tags.
5. After H4 (import into DJUCED, check cue positions on MP3 and FLAC, pad loops, playlist
   order): raise capabilities only for what survived.
6. Hand-off with H4 commands: `truelib convert --from rekordbox-db --to djuced=~/Documents/truelib-for-djuced.xml`
   then `IMPORT_INSTRUCTIONS`.

## Done when
The owner confirms the XML imports into DJUCED with cues in the right places (H4); all
format-common tests pass.
