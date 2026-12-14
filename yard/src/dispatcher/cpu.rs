//! Each host's CPU pressure, sampled for `GET /api/system` (repos.md,
//! Amendment 2026-12-12, section 6).

use super::Dispatcher;

impl Dispatcher {
    /// Keep `host`'s latest CPU pressure as a sample, at most once a
    /// minute. A host whose worker is not connected has no current reading:
    /// its slots still hold the last one it sent, and keeping that each
    /// minute of its downtime would invent readings, so none is kept.
    pub(super) fn sample_cpu_pressure(&self, host: &str) {
        if !super::connected(&self.config, &self.shared, host) {
            return;
        }
        let Some(pressure) = self
            .shared
            .slots(host)
            .gauges()
            .and_then(|gauges| gauges.cpu_pressure)
        else {
            return;
        };
        if let Err(error) = self.store.note_cpu_pressure(host, pressure) {
            eprintln!("yardd: keeping {host}'s CPU pressure: {error}");
        }
    }
}
