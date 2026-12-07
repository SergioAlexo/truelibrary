# T21: rekordbox master.db write (experimental)
Wave 2 · Depends on: T16 merged · Size L · Risk HIGH · Suggested: Sonnet, high effort · Read `_FORMAT_COMMON.md`

**Files you own:** `src/db/**` of `truelib-fmt-rekordbox`.

## Goal
Upsert tracks, cues, loops, track metadata and playlists directly into rekordbox 6/7 `master.db`, behind `WriteOptions.experimental` (CLI `--experimental`). Default advice in CLI output: use `rekordbox-xml` and import via rekordbox's XML bridge.

## Rules
- rekordbox must be closed (`requires_app_closed: true`). Back up `master.db`, `-wal`, `-shm` and touched ANLZ files.
- Respect rekordbox's sync bookkeeping: every inserted/updated row needs correct `UUID`, `rb_data_status`, `rb_local_data_status`, `rb_local_usn`, `usn`, `created_at`, `updated_at`, and the global USN counter in `agentRegistry` (`localUpdateCount`) must be incremented consistently. Study pyrekordbox (MIT) docs/code for how it does this; porting with attribution is allowed.
- New tracks: insert `djmdContent` + lookup rows (artist/album/genre/key/label, reuse existing IDs), `FolderPath`, `FileNameL`, `FileSize`, `FileType`, `Length`, `BPM`×100, `SampleRate`, `BitRate`. Leave analysis empty so rekordbox analyses on next open (document what rekordbox does with cues on unanalysed tracks; if it discards them, write the PQTZ grid + cues into new ANLZ files via rb-exp/baken if available, else report a loss).
- Cues → `djmdCue` (memory, hot cues A–H(–P if supported), loops with OutMsec, ActiveLoop), colours via `ColorTableIndex` + `Color`, preserving all existing cues per CuePolicy.
- Playlists → `djmdPlaylist` / `djmdSongPlaylist` with correct `Seq`/`TrackNo`, folders `Attribute=1`; smart playlists written natively only if source was rekordbox, else materialised.
- All in one SQLCipher transaction through rb-exp's connection helpers (request any missing write API from the owner via STATUS.md).

## Acceptance
Round-trip on a temp copy of fixture `master.db`; integrity check (`PRAGMA integrity_check`, foreign references valid, USN monotonic); HUMAN H4: open rekordbox on the written copy (owner points rekordbox at it via a test install/profile).
