//! Whether a job's `yard` commands reach `yardd`
//! (`docs/design/harness.md`, "When a session is not resumed").
//!
//! The command line marks the job's directory when `yardd` gives it no
//! answer and clears the mark on the next answer, so a mark left at the end
//! of a job means its session could not reach `yardd`.
//!
//! Holds: the mark.
//!
//! Edit it for: what makes a session count as unable to reach `yardd`.

use std::fs;
use std::path::Path;

/// The mark's file in the job directory.
const MARK: &str = "yardd-unreachable";

/// Record whether `yardd` answered a command of the job whose slot waits
/// (`YARD_SLOT_WAITS`) are under `waits`, beside which the mark is kept. A
/// failure to write it is ignored: the command's own result matters more.
pub(crate) fn note(waits: &Path, reached: bool) {
    let Some(dir) = waits.parent() else {
        return;
    };
    let _ = if reached {
        fs::remove_file(dir.join(MARK))
    } else {
        fs::write(dir.join(MARK), "")
    };
}

/// Whether the last command of the job in `dir` got no answer.
pub(crate) fn lost(dir: &Path) -> bool {
    dir.join(MARK).exists()
}
