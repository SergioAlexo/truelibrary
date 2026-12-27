//! Capability-aware downgrade of a canonical library for a target format, plus loss report.
//!
//! [`fit`] is a pure function: it turns any canonical [`Library`](truelib_model::Library)
//! into one the target format can store (as described by its
//! [`Capabilities`](truelib_core::Capabilities)) and returns every compromise as a
//! [`Loss`](truelib_core::Loss). Writers receive the fitted library and stay simple.
//!
//! Rules (each tunable in [`FitPolicy`]):
//!
//! 1. Positions: negative or non-finite positions are clamped to 0, positions beyond the
//!    track duration to the duration (`PositionClamped`). A loop/intro/outro whose end no
//!    longer lies after its start becomes a plain cue.
//! 2. Targets without any cue support lose all cues (one aggregated loss).
//! 3. Cue kinds the target lacks (Load, Fade In, Fade Out, Intro, Outro, Jump) become memory
//!    cues named after the kind, or are dropped ([`KindFallback`]).
//! 4. Loops: no loop support → a memory cue at the loop start (`LoopDropped`, "converted to
//!    cue") or dropped; memory-only targets demote hot loops. Hot loops share the hot-cue
//!    slot space when the target says `shares_slots`.
//! 5. Hot cues in slots the target does not have (or that collide) are demoted to memory
//!    cues (`HotCueDemotedToMemory`) or dropped (`HotCueDropped`). `compact_slots` moves
//!    A, C, E to A, B, C first.
//! 6. Memory cues beyond the target's limit: the earliest N are kept. Memory loops do not
//!    count, but a target with no memory cues at all (`Limit::None`) drops them too.
//! 7. Cue names are removed or truncated to `max_cue_name_len` characters (`NameTruncated`).
//! 8. Colours are mapped to the nearest palette entry (`ColorApproximated` when the CIE76
//!    ΔE exceeds the policy threshold) or removed.
//! 9. Grids: variable → constant uses [`BeatGrid::anchor_bpm`](truelib_model::BeatGrid::anchor_bpm)
//!    and reports the maximum drift (`GridSimplified`); no grid support drops the grid but
//!    keeps (or fills in) the track BPM.
//! 10. Rating, play count and other unsupported fields are dropped with one loss per field
//!     per library (`FieldUnsupported`).
//! 11. Smart playlists are materialized into plain playlists, evaluating the canonical
//!     rules ([`rules_match`]) when no materialized entries exist; folders are flattened
//!     into names `Folder / Sub / Playlist`.
//!
//! [`satisfies`] / [`violations`] check that a library fits a capability set;
//! `fit` always produces a library that satisfies the capabilities it was given (with the
//! default policy) and is idempotent: `fit(fit(x)) == fit(x)`.
//!
//! [`LossSummary`] aggregates losses for the CLI report; [`pair_losses`] describes
//! statically what is lost between two formats (`truelib matrix`).
//!
//! Owning task: T06 (see `docs/plan/tasks/`).

#![warn(missing_docs)]

mod check;
mod cues;
mod fit;
mod pair;
mod playlists;
mod policy;
mod rules;
mod sink;
mod summary;

pub use check::{satisfies, violations};
pub use fit::{fit, fit_cues_only};
pub use pair::pair_losses;
pub use policy::{FitPolicy, KindFallback, PolicyError};
pub use rules::{rule_matches, rules_match};
pub use summary::LossSummary;
