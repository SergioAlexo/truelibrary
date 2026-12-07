# T20: Serato write
Wave 2 · Depends on: T15 merged · Size L · Risk HIGH (modifies audio files) · Suggested: Sonnet, high effort · Read `_FORMAT_COMMON.md`

## Goal
Write Serato libraries: `database V2`, crates (with folder hierarchy), and GEOB/Vorbis/MP4 tags in audio files (cues, loops, grid, track colour, BPM/key tags). Flip caps `write: true`, `writes_audio_files: true`, `requires_app_closed: true`.

## Rules
1. **Audio safety**: modify tags only, never re-encode. Before writing a file record sha256 of the audio payload (everything except the tag region: for MP3 skip ID3v2 at start/ID3v1 at end; for FLAC hash the audio frames; for MP4 hash `mdat`); after writing recompute and **abort + restore from backup** if it changed. Use `lofty` for writing frames/atoms/comments; if lofty can't preserve a frame type losslessly, document and skip that file with a loss.
2. Preserve existing Serato tags you don't model (`Serato Overview`, `Serato Analysis`, unknown Markers2 entries) byte-for-byte unless overwriting cues per CuePolicy.
3. `Serato Markers2`: reproduce Serato's base64 quirks exactly (line wrap at 72, padding handling, trailing NUL padding to minimum size) as verified against real fixtures. Also write a matching legacy `Serato Markers_` for MP3 only if fixtures show Serato expects it.
4. `Serato BeatGrid` from canonical grid (constant → single terminal marker; variable → non-terminal markers + terminal).
5. Also write standard tags BPM (TBPM) and key (TKEY / initialkey) only if `WriteOptions` flag `write_standard_tags` (default off).
6. `database V2`: Upsert by `pfil`, keep unknown fields; new tracks get the minimal field set Serato itself writes (derive from fixtures). Paths relative to the drive root (truelib_paths::serato). Tracks on another drive go to that drive's `_Serato_` (create it if missing, with the same version header).
7. Crates: one `.crate` per playlist, nested names with `%%`, update `neworder.pref` if present. Never delete crates not created by this run unless `--mode replace`.
8. Promote the test-only TLV writer from T15 into the crate.

## Acceptance
Unit tests on every payload encoder vs T15 decoder (round-trip byte-exact with real fixture tags where available); audio-hash guard test (simulate a failing write); full library round-trip; upsert preservation of an existing `_Serato_` fixture. HUMAN H4 check in Serato DJ Lite.
