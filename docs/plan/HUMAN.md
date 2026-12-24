# Things only you (the owner) can do

Agents cannot run DJ apps. These steps provide the real-world fixtures and the final
"does it look right in the app" checks. Do them whenever you can; T26 is blocked on H1–H3.

## H1: Build the fixture set of tracks (after T03)

T03 generates `tests/fixtures/audio/` containing click tracks (a loud transient every beat at
exactly 120.000 BPM, first transient at exactly 1.000 s) as:
`click.wav`, `click.aiff`, `click.flac`, `click_lame_cbr.mp3`, `click_lame_vbr.mp3`,
`click_nolame.mp3` (no Xing/LAME header), `click.m4a` (AAC), plus `tempo_change.wav`
(120 → 128 BPM at 9 s) and a few normal tagged tracks with unicode titles and paths
(`tests/fixtures/audio/ünïcødé — test/`).

Copy that folder to a scratch location (NOT your real music folders), e.g. `D:\truelib-fixtures\audio`.

## H2: In each DJ app you have, create a fixture library (one per app)

Use a **fresh/test library** where the app allows it, or back up the real one first.

For every app, on the click tracks:
1. Import all fixture tracks; let the app analyse them.
2. Set the grid so beat 1 sits on the transient at 1.000 s (check it at max zoom).
3. Hot cue A exactly on the transient at 1.000 s, hot cue B at 3.000 s, hot cue C at 61.000 s (name it "Ünï"), colour each differently.
4. One memory cue at 5.000 s, one 4-beat loop at 9.000 s (saved as a hot loop if the app allows, slot D).
5. If the app allows more hot cues: set slots up to the maximum (E, F, G, H… at 13 s, 17 s, 21 s…).
6. Rate one track 3 stars, colour one track red, add a comment "fixture".
7. Playlists: folder `Fixtures` → playlist `All` (all tracks), playlist `Order` (3 tracks in a specific order, one duplicated), empty playlist `Empty`; plus a smart playlist "BPM 120" if the app has smart playlists.
8. Export / locate the library files listed below and copy them into `tests/fixtures/<app>/<app-version>/`.

| App | Files to copy |
|---|---|
| rekordbox | File → Export Collection in xml format → `rekordbox.xml`; also a copy of `%APPDATA%\Pioneer\rekordbox\master.db` + `share\PIONEER\USBANLZ` subfolders for the fixture tracks (from a test library); and a USB export of the `Fixtures` folder (whole `PIONEER` folder) |
| Traktor | `Documents\Native Instruments\Traktor <ver>\collection.nml` |
| Serato | the `_Serato_` folder used (Music folder) **and** the fixture audio files themselves (cues live in the tags) |
| VirtualDJ | `Documents\VirtualDJ\database.xml` and `Documents\VirtualDJ\Folders\` |
| Engine DJ | the `Engine Library` folder (desktop) and an Engine USB export |
| Mixxx | `%LOCALAPPDATA%\Mixxx\mixxxdb.sqlite` |
| djay Pro | the whole djay library folder (T17 tells you where) |
| DJUCED | the DJUCED database folder (T18 tells you where) |

Write the app version and OS into `tests/fixtures/<app>/<version>/README.md`.
Don't own an app? Skip it. The free versions (rekordbox free, Serato DJ Lite, VirtualDJ home, Engine DJ desktop, Mixxx, Traktor demo, DJUCED) are enough.

## H3: Timing ground truth (for T26)

For each app, the hot cue A you placed at the 1.000 s transient is the ground truth. `truelib calibrate` reads every
fixture and computes each app's offset per codec (commands per app: `docs/TESTING.md`). If an app shows a cue visibly off the transient on
any codec, note it in the fixture README.

## H4: Real-app verification of written libraries (after each format lands)

The step-by-step version of H1–H4, with every command, is `docs/TESTING.md`.

For each writer: run the command the agent lists in STATUS.md against a **copy**, open the target
app on that copy, and tick the checklist in STATUS.md (grid on transient, cues on transients, names,
colours, playlists, order, ratings).

## H5: Decisions to make

- ~~Project name~~: decided 2026-12-07, **TrueLibrary** (command `truelib`, repo github.com/sergioalexo/truelibrary). Still to do: create the GitHub repo when ready.
- Whether rekordbox DB writing (T21) ships enabled or behind `--experimental`.
- Whether to pin rb-exp by git rev (like MTC does) or publish rb-exp to crates.io first.
