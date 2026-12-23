# Traktor

Format `traktor` (`collection.nml`, Traktor Pro 3 and 4). Read: yes. Write: create, upsert,
replace. Status: **stable**, unverified with a real app.

Default location: `Documents/Native Instruments/Traktor <version>/collection.nml`. Close Traktor
before writing. The file is replaced atomically and backed up first.

```text
truelib convert --from traktor --to rekordbox-xml=out.xml --dry-run
truelib sync --from rekordbox-xml=rekordbox.xml --to traktor --dry-run
```

## Known limits

- Beat grid: one anchor plus BPM (constant tempo); variable grids from other apps are reduced.
- No cue colours; track colours are approximated to Traktor's 7-colour palette.
- Smart playlists are not evaluated (they are not carried over).
- Unknown NML data is preserved on in-place upsert, but how Traktor 4 stores some fields
  (grid marker, cue colours, file size) is unverified.
