# T17: djay Pro research spike
Wave 1 · Depends on: T02 · Size M (time-box: 1 agent session) · Suggested: Sonnet, high effort

## Goal
Decide how TrueLibrary can read and write djay Pro (Algoriddim) libraries, and document it. Output is a decision document, a prototype reader if feasible, and a brief for T23.

## Questions to answer (write answers in `docs/formats/djay.md`)
1. Where is the library on Windows (Microsoft Store/MSIX package path under `%LOCALAPPDATA%\Packages\…\LocalState` vs classic install) and macOS (`~/Music/djay/djay Media Library.djayMediaLibrary/`)? Which files (`MediaLibrary.db`, `-wal`, artwork…)?
2. Storage engine: community reports say YapDatabase (SQLite with `database2` table: collection, key, data BLOB, metadata BLOB). Confirm from public sources and from any fixture the owner provides (HUMAN H2). What serialization do the BLOBs use (NSKeyedArchiver/bplist, a custom "TSAF" binary, protobuf…)? Which collections hold tracks, locations, cue points, beatgrids/BPM, key, playlists?
3. Can we **read** cues/BPM/key/grid/playlists reliably? Prototype a reader in `crates/formats/truelib-fmt-djay` for whatever is decodable, returning partial data plus losses.
4. Can we **write** safely? Writing an undocumented binary store risks corrupting the user's library. Assess: (a) direct write, (b) the official import routes: djay Pro can integrate rekordbox, Serato, Traktor, Engine and iTunes/Music libraries (check current docs for which, and what metadata it imports: cues? grids?). If (b) carries cues, the djay **writer** = "write the best-supported import format and tell the user to enable that library in djay". Implement that as format ID `djay` with `write` delegating to the chosen writer and a clear message.
5. Licensing: list every source consulted; no code from unlicensed repos.

## Deliverables
- `docs/formats/djay.md` with findings, evidence and confidence level per claim.
- Prototype reader (behind feature `djay-experimental`) if feasible, with tests on whatever samples exist (synthetic YapDatabase built in the test if you understand the format).
- `docs/plan/tasks/T23-djay-adapter.md` rewritten with a concrete implementation brief (replace the placeholder).
