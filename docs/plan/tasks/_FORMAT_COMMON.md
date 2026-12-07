# Common requirements for every format task (T09–T25)

Read this in addition to your own brief.

1. **Crate**: work only in your format crate (`crates/formats/truelib-fmt-<app>/`) and `docs/formats/<app>.md`, plus fixtures you create under `tests/fixtures/synthetic/<format>/`.
2. **Export** `pub fn formats() -> Vec<Box<dyn truelib_core::Format>>` returning one `Format` per format ID your crate owns.
3. **Capabilities**: fill in `Capabilities` honestly. They drive truelib-transform and `truelib matrix`. Include `process_names` for Windows and macOS.
4. **detect()**: return default library locations on Windows and macOS (and Linux where the app exists). Only check existence; never open the file in detect().
5. **Reading**:
   - Convert every position to the canonical timeline with `truelib_timing::frame_for(format_id, &probe)` + `to_canonical`. Probe the audio only if the file exists (missing files: keep positions as-is and report a loss).
   - Paths via `truelib_paths` encoders only.
   - Everything you can't map goes to `extras` under `"<format-id>.<name>"` so writing back to the same format is lossless.
   - Be tolerant: unknown attributes/fields/tags are ignored (and preserved in extras), not errors. Truncated or corrupt entries are skipped with a warning; one bad track never fails the library.
   - Detect the app/schema version; refuse to **write** unknown versions (`UnsupportedVersion`), read best-effort.
6. **Writing**:
   - Assume the input is already fitted (truelib-transform), but still guard limits and report `Loss`es.
   - `Create` mode: write a fresh, minimal, valid library file.
   - `Upsert` mode: modify the existing library in place, preserving everything not in the model (unknown XML attributes/elements, unknown SQL columns/rows, unrelated tracks, playlists not touched).
   - Atomic: `truelib_core::io::atomic_write` for files, `truelib_core::io::with_sqlite_tx` for SQLite.
   - Deterministic output (stable ordering) so snapshot tests are stable.
7. **Tests** (in your crate's `tests/`):
   - Snapshot (`insta`) of `read()` → JSON for every fixture you have (synthetic now; real ones from HUMAN H2 when they land).
   - Round-trip: `read → write(Create) → read` equal under your caps (`assert_library_eq_under`).
   - Proptest: `arb_library` → `truelib_transform::fit(caps)` → write → read → equal. (If T06 isn't merged, write a minimal local fit for the test and switch later.)
   - Upsert preservation: write into a copy of a fixture, then diff: all unrelated content identical.
   - Edge cases: unicode names/paths, empty library, track with no cues/grid, 0 playlists, duplicate track in playlist, very long names.
8. **Docs**: fill `docs/formats/<app>.md` with storage locations per OS, every field you map (native name, type, unit → model field), timing behaviour, quirks, unknowns, sources consulted (respect the clean-room rule in AGENTS.md).
9. **Hand-off**: in STATUS.md give the exact `truelib convert ...` command the owner should run for the real-app check (HUMAN H4).

Format knowledge in the briefs comes from public documentation and community write-ups. Treat it as a **starting hypothesis**: confirm it against fixtures and correct `docs/formats/` where it's wrong.
