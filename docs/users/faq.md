# FAQ

**Is it safe to use on my real library?** It is pre-release and has only been tested on
synthetic data. Keep your own backups, use `--dry-run`, and try on a copy first. See the
Safety section of the README.

**Why does Serato need `--yes`?** Serato stores cues inside your audio files, so writing to
Serato edits those files (safely: hashed, backed up, atomic). `--yes` confirms you accept that.

**My cues are slightly early or late in the new app.** Cue timing for MP3 and AAC is not
calibrated yet; see [TIMING](../TIMING.md). WAV/AIFF/FLAC are not affected by encoder delay.

**What gets lost?** It depends on the pair. `truelib matrix` or `--dry-run` shows it;
[CAPABILITIES](../CAPABILITIES.md) lists every pair.

**It says the app is running.** Close the DJ app (exit code 3). `--force` overrides this but
risks corrupting the library.

**I changed my mind.** `truelib backup list`, then `truelib backup restore <id>`. A backup holds
the files that one write changed, so to undo several writes restore the newest backup first.

**My music is at a different path on the new computer.** Use `--map-path "OLD=NEW"`.

**Does it upload anything?** No. It never touches the network.

**Which writers are experimental?** All but rekordbox XML, Traktor, VirtualDJ and the
playlist formats, and even those are unverified. The experimental ones (`rekordbox-db`, `rekordbox-usb`, `serato`, `engine`, `mixxx`, `djay`, `djuced`)
additionally need `--experimental` to write.

**Can I use it from my own Rust program?** Yes; see the crate docs of `truelib-core` and
`truelib-pipeline`. Direct format writes do not take backups; the pipeline does.
