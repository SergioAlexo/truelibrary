# T22: rekordbox USB (CDJ/XDJ) read + write
Wave 2 · Depends on: T16, T10 merged · Size M · Suggested: Sonnet · Read `_FORMAT_COMMON.md`

**Files you own:** `src/usb/**` of `truelib-fmt-rekordbox`.

## Format ID: `rekordbox-usb` (Location = drive root or folder containing `PIONEER/`)

## Read
Parse `PIONEER/rekordbox/export.pdb` (DeviceSQL pages: tracks, artists, albums, genres, keys, colors, playlist tree, playlist entries) and per-track `PIONEER/USBANLZ/**/ANLZ0000.DAT/.EXT` (PQTZ grid, PCOB/PCO2 cues incl. hot cues, colours and comments in `.EXT`). Reuse anything rb-exp/baken already exposes (baken-core reads PDB/ANLZ); otherwise implement from public docs (Deep-Symmetry "Pioneer DJ Link / rekordbox export analysis" documentation describes the layout as prose: facts only, no code from crate-digger (EPL)). Also read `exportExt.pdb` / `PIONEER/rekordbox/exportLibrary.db` (newer devices, SQLCipher) if present.

## Write
Wrap `rb_exp::export` (`ExportRequest`, `ExportPlaylist`, `ExportTrack`). For tracks that came from rekordbox (have a rekordbox analysis) rb-exp reuses rekordbox's own ANLZ. For **foreign tracks** (from Traktor/Serato/etc.) check whether rb-exp/baken can generate ANLZ from supplied grid + cues; if not, implement minimal ANLZ generation (PQTZ beatgrid, PCOB/PCO2 cues, PWAV/PWV2 left empty or a flat preview if players accept that: verify with HUMAN on a CDJ/XDJ or rekordbox's USB browser) as a request to the owner for rb-exp, or in this crate if rb-exp shouldn't own it (owner decides via STATUS.md Request).

## Acceptance
Read: snapshot of a HUMAN USB fixture. Write: export the synthetic library to a temp "drive", then read it back with the reader → equal under caps. HUMAN H4: load in rekordbox's device browser and on hardware (owner has a DDJ-1000 + rekordbox; CDJ check optional).
