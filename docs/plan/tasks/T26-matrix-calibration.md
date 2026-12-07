# T26: N×N matrix tests + timing calibration
Wave 3 · Depends on: all format tasks you test (skip formats not merged yet; rerun later) + HUMAN H1–H3 fixtures · Size L · Suggested: Sonnet

## Goal
Prove "any to any" works, and calibrate per-app timing.

## Files
`crates/truelib-matrix-tests/**` (stubbed by T00), `tests/matrix/RESULTS.md`, `crates/truelib-timing/timing.toml`, `docs/TIMING.md`.

## Part 1: Timing calibration
1. For each real fixture app/version: read hot cue A of every click-track codec variant **raw** (temporarily `Gapless` frame) and compare with ground truth 1000.000 ms (GROUND_TRUTH.json).
2. Tabulate offset per (app, codec, LAME header yes/no). Fit each to a `TimingFrame` (identity / encoder delay / encoder+decoder delay / constant offset). Write `timing.toml` with a comment citing the measurement and app version.
3. Re-run: every app's hot cue A must read as 1000 ms ±1 ms (or ±1 MP3 frame where the app quantises; document).
4. `docs/TIMING.md`: table + method + caveats (e.g. files without LAME header, AAC priming).

## Part 2: Matrix
For every readable source fixture S and every writable format D (D ≠ S): `read S → fit(D) → write D (temp) → read D` and assert equal under `caps(D) ∩ caps(S)`; plus chains `S → D → S` vs `fit(S, caps(D))`. Generate `tests/matrix/RESULTS.md` (pass/fail grid + loss counts) and make the test fail on regressions. Also verify every pair through the CLI binary once (`assert_cmd`).

## Part 3
Regenerate `docs/CAPABILITIES.md` with `truelib matrix --markdown`.
