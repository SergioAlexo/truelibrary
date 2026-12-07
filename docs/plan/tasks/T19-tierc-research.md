# T19: Tier-C apps research spike
Wave 1 · Depends on: T02 · Size M (time-box) · Suggested: Sonnet

## Apps
Cross DJ (Mixvibes), UltraMixer, PCDJ DEX 3, MegaSeg (mac), plus a quick check for any other actively maintained DJ app with >1% share you find (e.g. Beatport DJ/Beatsource DJ web: likely cloud-only → out of scope; document).

## For each app
1. Library location + storage format (XML / SQLite / proprietary binary / cloud).
2. What metadata it stores (cues, loops, grid, BPM, key, playlists) and units.
3. Import/export routes it supports (M3U, iTunes XML, rekordbox XML…) and whether those carry cues.
4. Verdict: **A** full adapter feasible (plain XML/SQLite, understandable), **P** playlist-level only via generic formats, **X** not feasible. Assign format IDs for A-verdict apps (`crossdj`, `ultramixer`, `dex3`, `megaseg`).

## Deliverables
`docs/formats/tier-c.md` with a table + per-app sections and sources; rewrite `docs/plan/tasks/T25-tierc-adapters.md` with one concrete sub-brief per A-verdict app (each sub-brief must be implementable by one agent).
