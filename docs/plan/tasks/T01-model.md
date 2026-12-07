# T01: Canonical model (truelib-model)
Wave 0 · Depends on: T00 · Size M · Suggested: Sonnet

## Goal
Implement the canonical library model exactly as sketched in PLAN §4.3, plus the shared helpers every format needs. This crate is frozen after wave 0, so be thorough.

## Files
`crates/truelib-model/**` only.

## Deliverables
1. Types from PLAN §4.3: `Library, TrackId, Track, TrackLocation, FileInfo, Codec, Tags, Ms, BeatGrid, GridMarker, Cue, CueKind, Key, Rgb, TrackColor, Node, SmartRules, RuleSet, SourceInfo, FormatId, Extras`, all `Debug, Clone, PartialEq, Serialize, Deserialize`. `Ms` and BPM comparisons via helper `approx_eq(a,b,tol)`.
   - `TrackLocation { path: PathBuf /* canonical absolute */, original: String /* exactly as the source stored it */, volume: Option<String> }`. Leave encoding logic to truelib-paths (T05).
   - `Codec`: Mp3, Aac (m4a/mp4), Alac, Flac, Wav, Aiff, Ogg, Opus, Other(String).
   - `FormatId(Cow<'static,str>)` newtype with consts for the IDs in AGENTS.md.
   - `RuleSet`: a small canonical smart-playlist rule language: `{ match_all: bool, rules: Vec<Rule> }`, `Rule { field: RuleField (Bpm, Key, Genre, Artist, Title, Rating, DateAdded, Comment, Label, Year, Color, PlayCount), op: RuleOp (Is, IsNot, Contains, NotContains, StartsWith, Gt, Lt, Between, InLast(days)), value: RuleValue }`.
2. `Key`: parse from strings in Camelot (`8A`, `08A`), Open Key (`1m`, `1d`), musical (`Am`, `A#m`, `Bbm`, `A minor`, `a min`, `A♯m`, `B♭m`), and Traktor index 0–23 (document the mapping you use and cite source). Format to Camelot, Open Key, musical-sharp, musical-flat. Exhaustive table test for all 24 keys in every notation.
3. Colour: `Rgb`, hex parse/format, `nearest(c, palette) -> usize` using CIELAB distance (implement the conversion; no dependency needed). Provide named palettes as consts that format crates may use: leave them empty here; formats define their own palettes.
4. `BeatGrid` helpers: `is_constant(tol)`, `anchor_bpm() -> (Ms, f64, bool /*lossy*/)` (first downbeat + average or first BPM), `beat_positions(duration: Ms) -> Vec<Ms>`, `from_beats(&[Ms]) -> BeatGrid` (collapses runs of equal spacing into markers), `downbeat_at_or_before(pos)`. Property tests: `from_beats(beat_positions(g)) ≈ g`.
5. `Library` helpers: `track(id)`, `add_track(t) -> TrackId`, `find_by_path`, `all_playlists_flat() -> Vec<(Vec<String> /*folder path*/, &Node)>`, `validate() -> Vec<ValidationIssue>` (dangling TrackIds, unsorted grid, loop end <= start, duplicate hot-cue slots, rating > 5).
6. `proptest` `Arbitrary` strategies behind a `proptest` feature (used by format crates' round-trip tests): `arb_library(max_tracks)`, `arb_track()`, `arb_cue()`, `arb_grid()`.
7. Serde JSON snapshot of a hand-built sample library committed as `tests/snapshots/sample.json`.

## Acceptance
Unit tests for every helper; proptests for key round-trip, grid round-trip, colour nearest stability; `cargo doc` without warnings.

## Out of scope
Path encodings (T05), timing conversions (T04), format-specific palettes/integer encodings.
