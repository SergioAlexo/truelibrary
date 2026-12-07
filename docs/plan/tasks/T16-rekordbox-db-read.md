# T16: rekordbox master.db read (+ ANLZ beatgrids)
Wave 1 · Depends on: T02 · Size M · Suggested: Sonnet · Read `_FORMAT_COMMON.md`

**Files you own:** `src/db/**` of `truelib-fmt-rekordbox` + adding rb-exp to its Cargo.toml. Use palettes/tables from `src/common.rs` (owned by T10); need a change there → Request.

## Format ID: `rekordbox-db` (read; write is T21)
Location: Windows `%APPDATA%\Pioneer\rekordbox\master.db`, macOS `~/Library/Pioneer/rekordbox/master.db`. Analysis files: `<rekordbox dir>/share/PIONEER/USBANLZ/**/ANLZ0000.DAT|.EXT|.2EX`.

## Reuse rb-exp
Add `rb-exp = { git = "https://github.com/sergioalexo/rb-exp", rev = "<current main rev>", default-features = false }` to this crate. Use `rb_exp::sqlcipher` / `rb_exp::rekordbox` (`default_db_path`, `with_plain_db`, `COLOR_RGB`) to open the encrypted DB **read-only on a temp copy**. Do not reimplement SQLCipher. If rb-exp lacks a needed public API, file a Request in STATUS.md (rb-exp is the owner's MIT crate; the owner will add it). If the owner hasn't published rb-exp to GitHub yet, use a `path = "../../../../rb-exp"` dependency and note it.

## Tables (pyrekordbox (MIT) docs are a good reference)
- `djmdContent` (tracks: ID, FolderPath, FileNameL, Title, ArtistID, AlbumID, GenreID, KeyID, ColorID, LabelID, RemixerID, ComposerID, BPM (int ×100), Length, BitRate, SampleRate, Rating, DJPlayCount, Commnt, ReleaseYear, DateCreated, AnalysisDataPath, rb_local_deleted…), lookup tables `djmdArtist/Album/Genre/Key/Color/Label`.
- `djmdCue` (ContentID, InMsec, OutMsec, Kind (0 = memory; 1..n hot cue slot+1? verify), Color, ColorTableIndex, Comment, ActiveLoop, BeatLoopSize, CueMicrosec, InFrame/OutFrame …). Prefer the most precise position field available (`InMsec` vs frame/µs fields): document which.
- `djmdPlaylist` (ID, Seq, Name, Attribute: 0 playlist / 1 folder / 4 smart, ParentID, SmartList XML) + `djmdSongPlaylist` (PlaylistID, ContentID, TrackNo).
- Smart lists: `SmartList` XML → map to `RuleSet` where possible, keep native.
- Skip `rb_local_deleted = 1` rows.

## Beatgrid from ANLZ
Parse `PQTZ` section of the track's `.DAT` (`AnalysisDataPath`): entries (beat number in bar u16, tempo ×100 u16, time ms u32), big-endian. Check whether rb-exp/baken already exposes an ANLZ parser and reuse it. `PQT2` in `.EXT` optional. `PCOB/PCO2` cues as fallback when DB cues are missing.

## Capabilities
8 hot cues (A–H; rekordbox 6+ supports 16 in DB? verify), unlimited memory cues, hot loops, variable grid, palette colours (rekordbox hot-cue palette), smart playlists, folders, rating, play count. `requires_app_closed: false` for reading (read a temp copy), `true` for T21 write.
