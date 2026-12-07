# T27: Docs, packaging, release
Wave 3 · Depends on: T26 · Size M · Suggested: Sonnet

- `README.md`: what it does, supported apps table (from CAPABILITIES.md), install, 10 copy-paste recipes (rekordbox→Serato, Serato→rekordbox, Traktor→rekordbox, rekordbox→Engine USB, VirtualDJ→rekordbox, Mixxx↔everything, sync one source to many targets, restore a backup, path remapping when moving Mac→Windows, dry-run), safety section (backups, close the app, Serato writes tags), timing section linking TIMING.md, FAQ, credits/THIRD_PARTY, MIT license.
- `docs/` per-format pages cleaned up for users (separate from agent notes).
- Release: `cargo-dist` config (Windows MSI/zip, macOS universal tar + Homebrew tap formula, Linux tar), GitHub Actions release workflow on tag `v*`, `CHANGELOG.md` (Keep a Changelog). Do **not** create the GitHub repo, push, tag or publish: prepare everything; the owner does those steps.
- Library crate docs: `truelib-core`/`truelib-pipeline` usage example so MTC can embed truelib.
