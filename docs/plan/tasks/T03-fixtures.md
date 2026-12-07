# T03: Fixture corpus + synthetic click-track generator
Wave 1 · Depends on: T02 · Size M · Suggested: Sonnet

## Goal
Provide deterministic test audio with known ground truth, plus synthetic library files for every format so agents can test before real fixtures (HUMAN H2) arrive.

## Files
`tests/fixtures/**` and a new standalone generator crate `tools/gen-fixtures/` (excluded from the workspace by T00; run it with `cargo run --manifest-path tools/gen-fixtures/Cargo.toml`).

## Deliverables
1. Generator (Rust, `hound` for WAV) producing `tests/fixtures/audio/`:
   - `click.wav`: 44.1 kHz/16-bit stereo, 90 s, 120.000 BPM, first transient exactly at sample 44100 (1.000 s), every 4th click louder (downbeat). Silence otherwise.
   - `tempo_change.wav`: 120 BPM for 30 s then 128 BPM.
   - Encodings of click.wav: AIFF (write with your own minimal writer or `aiff` crate if license ok), FLAC (`flac` CLI if present, else skip with a note), MP3 LAME CBR 320, LAME VBR V0, MP3 *without* Xing/LAME header (strip the first frame's Xing/Info tag, or encode with `--noreplaygain -t`), AAC .m4a (`ffmpeg` if present). Use external encoders **only if already installed** (`lame`, `ffmpeg`, `flac`); never download. Record which files were produced and with which encoder versions in `tests/fixtures/audio/MANIFEST.json` (file, codec, encoder, encoder delay, padding, sha256).
   - Tagged "normal" tracks: 3 short WAV/MP3 files with unicode titles/artists, one in folder `ünïcødé — test/`, one path with `&`, `#`, `%` and spaces (exercise URL encoding).
2. Ground-truth file `tests/fixtures/audio/GROUND_TRUTH.json`: for each file, transient times in canonical ms, BPM, downbeats.
3. Synthetic library files hand-written from public format knowledge, one minimal valid example per format under `tests/fixtures/synthetic/<format>/`, referencing the fixture audio with relative-to-repo paths rewritten at test time: rekordbox.xml, collection.nml, VirtualDJ database.xml + one .vdjfolder, m3u/m3u8/pls/xspf, iTunes Library.xml. (DB formats Mixxx/Engine/Serato are created by their own format agents.) Each with 3 tracks, 3 hot cues, 1 memory cue, 1 loop, grid, 1 folder, 2 playlists. **Mark them as synthetic**: real-app fixtures from HUMAN H2 take precedence.
4. `truelib-core` test-support helper `fixture_copy(rel_path) -> TempDir` that copies a fixture tree to a temp dir and rewrites the `{{FIXTURE_AUDIO}}` placeholder inside text fixtures to the absolute temp audio path. (Allowed edit: add this to `crates/truelib-core/src/test_support.rs` only.)

## Acceptance
Generator is reproducible (same sha256 for WAV outputs on every run); a test checks GROUND_TRUTH against the WAV by locating transients; README in `tests/fixtures/` explains everything.
