# VirtualDJ

Format `virtualdj`. Read: yes. Write: create, upsert, replace. Status: **stable**, unverified
with a real app (several cue and loop encodings are educated guesses).

Library: `Documents/VirtualDJ/database.xml`, playlists in `Folders/**/*.vdjfolder`, smart
folders in `.vdjfilter`, and per-drive databases (`--include-drive-databases` reads them).
Close VirtualDJ before writing. Edits are made in place on the XML so data TrueLibrary does
not understand survives.

```text
truelib convert --from virtualdj --to rekordbox-xml=vdj.xml --dry-run
```

## Known limits

- Loop length unit, how memory cues are marked, colour encoding and star-rating scale are
  unverified.
- Sibling playlist order is not stored; folders come first, then alphabetical (reported as a
  loss).
- The beat grid is reduced to one anchor plus BPM.
