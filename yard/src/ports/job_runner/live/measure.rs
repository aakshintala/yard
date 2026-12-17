//! What a check's runs measured, read for its result (`docs/design/repos.md`
//! section 6).

use std::fs;

use super::{LiveJobRunner, base_key, rerun_key, supervise};
use crate::ports::job_runner::BuildMeasure;
use crate::ports::job_runner::split;

impl LiveJobRunner {
    /// What the check `key` measured (repos.md section 6): the peak memory
    /// of its own run, its rerun and its base run, each a build of its own,
    /// and the time of its own run and its base run. A run with no `measure`
    /// gives nothing.
    pub(super) fn check_measure(&self, key: &str) -> BuildMeasure {
        let read = |key: &str| -> BuildMeasure {
            fs::read_to_string(self.dir(key).join(supervise::MEASURE))
                .ok()
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_default()
        };
        let (check, rerun, base) = (read(key), read(&rerun_key(key)), read(&base_key(key)));
        let test_key = split::test_key(key);
        let test = read(&test_key);
        BuildMeasure {
            test_peak_mem_mb: test.peak_mem_mb,
            test_disk_mb: test.test_disk_mb,
            peak_mem_mb: check.peak_mem_mb,
            rerun_peak_mem_mb: rerun.peak_mem_mb,
            base_peak_mem_mb: base.peak_mem_mb,
            run_ms: check.run_ms,
            base_ms: base.run_ms,
        }
    }
}
