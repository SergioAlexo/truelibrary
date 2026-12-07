# T18: DJUCED research spike
Wave 1 · Depends on: T02 · Size S (time-box) · Suggested: Sonnet

## Goal
Same as T17 but for Hercules DJUCED (free, Windows/macOS).
1. Library location (believed: `Documents/DJUCED/` with a SQLite database, e.g. `DJUCED.db`; confirm) and schema: tracks, cues/hot cues, loops, beatgrid, BPM, key, playlists, folders, smart playlists.
2. Units for positions and key encoding.
3. Does DJUCED import other libraries (iTunes XML, rekordbox XML…)? With cues?
4. Write `docs/formats/djuced.md` and rewrite `docs/plan/tasks/T24-djuced-adapter.md` with a concrete brief. If the schema is plain SQLite and understandable, you may already implement the reader in `crates/formats/truelib-fmt-djuced` with synthetic-DB tests.
