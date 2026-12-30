//! Passive merge-review reset reasons; configured measurement stays upstairs.

use serde::{Deserialize, Serialize};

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
