//! Whether a merge of main's resolution is read by one `merge` review or
//! resets the code and behaviour reviews (conductor-holes.md section 4).
//! Pure: it reads a [`Resolution`], the files of the job's commits after
//! the merge (t-802) and the repo's [`MergeMeasure`].

use serde::{Deserialize, Serialize};

use crate::config::MergeMeasure;
use crate::config::glob::any_matches;
use crate::ports::git::{Remerged, Resolution};

/// Which measure reset the reviews: the first that holds, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Full {
    /// The merge commit differs from git's own merge in a file that did not
    /// conflict.
    Unconflicted,
    /// It adds more lines than the repo's limit, markers left out.
    Added,
    /// It removes more lines than the limit, markers left out.
    Dropped,
    /// A conflicted file is binary, which neither count sees.
    Binary,
    /// It adds or removes a line in a file matching `merge_always_full`.
    AlwaysFull,
    /// More than one merge needs the full branch review to read all resolutions.
    MultipleMerges,
}

impl Full {
    /// What the PR body and a park say of the measure.
    pub(crate) fn describe(self) -> &'static str {
        match self {
            Full::Unconflicted => "it changed a file that did not conflict",
            Full::Added => "it added more lines than the limit",
            Full::Dropped => "it dropped more lines than the limit",
            Full::Binary => "a conflicted file is binary",
            Full::AlwaysFull => "it changed a file whose every change is reviewed in full",
            Full::MultipleMerges => "the repair merged main more than once",
        }
    }
}

/// The resolution's counts and whether it resets the reviews.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Measured {
    pub(crate) added: u32,
    pub(crate) dropped: u32,
    pub(crate) full: Option<Full>,
    /// What still resets them after a clean repeat review: more than
    /// [`REPEAT_ADDED_LINES`] added, a binary conflict or an always-full file.
    pub(crate) full_after_clean_repeat: Option<Full>,
}

impl Measured {
    /// `merge.resolved`'s `full` and `skipped`, `skip` when this is a
    /// conflict repair after a clean repeat in a repo that sets
    /// `merge_skip_repeat`. What stays full then does so even where the
    /// repo's own limit is higher.
    pub(crate) fn after_repeat(&self, skip: bool) -> (Option<Full>, Option<Full>) {
        match (skip, self.full_after_clean_repeat) {
            (false, _) => (self.full, None),
            (true, Some(still)) => (self.full.or(Some(still)), None),
            (true, None) => (None, self.full),
        }
    }
}

/// The added lines past which a conflict repair is read in full even after
/// a clean repeat review.
const REPEAT_ADDED_LINES: u32 = 100;

/// `follow_up` is the diff from the merge commit to the head the job left,
/// when the job committed after its merge: its lines count under the same
/// rules, but it is never a change to a file that did not conflict, which
/// reads the merge commit alone.
pub fn measure(resolution: &Resolution, follow_up: &[Remerged], config: &MergeMeasure) -> Measured {
    let mut measured = Measured::default();
    let mut always_full = false;
    let mut unconflicted = false;
    for file in &resolution.remerged {
        unconflicted |= !file.conflicted;
    }
    for file in resolution.remerged.iter().chain(follow_up) {
        if any_matches(&config.always_full, &file.path) && file.added + file.removed > 0 {
            always_full = true;
        }
        if any_matches(&config.uncounted, &file.path) {
            continue;
        }
        measured.added += file.added;
        measured.dropped += file.removed;
    }
    measured.full = if unconflicted {
        Some(Full::Unconflicted)
    } else if measured.added > config.limit {
        Some(Full::Added)
    } else if measured.dropped > config.limit {
        Some(Full::Dropped)
    } else if !resolution.binary.is_empty() {
        Some(Full::Binary)
    } else if always_full {
        Some(Full::AlwaysFull)
    } else {
        None
    };
    measured.full_after_clean_repeat = if measured.added > REPEAT_ADDED_LINES {
        Some(Full::Added)
    } else if !resolution.binary.is_empty() {
        Some(Full::Binary)
    } else if always_full {
        Some(Full::AlwaysFull)
    } else {
        None
    };
    measured
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Glob;

    fn file(path: &str, conflicted: bool, added: u32, removed: u32) -> Remerged {
        Remerged {
            path: path.to_string(),
            conflicted,
            added,
            removed,
        }
    }

    fn resolution(remerged: Vec<Remerged>, binary: &[&str]) -> Resolution {
        Resolution {
            remerged,
            binary: binary.iter().map(|file| file.to_string()).collect(),
            ..Resolution::default()
        }
    }

    fn globs(texts: &[&str]) -> Vec<Glob> {
        texts
            .iter()
            .map(|text| Glob::parse(text).unwrap())
            .collect()
    }

    #[test]
    fn a_resolution_under_the_limit_keeps_the_reviews() {
        let both = resolution(vec![file("src/a.rs", true, 0, 0)], &[]);
        let measured = measure(&both, &[], &MergeMeasure::default());
        assert_eq!(measured, Measured::default());
        let at = resolution(vec![file("a", true, 20, 0), file("b", true, 10, 30)], &[]);
        let measured = measure(&at, &[], &MergeMeasure::default());
        assert_eq!(
            (measured.added, measured.dropped, measured.full),
            (30, 30, None)
        );
    }

    #[test]
    fn each_measure_resets_the_reviews_and_is_named() {
        let config = MergeMeasure::default();
        let cases = [
            (resolution(vec![file("a", true, 31, 0)], &[]), Full::Added),
            (resolution(vec![file("a", true, 0, 31)], &[]), Full::Dropped),
            (
                resolution(vec![file("a", true, 0, 0), file("b", false, 1, 0)], &[]),
                Full::Unconflicted,
            ),
            (
                resolution(vec![file("a", true, 0, 0)], &["img.png"]),
                Full::Binary,
            ),
        ];
        for (resolution, full) in cases {
            assert_eq!(measure(&resolution, &[], &config).full, Some(full));
        }
        let limit = MergeMeasure {
            limit: 100,
            ..MergeMeasure::default()
        };
        let small = resolution(vec![file("a", true, 100, 100)], &[]);
        assert_eq!(measure(&small, &[], &limit).full, None);
    }

    #[test]
    fn uncounted_files_change_neither_count_and_always_full_files_reset_on_one_line() {
        let config = MergeMeasure {
            limit: 30,
            uncounted: globs(&["Cargo.lock"]),
            always_full: globs(&["docs/*.md"]),
        };
        let lock = resolution(
            vec![
                file("yard/Cargo.lock", true, 500, 400),
                file("a", true, 1, 1),
            ],
            &[],
        );
        let measured = measure(&lock, &[], &config);
        assert_eq!(
            (measured.added, measured.dropped, measured.full),
            (1, 1, None)
        );

        let doc = resolution(vec![file("docs/contracts.md", true, 1, 0)], &[]);
        assert_eq!(measure(&doc, &[], &config).full, Some(Full::AlwaysFull));
        let kept = resolution(vec![file("docs/contracts.md", true, 0, 0)], &[]);
        assert_eq!(measure(&kept, &[], &config).full, None);
    }

    #[test]
    fn after_a_clean_repeat_only_100_added_lines_binary_and_always_full_stay_full() {
        let config = MergeMeasure {
            always_full: globs(&["docs/*.md"]),
            ..MergeMeasure::default()
        };
        let cases = [
            // Past the repo's limit, dropped and unconflicted: no repeat.
            (
                resolution(vec![file("a", true, 100, 500), file("b", false, 0, 1)], &[]),
                (None, Some(Full::Unconflicted)),
            ),
            (
                resolution(vec![file("a", true, 101, 0)], &[]),
                (Some(Full::Added), None),
            ),
            // An earlier measure hides neither a binary nor an always-full file.
            (
                resolution(vec![file("a", true, 0, 500)], &["img.png"]),
                (Some(Full::Dropped), None),
            ),
            (
                resolution(vec![file("docs/a.md", false, 1, 0)], &[]),
                (Some(Full::Unconflicted), None),
            ),
        ];
        for (resolution, repaired) in cases {
            let measured = measure(&resolution, &[], &config);
            assert_eq!(measured.after_repeat(true), repaired);
        }
    }

    #[test]
    fn after_a_clean_repeat_over_100_added_lines_is_full_under_a_higher_limit() {
        let config = MergeMeasure {
            limit: 200,
            ..MergeMeasure::default()
        };
        let repair = resolution(vec![file("a", true, 101, 0)], &[]);
        let measured = measure(&repair, &[], &config);
        assert_eq!(measured.after_repeat(true), (Some(Full::Added), None));
        assert_eq!(measured.after_repeat(false), (None, None));
    }

    /// The job's commits after its merge count their lines under the same
    /// rules, and a change there is not a change to an unconflicted file.
    #[test]
    fn a_follow_up_adds_its_lines_and_never_counts_as_unconflicted() {
        let config = MergeMeasure {
            limit: 30,
            uncounted: globs(&["Cargo.lock"]),
            always_full: globs(&["docs/*.md"]),
        };
        let merge = resolution(vec![file("a", true, 10, 2)], &[]);
        let format = [file("b", false, 3, 3)];
        assert_eq!(
            measure(&merge, &format, &config),
            Measured {
                added: 13,
                dropped: 5,
                full: None,
                full_after_clean_repeat: None,
            }
        );
        let large = [file("b", false, 21, 0)];
        assert_eq!(measure(&merge, &large, &config).full, Some(Full::Added));
        let lock = [file("Cargo.lock", false, 500, 500)];
        assert_eq!(measure(&merge, &lock, &config).full, None);
        let doc = [file("docs/spec.md", false, 1, 0)];
        assert_eq!(measure(&merge, &doc, &config).full, Some(Full::AlwaysFull));
    }
}
