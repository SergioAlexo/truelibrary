//! Cue points and loops.

use crate::{Ms, Rgb};
use serde::{Deserialize, Serialize};

/// What a [`Cue`] marks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum CueKind {
    /// Plain cue point.
    #[default]
    Cue,
    /// Loop (`end` is `Some`).
    Loop,
    /// Load marker (where the track is cued when loaded).
    Load,
    /// Fade-in marker.
    FadeIn,
    /// Fade-out marker.
    FadeOut,
    /// Intro section (`end` is `Some`).
    Intro,
    /// Outro section (`end` is `Some`).
    Outro,
    /// Jump / beat-jump cue: playback jumps from `start` to `target`.
    Jump {
        /// Jump destination on the canonical timeline.
        target: Ms,
    },
}

/// A hot cue, memory cue or loop.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Cue {
    /// What the cue marks.
    pub kind: CueKind,
    /// Position (loop / section start) on the canonical timeline.
    pub start: Ms,
    /// End position; `Some` for [`CueKind::Loop`], [`CueKind::Intro`], [`CueKind::Outro`].
    pub end: Option<Ms>,
    /// `Some(0..)` = hot cue / hot loop slot (`0` = A); `None` = memory cue.
    pub slot: Option<u8>,
    /// Cue name / label.
    pub name: Option<String>,
    /// Cue colour.
    pub color: Option<Rgb>,
    /// Auto-engaged loop (rekordbox "active loop", Traktor repeat).
    pub active_loop: bool,
    /// Locked against editing.
    pub locked: bool,
}

impl Cue {
    /// A memory cue of `kind` at `start`, all other fields default.
    pub fn new(kind: CueKind, start: Ms) -> Cue {
        Cue {
            kind,
            start,
            ..Cue::default()
        }
    }

    /// `true` if this cue occupies a hot cue / hot loop slot.
    pub fn is_hot(&self) -> bool {
        self.slot.is_some()
    }

    /// `true` for [`CueKind::Loop`].
    pub fn is_loop(&self) -> bool {
        matches!(self.kind, CueKind::Loop)
    }

    /// `true` if the kind requires an `end` (loop, intro, outro).
    pub fn kind_has_end(&self) -> bool {
        matches!(self.kind, CueKind::Loop | CueKind::Intro | CueKind::Outro)
    }

    /// `end - start`, if there is an end.
    pub fn length(&self) -> Option<Ms> {
        self.end.map(|e| e - self.start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers() {
        let mut c = Cue::new(CueKind::Loop, Ms(1000.0));
        assert!(!c.is_hot());
        assert!(c.is_loop());
        assert!(c.kind_has_end());
        assert_eq!(c.length(), None);
        c.end = Some(Ms(1500.0));
        c.slot = Some(2);
        assert!(c.is_hot());
        assert_eq!(c.length(), Some(Ms(500.0)));
        let j = Cue::new(CueKind::Jump { target: Ms(5.0) }, Ms(1.0));
        assert!(!j.kind_has_end() && !j.is_loop());
    }

    #[test]
    fn serde_shape() {
        let c = Cue::new(CueKind::Jump { target: Ms(5.0) }, Ms(1.0));
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!(v["kind"], serde_json::json!({"Jump": {"target": 5.0}}));
        let back: Cue = serde_json::from_value(v).unwrap();
        assert_eq!(back, c);
        let plain: Cue = serde_json::from_str(r#"{"kind":"Loop","start":2.0,"end":3.0}"#).unwrap();
        assert_eq!(plain.kind, CueKind::Loop);
        assert_eq!(plain.end, Some(Ms(3.0)));
    }
}
