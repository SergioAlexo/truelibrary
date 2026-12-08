# Status board

| ID | State | Branch | Agent notes |
|---|---|---|---|
| T00 | merged | task/T00-scaffold | workspace scaffold, all crates as stubs |
| T01 | merged | task/T01-model | canonical model + key/colour/grid helpers, proptest strategies |
| T01b | merged | task/T01b-node-ids | Node source_ids + extras |
| T02 | merged | task/T02-core | Format trait, registry, caps, TruelibError, reports, TimingFrame, test_support; formats() stubs in every format crate |
| T03–T28 | todo | | |

States: todo · in progress · review · merged · blocked

## Requests (cross-crate changes / model-change requests)

_(agents append here; owner decides)_

- **T02 → PLAN §4.4: approved and done in T02 (2026-12-08).** the CLI and writer contract mention `--mode replace`, but `WriteMode` is only `Create | Upsert`, so `WriteOptions` cannot express "replace". Proposed wording: add `Replace, // like Upsert, but may delete tracks/cues/playlists not in the source` to `WriteMode` in §4.4 (truelib-core would add the variant; formats list it in `write_modes` if supported). Needed before T07/T08 wire `--mode`.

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

### T01: Canonical model (2026-12-07)
Done: `truelib-model` implements every PLAN §4.3 type (`Library, TrackId, Track, TrackLocation, FileInfo, Codec, Tags, Ms, BeatGrid, GridMarker, Cue, CueKind, Key, Rgb, TrackColor, Node, SmartRules, RuleSet/Rule/RuleField/RuleOp/RuleValue, SourceInfo, FormatId, Extras`, plus `DateTimeUtc`, `ValidationIssue`), all `Debug, Clone, PartialEq, Serialize, Deserialize`; structs are `#[serde(default)]` so older JSON still loads after additive changes. Helpers: `approx_eq`, `TIMING_TOLERANCE_MS` (1.0) and `BPM_TOLERANCE` (0.001); `Ms` add/sub/secs. `FormatId` consts for every AGENTS.md ID. `Codec::from_extension`. `Key::parse`/`FromStr` (Camelot incl. `08A`/lowercase, Open Key, musical with `#`/`♯`/`b`/`♭` and `m`/`min`/`minor`/`maj`/`major`), `to_camelot/to_open_key/to_musical_sharp/to_musical_flat`, `from_traktor_index/to_traktor_index` (0–11 = C..B major, 12–23 = C..B minor; source cited in the doc comment). `Rgb` hex parse/format (serializes as `"#RRGGBB"`), u32 conversion, sRGB→CIELAB (D65), `nearest` (CIE76, ties go to the lowest index). `BeatGrid`: `constant`, `is_constant(bpm_tol)` (also checks that markers sit on the previous lattice within 1 ms), `anchor_bpm`, `beat_positions`, `from_beats`, `from_beats_with_phase`, `downbeat_at_or_before`. `Library`: `track`, `track_mut`, `add_track`, `find_by_path` (exact match), `all_playlists_flat`, `validate`. `arb` module (feature `proptest`; always built under `cfg(test)`): `arb_library(max_tracks)`, `arb_track`, `arb_cue`, `arb_grid`, plus `arb_key/arb_rgb/arb_date/arb_extras/arb_format_id/arb_cue_kind/arb_node`. `tests/snapshots/sample.json` is a hand-built sample library (regenerate with `UPDATE_SNAPSHOTS=1`).
Tests: 33 (32 unit + 1 snapshot). Exhaustive 24-key table across all notations plus variants. Proptests: key round-trip in every notation, grid `from_beats_with_phase(beat_positions(g)) == g` (1e-6), downbeat never after the query, `nearest` minimal/stable/self-mapping, and `arb_library` output validates cleanly and round-trips through JSON bit-exactly. fmt, clippy (`--all-features` and default), `RUSTDOCFLAGS=-D warnings cargo doc -p truelib-model --no-deps` (with and without features) and `cargo test --workspace --all-features` all pass.
Not done / limitations: small deviations from the brief's sketch signatures. `anchor_bpm()` returns `Option<(Ms, f64, bool)>` (None for an empty grid); PLAN's `to_anchor_bpm` name is not provided. `from_beats` returns `Option<BeatGrid>` (None for fewer than 2 beats or unsorted input) and assumes beat 1 is a downbeat; `from_beats_with_phase` takes the bar position. `beat_positions` returns a `Vec`, not an iterator. `nearest` returns 0 for an empty palette. No named palette consts are defined: formats define their own `&'static [Rgb]`. All grid helpers assume 4/4. `validate` checks hot loops and hot cues for duplicate slots separately (Serato numbers them independently). It also reports missing loop/intro/outro ends, invalid markers (BPM <= 0 or NaN, beat_in_bar outside 1..=4) and empty grids. The crate's `Cargo.toml` enables serde_json's `float_roundtrip` feature (it is additive, so it applies workspace-wide) so f64 positions survive JSON exactly. insta was not needed: the snapshot is a plain JSON file compared in the test, as the brief asked.
Open questions: the Traktor key mapping comes from three examples in a public README; T11 should confirm it against a real `collection.nml` fixture. Should `Codec` gain an `Unknown` variant, or is `Option<Codec>` enough? Should `Node` playlists carry their own `extras`/`source_ids`? Formats such as rekordbox and Engine have native playlist IDs; today these would need library-level extras keyed by path. If wanted, this must be added before the freeze after T02.
Requests: none.
How to try it: cargo test -p truelib-model

### T01b: Node source_ids + extras (2026-12-08)
Done: every `Node` variant (`Folder`, `Playlist`, `Smart`) gained named fields `source_ids: BTreeMap<FormatId, String>` (native playlist/folder IDs: rekordbox playlist ID, Engine list id, Traktor UUID, ...) and `extras: Extras` (namespaced `"<format>.<field>"`), both `#[serde(default)]`, so older JSON still parses. New accessors `Node::name_mut`, `source_ids`/`source_ids_mut`, `extras`/`extras_mut` (`name()` already existed), and short constructors `Node::folder(name, children)`, `Node::playlist(name, entries)`, `Node::smart(name, rules, materialized)` (`name: impl Into<String>`; source_ids/extras empty), now used by the crate's own tests. Updated `arb_node` (generates 0..3 source_ids, numeric or UUID-like, plus extras on every node), `all_playlists_flat`, library/playlist unit tests and the sample snapshot ("Friday" playlist now has a `rekordbox-xml` source_id and a `rekordbox.key_type` extra). `validate()` is unchanged and still passes.
Tests: 36 in truelib-model (35 unit + 1 snapshot). New: `constructors_match_literals`, `node_accessors_mut` (each variant: mutate name/ids/extras, JSON round-trip) and `node_json_without_ids_or_extras_deserializes` (old-shape JSON of all three variants, nested). The existing proptest checks that `arb_library` output with node ids/extras validates and round-trips through JSON. fmt, clippy `--all-features -D warnings`, `cargo test --workspace --all-features` and `RUSTDOCFLAGS=-D warnings cargo doc -p truelib-model --no-deps` all pass.
Not done / limitations: breaking change for code that builds `Node` variants with struct literals (they now need `source_ids`/`extras`; use the `Node::folder/playlist/smart` constructors instead). Only truelib-model built Nodes, so nothing else changed. Patterns that use `..` are unaffected.
Open questions: none.
Requests: none.
How to try it: cargo test -p truelib-model

### T02: Format trait, registry, capabilities, errors, reports (2026-12-08)
Done: `truelib-core` implements PLAN §4.4 exactly: `Format` trait (`id, display_name, capabilities, detect, read, files_touched, write`, default `timing_frame(Codec) -> Gapless`), `Capabilities` (all PLAN fields, `const NONE` for struct-update syntax, `supports_cue_kind`, `supports_write_mode`, `has_cues`; `Default` = `NONE`), `Limit` (`allows(n)`), `LoopSupport`, `GridSupport`, `ColorSupport` (`Palette(&'static [Rgb])`), `CueKindTag` (`of(&CueKind)`, `ALL`), `WriteMode { Create, Upsert, Replace }`. `Location { path, kind: LocationKind { File, Directory, Drive }, label }` with `file/directory/drive/with_label`. `ReadOptions` (Default: no filter, `include_unreferenced_tracks: true`, `read_audio_tags: false`), `WriteOptions` (Default: Create, Overwrite, no dry run), `CuePolicy`. `TruelibError` (thiserror): `Io(#[from])`, `Parse { format, file: Option<PathBuf>, line: Option<usize>, msg }` (+ `TruelibError::parse(fmt, msg)`), `UnsupportedVersion { format, found, supported }`, `AppRunning(String)`, `NotFound(String)`, `Sqlite(BoxError)`, `Xml(BoxError)`, `Other(String)`; `Result<T>`. `WriteReport` (+ `push_loss`), `Loss`, `LossKind` (all 10 variants). `Registry { pub formats }` with `new, extend, get(&str), ids, iter, detect_all -> Vec<(FormatId, Location)>`. `TimingFrame { Gapless, OffsetMs(f64), Mp3EncoderDelayIncluded, Mp3EncoderAndDecoderDelayIncluded }` (serde, Copy). `truelib_model` re-exported as `truelib_core::model`. Feature `test-support`: `test_support::assert_library_eq_under(caps, a, b)` plus `library_diffs_under` (returns the messages); rules are in the module docs (tracks matched by canonical path; title/artist always compared, other tags only when both present; rating/play_count/colours/grid/cues/folders/smart only when claimed; 1 ms / 0.001 BPM). Every format crate now depends on truelib-core and exposes `pub fn formats() -> Vec<Box<dyn truelib_core::Format>> { vec![] }`; truelib-fmt-rekordbox's `formats()` chains `xml::formats()`, `db::formats()`, `usb::formats()` (each a stub). `#![warn(missing_docs)]` in truelib-core; every public item documented.
Tests: 13 unit tests in truelib-core (incl. WriteOptions serde round-trip with `Replace`). A dummy in-memory `Format` exercises `Registry::get/ids/iter/detect_all`, read-before-write `NotFound`, dry-run, write → read round-trip checked with `assert_library_eq_under`, and `timing_frame` override. Also `CueKindTag` covers every `CueKind`, `Limit`/caps helpers, `TruelibError` messages and Send+Sync, and test_support itself (identical passes; reordered tracks + 0.9 ms / 0.0009 BPM drift + unmaterialized smart playlist passes; differences reported only when claimed; missing track; panic message). fmt, clippy `--workspace --all-targets` with and without `--all-features` `-D warnings`, `cargo test --workspace --all-features`, `RUSTDOCFLAGS=-D warnings cargo doc -p truelib-core --no-deps` (with/without features) all pass.
Not done / limitations: Location CLI parsing (`fmt=path`) is left to truelib-cli as the brief says. `TruelibError` holds SQLite/XML errors as `Box<dyn Error + Send + Sync>` (`TruelibError::Sqlite(e.into())`) so truelib-core does not depend on rusqlite/quick-xml; it is therefore not `Clone`/`PartialEq`. `Capabilities` is `Serialize` only (static slices cannot be deserialized). test_support does not compare dates, file info, `locked`/`active_loop`, `source_ids`, `extras`. Without `folders` it compares flattened playlists by leaf name, so a fitter that renames flattened playlists (e.g. `"Gigs - Friday"`) would need the expected library to carry the new names (it normally does, since the round-trip input is the fitted library).
Open questions: (1) Should `test_support` compare `active_loop`/`locked` and dates? No capability flag claims them today; adding flags would be a PLAN change.
Requests: PLAN §4.4 `WriteMode::Replace` (approved and done in T02, 2026-12-08).
Owner-approved follow-up (2026-12-08): added `WriteMode::Replace` ("like Upsert, but may delete tracks, cues and playlists that are not in the source"), and renamed the error type to `TruelibError` everywhere (old name removed) (no compatibility alias); PLAN.md §4.4 and the T02 brief updated to match.
How to try it: cargo test -p truelib-core
