# T08: truelib-cli
Wave 1 · Depends on: T02 (wire T07 when merged; until then build against its documented API with a feature flag or stub) · Size M · Suggested: Sonnet

## Goal
The `truelib` binary exactly as PLAN §4.6.

## Files
`crates/truelib-cli/**` only.

## Deliverables
- clap derive commands: `formats`, `detect`, `inspect`, `convert`, `sync`, `matrix`, `backup list|restore`, `validate`. Global `--verbose/-v`, `--quiet`, `--json` (machine output for every command), `--color auto|always|never`.
- Location syntax `--from traktor` (auto-detect via `Format::detect`, error if 0 or >1 found and list them) or `--from traktor=C:\path\collection.nml`.
- Registry built from every format crate's `formats()`.
- `inspect`: summary (track count, cue counts, playlists tree) or `--json` full model; `--track "<substring>"` filters.
- `convert`: shows the plan, a loss summary table (by kind, with examples), asks for confirmation when `writes_audio_files` and not `--yes`, prints backup id and how to restore. `--report file.json` writes full outcome.
- `matrix`: table of all format pairs × key features (✅ full / ⚠️ lossy / ❌ none) using `pair_losses`; `--markdown` writes the table used for docs/CAPABILITIES.md.
- Progress bars with `indicatif` (add as crate dep, MIT) disabled when not a TTY or `--json`.
- Exit codes per PLAN §4.6. Ctrl-C → cancellation token → clean abort before write, or finish current atomic write.
- `--help` texts with an example per command.

## Acceptance
`assert_cmd` + `predicates` tests (dev-deps) running the binary against synthetic fixtures (T03) through the M3U format at minimum; snapshot tests of `--help` output and `matrix --markdown`.
