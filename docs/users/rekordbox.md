# rekordbox

Three formats: `rekordbox-xml`, `rekordbox-db`, `rekordbox-usb`.

| Format | Read | Write | Status |
| --- | --- | --- | --- |
| `rekordbox-xml` | yes | create, upsert, replace | **stable**, unverified with a real app |
| `rekordbox-db` (`master.db`) | yes | upsert, replace | **experimental**, unverified with a real app |
| `rekordbox-usb` (CDJ/XDJ stick) | yes | create, upsert, replace | **experimental**, unverified with a real app |

## rekordbox XML (recommended route into and out of rekordbox)

Export from rekordbox with File > Export Collection in xml format; import by pointing
rekordbox at the file under Preferences > Advanced > Database > rekordbox xml. TrueLibrary
reads that file and writes a new one (or updates one in place). It is the safest way to get
data into rekordbox because rekordbox itself does the import. This is also the route used for
djay and DJUCED.

```text
truelib convert --from traktor --to rekordbox-xml=out.xml --dry-run
```

Stores 8 hot cues, unlimited memory cues, loops, variable beat grids, cue and track colours,
folders, ratings and play counts; no smart playlists. Not yet known: whether rekordbox 7
imports every mark type, memory-cue colours and BPM with more than two decimals.

## rekordbox database (`master.db`)

Reading works on a temporary copy of the encrypted database. **Writing is experimental**:
you need `--experimental`, rekordbox must be closed, and the write edits a temporary copy,
re-encrypts it, checks it and swaps it in. Keep your own copy of `master.db` before trying it.
The hot-cue colour palette is partly guessed. Prefer the XML route.

## rekordbox USB export

Reads and writes the `export.pdb` and analysis files on a stick prepared for CDJ/XDJ
players. Writing modifies audio files on the stick and needs `--yes`; it has never been
tried on real player hardware. The tool refuses your system drive.

## Timing

MP3/AAC cue offsets are not calibrated yet; see [TIMING](../TIMING.md).
