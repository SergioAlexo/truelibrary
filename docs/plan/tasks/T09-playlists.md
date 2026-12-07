# T09: Generic playlist formats (M3U, M3U8, PLS, XSPF, iTunes/Music XML)
Wave 1 · Depends on: T02 · Size S · Suggested: Sonnet · Read `_FORMAT_COMMON.md`

## Formats / IDs
`m3u` (+ `.m3u8` UTF-8, `#EXTM3U` / `#EXTINF:<secs>,<artist> - <title>`), `pls` (`[playlist] FileN= TitleN= LengthN= NumberOfEntries= Version=2`), `xspf` (XML, `file:///` URIs), `itunes-xml` (Apple plist "iTunes Music Library.xml" / Music app export: `Tracks` dict keyed by Track ID, `Playlists` array with `Playlist Items`, `Folder` + `Parent Persistent ID` for folders, `Location` file://localhost URLs, `BPM`, `Rating` 0–100 step 20, `Play Count`, `Comments`, `Grouping`, `Date Added`).

## Behaviour
- A Location may be a single playlist file or a **directory** (read every playlist file inside, sub-directories become folders; write one file per playlist mirroring the folder tree).
- Tracks in M3U/PLS/XSPF have no cues: read tags from audio with `lofty` when `ReadOptions.read_audio_tags` (BPM, key from TKEY/initialkey, title/artist) so a playlist-only source still carries useful metadata.
- Writing: relative paths when the playlist is on the same drive as the tracks (option `absolute_paths`), `#EXTINF` with duration, UTF-8 BOM-less for m3u8; for `m3u` use the system code page only if all paths are ASCII, else write m3u8 and report it.
- iTunes XML is the import route for several apps (and djay/Traktor/rekordbox can read it), so make it a complete, valid plist (Major/Minor Version, Application Version, Music Folder, Library Persistent ID, stable persistent IDs = hash of path).

## Capabilities
No cues/grids/colours (iTunes: rating, play count, BPM, comment, grouping, folders: yes; smart: no).
