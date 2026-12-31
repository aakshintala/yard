//! The live runner against a stand-in `claude` harness ([`setup::FAKE_CLAUDE`]): a
//! shell script each test writes into its `bin`, which the config's
//! `[harness.claude]` names, serving the `example/` models. Each run counts
//! itself in `claude.count`, keeps its argv, environment and first stdin line,
//! and prints the stream the test set with [`Setup::record`] or `claude.stdout`.
//!
//! The text of every record ends, as a real model's does, with the
//! `STATUS: <status>` line the harness layer tells the model to end with.
//!
//! The harness is in [`setup`]; this file holds no tests, only the
//! modules that do, each by area.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;

use super::*;
use crate::ports::job_runner::MergeConflict;
use crate::store::{Cause, Finding, FindingState, TicketKind};
use crate::testing::wait::{self, wait_until};
use crate::testing::yard_binary;
use crate::types::{CommitSha, FindingId, ReviewId, TicketId, Tier};

mod auto_mode;
mod base_runs;
mod briefs;
mod browser_to_ci;
mod builtin_jobs;
mod checks;
mod code_review;
mod every_job;
mod fiber_end;
mod fiber_tmp;
mod fix_again;
mod format;
mod jobs;
mod machine_reruns;
mod measure;
mod merge_generated;
mod models;
mod output_secrets;
mod outputs;
mod owner_messages;
mod pace;
mod pasted_text;
mod processes;
mod prompts;
mod records;
mod repair_briefs;
mod reruns;
mod sccache;
mod sends;
mod sessions;
mod setup;
mod shared_prefix;
mod skills;
mod slots;
mod split;
mod stale_lock;
mod supervisor;
mod temp_dirs;
mod test_guidance;
mod test_phase;
mod test_report;
mod test_threads;
mod threads;
mod tokens;
mod waits;
mod witness;
mod worktree_build;

/// The prompt the live runner writes for `spec`, for a test of another
/// module: what a job started elsewhere would be sent.
pub(crate) fn prompt_of(spec: &JobSpec) -> String {
    let setup = setup::Setup::new("prompt-of");
    let spec = JobSpec {
        worktree: setup.root.join("worktree"),
        models: None,
        ..spec.clone()
    };
    let runner = LiveJobRunner::new(setup.config());
    runner.prepare(&spec).unwrap().prompt.unwrap()
}
use setup::{
    DirWatch, MINUTE, Setup, entry, flaky_check, kill_supervisor, nowhere_under, p, recorded,
    rerun_log, run_git, running, wait_for_file, without_unread_note,
};
use witness::{Witness, wait_for_session};
