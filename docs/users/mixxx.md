# Mixxx

Format `mixxx` (`mixxxdb.sqlite`). Read: yes. Write: create, upsert, replace. Status:
**experimental** write; tested on copies of a real library, not yet opened in Mixxx.

Location: `%LOCALAPPDATA%\Mixxx` (Windows), `~/Library/Application Support/Mixxx` (macOS),
`~/.mixxx` (Linux). Close Mixxx before writing. Reading uses a temporary copy, so a running
Mixxx is not disturbed. `create` refuses to replace an existing library.

```text
truelib sync --from rekordbox-xml=rekordbox.xml --to mixxx --dry-run
```

## Known limits

- Mixxx has one memory-style cue (the main cue). The earliest memory cue becomes the main cue;
  the others, and memory loops, become hot cues after your existing ones (turn this off with
  `--fit promote-memory-cues=false`). 36 hot cues, beat grids with tempo
  changes (positions in the bar are not stored).
- The default `--cues overwrite` replaces cues you set in Mixxx. Use `--cues fill-empty` to keep
  them.
- Folders are flattened into playlist names ("Folder / Playlist").
- Beat grids and keys are written in the layout real Mixxx libraries use, but have not been
  checked in the app. Analyse in Mixxx if grids look wrong.
