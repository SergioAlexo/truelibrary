//! [`LossSummary`]: loss counts per kind plus a few examples, for the CLI report.

use serde::{Deserialize, Serialize};
use std::fmt;
use truelib_core::{Loss, LossKind};

/// Aggregated view of a loss list: how many of each [`LossKind`] and the first
/// [`LossSummary::MAX_EXAMPLES`] losses verbatim.
///
/// Counts are loss entries; per-field losses that [`fit`](crate::fit) aggregates (rating,
/// play count, ...) count once and carry the item count in their detail.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LossSummary {
    /// Total number of losses.
    pub total: usize,
    /// Count per kind, in order of first occurrence. `FieldUnsupported` kinds with different
    /// field names are counted separately.
    pub by_kind: Vec<(LossKind, usize)>,
    /// The first [`LossSummary::MAX_EXAMPLES`] losses.
    pub examples: Vec<Loss>,
}

impl LossSummary {
    /// How many losses are kept verbatim in [`LossSummary::examples`].
    pub const MAX_EXAMPLES: usize = 20;

    /// Summarizes `losses`.
    pub fn new(losses: &[Loss]) -> LossSummary {
        let mut s = LossSummary::default();
        for l in losses {
            s.add(l);
        }
        s
    }

    /// Adds one loss.
    pub fn add(&mut self, loss: &Loss) {
        self.total += 1;
        match self.by_kind.iter_mut().find(|(k, _)| *k == loss.kind) {
            Some((_, n)) => *n += 1,
            None => self.by_kind.push((loss.kind.clone(), 1)),
        }
        if self.examples.len() < Self::MAX_EXAMPLES {
            self.examples.push(loss.clone());
        }
    }

    /// Number of losses of `kind`.
    pub fn count(&self, kind: &LossKind) -> usize {
        self.by_kind
            .iter()
            .find(|(k, _)| k == kind)
            .map_or(0, |(_, n)| *n)
    }

    /// True if there were no losses.
    pub fn is_empty(&self) -> bool {
        self.total == 0
    }
}

impl Extend<Loss> for LossSummary {
    fn extend<I: IntoIterator<Item = Loss>>(&mut self, iter: I) {
        for l in iter {
            self.add(&l);
        }
    }
}

fn kind_name(kind: &LossKind) -> String {
    match kind {
        LossKind::FieldUnsupported(f) => format!("unsupported field ({f})"),
        LossKind::CueKindConverted(k) => format!("{k} cue converted or dropped"),
        LossKind::TrackSkipped(r) => format!("track skipped ({r})"),
        other => format!("{other:?}"),
    }
}

impl fmt::Display for LossSummary {
    /// Multi-line text report: totals per kind, then the examples.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_empty() {
            return writeln!(f, "no losses");
        }
        writeln!(f, "{} loss(es):", self.total)?;
        for (k, n) in &self.by_kind {
            writeln!(f, "  {n:>6}  {}", kind_name(k))?;
        }
        writeln!(f, "examples:")?;
        for l in &self.examples {
            let mut ctx = String::new();
            if let Some(t) = l.track {
                ctx = format!("track {}: ", t.0);
            } else if let Some(p) = &l.playlist {
                ctx = format!("playlist {p}: ");
            }
            writeln!(f, "  - {ctx}{}", l.detail)?;
        }
        if self.total > self.examples.len() {
            writeln!(f, "  ... and {} more", self.total - self.examples.len())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use truelib_model::TrackId;

    fn loss(kind: LossKind, i: u32) -> Loss {
        Loss {
            track: Some(TrackId(i)),
            playlist: None,
            kind,
            detail: format!("detail {i}"),
        }
    }

    #[test]
    fn counts_and_examples() {
        let mut losses: Vec<Loss> = (0..30).map(|i| loss(LossKind::HotCueDropped, i)).collect();
        losses.push(loss(LossKind::FieldUnsupported("rating".into()), 99));
        losses.push(loss(LossKind::FieldUnsupported("play count".into()), 98));
        let s = LossSummary::new(&losses);
        assert_eq!(s.total, 32);
        assert_eq!(s.count(&LossKind::HotCueDropped), 30);
        assert_eq!(s.count(&LossKind::FieldUnsupported("rating".into())), 1);
        assert_eq!(s.count(&LossKind::LoopDropped), 0);
        assert_eq!(s.by_kind.len(), 3);
        assert_eq!(s.examples.len(), LossSummary::MAX_EXAMPLES);
        let text = s.to_string();
        assert!(text.contains("32 loss(es)"));
        assert!(text.contains("unsupported field (rating)"));
        assert!(text.contains("... and 12 more"));
        let json = serde_json::to_string(&s).unwrap();
        let back: LossSummary = serde_json::from_str(&json).unwrap();
        assert_eq!(back, s);
        assert_eq!(LossSummary::new(&[]).to_string(), "no losses\n");
    }
}
