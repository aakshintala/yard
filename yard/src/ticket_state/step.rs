//! Compatibility step exports and configuration-dependent park hint assembly.
//! Passive step and park records live below storage in values.

pub use crate::values::step::*;

/// Config-dependent hint assembly on a passive park report.
pub(crate) trait ParkReportHints {
    fn with_hints(self, hints: &[crate::config::EnvironmentHint]) -> ParkReport;
}

impl ParkReportHints for ParkReport {
    /// The park with the hints whose pattern is in its `seen` added to
    /// `seen`, one line each, in config order, each hint once. The text
    /// matched is `seen` as given, before any hint: call this once, on a
    /// park just built, whatever its reason.
    fn with_hints(mut self, hints: &[crate::config::EnvironmentHint]) -> ParkReport {
        let mut added: Vec<&str> = Vec::new();
        for hint in crate::config::environment_hints(hints, &self.seen) {
            if !added.contains(&hint) {
                added.push(hint);
            }
        }
        for hint in added {
            self.seen = format!("{}\n{hint}", self.seen);
        }
        self
    }
}
