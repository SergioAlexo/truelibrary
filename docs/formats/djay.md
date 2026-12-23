# djay Pro (Algoriddim)

Format ID `djay`. Research spike T17 (2026-12-09). Confidence tags: **[H]** several
independent sources or verified by a byte-exact round trip upstream, **[M]** one good source,
**[L]** inference or conflicting reports. Nothing here was checked against a real djay
library (none was available to the agent; see "Fixtures wanted").

## Decision

| Direction | Route | Status |
|---|---|---|
| Write | Write a **rekordbox XML** file (delegating to `rekordbox-xml`) and let the user add it in djay: sidebar, External apps, rekordbox, Configure. djay's own database is never written. | implemented (needs T10 merged) |
| Read | Experimental read-only reader for `MediaLibrary.db` (TSAF blobs). Feature `djay-experimental`. | prototype, synthetic tests only |
| Direct write | **Not recommended.** See "Why not write MediaLibrary.db". | rejected for v1 |

## Storage location per OS

| OS | Path | Conf. |
|---|---|---|
| macOS (djay Pro 3/4/5/6, "djay Pro AI") | `~/Music/djay/djay Media Library.djayMediaLibrary/MediaLibrary.db` (+ `-wal`, `-shm` while running) | H |
| macOS (djay Pro 2) | `~/Music/djay Pro 2/djay Media Library.djayMediaLibrary/MediaLibrary.db`; blobs are NSKeyedArchiver plists, not TSAF | M |
| Windows (current Store app, package `59BEBC1A.djay_e3tqh12mt5rj6`) | `%USERPROFILE%\Music\djay\djay Media Library\MediaLibrary.db` (official help says `%HOMEPATH%\Music\djay`) | M |
| Windows, per-track analysis | `%LOCALAPPDATA%\Packages\59BEBC1A.djay_e3tqh12mt5rj6\LocalCache\Local\Algoriddim\djay\Metadata\<2 hex>\<titleID>.djayMetadata` | M |
| macOS, per-track analysis | `~/Library/Group Containers/VJXTL73S8G.com.algoriddim.userdata/Library/Application Support/Algoriddim/` | M (official help) |
| Legacy djay Pro 1 / old Windows | `djay Preset Library.plist` + `Metadata/` under `.../Algoriddim` | M, out of scope |

Other files in `~/Music/djay/`: `Backups/YYYY-MM-DD/...` (daily DB backup), MIDI mappings,
recordings, samples. The Windows build is a Microsoft Store (MSIX/UWP) app, but the media
library lives in the normal Music folder, **not** under `LocalState`; only analysis caches
and preferences live in the package folder. The library location is not user-configurable [M].

## File format

### Container: YapDatabase on SQLite [H]

One table `database2(rowid INTEGER PRIMARY KEY, collection CHAR NOT NULL, key CHAR NOT NULL,
data BLOB, metadata BLOB)`; `(collection, key)` is unique; `metadata` is NULL in practice.
Other tables are YapDatabase extension bookkeeping: secondary indexes, `view_*` tables (the
playlist views are `view_mediaItemPlaylistView_page`/`_map`), `fts_*`, `yap2`,
`relationship_*`. The DB runs in WAL mode while djay is open.

### Blob serialization: TSAF [H for the layout, M for field semantics]

djay Pro 5.x writes a proprietary typed object archive, magic `TSAF`, version `3.3`.
Djay Pro 2 used NSKeyedArchiver binary plists (`bplist00`). The `databaseInfo` collection
(`modelVersion`, `formatVersion`, `platform`) is also a keyed-archive plist even in current
versions, so a reader must accept both. Layout, as implemented in `src/tsaf.rs`:

```
"TSAF" | u16 3 | u16 3 | u64 container_count | u32 string_count      (20 bytes, LE)
value
```

Tags: `00` end-of-object, `02 idx` container back-ref, `05 idx` string back-ref, `08 utf8 00`
inline string (interned), `0A/0B/0C` arrays, `19` ordered set, `1A` set (u32 count, 4-aligned),
`0D`/`0E` true/false, `0F` u8 int, `10` u16 int (2-aligned), `11` u32 int (4-aligned), `13` f32
(4-aligned), `15` data (u32 len, 4-aligned, padded to 4), `21` URL (string token + `00`),
`2B` object (class-name string token, then value-then-name pairs, `00`), `2D` = int 1,
`2E` = int 0, `30` f64 (8-aligned, NSDate = CFAbsoluteTime seconds since 2001-01-01).
Alignment is relative to the start of the blob. `container_count` counts objects, arrays/sets,
data and `30` doubles in the order they finish (children first). One public write-up lists
`14` as an 8-byte double on Windows 5.6.4 [L]; the macOS-validated codec has no `14`. The
codec accepts it as an 8-aligned f64 and does not count it as a container.
Needs a Windows fixture.

### Collections [M-H]

| Collection | Class | Contents |
|---|---|---|
| `mediaItemTitleIDs` | `ADCMediaItemTitleID` | `uuid` (titleID, 32 hex), `title`, `artist`, `album`, `duration` (seconds) |
| `mediaItemAnalyzedData` | `ADCMediaItemAnalyzedData` | `bpm` (F32, integer-valued in practice), `keySignatureIndex`, `isStraightGrid` |
| `mediaItemUserData` | `ADCMediaItemUserData` | `cuePoints` (array of `ADCCuePoint`), `beatGridEdits` (`ADCBeatGridEdits`), `playCount`, `colorIndex`, `automixStartPoint/EndPoint`, `manualGain`, `userChangedCloudKeys`, `titleIDs`, `audioAlignmentFingerprint`-style `timestampIdentifier` object |
| `localMediaItemLocations` | `ADCMediaItemLocation` | `sourceURIs` (set of `file://` URLs, or a macOS bookmark) |
| `globalMediaItemLocations` | `ADCMediaItemLocation` | streaming URIs (`beatport:track:ID`, `soundcloud:tracks:ID`, `spotify:track:ID`), `isrc`, `type` |
| `mediaItems` | | `addedDate`, `modifiedDate` (CFAbsoluteTime) [L] |
| `mediaItemPlaylists` | `ADCMediaItemPlaylist` | `uuid`, `name`, `type`; root key `mediaItemPlaylist-root` with name `Playlists`. Member/child field names **unknown** [L] |
| `historySessions`, `historySessionItems`, `queues`, `contentPacks`, `contentPackMediaItems` | | play history, queue, Looper packs; not library data |

All per-track collections share one key, the titleID. Phantom location rows without a title
row exist and must not be treated as tracks on their own.

## Fields to model mapping

| Native | Type / unit | Model | Notes |
|---|---|---|---|
| `ADCMediaItemTitleID.title/artist/album` | string | `tags.*` | |
| `.duration` | seconds | `file.duration_ms` | |
| `sourceURIs` (`file://...`) | URL; Windows uses `file:///D:%5CMusic%5Cx.mp3` | `location` | percent-decoded; backslashes are encoded |
| streaming URIs | string | `extras["djay.source_uris"]` | skipped on write |
| `ADCMediaItemAnalyzedData.bpm` | BPM | `bpm` | integer-valued; the real grid is in `.djayMetadata` |
| `keySignatureIndex` | 0..23 | `extras["djay.key_signature_index"]` | **mapping unknown** [L]. Public guess "12 semitones x major/minor"; one data point (G minor reported as index 23 in `.djayMetadata.keyIndex`) contradicts the obvious layouts. Do not map without a fixture. |
| `ADCCuePoint.time` / `endTime` | **F32 seconds**, `endTime = -1` means no end | `Cue.start` / `end` (x1000) | F32 has about 60 us resolution at 10 min: within the 1 ms tolerance |
| `ADCCuePoint.number` | 1..8 = pads A..H (`2D` marker is 1); 0 = track start point, dropped by djay on load | `Cue.slot = number - 1` | non-pad numbers go to `extras["djay.non_pad_cue_points"]` |
| cue with `endTime` set | plays as loop when enabled on its pad | `CueKind::Loop` | `loopRegions` (djay Pro 2) may hold saved loops: unconfirmed |
| `ADCCuePoint.comment` | string | `Cue.name` | |
| `ADCCuePoint.colorIndex`, `ADCMediaItemUserData.colorIndex` | int | extras | palette unknown ("best guess" upstream) |
| `playCount` | int or marker | `play_count` | |
| `rating` | int | `rating` if 0..=5, always in `extras["djay.rating"]` | djay Pro 2 only seen; unconfirmed in 5.x |
| `beatGridEdits.firstDownbeatPosition` | F32 seconds | `grid` = constant grid at `bpm` | djay renders `anchor + k * 60 / bpm` [M]. Only present after a manual grid edit |
| `.djayMetadata` `deepBeatTrackerInfo` | bplist: `compressedBeats` = zlib, big-endian f32 beat times in seconds; `bpm`, `straightGrid`, `firstDownBeatIndex` | `grid` (variable) | not read yet; blocked on a real fixture (see "Status of T23") |
| `mediaItems.addedDate` | CFAbsoluteTime | `date_added` | [L] |

## Units/timing

Cue and grid positions are seconds relative to the file as djay decodes it. djay decodes MP3
with Apple/Qt decoders; whether the encoder delay is skipped is **unverified**. Public
reports of rekordbox-XML cues landing "slightly off" for MP3 in djay 5.4/5.5 suggest this
matters [M]. The adapter uses the `djay` entries of `timing.toml` (all `Gapless` until T26
calibrates them with click tracks); the reader converts cue and grid seconds through
`truelib_timing` with a probe of the audio file (files that are missing keep their stored
seconds and are counted in one `djay.read_warnings` entry). Per-track audio alignment fingerprints (`ADCAudioAlignmentFingerprint`, 2 percent of
records) let djay translate cue times between copies of a song; edited cue times on a track
that has one are risky.

## Official import routes (write path evidence)

- djay Pro 5.3/5.4 (Mac and Windows) added **External apps**: reads playlists, cue points
  and loops from rekordbox, Serato DJ and Traktor Pro libraries into the djay media library
  [M: App Store text, Digital DJ Tips, gearnews, help page "adding external apps"].
- Beat grids are not listed as imported; djay runs its own analysis [M]. Colours, ratings,
  memory cues and folders are not mentioned [L].
- Whether the rekordbox side reads the XML export or the rekordbox database is **not stated**
  in public docs. Users report importing "Rekordbox XML" in 2025-26 with cues slightly offset
  and some unexpected extra markers; engineering had not responded as of 2026-01 [M].
- Engine, VirtualDJ and iTunes/Music XML: iTunes/Music library access is documented for
  djay; Engine/VirtualDJ import is not documented. A separate community converter (DJ
  Conversion Utility) writes cues straight into djay's DB.
- djay can also create a rekordbox **OneLibrary** USB export (new in 2026), which is outside
  this task.

Chosen route: rekordbox XML, because it carries cues, loops and playlists, is already a
tier-A writer, and requires zero writes to djay's files. Capabilities are claimed
conservatively: 8 hot cues, pad loops sharing the slots, cue names, no memory cues, no
colours, no grid, no ratings, no folders (flattened). Raise them after HUMAN H4.

## Why not write MediaLibrary.db

An open-source tool (autohotcue, MIT) does it for hot cues and manual grid anchors, and
documents the dangers:
- djay must be fully quit; a running djay holds WAL state and re-saves records.
- Two real corruptions: editing `cuePoints` shifted a container back-reference
  (`timestampIdentifier` pointing at the audio-alignment fingerprint), and djay crashed with
  `-[ADCBeatGridEdits fingerprintFloatsArray]: unrecognized selector`, then re-saved a broken
  record permanently. Back-references count containers by finish order and must be recomputed
  on every edit.
- iCloud: direct writes bypass djay's sync; `userChangedCloudKeys` is set but externally
  written cues may be overwritten by a later pull (a forum report says CloudKit overwrote
  external changes immediately).
- Adding **new tracks** (title, location, analysis, user data, playlist view tables, YapDatabase
  secondary indexes) is untested by anyone publicly. Edits to existing tracks are the only
  demonstrated case.
- Algoriddim may change the schema at any time (5.x already differs from 2.x).

If T23 ever adds direct write it must be: experimental flag, djay closed, backup of db+wal+shm,
existing tracks only, byte-exact re-serialisation guard, recompute back-references, only the
cuePoints/beatGridEdits fields, and refuse records containing unknown object classes.

## Prototype status (crate `truelib-fmt-djay`)

- `tsaf` (always built): parser and serializer, strict count checks, never panics on bad
  input (proptest mutation test), `serialize(parse(b)) == b` for everything it builds.
  **Not yet validated against real blobs**; the upstream author reports byte-exact
  round trips over 38,385 real blobs for the same layout.
- `reader` (feature `djay-experimental`): copies `MediaLibrary.db` + `-wal` + `-shm` to a temp
  dir and reads the copy; reads tracks, locations, BPM, cues/loops, play count, constant
  grid from `beatGridEdits`, playlists (heuristic structure), `addedDate`. Skips and
  reports unreadable records in `extras["djay.read_warnings"]`. Tests use a synthetic DB built
  by the test from the serializer, so they prove self-consistency, not fidelity.
- Writer: delegates to `rekordbox-xml`; refuses any target inside djay's own library (a
  `*.djayMediaLibrary` or `djay Media Library` path component, `MediaLibrary.db` and its
  `-wal`/`-shm` sidecars, `*.djayMetadata`, or a folder that already contains a
  `MediaLibrary.db`), anything not ending in `.xml`, and every mode except `create`.
  Beat grids are stripped before writing (djay does not import them) and reported as
  `FieldUnsupported("grid")`. The report's `notes` carry `IMPORT_INSTRUCTIONS` and a timing
  caveat instead of the rekordbox import text.
- Paths: `file://` URIs go through `truelib_paths::file_url::decode`; the Windows form with
  percent-encoded backslashes (`file:///D:%5CMusic%5Ca.mp3`) is normalised to `/` first.

## Status of T23 (no real djay library available yet)

Done without a real fixture:
- Writer finished, tested through `rekordbox-xml` (round trip under djay's capabilities,
  hot cues <= 8, pad loops, flattened playlists in order with duplicates, no grid, XML output
  snapshot, refusal tests, dry run, empty library, 600-character names, proptest through
  `truelib_transform::fit`).
- Local URL decoder replaced by `truelib_paths`; reader positions go through `truelib_timing`.

Blocked on a real djay library (HUMAN H2) or the H4 check, deliberately **not** guessed:
- Reader stays behind `djay-experimental`; `Capabilities.read` is true only with it.
- Playlist member/child field names (heuristic in `reader::read_playlists` stays).
- `keySignatureIndex` to `Key` table, `colorIndex` palette, loop storage (`endTime` vs
  `loopRegions`), the `0x14` tag on Windows, `databaseInfo` app version.
- `.djayMetadata` beat grid (needs the `plist` crate and a sample; the current constant grid
  from `beatGridEdits` is an approximation).
- Byte-exact test over real blobs, real-fixture snapshot.
- Capabilities beyond cues, pad loops and names (memory cues, colours, ratings, folders):
  H4. The `djay` timing frame: T26.
- Direct DB write: out of scope unless the owner asks.

H4 check for the owner: `truelib convert --from rekordbox-db --to djay=~/Music/truelib-for-djay.xml`,
then the steps in `IMPORT_INSTRUCTIONS`, then compare: cue positions on one MP3 and one FLAC,
pad loops, playlist order, names.

## Quirks

- Titles may be missing in `historySessionItems` for untagged files; use the file name.
- Unicode paths on macOS: djay stores NFD or NFC depending on the file system; compare NFC
  (truelib-paths).
- Same track can have both local and streaming location rows.
- Cue number 0 is not a pad. Pads are counted from 1.
- `bpm` is stored integer-valued; half/double-time analysis is common (djay shows 80 for a
  160 lattice).
- djay writes a daily backup of the DB; do not confuse `Backups/` copies with the live DB.

## Unknowns / fixtures wanted (HUMAN H2)

1. A small real library from djay Pro 5.x on **macOS** and on **Windows** (about 5 tracks:
   one MP3 with hot cues A..H, one pad loop, a manual grid edit, a streaming track, a
   2-level playlist tree, ratings and colours set, known musical key per track written in
   the notes). Needed to confirm the playlist field names, `keySignatureIndex` mapping,
   `colorIndex` palette, loop storage, the `0x14` tag and the Windows `file:` URL form.
2. The same tracks exported to rekordbox XML and imported through External apps, with
   screenshots of cue positions (H4) to decide the timing frame and what survives.
3. `.djayMetadata` sample for one track (grid).
4. Does External apps read rekordbox XML or master.db? Test by pointing it at an XML.

## Sources consulted

Facts only; no code copied. Licences as reported by the GitHub API on 2026-12-08.

- dip-proto/djay-pro-autohotcue (MIT): `tsaf.py` module documentation, `djaydb.py`, README,
  `docs/audio-alignment-fingerprint.md`, `docs/grid-lock-spec.md`. TSAF layout, cue and grid
  record shapes, corruption incidents.
- chrisle/djay-connect (MIT): `docs/FORMAT.md`. Collections, Windows paths, `.djayMetadata`
  structure, source URI forms.
- parabolala/djtools (Apache-2.0): `djay/explorer.py` and `models.py` read via a summary
  (djay Pro 2 collections and field names). `tests/fixtures/djay/schema.sql`.
- openwave-studio/opendj issue 579 (issue text only; the repository is GPL-2.0 and its code
  was not read), gootecks/S4MK3-HID-MIDI-BRIDGE PR 53 description (MIT; copy-then-read-only
  pattern, playlist view tables).
- Algoriddim help: "How to find your djay data and move it to a new device"
  (help.algoriddim.com/topic/using-djay/where-does-djay-store-data), "adding external apps",
  "What to do if djay reports an error with the djay Media Library database".
- Algoriddim community threads: "Djay Database and Cue Point feedback from MixMasterG",
  "Rekordbox XML Import: Cue Points Slightly Off and Unexpected Markers in djay",
  "Transferring playlists w/cue points from Rekordbox to Djay Pro".
- Digital DJ Tips, "Djay Pro Gets Pioneer DDJ-FLX10 Support & External Apps Feature"; gearnews
  review of djay Pro 5.
- Not read: xsaardo/Djay-Pro-2-Export-Tools (no licence), any GPL/LGPL code.
