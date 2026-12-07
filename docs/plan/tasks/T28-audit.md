# T28: License + safety audit
Wave 3 · Depends on: everything · Size S · Suggested: Sonnet (or Opus for a second opinion)

1. `cargo deny check` (licenses, bans, advisories) clean.
2. Clean-room audit: for each format crate, compare against the GPL/LGPL/EPL projects listed in AGENTS.md for copied code (structure, comments, identifiers, magic tables beyond pure facts). Report suspicious similarity; owner decides.
3. `THIRD_PARTY.md` complete (ported MIT code attributed).
4. Safety review: every writer goes through backup + atomic write; app-running checks present for DB formats; no code path writes outside the target location + backup dir; Serato audio-hash guard covered by a test; dry-run writes nothing (test exists).
5. Fuzz smoke test (`cargo fuzz` optional, or proptest with random bytes) for every binary parser: Serato TLV, Markers2, BeatGrid, Engine blobs, PDB, ANLZ, Mixxx protobuf: no panics.
6. Report in STATUS.md with a go/no-go list for v0.1.
