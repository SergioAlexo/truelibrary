# TrueLibrary plan: start here

| File | For |
|---|---|
| [PLAN.md](PLAN.md) | Architecture, canonical model, Format trait, safety rules, CLI, waves, risks |
| [AGENTS.md](AGENTS.md) | Rules every agent follows + the prompt to paste when dispatching a task |
| [tasks/](tasks/) | One self-contained brief per task (T00–T28); format tasks also read `tasks/_FORMAT_COMMON.md` |
| [HUMAN.md](HUMAN.md) | Things only the owner can do: fixtures from each DJ app, real-app checks, decisions |
| [STATUS.md](STATUS.md) | Status board, cross-crate requests, hand-offs, verification checklist |

## Dispatch order

1. **Sequential:** T00 → T01 → T02 (merge each before starting the next).
2. **Parallel (wave 1):** T03–T19. Up to ~6 at once is manageable for reviewing; suggested first batch: T05, T04, T06, T10, T11, T12. Then T07, T13, T14, T15, T16, T09. Then T08, T03, T17, T18, T19.
3. **Wave 2:** T20 (after T15), T21 + T22 (after T16; T22 also after T10), T23–T25 (after their spike rewrote the brief).
4. **Wave 3:** T26 (needs HUMAN H1–H3), T27, T28.

Every agent works in its own worktree/branch `task/Txx-slug`; you review and merge into `main`, then tick STATUS.md.
