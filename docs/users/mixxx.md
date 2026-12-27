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

- Mixxx has one memory-style cue (the main cue); extra memory cues are dropped (only the
  earliest is kept). 36 hot cues, constant-tempo beat grid.
- Folders are flattened into playlist names ("Folder / Playlist").
- Beat grids and keys are written in the layout real Mixxx libraries use, but have not been
  checked in the app. Analyse in Mixxx if grids look wrong.
