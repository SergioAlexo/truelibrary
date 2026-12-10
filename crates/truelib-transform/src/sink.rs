//! Loss collection shared by the fitting passes.

use std::collections::BTreeMap;
use truelib_core::{CueKindTag, Loss, LossKind};
use truelib_model::{Ms, TrackId};

/// Collects per-item losses plus per-field aggregated losses (rule 10).
#[derive(Default)]
pub(crate) struct Sink {
    losses: Vec<Loss>,
    /// field name → (item count, reason)
    aggregated: BTreeMap<&'static str, (usize, &'static str)>,
}

impl Sink {
    /// A loss about one track.
    pub(crate) fn track(&mut self, track: TrackId, kind: LossKind, detail: String) {
        self.losses.push(Loss {
            track: Some(track),
            playlist: None,
            kind,
            detail,
        });
    }

    /// A loss about one playlist.
    pub(crate) fn playlist(&mut self, playlist: String, kind: LossKind, detail: String) {
        self.losses.push(Loss {
            track: None,
            playlist: Some(playlist),
            kind,
            detail,
        });
    }

    /// Counts `n` items of an unsupported field; reported once per library.
    pub(crate) fn field(&mut self, field: &'static str, n: usize, reason: &'static str) {
        if n == 0 {
            return;
        }
        let e = self.aggregated.entry(field).or_insert((0, reason));
        e.0 += n;
    }

    /// All losses: per-item ones in the order they occurred, then one per aggregated field.
    pub(crate) fn finish(mut self) -> Vec<Loss> {
        for (field, (n, reason)) in self.aggregated {
            self.losses.push(Loss {
                track: None,
                playlist: None,
                kind: LossKind::FieldUnsupported(field.to_string()),
                detail: format!("{field}: {reason} ({n} item(s) affected)"),
            });
        }
        self.losses
    }
}

/// `"12.345 s"`.
pub(crate) fn fmt_pos(ms: Ms) -> String {
    format!("{:.3} s", ms.0 / 1000.0)
}

/// Hot cue slot letter (`0` → `A`); slots beyond `Z` as `#27`, `#28`, ...
pub(crate) fn slot_label(slot: u8) -> String {
    if slot < 26 {
        char::from(b'A' + slot).to_string()
    } else {
        format!("#{}", u16::from(slot) + 1)
    }
}

/// Human name of a cue kind (`"Fade In"`), also used as a converted cue's name.
pub(crate) fn kind_label(tag: CueKindTag) -> &'static str {
    match tag {
        CueKindTag::Cue => "Cue",
        CueKindTag::Loop => "Loop",
        CueKindTag::Load => "Load",
        CueKindTag::FadeIn => "Fade In",
        CueKindTag::FadeOut => "Fade Out",
        CueKindTag::Intro => "Intro",
        CueKindTag::Outro => "Outro",
        CueKindTag::Jump => "Jump",
    }
}
