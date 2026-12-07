# Rules for every agent working on TrueLibrary

Read this file, `PLAN.md`, and **only your own task brief** in `tasks/`. Do not start other tasks.

## Working

1. Work in your own git worktree/branch: `task/Txx-short-slug` off `main`. Never push, never merge. The owner merges.
2. Touch only the files your brief lists, plus new files inside your own crate. If you believe another crate needs a change, **stop and write it in STATUS.md under "Requests"**. Do not make the change.
3. `crates/truelib-model` is **frozen** after T02. Need a new field? Use `extras` (namespaced `"<format>.<field>"`) and file a model-change request in STATUS.md.
4. The root `Cargo.toml` is frozen after T00. Add dependencies to your crate's own `Cargo.toml`; prefer `{ workspace = true }` for deps already listed in `[workspace.dependencies]`.
5. Rust 2021, MSRV 1.91 (same as rb-exp). `thiserror` for library errors, `anyhow` only in truelib-cli. No `unwrap()`/`expect()` outside tests except on proven invariants (comment why).
6. Before finishing: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`. All must pass.
7. Commit on your branch with clear messages. End each commit message with
   `Co-Authored-By: Claude Sonnet 5.5 <noreply@anthropic.com>`.
8. Append your hand-off to `docs/plan/STATUS.md` (template there).

## Safety

- **Never** read from or write to the owner's real DJ libraries (rekordbox `master.db`, `~/Music/_Serato_`, Traktor collection, Engine Library, etc.). Use `tests/fixtures/` copied into a temp dir (`tempfile` crate).
- Never run a real DJ app, never kill processes.
- Never download and execute binaries. Crates from crates.io are fine.

## Licensing (clean room, project is MIT)

- You **may** read any public documentation, spec, wiki, blog post or format write-up to learn *facts* (field names, byte layouts, units).
- You **may** port code from MIT/BSD/Apache-2.0/ISC/Zlib projects with attribution in `THIRD_PARTY.md` (e.g. pyrekordbox (MIT), Holzhaus/serato-tags (MIT), rb-exp (MIT)).
- You **must not** copy or translate code from GPL/LGPL/AGPL/EPL or unlicensed projects. That includes Mixxx (GPL-2+), RekordBuddy (GPL-3), traktor-nml-utils (GPL-3), libdjinterop (LGPL-3), crate-digger (EPL), and any repo without a license. Learn the format from their docs/specs, then write your own code. Say in `docs/formats/<app>.md` which sources you consulted.
- New dependencies must be MIT/Apache-2.0/BSD/ISC/Zlib/MPL-2.0/Unicode. `cargo deny check licenses` (configured by T00) must pass.

## Conventions

- Format IDs (kebab-case, stable, used on the CLI): `rekordbox-xml`, `rekordbox-db`, `rekordbox-usb`, `traktor`, `serato`, `virtualdj`, `engine`, `mixxx`, `djay`, `djuced`, `m3u`, `pls`, `xspf`, `itunes-xml`, plus tier-C IDs chosen in T19.
- Each format crate exposes `pub fn formats() -> Vec<Box<dyn truelib_core::Format>>`; the registry in truelib-core is filled by truelib-cli.
- Times on the canonical timeline in `Ms` (see PLAN §4.3). Convert at the format boundary only, via `truelib_timing`.
- Paths: always go through `truelib_paths` (never hand-roll URL or VOLUME encoding).
- Unknown/unsupported native data goes to `extras` on read and is written back when writing the same format (round-trip fidelity).
- Every format crate has `tests/` with: fixture snapshot tests (`insta`), round-trip test, proptest round-trip, upsert-preservation test.

## Dispatch prompt (what the owner pastes to a Sonnet agent)

```
You are implementing task <Txx> of the TrueLibrary project at C:\Users\sopas\Documents\claude\truelibrary.
Read docs/plan/AGENTS.md, docs/plan/PLAN.md and docs/plan/tasks/<Txx>-*.md, then do
exactly that task, following AGENTS.md. Work on branch task/<Txx>-<slug> in your own
worktree. Do not push. When done, append your hand-off to docs/plan/STATUS.md and reply
with a 5-line summary: done / tests / open questions / requests / next.
```
