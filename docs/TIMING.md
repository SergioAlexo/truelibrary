# Timing: where a cue really is

**Status: Mixxx against rekordbox is measured for MP3; everything else is not calibrated.**
All other apps are modelled as "gapless" (stored positions are used as they are). Everything
below the status line explains the model and what the owner must run to finish the calibration
(task T26).

## Why timing matters

A cue at "1:00.000" should land on the same beat in every app. For WAV, AIFF and FLAC this
is trivial. For MP3 and AAC the audio file begins with a little silence added by the
encoder (the *encoder delay*, typically 576 samples plus the codec frame, about 25-50 ms)
and ends with *padding*. Some players count position from the first decoded sample
(including that silence), others skip the silence ("gapless"). Two apps can therefore store
different numbers for the same musical moment, and a cue moved between them can land tens of
milliseconds early or late, enough to be audible on a tight beat match.

## The frame model

TrueLibrary stores every position on one canonical timeline in milliseconds, measured on
the **gapless** audio (silence from the encoder removed). Each format declares how its own
numbers relate to that timeline, per codec, as a *timing frame*:

| Frame | Meaning |
| --- | --- |
| `Gapless` | stored position = canonical position (default) |
| `OffsetMs(x)` | stored = canonical + x ms (a constant measured offset) |
| `Mp3EncoderDelayIncluded` | stored position counts the file's encoder delay (read from the LAME/Xing header) |
| `Mp3FirstFrameExcluded` | stored position is one MP3 frame (1152 samples) before canonical, only in files whose Xing/Info header was written by LAME itself or that have no header |
| `Mp3EncoderAndDecoderDelayIncluded` | also includes the decoder's own delay (assumes 576 + 529 samples when unknown) |

`crates/truelib-timing/timing.toml` is the table that picks a frame from
(format, codec, has LAME header). The most specific row wins; no row means `Gapless`.
When a file's header is missing or unreadable the conversion uses `Gapless` and reports a
warning. Conversion happens only when reading and writing a format, using the probe of the
actual audio file (`truelib-timing`), so all the logic and the table are in one place.

## Current status

### Mixxx and rekordbox, MP3 (measured 2026-12-27)

On a real library (Windows, Mixxx database version 43) the waveform each app had cached for a
track was aligned with the decoded audio (every frame after the Xing/Info header frame, encoder
delay included). Shift of the app's timeline against that audio:

| Files | Mixxx | rekordbox |
| --- | --- | --- |
| `Info` header by LAME, 44.1 kHz | 0.0 ms (24 files) | +26.0 ms median (70 files) |
| `Info` header by FFmpeg (`Lavc`), 44.1 and 48 kHz | 0.0 ms (16 files) | -0.1 ms median (70 files) |
| no header, 44.1 kHz | -26.1 ms (9 files) | -0.1 ms median (36 files) |

One MP3 frame is 26.12 ms: rekordbox counts LAME's header frame as audio, Mixxx does not. In a
file without a header Mixxx leaves out the first audio frame instead. The
beat grids of both apps show the same offset, and so do the grids and cues Mixxx itself imports
from a rekordbox USB drive (24 tracks compared). Not measured: LAME files with a `Xing` (VBR)
header or at 48 kHz (assumed to behave the same), and AAC.

This is the difference between two apps, not the distance of either from the gapless timeline.
rekordbox is taken as the reference (its rows stay `Gapless`), so conversions between
rekordbox and apps that are not calibrated yet are unchanged.

### Everything else

All other rows in `timing.toml` are placeholders set to `Gapless`. Consequences:

- WAV/AIFF/FLAC cues: no known issue from this cause.
- MP3/AAC cues moved between apps that disagree about encoder delay may be shifted by up to
  roughly one codec frame (about 20-50 ms). Which apps disagree is exactly what is unknown.
- No loss is reported for this, because it cannot be quantified yet.

## Calibration procedure (owner, needs real apps)

The step-by-step guide per app is `docs/TESTING.md` (section 2). In short:

1. The click-track fixtures are in `tests/fixtures/audio/` (MP3 with and without a LAME
   header, constant and variable bitrate, AAC/M4A, WAV, AIFF, FLAC; ground truth in
   `GROUND_TRUTH.json`: the first click is at exactly 1000.000 ms).
2. For each app and version you want to support: import the files, let the app analyse, set
   **hot cue A exactly on the first click** (waveform at maximum zoom, beat snap off), save,
   close the app and copy its library to a scratch folder.
3. Run `truelib calibrate` on that copy. It reads the library **raw** (timing forced to
   `Gapless`), matches tracks to the fixtures by file name or hash, and prints per
   (codec, LAME header yes/no): measured ms, ground truth, offset (stored minus canonical),
   the frame that explains it, and a ready-to-paste `timing.toml` snippet citing the app
   version. It never writes anything.

   ```text
   truelib calibrate --from traktor=collection.nml --app-version "Traktor Pro 4.x, Windows 11"
   truelib --json calibrate --from serato=_Serato_ --app-version "Serato DJ Lite 3.x"
   ```

   djay Pro cannot be calibrated this way yet (no reader).
4. Fit: offset ~0 -> `Gapless`; equals the file's encoder delay (576 samples = 13.06 ms at
   44.1 kHz) -> `Mp3EncoderDelayIncluded`; delay plus 529 samples (25.06 ms) ->
   `Mp3EncoderAndDecoderDelayIncluded`; anything else, a constant -> `{ OffsetMs = x }`.
   `truelib calibrate` does this and refuses to suggest a row when the files of one group
   disagree by more than 1 ms. AAC priming has no frame of its own: it shows up as a
   constant offset (the output notes when it equals the file's priming).
5. Put the rows into `timing.toml` with the comment the snippet already contains. Do not
   guess values. (Only the owner edits the values.)
6. Re-run `truelib calibrate` on the same library: with the table filled in, hot cue A must
   read 1000 ms +- 1 ms (or +- one MP3 frame for apps that quantise; note that here). Note
   that `calibrate` always reads raw, so to check the corrected value use
   `truelib inspect --from <fmt>=<path> --track click`, which applies the table.
7. Replace the status section above with the resulting table and caveats (files without a
   LAME header, AAC priming, variable-bitrate files).

## Open questions (will be answered by step 4)

- Does any app skip AAC priming (`AacPrimingIncluded`) differently from its MP3 handling?
- Do apps treat VBR files without Xing differently?
- Is the offset the same for imported versus analysed tracks?
