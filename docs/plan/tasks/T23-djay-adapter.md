# T23: djay Pro adapter
Wave 2 · Depends on: T17 (merged), T10 (rekordbox XML), T05 · Size M · Suggested: Sonnet, high effort

Read `docs/formats/djay.md` first; it holds the evidence. Read `_FORMAT_COMMON.md` too.

## Goal
Ship format ID `djay` in `crates/formats/truelib-fmt-djay/`:
1. **Write** = the supported route: write rekordbox XML for djay's External apps import. Done as
   a skeleton by T17; finish, test and polish it.
2. **Read** = promote the experimental `MediaLibrary.db` reader to a supported reader once a real
   fixture (HUMAN H2) confirms the unknowns.
3. Direct DB write stays **out of scope** unless the owner asks for it (see djay.md).

## State left by T17
- `src/tsaf.rs`: TSAF parser/serializer with proptests. Keep it generic.
- `src/reader.rs` (feature `djay-experimental`): copy-on-read reader with synthetic tests.
- `src/lib.rs`: `Djay` format, capabilities, `detect()`, write that delegates to the
  `rekordbox-xml` format found via `truelib_fmt_rekordbox::xml::formats()` and refuses targets
  inside djay's library or without a `.xml` extension; `IMPORT_INSTRUCTIONS` constant.
- `src/url.rs`: local `file://` decoder, marked TODO.

## Tasks
1. **Paths and timing**: replace `url.rs` with `truelib_paths` (T05, merged) and convert cue and
   grid seconds with `truelib_timing` (T04, merged) instead of assuming `Gapless`. Add the
   `djay` frame to the timing table once T26 calibrates it; until then Gapless and a note.
2. **Writer finish**:
   - Keep capabilities conservative; raise only what the H4 check confirms (memory cues,
     colours, folders, ratings, grid).
   - Output: also write a small `README-djay-import.txt` next to the XML? Only if the owner wants
     it; otherwise surface `IMPORT_INSTRUCTIONS` through the CLI (see Requests below).
   - Test: with T10 merged, `Djay.write` produces a file `rekordbox-xml` reads back with the
     same tracks, hot cues (<=8), loops, playlists (flattened), no grid. Proptest through
     `truelib_transform::fit(djay caps)`.
   - Refusal tests already exist; keep them.
3. **Reader (needs fixtures)**: with a real library (H2) in `tests/fixtures/real/djay/`:
   - confirm playlist member and child field names and replace the heuristic in
     `reader::read_playlists`; remove it only if the heuristic still matches;
   - map `keySignatureIndex` to `Key` (table in djay.md, with the fixture's known keys);
   - decode `colorIndex` to an RGB palette (cue colours, track colour);
   - confirm loop storage (`endTime` on pad cues vs `loopRegions`);
   - confirm the `0x14` tag on Windows or delete it from the codec;
   - read `.djayMetadata` (bplist; use the `plist` crate, MIT) for the real beat grid:
     `deepBeatTrackerInfo.compressedBeats` (zlib, big-endian f32 seconds), `straightGrid`,
     `firstDownBeatIndex`; build `BeatGrid::from_beats_with_phase`, collapse to constant when
     `straightGrid == 1`. Location: see djay.md (analysis folder), `titleID` filename.
   - add a byte-exact test: every blob of the real fixture satisfies
     `serialize(parse(b)) == b`.
   - snapshot (`insta`) the real fixture; keep the synthetic snapshot.
   - read `databaseInfo` (keyed-archive plist, `plist` crate) for `app_version`; refuse **write
     over DB** (not implemented) and warn on unknown `formatVersion` for read.
4. Make `read` non-experimental: drop the feature gate (or make it default) only after step 3.
5. `detect()`: keep existence-only. Add Linux: none (djay has no Linux build).
6. `docs/formats/djay.md`: update confidence tags with the fixture results.
7. Hand-off: give the owner the exact H4 commands:
   `truelib convert --from rekordbox-db --to djay=~/Music/truelib-for-djay.xml` then the djay
   steps in `IMPORT_INSTRUCTIONS`, and the checklist (cue positions on an MP3 and a FLAC,
   pad loops, playlist order, names).

## Optional, only if the owner asks: direct DB write (experimental)
Follow the checklist at the end of "Why not write MediaLibrary.db" in djay.md: djay closed,
backup of db+wal+shm, `files_touched` returns them, edit existing tracks only, `cuePoints`
(and `beatGridEdits`) only, recompute container back-references on every edit, refuse
records with unknown classes or that do not re-serialize byte-exactly, one SQLite transaction.
`requires_app_closed: true`, `experimental` flag required. Do not add new tracks.

## Requests to other tasks (file in STATUS.md when starting)
- T07/T08: a write that is an *import route* (XML for another app) cannot be verified by
  re-reading the target as `djay`; the pipeline verify step should skip it or re-read as
  `rekordbox-xml`. The CLI should print `truelib_fmt_djay::IMPORT_INSTRUCTIONS` after a
  successful `--to djay`.
- truelib-core (model-change request): optional `WriteReport.notes: Vec<String>` for such
  user instructions, instead of a CLI special case.

## Done when
`djay` writes a file the owner confirms imports into djay (H4) with cues in the right places,
and the reader snapshot matches the real fixture. All format-common tests pass.
