//! Measured confirmation rate per evidence grade. The calibration curve is a
//! universe property: how often facts at each grade actually held when probed,
//! so overconfidence is published rather than assumed.

use std::collections::BTreeMap;
use tensor_identity::Grade;

/// One grade's measured confirmation record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GradeCalibration {
    /// Confirmed probes.
    pub confirmed: u64,
    /// Refuted probes.
    pub refuted: u64,
}

impl GradeCalibration {
    /// Total probes.
    #[must_use]
    pub const fn probes(&self) -> u64 {
        self.confirmed + self.refuted
    }

    /// Measured confirmation rate; `None` with no probes.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn confidence(&self) -> Option<f64> {
        if self.probes() == 0 {
            None
        } else {
            Some(self.confirmed as f64 / self.probes() as f64)
        }
    }
}

/// Measured confirmation rate per evidence grade.
#[derive(Clone, Debug, Default)]
pub struct Calibration {
    grades: BTreeMap<Grade, GradeCalibration>,
}

impl Calibration {
    /// Create an empty grade calibration table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record one probe outcome for a grade.
    pub fn record(&mut self, grade: Grade, confirmed: bool) {
        let entry = self.grades.entry(grade).or_default();
        if confirmed {
            entry.confirmed = entry.confirmed.saturating_add(1);
        } else {
            entry.refuted = entry.refuted.saturating_add(1);
        }
    }

    /// One grade's record, when probed.
    #[must_use]
    pub fn grade(&self, grade: Grade) -> Option<GradeCalibration> {
        self.grades.get(&grade).copied()
    }

    /// Measured confirmation rate for one grade, when probed.
    #[must_use]
    pub fn confidence(&self, grade: Grade) -> Option<f64> {
        self.grades.get(&grade).and_then(GradeCalibration::confidence)
    }

    /// Claimed minus measured confirmation, positive when overconfident.
    #[must_use]
    pub fn overconfidence(&self, grade: Grade, claimed: f64) -> Option<f64> {
        self.confidence(grade).map(|measured| claimed - measured)
    }

    /// Whole curve in grade order.
    #[must_use]
    pub fn curve(&self) -> Vec<(Grade, GradeCalibration)> {
        self.grades
            .iter()
            .map(|(grade, record)| (*grade, *record))
            .collect()
    }

    /// Whether any probe was recorded.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.grades.is_empty()
    }
}
