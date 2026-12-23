# Hercules DJUCED

Format `djuced`. Read and write through rekordbox XML (create only). Status:
**experimental**, unverified with a real app.

DJUCED's own database schema is not public, so TrueLibrary does not read or write
`DJUCED.db`. It reads and writes rekordbox-style XML that DJUCED can import. Memory cues,
colours, beat grids, ratings and play counts are not carried over.

```text
truelib convert --from djuced=export.xml --to rekordbox-xml=out.xml --dry-run
```
