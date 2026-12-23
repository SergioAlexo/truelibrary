# TrueLibrary

TrueLibrary: move your DJ library between any DJ software, cues intact.

**Status: work in progress.** Nothing is usable yet; see `docs/plan/` for the plan.

The command-line tool is called `truelib`.

License: MIT (see `LICENSE`). Third-party code attributions: `THIRD_PARTY.md`.

## Usage (`truelib`)

```text
truelib formats                                  # supported formats, read/write
truelib detect                                   # find libraries on this machine (read-only)
truelib inspect --from traktor [--track "name"] [--json]
truelib convert --from rekordbox-xml=rekordbox.xml --to traktor=collection.nml --dry-run
truelib convert --from serato --to rekordbox-xml=out.xml --map-path "D:\Music=/Volumes/USB/Music"
truelib sync    --from traktor --to virtualdj,engine
truelib matrix [--markdown]                      # what each pair of formats loses
truelib backup list | restore <id>               # every write is backed up first
truelib validate --from rekordbox-xml=rekordbox.xml
```

`--from fmt` auto-detects the library; `--from fmt=<path>` names it. Always try
`--dry-run` first: it prints the plan and what would be lost and writes nothing. Before
every real write the files it touches are backed up and the backup ID is printed
(`truelib backup restore <id>` undoes it). A target app that is running is refused unless
`--force`; formats that modify audio files (Serato) need `--yes`. Global flags: `--json`,
`-v/--verbose`, `--quiet`, `--color auto|always|never`.

Exit codes: 0 ok, 1 error, 2 completed with losses (`--strict`), 3 app running, 4 user
aborted (or a confirmation was needed in a non-interactive session). The capability and
loss matrix is in `docs/CAPABILITIES.md` (regenerate: `TRUELIB_BLESS=1 cargo test -p truelib-cli matrix_markdown`).
