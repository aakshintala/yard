//! Whether a merge of main's resolution is read by one `merge` review or
//! resets the code and behaviour reviews (conductor-holes.md section 4).
//! Pure: it reads a [`Resolution`] and the repo's [`MergeMeasure`].

use serde::{Deserialize, Serialize};

use crate::config::MergeMeasure;
use crate::config::glob::any_matches;
use crate::ports::git::Resolution;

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
}

impl Full {
    /// What the PR body and a park say of the measure.
    pub fn describe(self) -> &'static str {
        match self {
            Full::Unconflicted => "it changed a file that did not conflict",
            Full::Added => "it added more lines than the limit",
            Full::Dropped => "it dropped more lines than the limit",
            Full::Binary => "a conflicted file is binary",
            Full::AlwaysFull => "it changed a file whose every change is reviewed in full",
        }
    }
}

/// The resolution's counts and whether it resets the reviews.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Measured {
    pub added: u32,
    pub dropped: u32,
    pub full: Option<Full>,
}

pub fn measure(resolution: &Resolution, config: &MergeMeasure) -> Measured {
    let mut measured = Measured::default();
    let mut always_full = false;
    let mut unconflicted = false;
    for file in &resolution.remerged {
        unconflicted |= !file.conflicted;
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
    measured
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Glob;
    use crate::ports::git::Remerged;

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
        let measured = measure(&both, &MergeMeasure::default());
        assert_eq!(measured, Measured::default());
        let at = resolution(vec![file("a", true, 20, 0), file("b", true, 10, 30)], &[]);
        let measured = measure(&at, &MergeMeasure::default());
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
            assert_eq!(measure(&resolution, &config).full, Some(full));
        }
        let limit = MergeMeasure {
            limit: 100,
            ..MergeMeasure::default()
        };
        let small = resolution(vec![file("a", true, 100, 100)], &[]);
        assert_eq!(measure(&small, &limit).full, None);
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
        let measured = measure(&lock, &config);
        assert_eq!(
            (measured.added, measured.dropped, measured.full),
            (1, 1, None)
        );

        let doc = resolution(vec![file("docs/contracts.md", true, 1, 0)], &[]);
        assert_eq!(measure(&doc, &config).full, Some(Full::AlwaysFull));
        let kept = resolution(vec![file("docs/contracts.md", true, 0, 0)], &[]);
        assert_eq!(measure(&kept, &config).full, None);
    }
}
