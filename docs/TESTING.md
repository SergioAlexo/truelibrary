# Testing TrueLibrary with your real DJ apps (owner's guide)

Agents cannot run DJ apps, so **nothing in TrueLibrary has been verified against a real app
yet**. This guide is the shortest route to changing that. It does two jobs:

1. **Calibration** (HUMAN H1-H3, task T26 part 1): measure where each app really stores a
   hot cue, per codec, with `truelib calibrate`. This produces the numbers for
   `crates/truelib-timing/timing.toml`.
2. **Write checks** (HUMAN H4): write a library with `truelib convert`, open it in the target
   app, and tick the checklist.

Commands are PowerShell on Windows; on macOS/Linux change the paths. Every flag below was
checked against `truelib <command> --help`; run `--help` yourself if a flag is rejected.

Nothing here was run against a real app by whoever wrote this guide. Results are yours to
report; do not assume a step works until you have seen it.

## 0. Safety first (read this before anything else)

- **Never test on your only copy.** Back up first, then work on copies.
- **Back up each app's library yourself** (copy the folders) before touching anything, even
  though TrueLibrary also makes its own backup before every write.
- **Close the DJ app** before reading or writing its files, unless a step says otherwise.
  Reading a database of a running app can see half-written data.
- Use a **test library** where the app allows it (a fresh profile or a new, empty library),
  and the fixture tracks only, not your music collection.
- Writers that change audio-file tags (`serato`, `rekordbox-usb`) need `--yes` and modify the
  files: only point them at **copies of the fixture files**.
- `--dry-run` first, always. It prints the plan and everything that would be lost and writes
  nothing.
- Experimental writers (`rekordbox-db`, `rekordbox-usb`, `serato`, `engine`, `mixxx`, `djay`,
  `djuced`) refuse to run without `--experimental`. That is on purpose.
- `truelib calibrate`, `inspect`, `validate`, `detect`, `matrix` only read.
- Never use cloud-synced folders (OneDrive, Dropbox) as the working location.

If something goes wrong: section 6.

## 1. Setup (once)

```powershell
# in the repository root
cargo install --path crates/truelib-cli --locked
truelib --version

# a scratch area for everything below (NOT your real music folders)
mkdir D:\truelib-test
mkdir D:\truelib-test\results
```

### 1.1 The click-track fixtures (H1)

`tests/fixtures/audio/` already contains the click tracks. They are 16 seconds long and have a
loud click every beat at 120 BPM, **the first click at exactly 1.000 s**
(`tests/fixtures/audio/GROUND_TRUTH.json`; file hashes in `MANIFEST.json`):

| File | What it is |
|---|---|
| `click.wav`, `click.aiff`, `click.flac` | lossless (no encoder delay) |
| `click_lame_cbr.mp3`, `click_lame_vbr.mp3` | MP3 **with** a LAME/Info header |
| `click_nolame.mp3` | MP3 **without** that header |
| `click.m4a` | AAC in MP4 |
| `tempo_change.wav` | 120 BPM, then 128 BPM at 9 s (first click also at 1.000 s) |

Copy them to a scratch folder, one copy per app that modifies audio files or whose
library you will edit (Serato writes into the files):

```powershell
Copy-Item -Recurse tests\fixtures\audio D:\truelib-test\audio
```

Keep the repository's own copy untouched: `truelib calibrate` reads it to learn each file's
codec and LAME header. **Do not rename the files**; tracks are matched to the ground truth by
file name (or by hash if the file is unchanged).

### 1.2 Check the tool sees the fixtures

```powershell
truelib formats
truelib detect
```

## 2. Calibration (H2 + H3): where does each app put hot cue A?

Do this for each app you own. It is independent of the write checks in section 4.

### 2.1 In the app (every app)

1. Use a fresh/test library. Import the files from `D:\truelib-test\audio` (the click tracks;
   the other fixtures are harmless).
2. Let the app analyse them.
3. On **every click-track file** place **hot cue A (the first pad/slot) exactly on the first
   click, at 1.000 s**. Zoom the waveform to the maximum and put the cue on the start of the
   transient. Turn **quantize / beat snap off** for this, or set the grid first so beat 1 is
   on the click. Do not rely on the app's auto-cue.
4. If the app lets you, also set hot cue B at 3.000 s and one memory cue at 5.000 s. The
   write checks use them. Optional for calibration.
5. Note anything odd: a cue that looks off the click, or the same file showing two different
   positions after re-analysis. Write it in the results (section 5).
6. Save the library and **quit the app**.
7. Copy the library files to a scratch copy (table below) and run the command on the copy.

Run commands from the repository root: the default ground truth is
`tests/fixtures/audio/GROUND_TRUTH.json`. Elsewhere add
`--ground-truth <path>\GROUND_TRUTH.json --audio-dir <path>\audio`.

`--app-version` is cited in the `timing.toml` snippet; use app name, version, OS.

### 2.2 `truelib calibrate`

Reads the library **raw** (no timing correction), finds hot cue A of each click-track file,
and prints per (codec, LAME header yes/no): measured ms, ground truth, offset, and the frame
that explains it (identity / encoder delay / encoder+decoder delay / constant offset), plus a
snippet for `timing.toml`. It never writes anything.

| App | What to copy to scratch | Command |
|---|---|---|
| rekordbox (XML) | File > Export Collection in xml format > `D:\truelib-test\rb\rekordbox.xml` | `truelib calibrate --from rekordbox-xml=D:\truelib-test\rb\rekordbox.xml --app-version "rekordbox 7.x, Windows 11"` |
| rekordbox (`master.db`) | copy `%APPDATA%\Pioneer\rekordbox\master.db` and the `share` folder next to it to `D:\truelib-test\rbdb\` | `truelib calibrate --from rekordbox-db=D:\truelib-test\rbdb\master.db --app-version "rekordbox 7.x, Windows 11"` |
| rekordbox (USB) | export the fixture playlist to a **spare** stick (Devices > export) | `truelib calibrate --from rekordbox-usb=E:\ --app-version "rekordbox 7.x USB export"` |
| Traktor | copy `Documents\Native Instruments\Traktor <version>\collection.nml` to `D:\truelib-test\traktor\` | `truelib calibrate --from traktor=D:\truelib-test\traktor\collection.nml --app-version "Traktor Pro 4.x, Windows 11"` |
| Serato | copy the `_Serato_` folder of the drive holding the fixtures **and** keep the fixture files (Serato stores cues inside them) at the same paths | `truelib calibrate --from serato=D:\truelib-test\_Serato_ --app-version "Serato DJ Lite 3.x"` |
| VirtualDJ | copy `Documents\VirtualDJ\database.xml` to `D:\truelib-test\vdj\` | `truelib calibrate --from virtualdj=D:\truelib-test\vdj\database.xml --app-version "VirtualDJ 2025"` |
| Engine DJ | copy the whole `Engine Library` folder (desktop: `%USERPROFILE%\Music\Engine Library`, or the one on your Engine USB) to `D:\truelib-test\engine\` | `truelib calibrate --from engine="D:\truelib-test\engine\Engine Library" --app-version "Engine DJ 4.x"` |
| Mixxx | copy `%LOCALAPPDATA%\Mixxx\mixxxdb.sqlite` to `D:\truelib-test\mixxx\` | `truelib calibrate --from mixxx=D:\truelib-test\mixxx\mixxxdb.sqlite --app-version "Mixxx 2.5"` |
| DJUCED | in DJUCED PRO/PRO+: Library, Playlists tab, gear next to All Songs, rekordbox.xml export, to `D:\truelib-test\djuced\export.xml` | `truelib calibrate --from djuced=D:\truelib-test\djuced\export.xml --app-version "DJUCED 6.x"` |
| djay Pro | not possible yet: `truelib` has no djay reader (it can only write). Skip calibration; do the write check in section 4 and look at where the cues land | none |

Notes per row:

- Where the printed table says "Not in the library" or "skipped", the file was missing or had
  no hot cue A; fix that in the app and repeat. The command stops with an error if no click
  track with a hot cue A is found.
- Serato: the cues are in the audio files' tags, so the files must be the ones you cued. The
  `_Serato_` copy's database must point to them (same drive layout). The files are modified
  by Serato, so matching is by name; that is why the files must keep their names.
- rekordbox USB: pass the drive root. Use a stick you do not mind.
- If auto-detection is unambiguous you may omit `=path` (`--from traktor`), but copies are
  the safe way.
- Also run it with `--json` and keep the result (PowerShell 5 needs the explicit encoding):

```powershell
truelib --json calibrate --from traktor=D:\truelib-test\traktor\collection.nml `
  --app-version "Traktor Pro 4.x, Windows 11" | Out-File -Encoding utf8 D:\truelib-test\results\calibrate-traktor.json
truelib calibrate --from traktor=D:\truelib-test\traktor\collection.nml `
  --app-version "Traktor Pro 4.x, Windows 11" | Out-File -Encoding utf8 D:\truelib-test\results\calibrate-traktor.txt
```

### 2.3 Reading the output

- **offset = stored - ground truth**. 0 ms for WAV/AIFF/FLAC means the app agrees with the
  gapless timeline. An MP3 with a LAME header at +13.06 ms (576 samples at 44.1 kHz) is
  "encoder delay"; +25.06 ms (1105 samples) is "encoder+decoder delay"; anything else is a
  constant offset.
- Within a group, files must agree within 1 ms. If not, the output says
  "files disagree: no suggestion": cue placement was probably not exact; redo the cues.
- A ready-to-paste snippet closes the output. **Do not edit `timing.toml` yourself**; send me
  the output and the snippet (section 5) and the values go in after review.
- An offset close to one MP3 frame (26.12 ms) is flagged. That usually means the app snaps to
  frames.

### 2.4 Bonus calibration check (H3, optional)

Create the cue in one app and read it in another (cue in rekordbox, then open the exported
XML in Serato via `truelib convert`, compare). That catches apps that read differently from
how they write. Record it as a free-text note.

## 3. Everything below needs a source library

The write checks (section 4) take any library as source. The easiest source is the
**rekordbox XML** you exported in 2.2 (it holds the fixture tracks with cues A and B and a
playlist). Save it as the source:

```powershell
$SRC = "rekordbox-xml=D:\truelib-test\rb\rekordbox.xml"
truelib validate --from $SRC
truelib inspect --from $SRC --track click
```

If you do not have rekordbox, use a Traktor or VirtualDJ library you made in 2.1 as source
instead (`--from traktor=...`).

## 4. Write checks (H4), per app

For each target: **dry run first**, then the real write, then open the target app on the
**copy** and look. For all of them check: **grid on the transient, cue A and B on the clicks
(by eye at max zoom and by ear), names, colours, playlists and their order, ratings**.
Write findings in the table of section 5.

The "what to look at" lists name the app-specific things that are most likely to go wrong.

### 4.1 rekordbox XML (target)

```powershell
truelib convert --from traktor=D:\truelib-test\traktor\collection.nml `
  --to rekordbox-xml=D:\truelib-test\out\rekordbox.xml --mode create --dry-run
truelib convert --from traktor=D:\truelib-test\traktor\collection.nml `
  --to rekordbox-xml=D:\truelib-test\out\rekordbox.xml --mode create
```

In rekordbox: Preferences > Advanced > Database > rekordbox xml > Imported Library = that
file. Open the "rekordbox xml" node in the tree, right-click a playlist, import it. Look at:
cue positions on an MP3 and on a FLAC (click tracks), grid, colours, ratings, playlist order.
Use `--mode upsert` to merge into an existing XML.

### 4.2 rekordbox `master.db` (EXPERIMENTAL, test profile only)

Copy `%APPDATA%\Pioneer\rekordbox` (`master.db` and `share`) to `D:\rb-test`. Run on that
copy only, rekordbox closed, and point a test install or profile at the copy.

```powershell
truelib convert --from $SRC --to rekordbox-db=D:\rb-test\master.db --mode upsert --experimental --dry-run
truelib convert --from $SRC --to rekordbox-db=D:\rb-test\master.db --mode upsert --experimental
```

Look at: tracks present, cues (especially on tracks rekordbox never analysed), loops,
colours, playlists; then restart rekordbox and run its own library check. **Never point this at
the real `%APPDATA%\Pioneer\rekordbox\master.db` until the copy works.** Do not use on a
cloud-synced library.

### 4.3 rekordbox USB (EXPERIMENTAL, spare stick)

```powershell
truelib convert --from $SRC --to rekordbox-usb=E:\ --mode create --dry-run
truelib convert --from $SRC --to rekordbox-usb=E:\ --mode create --experimental --yes
```

Look at: rekordbox (Devices) shows the stick; on a CDJ/XDJ/DDJ the tracks, waveforms, cues.
The tool refuses a system drive. It modifies audio files on the stick.
Report whether the player accepted the generated analysis data.

### 4.4 Traktor

Traktor closed; work on a **copy** of `collection.nml`.

```powershell
truelib convert --from $SRC --to traktor=D:\truelib-test\traktor-copy\collection.nml --mode upsert --dry-run
truelib convert --from $SRC --to traktor=D:\truelib-test\traktor-copy\collection.nml --mode upsert
```

Open the copy in Traktor (use a test Traktor profile or swap the file with Traktor closed and
swap it back afterwards). Look at: grid anchor and BPM, cues A/B, loops, playlists. Open
question: does Traktor accept entries without `MODIFIED_DATE`/`AUDIO_ID`? Reverse check:

```powershell
truelib convert --from traktor=D:\truelib-test\traktor-copy\collection.nml --to rekordbox-xml=D:\truelib-test\out\traktor-back.xml
```

### 4.5 Serato (EXPERIMENTAL, modifies audio files)

Serato closed. Use a small `_Serato_` folder copy **and copies of a few audio files** laid out
under the same relative paths. Never the real library.

```powershell
truelib convert --from $SRC --to serato=D:\truelib-test\serato\_Serato_ --mode upsert --experimental --yes --dry-run
truelib convert --from $SRC --to serato=D:\truelib-test\serato\_Serato_ --mode upsert --experimental --yes
```

Open the copy in Serato DJ Lite and compare cues, loops, colours, grid, crates by eye and by
ear. Also try `--cues skip` and `--cues fill-empty`. Reverse check:

```powershell
truelib convert --from serato=D:\truelib-test\serato\_Serato_ --to rekordbox-xml=D:\truelib-test\out\serato-back.xml
```

### 4.6 VirtualDJ

VirtualDJ closed; back up `Documents\VirtualDJ` first.

```powershell
truelib convert --from $SRC --to virtualdj=D:\truelib-test\vdj-copy\database.xml --mode upsert --dry-run
truelib convert --from $SRC --to virtualdj=D:\truelib-test\vdj-copy\database.xml --mode upsert
```

For the real test, put the result in `Documents\VirtualDJ\database.xml` only after backing
that folder up. Look at: grids, cues 1..N, loops (loop length unit is unverified), colours,
ratings (scale unverified), `Folders` playlists.

### 4.7 Engine DJ (EXPERIMENTAL)

Engine DJ closed; copy the `Engine Library` folder first.

```powershell
truelib convert --from $SRC --to engine="D:\truelib-test\engine-copy\Engine Library" --mode upsert --experimental --dry-run
truelib convert --from $SRC --to engine="D:\truelib-test\engine-copy\Engine Library" --mode upsert --experimental
```

Open the copy in Engine DJ. Look at: grid, cues, loops, playlist order. Open question: does
Engine accept a template-created `m.db` and do players accept it (try the USB form with a
spare stick: `--to engine=E:\ --map-path "D:\truelib-test\audio=E:\Music"`)?

### 4.8 Mixxx (EXPERIMENTAL)

Mixxx closed; copy `mixxxdb.sqlite` first.

```powershell
truelib convert --from $SRC --to mixxx=D:\truelib-test\mixxx-copy\mixxxdb.sqlite --mode upsert --experimental --dry-run
truelib convert --from $SRC --to mixxx=D:\truelib-test\mixxx-copy\mixxxdb.sqlite --mode upsert --experimental
```

Start Mixxx with `--settingsPath` pointing at a folder holding the copy (or swap the file
with a backup). Look at: cues, BPM/grid (re-analyse if the grid is wrong; report it),
playlists.

### 4.9 djay Pro (EXPERIMENTAL, write only)

```powershell
truelib convert --from $SRC --to djay=D:\truelib-test\out\djay-import.xml --experimental --dry-run
truelib convert --from $SRC --to djay=D:\truelib-test\out\djay-import.xml --experimental
```

In djay Pro 5.4+: sidebar > External apps > rekordbox > Configure > pick the XML. Check cue
positions on one MP3 and one FLAC, pad loops, playlist order, names. Open question: does djay's
"External apps" read this XML (or only `master.db`)? Because djay cannot be read back, this
visual check is the only timing information for djay.

### 4.10 DJUCED (EXPERIMENTAL)

```powershell
truelib convert --from $SRC --to djuced=D:\truelib-test\out\djuced.xml --experimental --dry-run
truelib convert --from $SRC --to djuced=D:\truelib-test\out\djuced.xml --experimental
```

In DJUCED 6.3.2+: Settings > Browser > enable "rekordbox XML"; Rekordbox.xml category >
Import; right-click a playlist > Import. Check cue positions on an MP3 and a FLAC, pad loops,
playlist order. DJUCED's help warns hot cue and grid positions may differ from rekordbox
because of different decoding; report what you see.

### 4.11 Playlists (m3u, pls, xspf, iTunes XML)

```powershell
truelib convert --from $SRC --to itunes-xml=D:\truelib-test\out\truelib-itunes.xml --dry-run
truelib convert --from $SRC --to m3u=D:\truelib-test\out\lists --playlist "Order" --dry-run
```

Remove `--dry-run` for the real files, then import them in djay, Traktor or rekordbox. Look at:
playlist order and duplicates, unicode names and paths (`ünïcødé — test`, `東京の夜.mp3`),
whether the `#EXTART:`/`#PLAYLIST:` lines and relative paths are accepted. Music.app: check it
still writes `file://localhost/` locations.

## 5. What to send back and how

For each app, send me:

1. `D:\truelib-test\results\calibrate-<app>.txt` and `.json` (section 2.2), or "not possible".
2. The library files you gave to `truelib` (the copies), if you are happy to share them. They
   become `tests/fixtures/<app>/<version>/`; add a `README.md` with the app version and OS.
   Do not send files that contain private data you do not want in the repository.
3. For write checks: the exact command, a screenshot of the target app showing hot cue A on a
   click at max zoom (MP3 with LAME, MP3 without, FLAC), and the checklist row below.
4. Anything strange: error text, exit code (`$LASTEXITCODE`), backup ID printed.

### 5.1 Calibration results (one row per app, codec, LAME)

| App + version + OS | Codec | LAME header | Measured ms | Offset ms (measured - 1000) | Suggested frame | Notes |
|---|---|---|---|---|---|---|
| | wav | - | | | | |
| | flac | - | | | | |
| | aiff | - | | | | |
| | mp3 | yes (cbr) | | | | |
| | mp3 | yes (vbr) | | | | |
| | mp3 | no | | | | |
| | aac (m4a) | - | | | | |

(`truelib calibrate` prints all of these; paste its table.)

### 5.2 Write-check checklist (matches the H4 table in `docs/plan/STATUS.md`)

| Target | Command used | Grid OK | Cues OK | Names/colours | Playlists/order | Ratings | Date | Problems |
|---|---|---|---|---|---|---|---|---|
| rekordbox-xml | | | | | | | | |
| rekordbox-db | | | | | | | | |
| rekordbox-usb | | | | | | | | |
| traktor | | | | | | | | |
| serato | | | | | | | | |
| virtualdj | | | | | | | | |
| engine | | | | | | | | |
| mixxx | | | | | | | | |
| djay | | | | | | | | |
| djuced | | | | | | | | |
| m3u / pls / xspf / itunes-xml | | | | | | | | |

Fill each cell with yes / no / n.a., and a number of ms if a cue was off.

## 6. If something goes wrong

Every real write prints a **backup ID** before it writes. To see and restore backups:

```powershell
truelib backup list
truelib backup restore <ID>        # asks before overwriting; add --yes when not on a terminal
```

- The app must be closed (`backup restore` refuses otherwise; `--force` overrides it, which
  is dangerous).
- A restore puts every file of that backup back exactly as it was and removes files that did
  not exist before.
- If TrueLibrary crashed half-way, the target is written atomically, so you should have either
  the old file or the new one. Check with `truelib validate --from <fmt>=<path>`.
- Backups live in the default per-user backup folder (`truelib backup list` prints it when
  empty). Your **own copies** (section 0) are the last resort: close the app, copy the folder
  back.
- Serato and `rekordbox-usb` modify audio files: restore from backup, or from your copies of
  the fixture files.
- If the DJ app looks broken after opening a written library, close it, restore, and send me
  the command, the printed output and the app version.

## 7. Waiting on you: T25 (PCDJ DEX 3)

T25 (the `dex3` adapter) **cannot start until it has a real DEX 3 library**, because
nothing about its XML is documented. If you have DEX 3 or DEX 3 RE:

1. Make a **small library** in DEX 3: about 10 tracks (the click tracks are fine), with
   cue points set (up to 5 per track), a few playlists / user lists, and a short play
   history.
2. Close DEX 3 and copy the **whole `DATABASE` folder** (Windows: in `Documents`; macOS: in
   `Docs`) to a scratch location. It contains the database XML, `favorites.xml` and the
   column settings.
3. Send me that folder (and, if you have both, one from Windows **and** one from macOS), plus the DEX 3 version.
   A note of where each cue sits (for example "cue 1 on the first click at 1.000 s") lets
   the reader be checked.

Until then T25 is **waiting for a DEX 3 `DATABASE` folder**. Cross DJ, UltraMixer and MegaSeg
have no adapter planned; if you want one, send their library folder/file and the app
version (if the library is SQLite, the output of `.schema` is enough).
