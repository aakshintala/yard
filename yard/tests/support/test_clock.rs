//! Shared clock file for tests that start real processes.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

pub struct TestClock {
    path: PathBuf,
    millis: u128,
}
impl TestClock {
    pub fn new(dir: &Path) -> Self {
        let clock = Self {
            path: dir.join("clock"),
            millis: 0,
        };
        std::fs::write(&clock.path, "0").unwrap();
        clock
    }
    pub fn command(&self, command: &mut Command) {
        command.env("YARD_TEST_CLOCK", &self.path);
    }
    pub fn skip(&mut self, duration: Duration) {
        self.millis += duration.as_millis();
        let next = self.path.with_extension("next");
        std::fs::write(&next, self.millis.to_string()).unwrap();
        std::fs::rename(next, &self.path).unwrap();
    }
}
