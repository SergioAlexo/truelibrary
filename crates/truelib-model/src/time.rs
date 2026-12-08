//! Time on the canonical timeline and tolerance helpers.

use serde::{Deserialize, Serialize};
use std::ops::{Add, Sub};

/// Default tolerance for comparing positions, in milliseconds (PLAN section 7).
pub const TIMING_TOLERANCE_MS: f64 = 1.0;

/// Default tolerance for comparing BPM values (PLAN section 7).
pub const BPM_TOLERANCE: f64 = 0.001;

/// `true` if `a` and `b` differ by at most `tol` (inclusive). NaN never compares equal.
///
/// Use it for both positions (`Ms.0`, tolerance [`TIMING_TOLERANCE_MS`]) and BPM
/// (tolerance [`BPM_TOLERANCE`]).
pub fn approx_eq(a: f64, b: f64, tol: f64) -> bool {
    (a - b).abs() <= tol
}

/// A position or duration in milliseconds on the **canonical timeline**.
///
/// `t = 0` is the first PCM sample a gapless-correct decoder outputs (encoder delay and
/// padding removed). Format adapters convert to and from native units with
/// `truelib_timing::TimingFrame`; nothing else should shift positions.
#[derive(Debug, Clone, Copy, Default, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Ms(pub f64);

impl Ms {
    /// Zero.
    pub const ZERO: Ms = Ms(0.0);

    /// Builds a position from seconds.
    pub fn from_secs(secs: f64) -> Ms {
        Ms(secs * 1000.0)
    }

    /// The position in seconds.
    pub fn as_secs(self) -> f64 {
        self.0 / 1000.0
    }

    /// `true` if `self` and `other` are within `tol` milliseconds.
    pub fn approx_eq(self, other: Ms, tol: f64) -> bool {
        approx_eq(self.0, other.0, tol)
    }
}

impl Add for Ms {
    type Output = Ms;
    fn add(self, rhs: Ms) -> Ms {
        Ms(self.0 + rhs.0)
    }
}

impl Sub for Ms {
    type Output = Ms;
    fn sub(self, rhs: Ms) -> Ms {
        Ms(self.0 - rhs.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approx() {
        assert!(approx_eq(1.0, 1.0009, BPM_TOLERANCE));
        assert!(!approx_eq(1.0, 1.002, BPM_TOLERANCE));
        assert!(!approx_eq(f64::NAN, f64::NAN, 1.0));
        assert!(Ms(10.0).approx_eq(Ms(11.0), TIMING_TOLERANCE_MS));
        assert!(!Ms(10.0).approx_eq(Ms(11.5), TIMING_TOLERANCE_MS));
    }

    #[test]
    fn arithmetic_and_units() {
        assert_eq!(Ms(1.5) + Ms(2.0), Ms(3.5));
        assert_eq!(Ms(1.5) - Ms(2.0), Ms(-0.5));
        assert_eq!(Ms::from_secs(1.25), Ms(1250.0));
        assert_eq!(Ms(500.0).as_secs(), 0.5);
        assert_eq!(serde_json::to_string(&Ms(1.5)).unwrap(), "1.5");
    }
}
