# T00: Workspace scaffold, CI, conventions
Wave 0 · Depends on: none · Size S · Suggested: Sonnet

## Goal
Create the git repo and a compiling Cargo workspace with **every crate from PLAN §4.1 as a stub**, so later agents never edit the root manifest.

## Deliverables
- `git init` at `C:\Users\sopas\Documents\claude\truelibrary` (keep existing `docs/plan/`), branch `main`, first commit.
- Root `Cargo.toml`: `[workspace] resolver = "2"`, `exclude = ["tools"]`, all members listed (core crates + all `crates/formats/*`), `[workspace.package]` (edition 2021, rust-version 1.91, license "MIT", repository "https://github.com/sergioalexo/truelibrary"), `[workspace.dependencies]` with: serde (derive), serde_json, thiserror, anyhow, chrono (serde), quick-xml (serialize), rusqlite (bundled), lofty, symphonia (mp3, aac, isomp4, flac, wav, aiff, pcm features), base64, flate2, byteorder, percent-encoding, url, unicode-normalization, sysinfo, directories, tempfile, clap (derive), insta (yaml, json), proptest, similar, tracing, tracing-subscriber, walkdir, sha2, indexmap. Do NOT add rb-exp yet (T16 adds it to truelib-fmt-rekordbox only).
- Also create `crates/truelib-matrix-tests/` (empty test crate for T26, `publish = false`).
- `crates/formats/truelib-fmt-rekordbox` is shared by T10, T16, T21 and T22, so pre-split it: `src/lib.rs` already wires `formats()` to `xml::formats()`, `db::formats()`, `usb::formats()` (each a stub returning `vec![]` after T02 exists; until then leave the modules empty), plus stub files `src/common.rs` (owned by T10: palettes, key/rating tables), `src/xml/mod.rs` (T10), `src/db/mod.rs` (T16, T21), `src/usb/mod.rs` (T22). Pre-add quick-xml, rusqlite and percent-encoding to its Cargo.toml.
- Each crate: `Cargo.toml` (`version.workspace = true` etc.), `src/lib.rs` with a crate doc comment stating its purpose and owning task ID. `truelib-cli` has `src/main.rs` printing version, `[[bin]] name = "truelib"`.
- Format crates: leave an empty lib with a `// TODO(Txx)` comment; T02 defines the trait and the `formats()` stub.
- `LICENSE` (MIT, "Copyright (c) 2026 Sergio Alexo"), `README.md` ("TrueLibrary: move your DJ library between any DJ software, cues intact." + "work in progress"), `THIRD_PARTY.md` (empty table), `.gitignore` (target/, *.truelib-tmp, tests/fixtures/**/private/), `rustfmt.toml` (defaults), `clippy.toml` if needed.
- `deny.toml` for cargo-deny: allow MIT, Apache-2.0, BSD-2/3-Clause, ISC, Zlib, MPL-2.0, Unicode-3.0, Unicode-DFS-2016, CC0-1.0; deny GPL/LGPL/AGPL.
- `.github/workflows/ci.yml`: matrix windows-latest, macos-latest, ubuntu-latest; steps fmt check, clippy -D warnings, test, cargo-deny.
- `tests/fixtures/README.md` explaining layout `<app>/<version>/` and pointing to docs/plan/HUMAN.md.
- `docs/formats/` with an empty `<app>.md` per format containing headings: Storage location per OS · File format · Fields → model mapping · Units/timing · Quirks · Unknowns · Sources consulted.

## Acceptance
- `cargo build --workspace`, `cargo test --workspace`, `cargo clippy --workspace -- -D warnings` pass on Windows.
- `cargo run -p truelib-cli -- --version` prints the version.

## Out of scope
Any real types or logic.
