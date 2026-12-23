# User guides

One page per app. These are written for DJs; the notes TrueLibrary's developers use while
implementing a format live in [`../formats/`](../formats/).

**Status words** (used on every page):

- **stable**: file-based, written atomically, backed up first, covered by round-trip tests
  on synthetic data. The encodings could still differ in details from the real app.
- **experimental**: more likely to be rejected or misread by the real app (database schema,
  binary tags, hardware players), or modifies your audio files.
- **unverified with a real app**: applies to **every** writer and reader today. All tests use
  synthetic fixtures built from public descriptions of the formats; nobody has yet checked
  the output in the real program. This is tracked by the real-app checklist in
  `docs/plan/STATUS.md`.

Pages: [rekordbox](rekordbox.md) · [Serato](serato.md) · [Traktor](traktor.md) ·
[VirtualDJ](virtualdj.md) · [Engine DJ](engine.md) · [Mixxx](mixxx.md) · [djay](djay.md) ·
[DJUCED](djuced.md) · [playlists and iTunes](playlists.md) · [FAQ](faq.md) ·
[timing](../TIMING.md) · [what each pair of formats loses](../CAPABILITIES.md)
