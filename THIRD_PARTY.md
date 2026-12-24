# Third-party code

Code ported or adapted from permissively licensed projects (MIT/BSD/Apache-2.0/ISC/Zlib).
Add a row whenever you port code. Never port from GPL/LGPL/AGPL/EPL or unlicensed projects.

| Project | License | URL | What was used | Where (file/module) |
|---|---|---|---|---|
| djay-pro-autohotcue (dip-proto) | MIT | https://github.com/dip-proto/djay-pro-autohotcue | Facts only, no code: TSAF layout, cue and grid record shapes, corruption incidents | docs/formats/djay.md, truelib-fmt-djay |
| djay-connect (chrisle) | MIT | https://github.com/chrisle/djay-connect | Facts only, no code: collections, Windows paths, `.djayMetadata` structure, source URI forms | docs/formats/djay.md, truelib-fmt-djay |
| djtools (parabolala) | Apache-2.0 | https://github.com/parabolala/djtools | Facts only, no code: djay Pro 2 collections and field names | docs/formats/djay.md, truelib-fmt-djay |
| serato-tags (Holzhaus) | MIT | https://github.com/Holzhaus/serato-tags | Facts only, no code: GEOB tag layouts (Markers2, BeatGrid, Autotags, Markers_), Vorbis/MP4 wrappers, base64 padding quirk | docs/formats/serato.md, truelib-fmt-serato/src/geob.rs |
| rb-exp (SergioAlexo) | MIT | https://github.com/SergioAlexo/rb-exp | Used as a git dependency pinned at `6be8ef6` (v0.4.1) (`rb_exp::rekordbox`, `rb_exp::sqlcipher` incl. replay of committed `-wal` frames when decrypting for reads); ported facts and small tables: hot cue colour menu (`ColorTableIndex` to RGB, originally baken-export), `djmdCue.Kind` mapping, smart-list property/operator numbers | truelib-fmt-rekordbox `src/db/` |
| baken-export (M-Igashi) | MIT | https://github.com/M-Igashi/baken | Used as a direct dependency (the engine under rb-exp; already in the tree): writes export.pdb/ANLZ. Facts and small tables copied for the reader: DeviceSQL row layouts, PCO2/PCOB layouts, hot cue colour codes | truelib-fmt-rekordbox `src/usb/` |

## Additional fact sources and exceptions (added by the T28 audit, 2026-12-22)

No code was ported from any of these; they are listed so the provenance of tables and layouts is
traceable. "Facts" means names, numbers, byte layouts and units, never code, comments or prose.

| Source | License | URL | What was used | Where |
|---|---|---|---|---|
| pyrekordbox (dylanljones) | MIT | https://github.com/dylanljones/pyrekordbox | Facts only, from its documentation: smart-list property and operator numbers, `djmdContent.FileType` codes, sync bookkeeping columns (`rb_local_usn`, `agentRegistry.localUpdateCount`) | docs/formats/rekordbox.md, truelib-fmt-rekordbox `src/db/smart.rs`, `src/db/write.rs` |
| Deep Symmetry, "rekordbox export analysis" (djl-analysis) | not verified (the organisation's code, crate-digger, is EPL and was not read) | https://djl-analysis.deepsymmetry.org | Facts only, as prose: `export.pdb` page/row layout and ANLZ sections. **Owner: check the licence of the write-up itself** | docs/formats/rekordbox.md, truelib-fmt-rekordbox `src/usb/pdb.rs` |
| Mixxx wiki, "Engine library format" | the Mixxx project is GPL-2+; the wiki's own terms were not checked | https://github.com/mixxxdj/mixxx/wiki/Engine%20library%20format | Facts only: Engine `m.db` tables, blob layouts, key table (a unit test covers the table). **Owner: confirm the wiki text may be used as a source** | docs/formats/engine.md, truelib-fmt-engine `src/blob.rs`, `src/conv.rs` |
| endjine docs (docs.rs) | MPL-2.0 | https://docs.rs/endjine | Published table and column names of `Track`, `Playlist`, `PlaylistEntity`, `PerformanceData` (no code) | docs/formats/engine.md, truelib-fmt-engine `src/db.rs` |
| Denon DJ support, "Engine DJ v3.0: support for third-party database tools" | n/a (vendor documentation) | https://support.denondj.com | Facts only: do not edit the schema, natural keys | docs/formats/engine.md |
| libdjinterop public documentation (LGPL-3 project) | LGPL-3 (code not read) | https://github.com/xsco/libdjinterop | Only as relayed through the T14 task brief (blob layouts, linked-list playlists): facts. **Owner: see the clean-room audit note in STATUS.md** | docs/formats/engine.md |
| Mixxx manual; protobuf encoding specification | GPL-2+ project / CC-BY 4.0 | https://manual.mixxx.org, https://protobuf.dev/programming-guides/encoding | Facts only: settings folder, library chapters, wire format of `BeatGrid-2.0` / `BeatMap-1.0` blobs | docs/formats/mixxx.md, truelib-fmt-mixxx `src/proto.rs` |
| VDJPedia (virtualdj.com wiki) | vendor documentation | https://virtualdj.com/wiki | Facts only: `database.xml` elements and attributes | docs/formats/virtualdj.md |
| gootecks/S4MK3-HID-MIDI-BRIDGE (PR 53 description) | MIT | https://github.com/gootecks/S4MK3-HID-MIDI-BRIDGE | Facts only: copy-then-read-only access pattern for djay's database | docs/formats/djay.md |
| openwave-studio/opendj (issue 579 text only) | GPL-2.0 (repository not read) | https://github.com/openwave-studio/opendj | Issue text only: djay database observations | docs/formats/djay.md |
| XSPF 1.0 specification, M3U/PLS descriptions, Apple iTunes Library XML (plist) | public specifications | https://xspf.org | Format structure | docs/formats/playlists.md |

### Dependencies that need a licence note

- **git dependency**: `rb-exp` (MIT, SergioAlexo) pinned by revision in `truelib-fmt-rekordbox`; the only
  entry allowed by `deny.toml` `[sources] allow-git`. It brings `baken-core` (MIT) and `jpeg-encoder`
  (`(MIT OR Apache-2.0) AND IJG`) transitively.
- **IJG licence**: `jpeg-encoder` is exempted in `deny.toml` (`exceptions`). IJG is a BSD-style licence
  that requires the acknowledgement "this software is based in part on the work of the Independent
  JPEG Group" in documentation that ships with binary distributions. **Owner decision** (pending): keep the
  exception and add that sentence to the release notes / README, or make `baken-core` optional in rb-exp.
- All other crates.io dependencies are covered by `cargo deny check licenses` (permissive licences only).
- The synthetic fixtures under `tests/fixtures/` are generated by `tools/gen-fixtures` (this project's own
  code); they contain no third-party audio.
