# T07: truelib-pipeline: merge, backup, atomic write, verify, safety
Wave 1 · Depends on: T02 (uses T05/T06 APIs; code against their signatures in PLAN and integrate after they merge) · Size L · Suggested: Sonnet

## Goal
The orchestration layer the CLI calls: `convert(req: ConvertRequest, registry: &Registry, progress: &dyn Progress) -> Result<ConvertOutcome>` implementing PLAN §4.2 and §4.5.

## Files
`crates/truelib-pipeline/**` only.

## Deliverables
1. `ConvertRequest { from: (FormatId, Location), to: Vec<(FormatId, Location)>, playlists: Vec<String>, write: WriteOptions, fit: FitPolicy, force: bool, yes: bool }`.
2. Steps:
   1. Read source (with playlist filter: keep selected playlists + their tracks; folder selection includes children).
   2. Apply `PathMap`; warn about missing files (don't fail).
   3. For `Upsert`: read target if it exists → `TrackMatcher` → merge: matched tracks get source cues/grid/tags per `CuePolicy` (`Overwrite`: replace cues; `FillEmpty`: only if target track has none; `Skip`: keep target cues) and tags updated only where source has a value; unmatched source tracks appended; playlists with same folder path + name replaced, others added; target-only data untouched.
   4. `truelib_transform::fit` to target caps.
   5. Plan: compute a human-readable diff (tracks added/updated, cues changed, playlists added/replaced, files to touch).
   6. `--dry-run` → return plan.
   7. Safety: app-running check (`sysinfo`; process names from `Capabilities.process_names`, e.g. rekordbox.exe/rekordbox, Traktor.exe/Traktor, Serato DJ Pro.exe/Serato DJ Pro, Serato DJ Lite, virtualdj.exe/VirtualDJ, Engine DJ.exe/Engine DJ, mixxx.exe/mixxx, djay Pro.exe/djay Pro, DJUCED.exe). Formats with `writes_audio_files` require `yes`.
   8. Backup: copy `files_touched()` into `<directories data_dir>/truelib/backups/<UTC ts>-<target>/` preserving relative structure, `manifest.json` (original path, sha256, size). `restore(id)` and `list()`.
   9. Write via the format. Formats write atomically themselves using helpers `atomic_write(path, bytes)` and `with_sqlite_tx(path, f)`, which you add to **truelib-core** (allowed edit: `crates/truelib-core/src/io.rs` + `pub mod io;`) so formats never depend on truelib-pipeline.
   10. Verify: re-read target, compare to the fitted library with `assert_library_eq_under` semantics (non-panicking variant returning mismatches).
   11. Outcome: per target `WriteReport`, `LossSummary`, verify mismatches, backup id, timings.
3. Progress trait (`start(stage, total)`, `inc`, `message`) + cancellation token checked between tracks.
4. Multi-target `sync`: run steps 4–11 for each target with the same source read.

## Acceptance
Integration tests with a fake in-memory `Format` (two instances): create, upsert with each CuePolicy, playlist replace semantics, backup+restore round-trip byte-identical, dry-run writes nothing (assert temp dir unchanged), app-running refusal (inject a fake process lister), verify catches a deliberately lossy fake writer.
