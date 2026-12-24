# playlists: M3U / M3U8, PLS, XSPF, iTunes / Music XML

Crate `truelib-fmt-playlists` (task T09). Format ids: `m3u` (covers `.m3u` and `.m3u8`), `pls`,
`xspf`, `itunes-xml`. These are the universal fallback: almost every DJ app imports at least one
of them.

## Storage location per OS

| Format | Where it lives | `detect()` |
|---|---|---|
| m3u / pls / xspf | wherever the user saves them (no default) | nothing |
| itunes-xml | Windows: `%USERPROFILE%\Music\iTunes\iTunes Music Library.xml` (also `iTunes Library.xml`); macOS: `~/Music/iTunes/iTunes Music Library.xml`, or a file exported with *File > Library > Export Library...* in Music.app (there is no automatic file any more) | the files above if they exist (existence only, never opened) |

A `Location` may be a single file or a **directory**. Reading a directory reads every playlist
file inside (extension `m3u`/`m3u8`, `pls`, `xspf` according to the format, case-insensitive;
hidden entries starting with `.` are skipped). Sub-directories become folders; directories
without playlists are dropped. Entries are sorted case-insensitively by name (folders before
files of the same name), so reading is deterministic. Writing a directory mirrors the folder
tree with one file per playlist. A corrupt file inside a directory is skipped with a warning in
`library.extras["<id>.read_warnings"]`; a corrupt single file is an error.

## File formats

### M3U / M3U8

Plain text, one entry per line; `#EXTM3U` first, `#EXTINF:<seconds>,<display>` before an entry.
`.m3u8` is UTF-8. `.m3u` has no declared encoding: the reader tries UTF-8 (BOM stripped) and
falls back to Windows-1252.

- Read: `#EXTINF` (seconds -> `file.duration_ms`, display -> artist/title, see below),
  `#EXTART:` (explicit artist, written by TrueLibrary only when needed), `#PLAYLIST:` (playlist
  name), every other `#` line is kept per track in `extras["m3u.directives"]` (array of lines)
  and written back before the entry. Entries are paths (absolute or relative to the playlist's
  directory, `\` or `/`) or `file:` URLs; `http://` entries are skipped with a warning.
- Write: LF line endings, no BOM, `#EXTINF:<round(duration s) or -1>,<artist> - <title>`.
  `#PLAYLIST:<name>` is written when the name differs from the file name. Paths are relative
  to the playlist's directory when the track is on the same drive (otherwise absolute);
  `WriteConfig::absolute_paths` forces absolute. **`.m3u` is written only if the whole file is
  ASCII**; otherwise the file is written as UTF-8 `.m3u8` instead (the report's `files_written`
  names the real file and `notes` explains).

### PLS

INI style: `[playlist]`, `FileN=`, `TitleN=`, `LengthN=` (seconds, -1 unknown),
`NumberOfEntries=`, `Version=2`. Keys are case-insensitive; the reader tolerates missing or
wrong `NumberOfEntries`. `ArtistN=` is a TrueLibrary addition written only when the display
string would not split back into the same artist and title. Other `<name>N` keys go to the
track's `extras["pls.<name>"]`. PLS cannot store a playlist name; it is the file name.

### XSPF

XML (`http://xspf.org/ns/0/`). Read: playlist `title` (= playlist name), `creator`,
`annotation`, `info`, `image`, `date` (-> node extras `xspf.<name>`); per track `location`
(`file:` URL or percent-encoded relative reference), `title`, `creator` (artist), `album`,
`annotation` (comment), `trackNum`, `duration` (ms), and `identifier`, `info`, `image`
(-> `extras["xspf.<name>"]`). `link`, `meta`, `extension` are ignored. Tracks without a usable
`location` (including streams) are skipped with a warning.

### iTunes / Music XML (Apple property list)

Top-level dict: `Major Version`, `Minor Version`, `Application Version`, `Date`, `Features`,
`Show Content Ratings`, `Library Persistent ID`, `Tracks` (dict keyed by Track ID),
`Playlists` (array), `Music Folder`. Reading is best effort for any version; writing refuses
(`UnsupportedVersion`) an existing file whose `Major Version` is not 1.

## Fields -> model mapping

M3U / PLS / XSPF carry only what is listed; the model fields not mentioned stay empty (they can
be filled from the audio files, see below).

| Model field | M3U | PLS | XSPF | iTunes key |
|---|---|---|---|---|
| `tags.title` / `tags.artist` | EXTINF display | `TitleN` (+`ArtistN`) | `title` / `creator` | `Name` / `Artist` |
| `tags.album` | | | `album` | `Album` |
| `tags.comment` | | | `annotation` | `Comments` |
| `tags.track_no` | | | `trackNum` | `Track Number` |
| `tags.album_artist`, `composer`, `grouping`, `genre`, `year`, `disc_no` | | | | `Album Artist`, `Composer`, `Grouping`, `Genre`, `Year`, `Disc Number` |
| `file.duration_ms` | EXTINF seconds | `LengthN` seconds | `duration` ms | `Total Time` ms |
| `file.size`, `bitrate`, `sample_rate`, `mtime` | | | | `Size`, `Bit Rate`, `Sample Rate`, `Date Modified` |
| `bpm` | | | | `BPM` (integer; fractions are rounded and reported as a loss) |
| `rating` (0..5 stars) | | | | `Rating` 0..100, 20 per star (read: `(r+10)/20`) |
| `play_count`, `last_played` | | | | `Play Count`, `Play Date UTC` |
| `date_added` | | | | `Date Added` |
| `location` | entry line | `FileN` | `location` | `Location` (`file://localhost/...`, `truelib_paths::itunes`) |
| `source_ids["itunes-xml"]` | | | | `Persistent ID` (16 hex digits) |
| playlist name | `#PLAYLIST` / file name | file name | `title` | `Name` |
| folders | directories | directories | directories | `Folder` + `Parent Persistent ID` |
| playlist `source_ids["itunes-xml"]` | | | | `Playlist Persistent ID` |
| smart playlists | n/a | n/a | n/a | read as `Node::Smart` (materialized entries, `Smart Info|Smart Criteria` base64 in `rules.native` as `"<info>|<criteria>"`); written back natively only for itunes-xml itself, otherwise materialized |

Everything else in an iTunes track/playlist/header dict goes to `extras["itunes-xml.<Key>"]`
(JSON; dates as `{"$date": ...}`, data as `{"$data": ...}`), including `Track ID` and
`Playlist ID`, and is written back by `Create` (so an iTunes -> iTunes copy keeps `Kind`,
`Track Type`, `Rating Computed`, ...). The master list (`Master`) and the built-in lists
(`Distinguished Kind`) are not read; `Create` writes a fresh master list `Library`.

### Display string `<artist> - <title>`

EXTINF and PLS titles have one text field. Reading splits at the first `" - "`. The writers
check that the string they are about to write splits back into exactly the stored artist and
title; if not (a title containing `" - "` and no artist, an artist containing `" - "`, ...)
they add the explicit artist (`#EXTART:` / `ArtistN=`), which TrueLibrary's reader prefers.

### Audio tags (`ReadOptions::read_audio_tags`)

For tracks whose file exists, empty fields are filled: probe via `truelib_timing::probe`
(codec, sample rate, channels, bitrate, duration, which replaces EXTINF's rounded seconds) and
tags via `lofty` (title, artist, album, genre, comment, year, track/disc number, BPM from
`BPM`/`TBPM`/`tmpo`, key from `INITIALKEY`/`TKEY`). Tags never overwrite what the playlist
already says. Without the option only the codec guessed from the extension is set.

## Units / timing

No positions are stored by any of these formats, so there is no timing frame (`Gapless`).
Durations: M3U/PLS whole seconds, XSPF and iTunes milliseconds, on the gapless timeline when
filled from the audio probe.

## Writing

- `Create` and `Upsert` are supported; `Replace` is refused. Output is deterministic (stable
  order; iTunes `Date` is the library's `source.read_at`, else the Unix epoch).
- **Directory targets** (m3u/pls/xspf): one file per playlist; file names are sanitised
  (`<>:"/\|?*` and control characters -> `_`, surrounding spaces and trailing dots removed,
  reserved Windows names prefixed with `_`, at most 100 bytes) and made unique
  case-insensitively with ` (2)`, ... A changed name is reported as `NameTruncated`, except where
  the file stores the real name (M3U `#PLAYLIST`, XSPF `title`). `Create` and `Upsert` behave
  the same: playlist files are (over)written, nothing else in the directory is touched, nothing
  is deleted. Folders without playlists cannot be stored (reported as
  `FieldUnsupported("empty folder")`). A library with tracks but no playlists is written as a
  playlist named `Library`.
- **Single-file targets**: one playlist. A library with several playlists is **refused** with
  an error (nothing is written; merging would silently change the library and could not be
  verified: write to a directory instead); with none,
  all tracks are written. The target path is used as given (an `.m3u` may become `.m3u8`).
- Tracks that belong to no playlist cannot be stored in playlist files; one aggregated
  `TrackSkipped("in no playlist")` loss names the count. Smart playlists are written as plain
  lists (`SmartPlaylistMaterialized`). Tracks whose path is not absolute are skipped.
- **iTunes `Create`** writes the complete property list: header keys, `Tracks` (new Track IDs
  from the `Track ID` extra when free, else sequential), a master `Library` list, folders and
  playlists (`Parent Persistent ID`, `Folder`), `Music Folder` = common parent of all tracks.
  Persistent IDs are `SHA-256(canonical path key)[0..8]` in upper-case hex (stable), playlists
  use a hash of parent, name and position unless the model carries a valid `source_ids`.
- **iTunes `Upsert`** parses the existing file and keeps every key, track and playlist it does
  not touch (unknown header keys, extra track/playlist keys, tracks and playlists not in the
  source). Tracks are matched by canonical path (`match_key`); matched tracks only get the keys
  the model has a value for (so `Persistent ID`, `Kind`, ... stay), new tracks are appended
  with a free Track ID (and added to an existing master list). Playlists are matched by
  (parent, name, folder?) and only their `Playlist Items` are replaced.

## Quirks

- Directory order is alphabetical, not the model's order, and `Upsert` into a directory never
  removes files for playlists that no longer exist.
- The proptest round trip therefore normalises libraries for the three file formats: tracks in
  no playlist are dropped, empty folders removed, names trimmed and made case-insensitively
  unique, nodes sorted like a directory listing. For iTunes only BPM is rounded.
- `JSON` extras are key-sorted, so key order of an unknown dict-valued iTunes key is not
  preserved by an iTunes -> model -> iTunes copy (content is).
- iTunes XML stores `BPM` as an integer and no musical key.
- `.m3u` with a legacy code page is decoded as Windows-1252 only when it is not valid UTF-8.
- `Rating` of an album-computed rating (`Album Rating`) is not used.

## Unknowns

- No real iTunes/Music export was available: the `itunes-xml` fixture is synthetic
  (`tests/fixtures/synthetic/itunes-xml/`). Real exports (HUMAN H2) may carry keys or escaping
  we have not seen (e.g. `&#38;`, which the reader handles, versus `&amp;`, which we write).
  Whether Music.app on macOS 15+ still names `Location` as `file://localhost/...` is unverified.
- How rekordbox, djay and Traktor treat our extra `#EXTART:` / `ArtistN=` lines and
  `#PLAYLIST:` is untested (they should ignore unknown comment lines / keys).
- Whether Serato, VirtualDJ or Engine DJ resolve relative M3U entries against the playlist file
  (most do); use `absolute_paths` if an app does not.

## Sources consulted

Public specifications and format descriptions only; no code was copied or translated.

- XSPF 1.0 specification (xspf.org).
- Wikipedia articles on M3U, PLS and Extended M3U (`#EXTINF`, `#EXTM3U`, `#PLAYLIST`,
  `#EXTART` usage by players such as VLC).
- Apple's property list DTD (`PropertyList-1.0.dtd`) and Apple's plist documentation;
  community write-ups of the iTunes Music Library.xml structure (Tracks dict, Playlists array,
  `Parent Persistent ID`, `Folder`, `Master`, `Distinguished Kind`, `Smart Info`, `Rating` in
  steps of 20).
- Own synthetic fixtures from T03 (`tests/fixtures/synthetic/{m3u,pls,xspf,itunes-xml}`).
