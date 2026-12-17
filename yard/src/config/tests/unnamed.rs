//! The table of a repo the config does not name.

use super::*;

/// `Repo::unnamed` holds what the hand-written table `yard live` used
/// before it: `main`, a failing check, and each key's default.
#[test]
fn an_unnamed_repo_reads_each_keys_default() {
    let repo = Repo::unnamed();
    assert_eq!(repo.base_branch, "main");
    assert_eq!(repo.check, "false");
    assert_eq!(repo.ci_start_minutes, DEFAULT_CI_START_MINUTES);
    assert_eq!(
        repo.merge_full_review_lines,
        DEFAULT_MERGE_FULL_REVIEW_LINES
    );
    assert!(repo.red_main_holds_merges);
    assert!(repo.rerun_failed_checks);
    assert!(repo.file_flake_tickets);
    assert_eq!(repo.receipt_days, 3);
    assert_eq!(repo.overlap_wait_minutes, 240);
    assert_eq!(repo.fix_cancel_after_secs, 60);
    assert_eq!(repo.fix_cancel_max_fraction, Fraction(0.5));
    assert_eq!(repo.job_build_dir, JobBuildDir::Slot);
    assert_eq!((repo.build_mem_gb, repo.build_free_gb), (0, 0));
    assert_eq!(repo.second_review, None);
    assert_eq!(repo.ci_verdict, None);
    assert_eq!(repo.pipeline, None);
    assert!(repo.required_checks.is_empty() && repo.deep_paths.is_empty());
}
