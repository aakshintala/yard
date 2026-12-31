//! The notes on a fix's evidence. A fix gives its evidence in its form's
//! `evidence` field, one entry per finding of at most 20 lines, which
//! `yard job end` checks (`docs/design/pipeline.md`, section 3). The
//! conductor records each entry on its finding (`finding.evidence`) and
//! notes on `fix.done` an entry it did not keep: one for a finding the fix
//! was not sent (review-rounds.md, section 3).

use serde::{Deserialize, Serialize};

use crate::values::ids::FindingId;

/// What became of evidence yard did not keep as given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Case {
    /// The finding was not one the job was sent: the evidence is ignored.
    NotSent,
}

impl Case {
    /// The note as the verify is shown it.
    pub fn says(self) -> &'static str {
        match self {
            Case::NotSent => {
                "the fix gave evidence for it though it was not sent it; it was ignored"
            }
        }
    }
}

/// A note on one finding's evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub finding: FindingId,
    pub case: Case,
}
