# T02: Format trait, registry, capabilities, errors, reports (truelib-core)
Wave 0 · Depends on: T01 · Size S · Suggested: Sonnet

## Goal
Define the contract every format implements (PLAN §4.4) so wave 1 can run in parallel.

## Files
`crates/truelib-core/**` only. Then replace each format crate's placeholder with a stub `pub fn formats() -> Vec<Box<dyn truelib_core::Format>> { vec![] }` (this one-line edit in every format crate is allowed for T02).

## Deliverables
- `Format` trait, `Capabilities`, `Limit`, `LoopSupport`, `GridSupport`, `ColorSupport`, `CueKindTag`, `WriteMode` (`Create | Upsert | Replace`) exactly as PLAN §4.4.
- `Location { path: PathBuf, kind: LocationKind (File | Directory | Drive) , label: Option<String> }`; parse from CLI syntax `fmt=path` (parsing in truelib-cli, type here).
- `ReadOptions { playlists_filter: Vec<String>, include_unreferenced_tracks: bool, read_audio_tags: bool }`, `WriteOptions { mode: WriteMode, cue_policy: CuePolicy (Overwrite|FillEmpty|Skip), dry_run: bool, path_map: Vec<(String,String)>, experimental: bool }`.
- `TruelibError` (thiserror): Io, Parse { format, file, line, msg }, UnsupportedVersion { format, found, supported }, AppRunning(String), NotFound, Sqlite, Xml, Other. `Result<T> = std::result::Result<T, TruelibError>`.
- `WriteReport { files_written: Vec<PathBuf>, tracks_written: usize, playlists_written: usize, losses: Vec<Loss> }`, `Loss { track: Option<TrackId>, playlist: Option<String>, kind: LossKind, detail: String }` with `LossKind` = HotCueDropped, HotCueDemotedToMemory, LoopDropped, GridSimplified, ColorApproximated, NameTruncated, SmartPlaylistMaterialized, FieldUnsupported(String), TrackSkipped(String), PositionClamped.
- `Registry { formats: Vec<Box<dyn Format>> }` with `get(id)`, `ids()`, `detect_all()`.
- `TimingFrame` enum defined here (not in truelib-timing) so formats only depend on truelib-core: `Gapless`, `OffsetMs(f64)`, `Mp3EncoderDelayIncluded`, `Mp3EncoderAndDecoderDelayIncluded`. Plain data, serde-able. truelib-timing implements the conversion math.
- `test_support` module (feature `test-support`): helper `assert_library_eq_under(caps, a, b)` comparing only what `caps` claims, with 1 ms / 0.001 BPM tolerance. Every format's round-trip test uses this.

## Acceptance
Compiles; a dummy in-test `Format` impl exercises the registry; docs on every public item. Update PLAN.md §4.4 ONLY if you had to deviate (explain in STATUS.md).
