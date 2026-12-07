# T06: truelib-transform: fit a library to a target's capabilities
Wave 1 · Depends on: T02 · Size M · Suggested: Sonnet

## Goal
`fit(lib: &Library, caps: &Capabilities, policy: &FitPolicy) -> (Library, Vec<Loss>)`: a pure function that turns any canonical library into one the target can store, recording every compromise. Writers then stay simple.

## Files
`crates/truelib-transform/**` only.

## Rules to implement (each one configurable in `FitPolicy`, defaults shown)
1. **Hot cue slots**: if `slot >= caps.hot_cues` → demote to memory cue if `memory_cues` allows (`HotCueDemotedToMemory`), else drop (`HotCueDropped`). Option `compact_slots` (default false) moves A,C,E → A,B,C instead.
2. **Memory cue limit**: keep the earliest N, drop the rest.
3. **Loops**: target without hot loops → loop becomes memory loop if supported, else a cue at loop start (`LoopDropped` detail "converted to cue"). Hot loops share the hot-cue slot space when `LoopSupport::HotAndMemory { shares_slots: true }`.
4. **Cue kinds**: Load/FadeIn/FadeOut/Intro/Outro unsupported → memory cue named after the kind (`"Fade In"`) or drop per policy.
5. **Grid**: `Variable → Constant` target: use `anchor_bpm()`; report `GridSimplified` with max drift in ms over the track. `None` target: drop grid but keep BPM.
6. **Colours**: palette targets → `nearest()`; report `ColorApproximated` only when ΔE > 5. Track colours likewise.
7. **Names**: truncate to `caps.max_cue_name_len` (UTF-8 safe) and report `NameTruncated`.
8. **Smart playlists**: target without smart support → `Playlist` with `materialized` entries (`SmartPlaylistMaterialized`). If `materialized` is empty and `canonical` rules exist, evaluate rules against the library (implement a small evaluator for `RuleSet`).
9. **Folders**: target without folders → flatten names `Folder / Sub / Playlist`.
10. **Rating / play count / unsupported fields** → dropped, reported once per field per library, not per track (aggregate losses).
11. Positions: clamp negative positions to 0 and positions beyond duration (`PositionClamped`).

## Deliverables
- `fit()`, `FitPolicy` (serde, CLI-settable), `LossSummary` aggregation (`by_kind` counts + first 20 examples) for the CLI report.
- `pair_losses(src_caps, dst_caps) -> Vec<String>`: static description of what's lost between two formats, used by `truelib matrix`.

## Acceptance
Unit test per rule; proptest: `fit(fit(x)) == fit(x)` (idempotent) and the output always satisfies the caps (write a `satisfies(lib, caps)` checker and test it too).
