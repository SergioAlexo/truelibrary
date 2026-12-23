# T25: Tier-C adapters
Wave 2 · Depends on: T19 (done), H2 fixture for DEX 3 · Rewritten by T19. Research: `docs/formats/misc.md`.

T19 found only one candidate. Cross DJ, UltraMixer and MegaSeg are **P** (no adapter; the user
imports `rekordbox-xml` / `m3u` / `itunes-xml`), so they have no sub-brief. If the owner later
supplies library samples for them (H2), file a new brief.

## T25a: PCDJ DEX 3 adapter (format ID `dex3`), one agent
Precondition: owner supplied the `DATABASE` folder fixture (H2). **If no fixture exists, do
not start**; write a hand-off saying so.

Scope: crate `crates/formats/truelib-fmt-misc` (module `dex3`), `formats()` returns `dex3`.
1. Document the real XML in `docs/formats/misc.md` (file names, locations Windows/macOS,
   element/attribute names, units for cue positions and BPM, key format, playlists/lists, how
   paths are stored). Mark confidence per field.
2. Reader: tracks (tags, BPM, key, rating), cues (up to 5 hot cues), playlists/user lists.
   Unknown elements/attributes go to `extras` (`dex3.*`).
3. Writer: Create plus Upsert preserving unknown XML (house style: order-preserving DOM like
   `truelib-fmt-virtualdj`). Refuse unknown versions. Never write to a live library in tests.
4. Tests per AGENTS.md: insta fixture snapshot, round trip, proptest, upsert preservation.
5. Capabilities honest (hot cues max 5, grid none unless proven).
Downgrade rule: if the sample shows an opaque or encrypted structure, report **P** and stop.
