# Test fixtures

Fixtures are laid out as `<app>/<version>/`, for example `rekordbox/7.0.4/` or
`traktor/4.1/`. Each version directory holds the library files exactly as that app
version wrote them, plus any small audio files they reference.

- Fixtures are created by the owner following `docs/plan/HUMAN.md` (and organised by T03).
- Tests must never modify fixtures in place: copy them into a temp dir (`tempfile`) first.
- Anything under a `private/` directory is git-ignored (real-library samples that must not
  be committed).
