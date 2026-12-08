# Status board

| ID | State | Branch | Agent notes |
|---|---|---|---|
| T00 | review | task/T00-scaffold | workspace scaffold, all crates as stubs |
| T01–T28 | todo | | |

States: todo · in progress · review · merged · blocked

## Requests (cross-crate changes / model-change requests)

_(agents append here; owner decides)_

## Real-app verification checklist (HUMAN H4)

| Writer | Command used | Grid OK | Cues OK | Names/colours | Playlists/order | Ratings | Date |
|---|---|---|---|---|---|---|---|

## Hand-offs

Template:

```
### Txx: <title> (<date>)
Done: …
Tests: … (counts, what's covered)
Not done / limitations: …
Open questions: …
Requests: …
How to try it: truelib … (if applicable)
```

### T00: Workspace scaffold, CI, conventions (2026-12-07)
Done: root `Cargo.toml` (resolver 2, `exclude = ["tools"]`, 18 members, `[workspace.package]`, `[workspace.dependencies]` with every crate from the brief); every crate from PLAN §4.1 as a compiling stub with a crate doc comment and owning task; `truelib-cli` bin `truelib` (`--version`); `truelib-matrix-tests` (`publish = false`); `truelib-fmt-rekordbox` pre-split into `common`, `xml/`, `db/`, `usb/` modules with quick-xml, rusqlite and percent-encoding pre-added (`formats()` left as a TODO(T02) comment because `truelib_core::Format` does not exist yet); LICENSE, README, THIRD_PARTY.md, .gitignore, rustfmt.toml, deny.toml, `.github/workflows/ci.yml`, `tests/fixtures/README.md`, `docs/formats/{rekordbox,traktor,serato,virtualdj,engine,mixxx,djay,djuced,playlists,misc}.md` (headings only). Cargo.lock committed.
Tests: build, `fmt --check`, `clippy --workspace --all-targets -D warnings`, `test --workspace` (0 tests, 35 empty harnesses) and `cargo run -p truelib-cli -- --version` all pass on Windows (rustc 1.96.1). `cargo deny check licenses` passes (cargo-deny 0.22.3). It was also run with every workspace dependency temporarily pulled into the graph, so all listed deps resolve and pass the license policy.
Not done / limitations: dependency versions were chosen to match rb-exp and keep MSRV 1.91. rusqlite 0.43 and quick-xml 0.42 are the same as rb-exp; this matters because `libsqlite3-sys` is a `links` crate, so two rusqlite versions can't coexist. sysinfo is pinned to 0.38 (0.39+ needs Rust 1.95). Also symphonia 0.6, lofty 0.26, sha2 0.11, base64 0.23, similar 3. Every resolved crate declares rust-version <= 1.91 (checked with cargo metadata), but nothing was built with a real 1.91 toolchain. CI runs cargo-deny as a separate Ubuntu job (cargo-deny-action is Linux-only); fmt/clippy/test run on the 3-OS matrix.
Open questions: should CI also add a 1.91 MSRV job? Should `docs/formats/` hold one file per format ID (e.g. separate rekordbox-xml/db/usb files) instead of one per app?
Requests: none.
How to try it: cargo run -p truelib-cli -- --version
