# T05: truelib-paths: path encodings, remapping, track matching
Wave 1 · Depends on: T02 · Size M · Suggested: Sonnet

## Goal
One place that knows how every app spells a file path, and how to decide two tracks are the same file.

## Files
`crates/truelib-paths/**` only.

## Deliverables
1. `CanonicalPath`: absolute, `\` vs `/` normalised per OS, Unicode NFC (macOS stores NFD), drive letter upper-case, no trailing separators. Keep the original string for round-trips.
2. Encoders/decoders (each with exhaustive tests incl. unicode, spaces, `#`, `%`, `&`, `+`, `'`):
   - rekordbox XML `Location`: `file://localhost/C:/Music/a%20b.mp3` (Windows) and `file://localhost/Users/x/a.mp3` (mac). Percent-encode per RFC 3986 path rules.
   - Traktor NML: `VOLUME="C:" DIR="/:Music/:Sub/:" FILE="a.mp3"`; mac volume names (`Macintosh HD`) map to `/`. Also Traktor's `PRIMARYKEY KEY="C:/:Music/:Sub/:a.mp3"`.
   - Serato: paths stored **relative to the drive root that holds the `_Serato_` folder**, `/`-separated, no leading slash on Windows (e.g. `Users/x/Music/a.mp3` for `C:`); external-drive crates on that drive.
   - VirtualDJ: absolute Windows path or mac path as-is in `FilePath`.
   - Engine DJ: `path` relative to the `Engine Library` folder (e.g. `../Music/a.mp3`) on desktop; relative from the drive root's `Engine Library` on USB.
   - Mixxx: absolute path in `track_locations.location` (forward slashes on Windows too).
   - M3U/PLS/XSPF: relative or absolute; XSPF uses `file:///` URIs.
   - iTunes XML: `file://localhost/` URLs like rekordbox.
3. `PathMap`: ordered list of prefix rewrites from `--map-path FROM=TO` (case-insensitive on Windows); applied to every track location; reports unmapped paths that don't exist.
4. `TrackMatcher`: given source library and target library, map source tracks to target tracks:
   1) exact canonical path; 2) same path after PathMap; 3) same file name + size; 4) same (artist, title, duration ±1 s) when unique. Return match confidence and ambiguity list. Never auto-merge ambiguous matches.
5. `exists_cached()` with a cache for large libraries.

## Acceptance
Table-driven tests for every encoding both directions; Windows and Unix path tests via `cfg` + pure-string functions (don't depend on the host OS where possible); matcher tests with duplicates and renamed files.
