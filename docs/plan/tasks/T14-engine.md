# T14: Engine DJ (desktop library + USB)
Wave 1 · Depends on: T02 · Size L · Suggested: Sonnet (careful)

Read `_FORMAT_COMMON.md`.

## Format IDs: `engine` (one format; Location = an `Engine Library` folder, desktop or on a drive root)
Locations: desktop Windows `%USERPROFILE%\Music\Engine Library\`, macOS `~/Music/Engine Library/`; USB `<drive>/Engine Library/`.

## Clean-room note
libdjinterop (LGPL) documents this format well. Read its docs/headers to learn facts; write your own Rust. Do not translate its code.

## Format notes (verify!)
- `Database2/m.db` (SQLite) is the main DB; `Database2/hm.db` history (ignore unless trivial). `Information` table: `uuid`, `schemaVersionMajor/Minor/Patch` (2.x for Engine 2.x, 3.x for Engine 3/4). Support the versions you have fixtures for; refuse others on write.
- `Track`: id, path (relative to the Engine Library dir), filename, title, artist, album, genre, comment, label, composer, remixer, key (int), rating (0–100?), bpm (int?) + bpmAnalyzed (real), length, bitrate, year, timeLastPlayed, dateAdded, isAnalyzed, fileBytes, originDatabaseUuid/originTrackId, albumArtId, plus in schema 2.x+ the performance columns directly on Track (beatData, quickCues, loops, overviewWaveFormData, trackData, activeOnLoadLoops). In older schema these live in a `PerformanceData` table.
- Performance BLOBs: each is a 4-byte big-endian uncompressed length + zlib stream (verify per blob; some are not compressed). Contents are big-endian:
  - `trackData`: sample rate (f64), total samples (i64), average loudness, key (i32).
  - `beatData`: sample rate, total samples, flag, then **default grid** markers and **adjusted grid** markers (each: sample offset f64, beat number i64, beats until next marker i32, unknown i32).
  - `quickCues`: count (i64) then per cue: label length (u8) + UTF-8 label, sample offset (f64; −1 = unset), colour ARGB (4 bytes); then main cue (adjusted) offset + flag + default main cue offset.
  - `loops`: count (i64), per loop: label, start offset (f64), end offset (f64), start set (u8), end set (u8), colour ARGB.
  Positions are **samples at the track's sample rate**.
- Engine has 8 hot cues and 8 saved loops; no memory cues → `memory_cues: None`.
- Key int mapping: document from fixtures.
- Playlists: `Playlist` (id, title, parentListId, isPersisted, nextListId, lastEditTime, isExplicitlyExported) forming a **linked list per parent** via `nextListId`; `PlaylistEntity` (id, listId, trackId, databaseUuid, nextEntityId, membershipReference) linked list via `nextEntityId`. Maintain these linked lists correctly on write (this is the classic bug source). Folders = playlists with children.
- Smart crates in 3.x+ (`Smartlist` table?): read native if present; else none.
- Waveform/overview: leave NULL/empty for new tracks and set the "needs analysis" flag so Engine re-analyses; keep existing blobs untouched on upsert.
- Triggers: m.db contains triggers that update playlist links; test that your inserts are consistent with them (or disable/re-enable them as Engine does: decide from docs/fixtures and document).

## Writing
Create = copy an embedded empty library template (`Database2/m.db` from a fixture, all user rows removed) to the target; Upsert = in place. One transaction per DB.
