# Mixxx

Format `mixxx` (`mixxxdb.sqlite`). Read: yes. Write: create, upsert, replace. Status:
**experimental** write, unverified with a real app.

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
- The beat-grid blobs are hand-encoded from the published protobuf wire format; Mixxx could
  disagree with them in details. Analyse in Mixxx if grids look wrong.
