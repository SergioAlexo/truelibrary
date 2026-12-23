# Third-party code

Code ported or adapted from permissively licensed projects (MIT/BSD/Apache-2.0/ISC/Zlib).
Add a row whenever you port code. Never port from GPL/LGPL/AGPL/EPL or unlicensed projects.

| Project | License | URL | What was used | Where (file/module) |
|---|---|---|---|---|
| djay-pro-autohotcue (dip-proto) | MIT | https://github.com/dip-proto/djay-pro-autohotcue | Facts only, no code: TSAF layout, cue and grid record shapes, corruption incidents | docs/formats/djay.md, truelib-fmt-djay |
| djay-connect (chrisle) | MIT | https://github.com/chrisle/djay-connect | Facts only, no code: collections, Windows paths, `.djayMetadata` structure, source URI forms | docs/formats/djay.md, truelib-fmt-djay |
| djtools (parabolala) | Apache-2.0 | https://github.com/parabolala/djtools | Facts only, no code: djay Pro 2 collections and field names | docs/formats/djay.md, truelib-fmt-djay |
| serato-tags (Holzhaus) | MIT | https://github.com/Holzhaus/serato-tags | Facts only, no code: GEOB tag layouts (Markers2, BeatGrid, Autotags, Markers_), Vorbis/MP4 wrappers, base64 padding quirk | docs/formats/serato.md, truelib-fmt-serato/src/geob.rs |
| rb-exp (SergioAlexo) | MIT | https://github.com/SergioAlexo/rb-exp | Used as a git dependency (`rb_exp::rekordbox`, `rb_exp::sqlcipher`); ported facts and small tables: hot cue colour menu (`ColorTableIndex` to RGB, originally baken-export), `djmdCue.Kind` mapping, smart-list property/operator numbers | truelib-fmt-rekordbox `src/db/` |
| baken-export (M-Igashi) | MIT | https://github.com/M-Igashi/baken | Used as a direct dependency (the engine under rb-exp; already in the tree): writes export.pdb/ANLZ. Facts and small tables copied for the reader: DeviceSQL row layouts, PCO2/PCOB layouts, hot cue colour codes | truelib-fmt-rekordbox `src/usb/` |
