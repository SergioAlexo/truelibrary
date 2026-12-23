# Playlist files and iTunes / Music XML

Formats `m3u` (M3U/M3U8), `pls`, `xspf`, `itunes-xml`. Read and write (create, upsert).
Status: **stable**, tested on synthetic files only.

They carry playlists (and for iTunes XML also ratings and play counts), never cues, loops or
grids. A path may be one file or a **folder**: reading a folder reads every playlist inside;
writing to a folder writes one file per playlist. Paths are written in the form each format
expects, and `--map-path` rewrites them.

```text
truelib convert --from serato --to m3u=playlists/ --dry-run
```

iTunes / Music: export with File > Library > Export Library..., then read that file.
