# Serato DJ

Format `serato`. Read: yes. Write: create, upsert, replace. Status: **experimental**
(and unverified with a real app).

Library folders are `_Serato_` in your Music folder and on every external drive. TrueLibrary
reads the track database, crates, smart crates and the cue/loop/beat-grid tags stored in the
audio files.

## What writing means

Serato keeps cues, loops and beat grids **inside your audio files** (MP3, AIFF, WAV, FLAC,
Ogg, M4A). Writing to Serato therefore modifies audio files, which is why it needs `--yes`.
Each file is hashed, copied to a backup, edited as a work copy, verified and atomically
swapped in; on any failure the original is left alone. The audio data itself is never
changed. Serato must be closed.

```text
truelib sync --from rekordbox-xml=rekordbox.xml --to serato --yes --dry-run
```

## Known limits

- Serato has no memory cues. Memory cues and loops take free hot cue and loop slots (8 each);
  those that find none are dropped, and so are ratings and play counts (see
  [CAPABILITIES](../CAPABILITIES.md)).
- Serato counts bars from the first grid marker, so a grid is moved to start on a downbeat.
- Cue colours are approximated to Serato's 18-colour palette.
- Several tag layouts (cue/loop entries, beat grid footer, database entries) were written from
  public descriptions and could be rejected or misread by Serato. Try on a copy first.
- Smart crate rules are not decoded.
- DJ Lite 5.2 does not import new WAV tracks from the track database; only those in a crate show up.
- In grids with tempo changes, a tempo may shift slightly: Serato needs whole beats between markers.
- `create` refuses to replace an existing `_Serato_` library; use `upsert` or `replace`.
