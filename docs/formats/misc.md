# Tier-C apps (misc): Cross DJ, UltraMixer, PCDJ DEX 3, MegaSeg, others

Research spike T19 (2026-12-22). Desk research only, from public pages. Nothing was checked
against a real library (none available; see "Fixtures wanted"). Confidence tags: **[H]** several
sources, **[M]** one good source, **[L]** inference or old/conflicting reports.

**Headline: public documentation about the on-disk libraries of these apps is very thin.**
Only PCDJ DEX 3 documents (in one sentence) that its database is XML. For the other three,
no source states the storage engine or path, so an adapter cannot be specified without a
real library sample (HUMAN H2). Verdicts below reflect that.

## Verdict table

| App | Format ID | Library storage | Cues/grid stored | Import/export routes | Verdict |
|---|---|---|---|---|---|
| Cross DJ (Mixvibes) | `crossdj` (reserved, unused) | unknown, unpublished [L] | hot cues, loops, grid (it imports them from other apps) [M] | imports rekordbox, Traktor, VirtualDJ, iTunes libraries incl. grid/hot cues/loops [M]; syncs with rekordbox | **P** (write a rekordbox XML / M3U; Cross reads it) |
| UltraMixer | `ultramixer` (reserved, unused) | "FileArchive", engine unknown [L] | up to 6 cue points (known from BPM Studio import) [M] | M3U import/export (UTF-8), iTunes/Music library XML, BPM Studio FileArchive, whole-library export (db + files) | **P** |
| PCDJ DEX 3 / DEX 3 RE | `dex3` | `DATABASE` folder in Documents (Windows) / "Docs" (macOS): one XML database file + `favorites.xml` + column settings [M] | cue points, waveforms, history, user lists in the XML [M]; 5 cue/hot-cue points [M] | iTunes library import; folder import; XML database | **A-provisional**: plain XML, but schema unseen. Needs H2 fixture before T25 can start |
| MegaSeg (macOS) | `megaseg` (reserved, unused) | own "Library Database" (format unpublished); reads Music.app/iTunes library and playlists directly [M] | unknown | Music.app / iTunes playlists | **P** (via `itunes-xml` / m3u) |
| Beatport DJ / Beatsource DJ, other streaming-only apps | none | cloud accounts; no local library | n/a | n/a | **X**, out of scope |

Verdict key: **A** full adapter feasible, **P** playlist-level only via generic formats
(`m3u`, `pls`, `xspf`, `itunes-xml`, `rekordbox-xml`), **X** not feasible.

Only IDs actually adopted: **`dex3`**. The others are reserved so nobody invents a different
string; do not register them in `formats()` until an adapter exists.

## Per-app notes

### Cross DJ (Mixvibes)
- Storage: no public statement of path or engine. Treat as unknown [L].
- Cross's marketing and press say it imports libraries from rekordbox and other apps
  (Traktor, VirtualDJ) including beat grid and hot cues, and iTunes collections/playlists [M].
  Traktor playlists can be read through "Open > Third Party Database" (user report, old) [L].
- Cross's rekordbox sync (2013) maps each Cross hot cue to a rekordbox memory point and hot
  cues 1-3 to hot cues A-C [M]. Useful as a quirk if round-tripping through rekordbox XML.
- Route for TrueLibrary: write `rekordbox-xml` (carries cues/grid) and let the user import it
  in Cross; or `m3u` for playlists only. No new crate code needed. Verdict **P**.

### UltraMixer
- Storage: "FileArchive" holds imported titles, playlists, wishlist, waitlist. Engine/path not
  documented in anything found [L].
- Import: BPM Studio FileArchive (up to 6 cue points + playlists), iTunes library XML (set path
  under Settings > FileArchive, "Add iTunes Playlist"); Music.app via File > Library > Export
  Library (must re-export for new songs) [M]. M3U import and export, UTF-8, relative paths
  handled in newer builds [M]. Whole-library export/import (database + music files) since 5.1 [L].
- Route: `m3u` / `itunes-xml` from T09. Cues cannot be carried by those. Verdict **P**.

### PCDJ DEX 3 / DEX 3 RE
- PCDJ's own backup article: a `DATABASE` folder in Documents (Windows) or Docs (macOS) holds
  the database XML (user lists and database list, history, cue point and waveform data, search
  cache), `favorites.xml`, and column settings [M].
- Another PCDJ tip describes importing the database into Excel, which suggests the XML is
  regular and tabular [L].
- DEX 3 RE advertises iTunes library import and 5 CUE/hot-CUE points [M].
- Unknown: element/attribute names, cue time units, grid representation, key format, file name
  and size scaling, whether a file for a large library is a single file.
- Verdict **A-provisional**: feasible if the sample confirms plain XML with cues, otherwise
  downgrade to **P**. Format ID `dex3`. Brief in `docs/plan/tasks/T25-tierc-adapters.md`.

### MegaSeg (macOS)
- Reads the Music.app/iTunes library and playlists directly (App Store text) [M]. Own
  "Library Database" exists (old readme heading) but no layout is public [L].
- Route: `itunes-xml` for playlists. Verdict **P**.

### Other apps checked
- Mixxx, djay, Engine, VirtualDJ, DJUCED, Serato, Traktor, rekordbox: already in other tasks.
- Beatport DJ / Beatsource DJ (and similar streaming-first apps): cloud-only libraries, **X**.
- Market share (Digital DJ Tips census 2026, reader survey, not representative): rekordbox 34%,
  Serato 27%, VirtualDJ ~17%. No source gave Cross, UltraMixer, DEX or MegaSeg a number; none
  was shown to exceed the 1% bar, so no further app was added.

## Fixtures wanted (HUMAN H2)
1. DEX 3: the whole `DATABASE` folder from a small library (10 tracks, with cues, a few
   playlists, history), Windows and macOS if possible.
2. Cross DJ, UltraMixer, MegaSeg: the library folder/file and a note of the app version, to
   learn the storage engine (if it is SQLite, `.schema` output suffices).
Reading these is outside the agent's remit; the owner supplies copies.

## Storage location per OS
See per-app sections; only DEX 3 is documented.

## File format
Only DEX 3 is documented (XML). See above.

## Fields → model mapping
Not yet possible; wait for fixtures (T25 DEX 3 brief covers it).

## Units/timing
Unknown for all four.

## Quirks
Cross DJ hot cue -> rekordbox memory point mapping (above).

## Unknowns
Everything not tagged [H]/[M] above; in particular all storage engines except DEX 3's XML.

## Sources consulted
Public pages only; no code read or copied.
- PCDJ, DEX 3 database backup and restore article (pcdj.com)
- PCDJ, DEX 3 RE product page, importing DEX 3 database into Excel tip
- UltraMixer help pages (ultramixer.com) on import/export and changelogs (Softpedia)
- DJ TechTools / ask.audio articles on Cross DJ 2.6 rekordbox sync (2013); Cross DJ 4 listings
- Mac App Store listing and Softpedia changelog for MegaSeg DJ
- Digital DJ Tips 2026 census articles
