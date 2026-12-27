# TrueLibrary

Move your DJ library between DJ programs, with cue points, loops, beat grids, colours,
ratings and playlists intact where the target program can hold them, and a clear list of
what was lost where it cannot.

The command-line tool is called `truelib`. License: MIT (see `LICENSE`).

> **Honest status (pre-release, v0.1.0 not yet tagged).** Every reader and writer is
> tested only against **synthetic fixtures** built from public format descriptions.
> **Nothing has been verified against a real DJ app yet.** Cue timing offsets are **not
> calibrated** (see [Timing](#timing)). Always run with `--dry-run` first, keep your own
> backups, and read [Safety](#safety).

## What it does

- Reads a library from one DJ program and writes it to another (`convert`), or merges it
  into libraries that already exist (`sync`), to one or many targets at once.
- Carries over: tracks, hot cues, memory cues, loops, beat grids, cue and track colours,
  ratings, play counts, folders, playlists and smart playlists, as far as each target
  supports them.
- Tells you exactly what a conversion loses *before* it writes (`--dry-run`, `truelib matrix`).
- Backs up every file it is about to touch and prints a backup ID you can restore.
- Refuses to write while the target app is running (unless you force it).
- Rewrites file paths when your music moves between computers (`--map-path`).

## Supported apps

Generated from [docs/CAPABILITIES.md](docs/CAPABILITIES.md) (the full capability matrix and
the list of losses for every pair). "Status" is described in [docs/users/](docs/users/):
**stable** = file-based, atomic write, backed up, synthetic-tested; **experimental** =
works on synthetic data but its encoding or risk profile makes it more likely to be wrong
or rejected by the real app. *No row is verified against the real app.*

| Format ID | App | Read | Write | Write modes | Status | Page |
| --- | --- | --- | --- | --- | --- | --- |
| `rekordbox-xml` | rekordbox (XML export/import) | yes | yes | create, upsert, replace | stable | [rekordbox](docs/users/rekordbox.md) |
| `rekordbox-db` | rekordbox database (`master.db`) | yes | yes | upsert, replace | **experimental** write (needs `--experimental`, app closed) | [rekordbox](docs/users/rekordbox.md) |
| `rekordbox-usb` | rekordbox USB export (CDJ/XDJ) | yes | yes | create, upsert, replace | **experimental** write (modifies audio files, needs `--yes`) | [rekordbox](docs/users/rekordbox.md) |
| `traktor` | Traktor (`collection.nml`) | yes | yes | create, upsert, replace | stable | [traktor](docs/users/traktor.md) |
| `serato` | Serato DJ | yes | yes | create, upsert, replace | **experimental** write (writes tags into audio files, needs `--yes`) | [serato](docs/users/serato.md) |
| `virtualdj` | VirtualDJ | yes | yes | create, upsert, replace | stable | [virtualdj](docs/users/virtualdj.md) |
| `engine` | Engine DJ | yes | yes | create, upsert, replace | **experimental** write | [engine](docs/users/engine.md) |
| `mixxx` | Mixxx | yes | yes | create, upsert, replace | **experimental** write | [mixxx](docs/users/mixxx.md) |
| `djay` | djay Pro (write via rekordbox XML import) | no | yes | create | **experimental** | [djay](docs/users/djay.md) |
| `djuced` | Hercules DJUCED (via rekordbox XML import) | yes | yes | create | **experimental** | [djuced](docs/users/djuced.md) |
| `m3u`, `pls`, `xspf` | playlist files | yes | yes | create, upsert | stable | [playlists](docs/users/playlists.md) |
| `itunes-xml` | iTunes / Music library XML | yes | yes | create, upsert | stable | [playlists](docs/users/playlists.md) |

Run `truelib formats` to see the same list from the installed program.

## Install

There are no published releases yet. Until the first release is tagged, build from source
(Rust 1.91 or newer):

```text
git clone https://github.com/sergioalexo/truelibrary
cd truelibrary
cargo install --path crates/truelib-cli --locked
truelib --version
```

Once releases exist, the release page will carry prebuilt archives for Windows, macOS
(Intel and Apple silicon) and Linux, plus installer scripts (see
`.github/workflows/release.yml`).

## Quick start

```text
truelib detect                                   # find libraries on this machine (read-only)
truelib inspect --from traktor --track "daft"    # look inside one
truelib convert --from traktor --to rekordbox-xml=out.xml --dry-run
```

`--from fmt` auto-detects the library; `--from fmt=<path>` names it. Global flags:
`--json`, `-v/--verbose`, `--quiet`, `--color auto|always|never`. Exit codes: 0 ok, 1 error,
2 completed with losses (`--strict`), 3 app running, 4 user aborted.

## Recipes

Every recipe starts with `--dry-run`. Remove it only when the plan and the list of losses
look right. Close the DJ apps involved first.

**1. rekordbox → Serato.** Export your collection from rekordbox as XML
(File > Export Collection in xml format), then merge it into Serato. Serato writes cue data
into the audio files' tags, so `--yes` is required.

```text
truelib sync --from rekordbox-xml=rekordbox.xml --to serato --yes --dry-run
truelib sync --from rekordbox-xml=rekordbox.xml --to serato --yes
```

**2. Serato → rekordbox.** Produces an XML file you import in rekordbox (Preferences >
Advanced > Database > rekordbox xml).

```text
truelib convert --from serato --to rekordbox-xml=serato-export.xml --dry-run
truelib convert --from serato --to rekordbox-xml=serato-export.xml
```

**3. Traktor → rekordbox.**

```text
truelib convert --from traktor --to rekordbox-xml=traktor-export.xml --dry-run
truelib convert --from traktor --to rekordbox-xml=traktor-export.xml
```

**4. rekordbox → Engine DJ USB stick.** Point the target at the stick's drive root (an
`Engine Library` folder on the stick is what Engine DJ players read). Your music must be reachable from the player at
the paths stored in the library, so map the paths to the stick.

```text
truelib convert --from rekordbox-xml=rekordbox.xml --to engine=E:\ --map-path "C:\Music=E:\Music" --dry-run
```

**5. VirtualDJ → rekordbox.**

```text
truelib convert --from virtualdj --to rekordbox-xml=vdj-export.xml --dry-run
```

**6. Mixxx ↔ everything.** Mixxx is both a source and a target.

```text
truelib convert --from mixxx --to rekordbox-xml=mixxx-export.xml --dry-run
truelib sync    --from rekordbox-xml=rekordbox.xml --to mixxx --dry-run
```

**7. Sync one source to many targets.** A comma-separated target list; every target's
safety checks run before the first one is written.

```text
truelib sync --from traktor --to virtualdj,engine --dry-run
```

**8. Restore a backup.** Every real write prints a backup ID first.

```text
truelib backup list
truelib backup restore 20260101T120000Z
```

**9. Moving from Mac to Windows (path remapping).** `--map-path` rewrites a path prefix and
is repeatable.

```text
truelib convert --from traktor=collection.nml --to rekordbox-xml=out.xml --map-path "/Users/me/Music=D:\Music" --dry-run
```

**10. Dry run, and a report.** Shows the plan and everything that would be lost; writes
nothing. `--strict` turns any loss into exit code 2, `--report` saves the full outcome.

```text
truelib convert --from serato --to traktor=collection.nml --dry-run --strict --report plan.json
truelib matrix --markdown          # what every pair of formats loses
```

**11. Calibrate timing against a real app** (needs the click-track fixtures; read-only).
See `docs/TESTING.md` for the full owner's guide.

```text
truelib calibrate --from traktor=collection.nml --app-version "Traktor Pro 4.x"
```

Useful options on `convert`/`sync`: `--mode create|upsert|replace` (upsert never deletes;
replace also removes what the source does not have), `--cues overwrite|fill-empty|skip`,
`--playlist NAME` (only this playlist), `--fit key=value`, `--format-option key=value`.
See `truelib convert --help`.

## Safety

- **Back up your libraries yourself too.** TrueLibrary backs up each file it is about to
  change and prints a backup ID (`truelib backup restore <id>` puts it back), but the
  software is unproven against real apps. There is no automatic restore if a write fails
  half-way: the files are written atomically, but check the result.
- **Close the DJ app** you are writing to. A running target is refused (exit code 3) unless
  you pass `--force`, which you should not.
- **Serato writes tags into your audio files.** Serato keeps cues in the files themselves, so
  writing to Serato modifies audio files (guarded by hashing, a backup copy and an atomic
  swap) and needs `--yes`.
- **Experimental writers.** `rekordbox-db`, `rekordbox-usb`, `serato`, `engine`, `mixxx`,
  `djay` and `djuced` were built from public descriptions and synthetic data only. Writing to
  any of them needs `--experimental` (reads never do). Use a copy of the library first.
- **Reading is read-only.** `detect`, `inspect`, `validate` and `matrix` never write.
- **Embedding the library skips these checks.** Calling a format writer directly from Rust
  does not take a backup or check for a running app; the `truelib-pipeline` crate does.

## Timing

Different DJ programs place cue points relative to slightly different time origins for
MP3 and AAC files (encoder delay, decoder delay, priming), which can shift a cue by tens of
milliseconds. TrueLibrary has a model for this, but **only the offset between Mixxx and
rekordbox (MP3) is measured so far: every other app is treated as "gapless" (no shift).** Cues on MP3/AAC files may be
off by an encoder delay (roughly 20-50 ms) in some apps; WAV, AIFF and FLAC are not
affected by this. See [docs/TIMING.md](docs/TIMING.md) for the model, the calibration
procedure and the current status.

## FAQ

See [docs/users/faq.md](docs/users/faq.md).

## Library use

The crates `truelib-core` (format trait, registry, errors) and `truelib-pipeline`
(read, merge, fit, back up, write, verify) can be embedded in other Rust programs; see
the examples in their crate documentation (`cargo doc --open -p truelib-pipeline`).

## Credits and licenses

- Licensed under the MIT license. Third-party attributions and the sources consulted for each
  format are in [THIRD_PARTY.md](THIRD_PARTY.md).
- rekordbox database and USB-export support builds on `rb-exp` (MIT).
- This software is based in part on the work of the Independent JPEG Group (via the
  `jpeg-encoder` crate used by `rb-exp`).
- Product names (rekordbox, Serato, Traktor, VirtualDJ, Engine DJ, Mixxx, djay, DJUCED, iTunes)
  belong to their owners; TrueLibrary is not affiliated with or endorsed by them.
